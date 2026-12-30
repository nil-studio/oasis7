#!/usr/bin/env bash
set -euo pipefail

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
script_path="$repo_root/scripts/check-rust-file-size.sh"
tmp_dir=$(mktemp -d)
trap 'rm -rf "$tmp_dir"' EXIT

fixture_repo="$tmp_dir/repo"
mkdir -p "$fixture_repo/crates/demo/src" "$fixture_repo/tools/tool/src"
cd "$fixture_repo"
git init -q
git config user.email "test@example.invalid"
git config user.name "Test User"

cat >crates/demo/src/lib.rs <<'RS'
pub fn ok() {}
RS
cat >tools/tool/src/main.rs <<'RS'
fn main() {}
RS
git add crates/demo/src/lib.rs tools/tool/src/main.rs
git commit -q -m "valid rust files"

valid_out="$tmp_dir/valid.out"
OASIS7_RUST_FILE_SIZE_REPO_ROOT="$fixture_repo" "$script_path" >"$valid_out"
grep -q "oversized code files=0, test files=0, structural slice files=0, include targets=0, limit=1200" "$valid_out"
grep -q "check-rust-file-size: OK" "$valid_out"

# 1. Oversized Rust file (> 1200 lines) fails.
python3 - <<'PY'
from pathlib import Path

Path("crates/demo/src/large.rs").write_text(
    "".join(f"// line {i}\n" for i in range(1201)),
    encoding="utf-8",
)
PY
git add crates/demo/src/large.rs
if OASIS7_RUST_FILE_SIZE_REPO_ROOT="$fixture_repo" "$script_path" >"$tmp_dir/oversized.out" 2>&1; then
  echo "expected oversized Rust file to fail" >&2
  exit 1
fi
grep -q $'code\tcrates/demo/src/large.rs\t1201' "$tmp_dir/oversized.out"
grep -q "oversized code files=1, test files=0, structural slice files=0, include targets=0, limit=1200" "$tmp_dir/oversized.out"
git reset -q --hard HEAD

# 2. Numbered structural slice filename fails.
cat >crates/demo/src/split_part1.rs <<'RS'
pub fn split() {}
RS
git add crates/demo/src/split_part1.rs
if OASIS7_RUST_FILE_SIZE_REPO_ROOT="$fixture_repo" "$script_path" >"$tmp_dir/slice-file.out" 2>&1; then
  echo "expected structural slice file to fail" >&2
  exit 1
fi
grep -q $'slice_file\tcrates/demo/src/split_part1.rs\t-' "$tmp_dir/slice-file.out"
grep -q "structural slice files=1, include targets=0" "$tmp_dir/slice-file.out"
git reset -q --hard HEAD

# 3. Numbered structural include!("impl_part2.rs") target fails.
cat >crates/demo/src/lib.rs <<'RS'
include!("impl_part2.rs");
pub fn ok() {}
RS
git add crates/demo/src/lib.rs
if OASIS7_RUST_FILE_SIZE_REPO_ROOT="$fixture_repo" "$script_path" >"$tmp_dir/include-target.out" 2>&1; then
  echo "expected structural include target to fail" >&2
  exit 1
fi
grep -q $'include_target\tcrates/demo/src/lib.rs\timpl_part2.rs' "$tmp_dir/include-target.out"
grep -q "structural slice files=0, include targets=1" "$tmp_dir/include-target.out"
git reset -q --hard HEAD

