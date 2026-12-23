#!/usr/bin/env bash
set -euo pipefail

repo_root=${OASIS7_RUST_FILE_SIZE_REPO_ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}
cd "$repo_root"

readonly RUST_FILE_LINE_LIMIT=1200
readonly STRUCTURAL_SLICE_PATTERN='(^|[_/])(split_part[0-9]+|part[0-9]+|impl_part[0-9]+)\.rs$'

usage() {
  cat <<'USAGE'
Usage: ./scripts/check-rust-file-size.sh

Checks:
  1. Scan tracked first-party Rust source/test files under crates/ and tools/ and identify files > 1200 lines.
  2. Require the current oversized Rust scan to be empty.
  3. Require the current structural slicing and non-exempted first-party include!(...) scan to be empty
     (comment/string/char-stripped Rust lexical scan; exempting only OUT_DIR build artifacts and
     crates/oasis7_builtin_wasm_modules/*/src/lib.rs guest module templates).

Options:
  -h, --help                   Show this help.
USAGE
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    -h|--help)
      usage
      exit 0
      ;;
    *)
      usage
      exit 1
      ;;
  esac
  shift
done

failures=0

fail() {
  echo "check-rust-file-size: FAIL: $*"
  failures=$((failures + 1))
}

current_scan_tmp=$(mktemp)
current_structural_tmp=$(mktemp)
cleanup() {
  rm -f \
    "$current_scan_tmp" \
    "$current_structural_tmp"
}
trap cleanup EXIT

python3 - "$RUST_FILE_LINE_LIMIT" "$STRUCTURAL_SLICE_PATTERN" "$current_scan_tmp" "$current_structural_tmp" <<'PY'
from __future__ import annotations

from pathlib import Path, PurePosixPath
import re
import subprocess
import sys


line_limit = int(sys.argv[1])
structural_slice_pattern = re.compile(sys.argv[2])
oversized_output = Path(sys.argv[3])
structural_output = Path(sys.argv[4])

_WS_RE = re.compile(r"\s+")
_BSTEP_RE = re.compile(r"/\*|\*/")
_RAW_START_RE = re.compile(r'(?:br|cr|r)(#*)"')
_SBODY_RE = re.compile(r'(?:[^"\\]|\\.)*"', re.DOTALL)
_FIDENT_RE = re.compile(r"(?:r#)?(?:[^\W\d]|_)\w*")
_SUF_RE = re.compile(r"(?:[^\W\d]|_)\w*")
_NUM_RE = re.compile(r"[0-9][0-9_]*(?:\.[0-9_]+)?(?:[eE][+-]?[0-9_]+)?")
_CHR_RE = re.compile(
    r"(?:b)?'(?:[^'\\\r\n]|\\(?:[nrt0\\'\"]|x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}))'"
)
_PLAIN_STR_RE = re.compile(r'^"((?:[^"\\]|\\.)*)"$', re.DOTALL)
_RAW_FULL_RE = re.compile(r'^r(#*)"(.*)"\1$', re.DOTALL)
_OUT_DIR_EXPR_RE = re.compile(
    r'^(?:(?:::)?(?:std|core)::)?concat!\('
    r'(?:(?:::)?(?:std|core)::)?env!\("OUT_DIR",?\),'
    r'(?:"([^"\\\r\n]+)"|r(#*)"([^"\r\n]+)"\2),?\)$'
)
_BUILTIN_WASM_CALLER_RE = re.compile(
    r"^crates/oasis7_builtin_wasm_modules/[^/]+/src/lib\.rs$"
)
_BUILTIN_WASM_TEMPLATE_RE = re.compile(
    r"^\.\./\.\./_templates/m4_(?:factory|product|recipe)_module_template\.rs$"
)
_STD_INCLUDE_NAMESPACES = (
    ["std"],
    ["core"],
    ["v1", "prelude", "std"],
    ["v1", "prelude", "core"],
)


def classify_rust_file_kind(path: str) -> str:
    base = Path(path).name
    if "/tests/" in f"/{path}" or path.endswith("/tests.rs") or "tests" in base or base.endswith("_tests.rs"):
        return "test"
    return "code"


def path_matches_structural_slice_pattern(path: str) -> bool:
    return structural_slice_pattern.search(path) is not None


def tokenize_rust_source(source: str) -> tuple[list[tuple[str, str, int]], dict[int, int]]:
    tokens: list[tuple[str, str, int]] = []
    pos, slen = 0, len(source)

    def add_lit(kind: str, s: int, e: int) -> int:
        if (
            e < slen
            and (source[e] == "_" or source[e].isalpha() or not source[e].isascii())
            and (m := _SUF_RE.match(source, e))
        ):
            e = m.end()
            if e < slen and not source[e].isascii():
                while e < slen and ("_" + source[e]).isidentifier():
                    e += 1
            kind = "suffixed_literal"
        tokens.append((kind, source[s:e], s))
        return e

    while pos < slen:
        if ws := _WS_RE.match(source, pos):
            pos = ws.end()
            if pos >= slen:
                break
        start, ch = pos, source[pos]
        if ch == "/" and source.startswith("//", pos):
            nl = source.find("\n", pos + 2)
            pos = slen if nl < 0 else nl + 1
        elif ch == "/" and source.startswith("/*", pos):
            depth, pos = 1, pos + 2
            while depth:
                if (step := _BSTEP_RE.search(source, pos)) is None:
                    raise ValueError("unterminated Rust block comment")
                depth += 1 if step.group(0) == "/*" else -1
                pos = step.end()
        elif ch in ("r", "b", "c") and (raw := _RAW_START_RE.match(source, pos)):
            cd = '"' + raw.group(1)
            if (end := source.find(cd, raw.end())) < 0:
                raise ValueError("unterminated Rust raw string")
            pos = add_lit("string", start, end + len(cd))
        elif ch == '"' or (ch in ("b", "c") and pos + 1 < slen and source[pos + 1] == '"'):
            quote_pos = pos if ch == '"' else pos + 1
            if (body := _SBODY_RE.match(source, quote_pos + 1)) is None:
                raise ValueError("unterminated Rust string")
            pos = add_lit("string", start, body.end())
        elif (
            ch == "'" or (ch == "b" and pos + 1 < slen and source[pos + 1] == "'")
        ) and (cm := _CHR_RE.match(source, pos)):
            pos = add_lit("character", start, cm.end())
        elif "0" <= ch <= "9":
            num_match = _NUM_RE.match(source, pos)
            if num_match is None:
                tokens.append(("punctuation", ch, pos))
                pos += 1
            else:
                pos = add_lit("number", start, num_match.end())
        elif (
            ch == "_"
            or ("a" <= ch <= "z")
            or ("A" <= ch <= "Z")
            or not ch.isascii()
        ) and (im := _FIDENT_RE.match(source, pos)):
            pos = im.end()
            if pos < slen and not source[pos].isascii():
                while pos < slen and ("_" + source[pos]).isidentifier():
                    pos += 1
            tokens.append(("identifier", source[start:pos], start))
        else:
            tokens.append(("punctuation", ch, pos))
            pos += 1

    closing: dict[int, int] = {}
    stack: list[int] = []
    pairs = {")": "(", "]": "[", "}": "{"}
    for idx, (kind, val, _) in enumerate(tokens):
        if kind == "punctuation" and val in ("(", "[", "{"):
            stack.append(idx)
        elif kind == "punctuation" and val in pairs:
            if not stack or tokens[stack[-1]][1] != pairs[val]:
                raise ValueError("unbalanced Rust token delimiters")
            closing[stack.pop()] = idx
    if stack:
        raise ValueError("unclosed Rust token delimiter")
    return tokens, closing


def is_exempt_out_dir_include(compact_expr: str) -> bool:
    match = _OUT_DIR_EXPR_RE.fullmatch(compact_expr)
    if match is None:
        return False
    rel_path = match.group(1) if match.group(1) is not None else match.group(3)
    return ".." not in PurePosixPath(rel_path).parts


def extract_string_literal_target(token_val: str) -> tuple[str | None, bool]:
    plain = _PLAIN_STR_RE.fullmatch(token_val)
    if plain is not None:
        body = plain.group(1)
        is_unescaped_plain = "\\" not in body and "\n" not in body and "\r" not in body
        return body, is_unescaped_plain
    raw = _RAW_FULL_RE.fullmatch(token_val)
    if raw is not None:
        return raw.group(2), False
    return None, False


def find_blocked_include_targets(path: str, source: str) -> list[str]:
    try:
        tokens, closing = tokenize_rust_source(source)
    except ValueError as exc:
        return [f"<rust_lexical_error: {exc}>"]

    blocked: list[str] = []
    for idx, (kind, val, _) in enumerate(tokens):
        if kind != "identifier" or val.removeprefix("r#") != "include":
            continue
        if idx + 1 >= len(tokens) or tokens[idx + 1][:2] != ("punctuation", "!"):
            continue

        cur = idx - 1
        ns: list[str] = []
        while (
            cur >= 2
            and tokens[cur - 1][:2] == ("punctuation", ":")
            and tokens[cur][:2] == ("punctuation", ":")
            and tokens[cur - 2][0] == "identifier"
        ):
            ns.append(tokens[cur - 2][1].removeprefix("r#"))
            cur -= 3
        if (
            cur >= 1
            and tokens[cur - 1][:2] == ("punctuation", ":")
            and tokens[cur][:2] == ("punctuation", ":")
        ):
            cur -= 2

        if cur >= 0 and tokens[cur][:2] == ("punctuation", "$"):
            continue
        has_path_prefix = (
            idx >= 2
            and tokens[idx - 2][:2] == ("punctuation", ":")
            and tokens[idx - 1][:2] == ("punctuation", ":")
        )
        if has_path_prefix and ns not in _STD_INCLUDE_NAMESPACES:
            continue

        if (
            idx + 2 >= len(tokens)
            or tokens[idx + 2][0] != "punctuation"
            or tokens[idx + 2][1] not in ("(", "[", "{")
        ):
            continue
        end = closing.get(idx + 2)
        if end is None:
            blocked.append("<unclosed_include_macro>")
            continue

        args = tokens[idx + 3 : end]
        if args and args[-1][:2] == ("punctuation", ","):
            args = args[:-1]
        compact_expr = "".join(tok[1] for tok in args)
        if is_exempt_out_dir_include(compact_expr):
            continue

        literal_target: str | None = None
        is_unescaped_plain = False
        if len(args) == 1 and args[0][0] == "string":
            literal_target, is_unescaped_plain = extract_string_literal_target(args[0][1])

        if (
            is_unescaped_plain
            and literal_target is not None
            and _BUILTIN_WASM_CALLER_RE.fullmatch(path) is not None
            and _BUILTIN_WASM_TEMPLATE_RE.fullmatch(literal_target) is not None
        ):
            continue

        if literal_target is not None:
            display = re.sub(r"[\t\r\n]+", " ", literal_target)
        else:
            raw_slice = source[tokens[idx + 2][2] + 1 : tokens[end][2]].strip()
            display = re.sub(r"\s+", " ", raw_slice) or "<empty>"
        blocked.append(display)

    return blocked


tracked = subprocess.run(
    ["git", "ls-files", "-z", "crates/**/*.rs", "tools/**/*.rs"],
    check=True,
    stdout=subprocess.PIPE,
)
paths = [path.decode("utf-8") for path in tracked.stdout.split(b"\0") if path]
oversized_entries: list[tuple[str, str, str]] = []
structural_entries: list[tuple[str, str, str]] = []

for path in paths:
    file_path = Path(path)
    data = file_path.read_bytes()
    line_count = data.count(b"\n")
    if line_count > line_limit:
        oversized_entries.append((classify_rust_file_kind(path), path, str(line_count)))

    if path_matches_structural_slice_pattern(path):
        structural_entries.append(("slice_file", path, "-"))

    if b"include" not in data:
        continue
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError:
        text = data.decode("utf-8", errors="ignore")
    for include_target in find_blocked_include_targets(path, text):
        structural_entries.append(("include_target", path, include_target))

oversized_entries.sort(key=lambda entry: (entry[0], entry[1]))
structural_entries.sort(key=lambda entry: (entry[0], entry[1], entry[2]))
oversized_output.write_text(
    "".join("\t".join(entry) + "\n" for entry in oversized_entries),
    encoding="utf-8",
)
structural_output.write_text(
    "".join("\t".join(entry) + "\n" for entry in structural_entries),
    encoding="utf-8",
)
PY

if [[ -s "$current_structural_tmp" ]]; then
  echo "check-rust-file-size: current structural slicing scan must be empty:"
  cat "$current_structural_tmp"
  fail "split_part/non-exempted include!-based structural slicing entries must be retired before merge"
fi

if [[ -s "$current_scan_tmp" ]]; then
  echo "check-rust-file-size: current oversized scan must be empty:"
  cat "$current_scan_tmp"
  fail "oversized Rust files must be reduced below ${RUST_FILE_LINE_LIMIT} lines before merge"
fi

code_count=$(awk -F '\t' '$1 == "code" {count++} END {print count + 0}' "$current_scan_tmp")
test_count=$(awk -F '\t' '$1 == "test" {count++} END {print count + 0}' "$current_scan_tmp")
slice_file_count=$(awk -F '\t' '$1 == "slice_file" {count++} END {print count + 0}' "$current_structural_tmp")
include_target_count=$(awk -F '\t' '$1 == "include_target" {count++} END {print count + 0}' "$current_structural_tmp")
echo "check-rust-file-size: oversized code files=${code_count}, test files=${test_count}, structural slice files=${slice_file_count}, include targets=${include_target_count}, limit=${RUST_FILE_LINE_LIMIT}"

if (( failures > 0 )); then
  exit 1
fi

echo "check-rust-file-size: OK"
