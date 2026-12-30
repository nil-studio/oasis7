#!/usr/bin/env bash
set -euo pipefail

repo_root=${OASIS7_RUST_FILE_SIZE_REPO_ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}
cd "$repo_root"

readonly RUST_FILE_LINE_LIMIT=1200
readonly RUST_FILE_SOFT_LINE_LIMIT=950
readonly RUST_DENSE_SEMICOLON_LIMIT=5
readonly STRUCTURAL_SLICE_PATTERN='(^|[_/])(split_part[0-9]+|part[0-9]+|impl_part[0-9]+)\.rs$'

base_ref="${OASIS7_PRODUCT_DOC_BASE:-}"
head_ref="${OASIS7_PRODUCT_DOC_HEAD:-}"
explicit_range=0

usage() {
  cat <<'USAGE'
Usage: ./scripts/check-rust-file-size.sh [--base <ref> --head <ref>]

Checks:
  1. Scan tracked first-party Rust source/test files under crates/ and tools/ and identify files > 1200 lines.
  2. Require the current oversized Rust scan to be empty.
  3. Require the current structural slicing and non-exempted first-party include!(...) scan to be empty
     (comment/string/char-stripped Rust lexical scan; exempting only OUT_DIR build artifacts and
     crates/oasis7_builtin_wasm_modules/*/src/lib.rs guest module templates).
  4. When --base/--head (or OASIS7_PRODUCT_DOC_BASE/OASIS7_PRODUCT_DOC_HEAD) is present, enforce the
     950-line incremental soft ratchet (files <= 950 lines at merge-base may not cross 950; legacy
     951..1200-line files may not grow) and block single-line multi-statement cramming (>= 5 top/brace-level
     semicolons on a diff-added line).

Options:
  --base <ref>                 Git base ref for incremental 950-line soft ratchet.
  --head <ref>                 Git head ref for incremental 950-line soft ratchet.
  -h, --help                   Show this help.
USAGE
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --base)
      [[ $# -ge 2 ]] || { usage; exit 1; }
      base_ref="$2"
      explicit_range=1
      shift 2
      continue
      ;;
    --head)
      [[ $# -ge 2 ]] || { usage; exit 1; }
      head_ref="$2"
      explicit_range=1
      shift 2
      continue
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      usage
      exit 1
      ;;
  esac
done

if [[ "$explicit_range" -eq 1 && ( -z "$base_ref" || -z "$head_ref" ) ]]; then
  echo "check-rust-file-size: ERROR: --base and --head must be supplied together" >&2
  exit 1
fi

failures=0

fail() {
  echo "check-rust-file-size: FAIL: $*"
  failures=$((failures + 1))
}

current_scan_tmp=$(mktemp)
current_structural_tmp=$(mktemp)
current_ratchet_tmp=$(mktemp)
cleanup() {
  rm -f \
    "$current_scan_tmp" \
    "$current_structural_tmp" \
    "$current_ratchet_tmp"
}
trap cleanup EXIT

python3 - \
  "$RUST_FILE_LINE_LIMIT" \
  "$RUST_FILE_SOFT_LINE_LIMIT" \
  "$RUST_DENSE_SEMICOLON_LIMIT" \
  "$STRUCTURAL_SLICE_PATTERN" \
  "$current_scan_tmp" \
  "$current_structural_tmp" \
  "$current_ratchet_tmp" \
  "$base_ref" \
  "$head_ref" \
  "$explicit_range" <<'PY'
from __future__ import annotations

import bisect
from pathlib import Path, PurePosixPath
import re
import subprocess
import sys


line_limit = int(sys.argv[1])
soft_line_limit = int(sys.argv[2])
dense_semicolon_limit = int(sys.argv[3])
structural_slice_pattern = re.compile(sys.argv[4])
oversized_output = Path(sys.argv[5])
structural_output = Path(sys.argv[6])
ratchet_output = Path(sys.argv[7])
base_ref = sys.argv[8]
head_ref = sys.argv[9]
explicit_range = sys.argv[10] == "1"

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
    r"^\.\./\.\./_templates/(?:m4_(?:factory|product|recipe)_module_template|business_decision_v1)\.rs$"
)
_STD_INCLUDE_NAMESPACES = (
    ["std"],
    ["core"],
    ["v1", "prelude", "std"],
    ["v1", "prelude", "core"],
)
_HUNK_RE = re.compile(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@")


def count_text_lines(data: bytes) -> int:
    if not data:
        return 0
    nl = data.count(b"\n")
    return nl if data.endswith(b"\n") else nl + 1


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


def count_top_or_brace_semicolons_by_line(source: str) -> dict[int, int]:
    try:
        tokens, _ = tokenize_rust_source(source)
    except ValueError:
        return {}
    newline_offsets = [m.start() for m in re.finditer(r"\n", source)]
    paren_bracket_depth = 0
    counts: dict[int, int] = {}
    for kind, val, offset in tokens:
        if kind == "punctuation":
            if val in ("(", "["):
                paren_bracket_depth += 1
            elif val in (")", "]"):
                paren_bracket_depth = max(0, paren_bracket_depth - 1)
            elif val == ";" and paren_bracket_depth == 0:
                line_no = bisect.bisect_right(newline_offsets, offset) + 1
                counts[line_no] = counts.get(line_no, 0) + 1
    return counts


def is_scanned_rust_path(rel_path: str) -> bool:
    return (rel_path.startswith("crates/") or rel_path.startswith("tools/")) and rel_path.endswith(".rs")


def evaluate_soft_ratchet_and_packing(merge_base: str) -> list[tuple[str, str, str]]:
    findings: list[tuple[str, str, str]] = []
    status_proc = subprocess.run(
        ["git", "-c", "core.quotePath=false", "diff", "--name-status", "-M", "-z", merge_base],
        check=True,
        stdout=subprocess.PIPE,
    )
    fields = [chunk.decode("utf-8", errors="replace") for chunk in status_proc.stdout.split(b"\0") if chunk]
    idx = 0
    while idx < len(fields):
        status = fields[idx]
        idx += 1
        if status.startswith(("R", "C")):
            if idx + 1 >= len(fields):
                break
            old_path = fields[idx]
            new_path = fields[idx + 1]
            idx += 2
        else:
            if idx >= len(fields):
                break
            old_path = fields[idx]
            new_path = old_path
            idx += 1

        if status.startswith("D") or not is_scanned_rust_path(new_path):
            continue
        target = Path(new_path)
        if not target.is_file():
            continue

        curr_bytes = target.read_bytes()
        curr_lines = count_text_lines(curr_bytes)
        base_lines = 0
        if not status.startswith("A"):
            blob_proc = subprocess.run(
                ["git", "cat-file", "-p", f"{merge_base}:{old_path}"],
                stdout=subprocess.PIPE,
                stderr=subprocess.DEVNULL,
                check=False,
            )
            if blob_proc.returncode == 0:
                base_lines = count_text_lines(blob_proc.stdout)

        if base_lines <= soft_line_limit and curr_lines > soft_line_limit:
            findings.append(("soft_limit_crossed", new_path, f"{base_lines}->{curr_lines}"))
        elif base_lines > soft_line_limit and curr_lines > base_lines:
            findings.append(("soft_ratchet_growth", new_path, f"{base_lines}->{curr_lines}"))

        diff_paths = [old_path, new_path] if old_path != new_path else [new_path]
        diff_proc = subprocess.run(
            ["git", "-c", "core.quotePath=false", "diff", "-M", "--unified=0", "--no-color", merge_base, "--", *diff_paths],
            check=True,
            stdout=subprocess.PIPE,
        )
        added_lines: set[int] = set()
        for dline in diff_proc.stdout.decode("utf-8", errors="replace").splitlines():
            m_hunk = _HUNK_RE.match(dline)
            if m_hunk:
                start_ln = int(m_hunk.group(1))
                cnt = int(m_hunk.group(2)) if m_hunk.group(2) is not None else 1
                for ln in range(start_ln, start_ln + cnt):
                    added_lines.add(ln)
        if added_lines:
            text = curr_bytes.decode("utf-8", errors="ignore")
            semi_counts = count_top_or_brace_semicolons_by_line(text)
            for ln in sorted(added_lines):
                sc = semi_counts.get(ln, 0)
                if sc >= dense_semicolon_limit:
                    findings.append(("dense_line_packing", f"{new_path}:{ln}", f"semicolons={sc}"))

    findings.sort(key=lambda entry: (entry[0], entry[1], entry[2]))
    return findings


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

ratchet_entries: list[tuple[str, str, str]] = []
if base_ref and head_ref:
    mb_proc = subprocess.run(
        ["git", "merge-base", base_ref, head_ref],
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        check=False,
    )
    if mb_proc.returncode == 0 and mb_proc.stdout.strip():
        ratchet_entries = evaluate_soft_ratchet_and_packing(mb_proc.stdout.strip())
    elif explicit_range:
        print(
            f"check-rust-file-size: ERROR: unable to resolve merge-base between {base_ref} and {head_ref}: {mb_proc.stderr.strip()}",
            file=sys.stderr,
        )
        sys.exit(2)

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
ratchet_output.write_text(
    "".join("\t".join(entry) + "\n" for entry in ratchet_entries),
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

if [[ -s "$current_ratchet_tmp" ]]; then
  echo "check-rust-file-size: incremental ${RUST_FILE_SOFT_LINE_LIMIT}-line soft ratchet / dense packing violations:"
  cat "$current_ratchet_tmp"
  fail "modified Rust files must not cross ${RUST_FILE_SOFT_LINE_LIMIT} lines, grow above ${RUST_FILE_SOFT_LINE_LIMIT} lines, or pack >= ${RUST_DENSE_SEMICOLON_LIMIT} statements onto one line"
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