# 4. Non-numbered semantic first-party include!(...) in crates/ and tools/ fails.
cat >crates/demo/src/lib.rs <<'RS'
include!("semantic_helper.rs");
pub fn ok() {}
RS
cat >tools/tool/src/main.rs <<'RS'
include!(r#"cli_helpers.rs"#);
fn main() {}
RS
git add crates/demo/src/lib.rs tools/tool/src/main.rs
if OASIS7_RUST_FILE_SIZE_REPO_ROOT="$fixture_repo" "$script_path" >"$tmp_dir/semantic-include.out" 2>&1; then
  echo "expected non-numbered semantic first-party include! to fail" >&2
  exit 1
fi
grep -q $'include_target\tcrates/demo/src/lib.rs\tsemantic_helper.rs' "$tmp_dir/semantic-include.out"
grep -q $'include_target\ttools/tool/src/main.rs\tcli_helpers.rs' "$tmp_dir/semantic-include.out"
grep -q "structural slice files=0, include targets=2" "$tmp_dir/semantic-include.out"
git reset -q --hard HEAD

# 5. Qualified std/core include!, alternate delimiters, and CARGO_MANIFEST_DIR concat! fail.
cat >crates/demo/src/lib.rs <<'RS'
std::include!["alt_bracket.rs"];
core::include! { "alt_brace.rs" }
include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/manifest_slice.rs"));
RS
git add crates/demo/src/lib.rs
if OASIS7_RUST_FILE_SIZE_REPO_ROOT="$fixture_repo" "$script_path" >"$tmp_dir/qualified-include.out" 2>&1; then
  echo "expected qualified/alternate-delimiter/CARGO_MANIFEST_DIR include! to fail" >&2
  exit 1
fi
grep -q $'include_target\tcrates/demo/src/lib.rs\talt_bracket.rs' "$tmp_dir/qualified-include.out"
grep -q $'include_target\tcrates/demo/src/lib.rs\talt_brace.rs' "$tmp_dir/qualified-include.out"
grep -q $'include_target\tcrates/demo/src/lib.rs\tconcat!(env!("CARGO_MANIFEST_DIR"), "/src/manifest_slice.rs")' "$tmp_dir/qualified-include.out"
grep -q "structural slice files=0, include targets=3" "$tmp_dir/qualified-include.out"
git reset -q --hard HEAD

# 6. Comments, nested block comments, plain/raw strings, char quotes, lifetimes,
#    macro metavariables, and include_str!/include_bytes! produce zero false positives.
cat >crates/demo/src/lib.rs <<'RS'
// include!("line_comment_ignored.rs");
/* outer block comment
   /* nested include!("nested_block_comment_ignored.rs"); */
   include!("block_comment_ignored.rs");
*/
const QUOTE_CHAR: char = '"';
const ESCAPED_QUOTE_CHAR: u8 = b'\"';
const PLAIN_FIXTURE: &str = "include!(\"plain_string_fixture.rs\");";
const RAW_FIXTURE: &str = r#"
mod fixture {
    include!("raw_string_fixture.rs");
}
"#;
const EMBEDDED_TEXT: &str = include_str!("data.txt");
const EMBEDDED_BYTES: &[u8] = include_bytes!("data.bin");

macro_rules! forward_macro {
    ($include:ident) => {
        $include!("metavar_ignored.rs");
    };
}

pub fn with_lifetimes<'a, 'b>(lhs: &'a str, _rhs: &'b str) -> &'a str {
    let _ = (QUOTE_CHAR, ESCAPED_QUOTE_CHAR, PLAIN_FIXTURE, RAW_FIXTURE, EMBEDDED_TEXT, EMBEDDED_BYTES);
    lhs
}
RS
git add crates/demo/src/lib.rs
OASIS7_RUST_FILE_SIZE_REPO_ROOT="$fixture_repo" "$script_path" >"$tmp_dir/comments-strings.out"
grep -q "structural slice files=0, include targets=0" "$tmp_dir/comments-strings.out"
grep -q "check-rust-file-size: OK" "$tmp_dir/comments-strings.out"
git reset -q --hard HEAD

# 7. Exemption A: OUT_DIR generated build artifacts pass, while parent-traversal escapes fail.
cat >crates/demo/src/lib.rs <<'RS'
include!(concat!(env!("OUT_DIR"), "/generated_proto.rs"));
std::include!(std::concat!(std::env!("OUT_DIR"), "/bindings.rs",));
RS
git add crates/demo/src/lib.rs
OASIS7_RUST_FILE_SIZE_REPO_ROOT="$fixture_repo" "$script_path" >"$tmp_dir/out-dir-ok.out"
grep -q "structural slice files=0, include targets=0" "$tmp_dir/out-dir-ok.out"
grep -q "check-rust-file-size: OK" "$tmp_dir/out-dir-ok.out"

cat >crates/demo/src/lib.rs <<'RS'
include!(concat!(env!("OUT_DIR"), "/../src/escaped.rs"));
RS
git add crates/demo/src/lib.rs
if OASIS7_RUST_FILE_SIZE_REPO_ROOT="$fixture_repo" "$script_path" >"$tmp_dir/out-dir-escape.out" 2>&1; then
  echo "expected OUT_DIR parent-traversal include! to fail" >&2
  exit 1
fi
grep -q "structural slice files=0, include targets=1" "$tmp_dir/out-dir-escape.out"
git reset -q --hard HEAD

# 8. Exemption B: crates/oasis7_builtin_wasm_modules/*/src/lib.rs guest templates pass,
#    while unapproved template targets or non-builtin callers fail.
mkdir -p \
  "$fixture_repo/crates/oasis7_builtin_wasm_modules/m4_factory_demo/src" \
  "$fixture_repo/crates/oasis7_builtin_wasm_modules/m4_product_demo/src" \
  "$fixture_repo/crates/oasis7_builtin_wasm_modules/m4_recipe_demo/src"
cat >crates/oasis7_builtin_wasm_modules/m4_factory_demo/src/lib.rs <<'RS'
include!("../../_templates/m4_factory_module_template.rs");
RS
cat >crates/oasis7_builtin_wasm_modules/m4_product_demo/src/lib.rs <<'RS'
include!("../../_templates/m4_product_module_template.rs");
RS
cat >crates/oasis7_builtin_wasm_modules/m4_recipe_demo/src/lib.rs <<'RS'
include!("../../_templates/m4_recipe_module_template.rs");
RS
mkdir -p crates/oasis7_builtin_wasm_modules/decision_demo/src
cat >crates/oasis7_builtin_wasm_modules/decision_demo/src/lib.rs <<'RS'
include!("../../_templates/business_decision_v1.rs");
RS
git add crates/oasis7_builtin_wasm_modules
OASIS7_RUST_FILE_SIZE_REPO_ROOT="$fixture_repo" "$script_path" >"$tmp_dir/wasm-templates-ok.out"
grep -q "structural slice files=0, include targets=0" "$tmp_dir/wasm-templates-ok.out"
grep -q "check-rust-file-size: OK" "$tmp_dir/wasm-templates-ok.out"

cat >crates/oasis7_builtin_wasm_modules/m4_factory_demo/src/lib.rs <<'RS'
include!("../../_templates/unapproved_helper.rs");
include!("../../_templates/business_decision_v1_extra.rs");
RS
git add crates/oasis7_builtin_wasm_modules/m4_factory_demo/src/lib.rs
if OASIS7_RUST_FILE_SIZE_REPO_ROOT="$fixture_repo" "$script_path" >"$tmp_dir/wasm-unapproved.out" 2>&1; then
  echo "expected unapproved builtin wasm include! target to fail" >&2
  exit 1
fi
grep -q $'include_target\tcrates/oasis7_builtin_wasm_modules/m4_factory_demo/src/lib.rs\t../../_templates/unapproved_helper.rs' "$tmp_dir/wasm-unapproved.out"
grep -q $'include_target\tcrates/oasis7_builtin_wasm_modules/m4_factory_demo/src/lib.rs\t../../_templates/business_decision_v1_extra.rs' "$tmp_dir/wasm-unapproved.out"
git reset -q --hard HEAD

cat >crates/demo/src/lib.rs <<'RS'
include!("../../_templates/m4_factory_module_template.rs");
include!("../../_templates/business_decision_v1.rs");
RS
git add crates/demo/src/lib.rs
if OASIS7_RUST_FILE_SIZE_REPO_ROOT="$fixture_repo" "$script_path" >"$tmp_dir/non-wasm-caller.out" 2>&1; then
  echo "expected non-builtin caller using wasm template path to fail" >&2
  exit 1
fi
grep -q $'include_target\tcrates/demo/src/lib.rs\t../../_templates/m4_factory_module_template.rs' "$tmp_dir/non-wasm-caller.out"
grep -q $'include_target\tcrates/demo/src/lib.rs\t../../_templates/business_decision_v1.rs' "$tmp_dir/non-wasm-caller.out"

git reset -q --hard HEAD

# 9. Incremental 950-line soft ratchet blocks crossing 950 lines while allowing <= 950 lines.
base_sha=$(git rev-parse HEAD)
python3 - <<'PY'
from pathlib import Path

Path("crates/demo/src/lib.rs").write_text(
    "".join(f"// line {i}\n" for i in range(950)),
    encoding="utf-8",
)
PY
OASIS7_RUST_FILE_SIZE_REPO_ROOT="$fixture_repo" "$script_path" --base "$base_sha" --head HEAD >"$tmp_dir/soft-950-ok.out"
grep -q "check-rust-file-size: OK" "$tmp_dir/soft-950-ok.out"

python3 - <<'PY'
from pathlib import Path

Path("crates/demo/src/lib.rs").write_text(
    "".join(f"// line {i}\n" for i in range(951)),
    encoding="utf-8",
)
PY
if OASIS7_RUST_FILE_SIZE_REPO_ROOT="$fixture_repo" OASIS7_PRODUCT_DOC_BASE="$base_sha" OASIS7_PRODUCT_DOC_HEAD="HEAD" "$script_path" >"$tmp_dir/soft-951-fail.out" 2>&1; then
  echo "expected crossing 950-line soft ceiling to fail" >&2
  exit 1
fi
grep -q $'soft_limit_crossed\tcrates/demo/src/lib.rs\t1->951' "$tmp_dir/soft-951-fail.out"
git reset -q --hard HEAD

# 10. Pre-existing legacy >950-line file may shrink or be pure-renamed, but may not grow.
python3 - <<'PY'
from pathlib import Path

Path("crates/demo/src/legacy_big.rs").write_text(
    "pub fn legacy_packed() -> i32 { let a = 1; let b = 2; let c = 3; let d = 4; let e = 5; a + b + c + d + e }\n"
    + "".join(f"// legacy {i}\n" for i in range(1049)),
    encoding="utf-8",
)
PY
git add crates/demo/src/legacy_big.rs
git commit -q -m "seed legacy 1050-line file"
legacy_base=$(git rev-parse HEAD)

python3 - <<'PY'
from pathlib import Path

Path("crates/demo/src/legacy_big.rs").write_text(
    "".join(f"// legacy {i}\n" for i in range(1040)),
    encoding="utf-8",
)
PY
OASIS7_RUST_FILE_SIZE_REPO_ROOT="$fixture_repo" "$script_path" --base "$legacy_base" --head HEAD >"$tmp_dir/legacy-shrink-ok.out"
grep -q "check-rust-file-size: OK" "$tmp_dir/legacy-shrink-ok.out"
git reset -q --hard "$legacy_base"

git mv crates/demo/src/legacy_big.rs crates/demo/src/legacy_renamed.rs
OASIS7_RUST_FILE_SIZE_REPO_ROOT="$fixture_repo" "$script_path" --base "$legacy_base" --head HEAD >"$tmp_dir/legacy-rename-ok.out"
grep -q "check-rust-file-size: OK" "$tmp_dir/legacy-rename-ok.out"
git reset -q --hard "$legacy_base"

python3 - <<'PY'
from pathlib import Path

Path("crates/demo/src/legacy_big.rs").write_text(
    "".join(f"// legacy {i}\n" for i in range(1051)),
    encoding="utf-8",
)
PY
if OASIS7_RUST_FILE_SIZE_REPO_ROOT="$fixture_repo" "$script_path" --base "$legacy_base" --head HEAD >"$tmp_dir/legacy-grow-fail.out" 2>&1; then
  echo "expected growing legacy >950-line file to fail" >&2
  exit 1
fi
grep -q $'soft_ratchet_growth\tcrates/demo/src/legacy_big.rs\t1050->1051' "$tmp_dir/legacy-grow-fail.out"
git reset -q --hard "$legacy_base"

# 11. Single-line multi-statement cramming (>= 5 top/brace-level semicolons) fails, while [T; N] arrays pass.
cat >crates/demo/src/lib.rs <<'RS'
pub fn arrays(a: [u8; 4], b: [u8; 4], c: [u8; 4], d: [u8; 4], e: [u8; 4]) -> usize { a.len() + b.len() + c.len() + d.len() + e.len() }
RS
OASIS7_RUST_FILE_SIZE_REPO_ROOT="$fixture_repo" "$script_path" --base "$legacy_base" --head HEAD >"$tmp_dir/arrays-ok.out"
grep -q "check-rust-file-size: OK" "$tmp_dir/arrays-ok.out"

cat >crates/demo/src/lib.rs <<'RS'
pub fn packed() -> i32 { let a = 1; let b = 2; let c = 3; let d = 4; let e = 5; a + b + c + d + e }
RS
if OASIS7_RUST_FILE_SIZE_REPO_ROOT="$fixture_repo" "$script_path" --base "$legacy_base" --head HEAD >"$tmp_dir/packed-fail.out" 2>&1; then
  echo "expected single-line multi-statement cramming to fail" >&2
  exit 1
fi
grep -q $'dense_line_packing\tcrates/demo/src/lib.rs:1\tsemicolons=5' "$tmp_dir/packed-fail.out"

echo "check-rust-file-size.test: OK"
