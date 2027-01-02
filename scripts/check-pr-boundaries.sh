#!/usr/bin/env bash
# Enforce PR slice size caps, Allowed-Crates scope-lock, L0..L3 ring span, and advisory branch drift.
set -euo pipefail

BASE_REF="${BASE_REF:-origin/main}"
HEAD_REF="${HEAD_REF:-HEAD}"
PR_TITLE="${PR_TITLE:-}"
PR_BODY="${PR_BODY:-}"
PR_LABELS="${PR_LABELS:-}"
PR_AUTHOR="${PR_AUTHOR:-}"
CLI_SLICE=""
CLI_ALLOWED_CRATES=""
CLI_CONTROL_PLANE_LOCK_MODE=""
CLI_CONTROL_PLANE_LOCK_MODE_SET=0
CLI_TRACE_REFS_GATE_MODE=""
CLI_TRACE_REFS_GATE_MODE_SET=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --base)
      [[ $# -ge 2 ]] || { echo "Missing value for --base" >&2; exit 2; }
      BASE_REF="$2"
      shift 2
      ;;
    --head)
      [[ $# -ge 2 ]] || { echo "Missing value for --head" >&2; exit 2; }
      HEAD_REF="$2"
      shift 2
      ;;
    --slice)
      [[ $# -ge 2 ]] || { echo "Missing value for --slice" >&2; exit 2; }
      CLI_SLICE="$2"
      shift 2
      ;;
    --allowed-crates)
      [[ $# -ge 2 ]] || { echo "Missing value for --allowed-crates" >&2; exit 2; }
      CLI_ALLOWED_CRATES="$2"
      shift 2
      ;;
    --ci-control-plane-lock-mode)
      [[ $# -ge 2 ]] || { echo "Missing value for --ci-control-plane-lock-mode" >&2; exit 2; }
      CLI_CONTROL_PLANE_LOCK_MODE="$2"
      CLI_CONTROL_PLANE_LOCK_MODE_SET=1
      shift 2
      ;;
    --trace-refs-gate-mode)
      [[ $# -ge 2 ]] || { echo "Missing value for --trace-refs-gate-mode" >&2; exit 2; }
      CLI_TRACE_REFS_GATE_MODE="$2"
      CLI_TRACE_REFS_GATE_MODE_SET=1
      shift 2
      ;;
    -h|--help)
      echo "Usage: $0 [--base origin/main] [--head HEAD] [--slice Dark|Adapter|Cutover|Bugfix|Docs|Chore|CI-Release] [--allowed-crates crate_a,crate_b|none] [--ci-control-plane-lock-mode off|advisory|blocking]"
      exit 0
      ;;
    *)
      echo "Unknown argument: $1" >&2
      exit 2
      ;;
  esac
done

# Resolve beside this script so fixture repositories and arbitrary cwd work.
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/governance/pr-boundary-limits.sh"

if (( CLI_CONTROL_PLANE_LOCK_MODE_SET == 1 )); then
  CONTROL_PLANE_LOCK_MODE="$CLI_CONTROL_PLANE_LOCK_MODE"
else
  CONTROL_PLANE_LOCK_MODE="${OASIS7_CI_CONTROL_PLANE_LOCK_MODE:-${CI_CONTROL_PLANE_LOCK_DEFAULT_MODE:-advisory}}"
fi

case "$CONTROL_PLANE_LOCK_MODE" in
  off|advisory|blocking) ;;
  *)
    echo "[ERROR] Invalid CI control-plane lock mode '${CONTROL_PLANE_LOCK_MODE}' (expected: off|advisory|blocking)." >&2
    exit 2
    ;;
esac

if (( CLI_TRACE_REFS_GATE_MODE_SET == 1 )); then
  TRACE_REFS_MODE="$CLI_TRACE_REFS_GATE_MODE"
else
  TRACE_REFS_MODE="${OASIS7_TRACE_REFS_GATE_MODE:-${TRACE_REFS_GATE_DEFAULT_MODE:-advisory}}"
fi

case "$TRACE_REFS_MODE" in
  off|advisory|blocking) ;;
  *)
    echo "[ERROR] Invalid trace-refs gate mode '${TRACE_REFS_MODE}' (expected: off|advisory|blocking)." >&2
    exit 2
    ;;
esac

normalize_slice_name() {
  local lower
  lower="$(printf '%s' "$1" | tr '[:upper:]' '[:lower:]')"
  case "$lower" in
    dark)       echo "Dark" ;;
    adapter)    echo "Adapter" ;;
    cutover)    echo "Cutover" ;;
    bugfix)     echo "Bugfix" ;;
    docs)       echo "Docs" ;;
    chore)      echo "Chore" ;;
    ci-release) echo "CI-Release" ;;
    *)          printf '%s' "$1" ;;
  esac
}

extract_body_field() {
  local field_name="$1"
  printf '%s\n' "$PR_BODY" | awk -v key="$field_name" '
    BEGIN { key_l = tolower(key); in_comment = 0 }
    {
      line = $0
      sub(/\r$/, "", line)
      while (1) {
        if (in_comment) {
          e = index(line, "-->")
          if (e > 0) {
            line = substr(line, e + 3)
            in_comment = 0
          } else {
            line = ""
            break
          }
        }
        s = index(line, "<!--")
        if (s > 0) {
          rest_comment = substr(line, s + 4)
          e = index(rest_comment, "-->")
          if (e > 0) {
            line = substr(line, 1, s - 1) substr(rest_comment, e + 3)
          } else {
            line = substr(line, 1, s - 1)
            in_comment = 1
            break
          }
        } else {
          break
        }
      }
      trimmed = line
      sub(/^[-[:space:]*]+/, "", trimmed)
      if (tolower(substr(trimmed, 1, length(key_l))) == key_l) {
        rest = substr(trimmed, length(key_l) + 1)
        if (match(rest, /^[*]*:[[:space:]*]*/)) {
          val = substr(rest, RLENGTH + 1)
          gsub(/`/, "", val)
          sub(/^[[:space:]*]+/, "", val)
          sub(/[[:space:]*]+$/, "", val)
          print val
          exit
        }
      }
    }
  '
}

has_active_merge_hold_in_body() {
  [[ -z "$PR_BODY" ]] && return 1
  local found
  found="$(printf '%s\n' "$PR_BODY" | awk '
    BEGIN { key_l = "merge-hold"; in_comment = 0; hit = 0 }
    {
      line = $0
      sub(/\r$/, "", line)
      while (1) {
        if (in_comment) {
          e = index(line, "-->")
          if (e > 0) {
            line = substr(line, e + 3)
            in_comment = 0
          } else {
            line = ""
            break
          }
        }
        s = index(line, "<!--")
        if (s > 0) {
          rest_comment = substr(line, s + 4)
          e = index(rest_comment, "-->")
          if (e > 0) {
            line = substr(line, 1, s - 1) substr(rest_comment, e + 3)
          } else {
            line = substr(line, 1, s - 1)
            in_comment = 1
            break
          }
        } else {
          break
        }
      }
      trimmed = line
      sub(/^[-[:space:]*]+/, "", trimmed)
      if (tolower(substr(trimmed, 1, length(key_l))) == key_l) {
        rest = substr(trimmed, length(key_l) + 1)
        if (match(rest, /^[*]*:[[:space:]*]*/)) {
          val = substr(rest, RLENGTH + 1)
          gsub(/`/, "", val)
          sub(/^[[:space:]*]+/, "", val)
          sub(/[[:space:]*]+$/, "", val)
          low = tolower(val)
          if (low ~ /^active($|[[:space:]:;,.(\/-])/) {
            hit = 1
            exit
          }
        }
      }
    }
    END { print hit ? "true" : "false" }
  ')"
  [[ "$found" == "true" ]]
}

contains_cjk() {
  local text="$1"
  if [[ -z "$text" ]]; then
    return 1
  fi
  if command -v jq >/dev/null 2>&1; then
    local hit
    hit="$(printf '%s' "$text" | jq -R -s '
      explode | any(
        (. >= 13312 and . <= 19903) or
        (. >= 19968 and . <= 40959) or
        (. >= 12288 and . <= 12351) or
        (. >= 65280 and . <= 65519)
      )
    ')"
    [[ "$hit" == "true" ]]
    return $?
  elif command -v python3 >/dev/null 2>&1; then
    printf '%s' "$text" | python3 -I -c '
import sys
s = sys.stdin.buffer.read().decode("utf-8", errors="replace")
found = any(
    0x3400 <= ord(c) <= 0x4DBF or
    0x4E00 <= ord(c) <= 0x9FFF or
    0x3000 <= ord(c) <= 0x303F or
    0xFF00 <= ord(c) <= 0xFFEF
    for c in s
)
sys.exit(0 if found else 1)
'
    return $?
  fi
  return 1
}

strip_commit_trailers() {
  awk '
    {
      line = $0
      sub(/\r$/, "", line)
      low = tolower(line)
      if (low ~ /^[[:space:]]*(co-authored-by|signed-off-by|reviewed-by|acked-by|tested-by|reported-by|helped-by):/) {
        next
      }
      print line
    }
  '
}

is_excluded_churn_path() {
  case "$1" in
    Cargo.lock|*/Cargo.lock|*package-lock.json|*pnpm-lock.yaml|skills-lock.json|*.snap) return 0 ;;
    fixtures/*|doc/testing/evidence/*|vendor/*|third_party/*|ci/workflows/*.yml.tmpl) return 0 ;;
    *) return 1 ;;
  esac
}

is_disallowed_docs_path() {
  case "$1" in
    tools/*|scripts/*|.github/workflows/*|.github/actions/*|docker/*|.codex/*|vendor/*|third_party/*)
      return 0
      ;;
    Cargo.toml|Cargo.lock|deny.toml|rust-toolchain.toml|package.json|package-lock.json|pnpm-lock.yaml|Makefile|justfile|Dockerfile|Dockerfile.*)
      return 0
      ;;
    *.rs|*.py|*.sh|*.bash|*.zsh|*.ps1|*.js|*.mjs|*.cjs|*.ts|*.tsx|*.jsx|*.toml|*.c|*.cc|*.cpp|*.h|*.go|*.wasm)
      return 0
      ;;
    *)
      return 1
      ;;
  esac
}

is_allowed_ci_release_path() {
  case "$1" in
    third_party/oasis7-ci/*|ci/policy.toml|ci/workflows/*|.github/workflows/rust.yml|.github/workflows/rust-full.yml|docker/ci-base/*)
      return 0
      ;;
    *)
      return 1
      ;;
  esac
}

is_ci_policy_dynamic_only_change() {
  local base_rev="$1"
  local head_rev="$2"
  command -v python3 >/dev/null 2>&1 || return 1
  python3 -I -c '
import subprocess
import sys

try:
    import tomllib
except ModuleNotFoundError:
    sys.exit(1)

ALLOWED_DYNAMIC_KEYS = frozenset({"routing", "package_overrides"})
MAX_POLICY_BYTES = 1_048_576
I64_MIN = -(1 << 63)
I64_MAX = (1 << 63) - 1


def _is_valid_toml_lite_value(v) -> bool:
    t = type(v)
    if t is str or t is bool:
        return True
    if t is int:
        return I64_MIN <= v <= I64_MAX
    if t is list:
        return all(_is_valid_toml_lite_value(item) for item in v)
    if t is dict:
        return all(
            type(k) is str and _is_valid_toml_lite_value(val)
            for k, val in v.items()
        )
    return False


def _toml_exact_equal(a, b) -> bool:
    if type(a) is not type(b):
        return False
    if type(a) is dict:
        if a.keys() != b.keys():
            return False
        return all(_toml_exact_equal(a[k], b[k]) for k in a)
    if type(a) is list:
        if len(a) != len(b):
            return False
        return all(_toml_exact_equal(x, y) for x, y in zip(a, b))
    return a == b


def _load_regular_policy_toml(rev: str) -> dict:
    ls_proc = subprocess.run(
        ["git", "ls-tree", "-z", rev, "--", "ci/policy.toml"],
        check=True,
        capture_output=True,
    )
    entries = [e for e in ls_proc.stdout.split(b"\x00") if e]
    if len(entries) != 1:
        raise ValueError("ci/policy.toml missing or ambiguous")
    header, sep, path_bytes = entries[0].partition(b"\t")
    if not sep or path_bytes != b"ci/policy.toml":
        raise ValueError("unexpected ls-tree path")
    parts = header.decode("ascii", errors="strict").split(" ")
    if len(parts) != 3:
        raise ValueError("unexpected ls-tree header")
    mode, obj_type, blob_sha = parts
    if mode != "100644" or obj_type != "blob":
        raise ValueError("ci/policy.toml must be a 100644 regular blob")
    blob_proc = subprocess.run(
        ["git", "cat-file", "blob", blob_sha],
        check=True,
        capture_output=True,
    )
    if len(blob_proc.stdout) > MAX_POLICY_BYTES:
        raise ValueError("ci/policy.toml exceeds size cap")
    if b"\x00" in blob_proc.stdout:
        raise ValueError("NUL byte forbidden in ci/policy.toml")
    raw_text = blob_proc.stdout.decode("utf-8", errors="strict")
    doc = tomllib.loads(raw_text)
    if (
        type(doc) is not dict
        or "ci_version" not in doc
        or not _is_valid_toml_lite_value(doc)
    ):
        raise ValueError("invalid ci/policy.toml schema or unsupported TOML scalar domain")
    return doc


try:
    base_doc = _load_regular_policy_toml(sys.argv[1])
    head_doc = _load_regular_policy_toml(sys.argv[2])
    dynamic_changed = False
    for key in set(base_doc.keys()) | set(head_doc.keys()):
        if key in ALLOWED_DYNAMIC_KEYS:
            if key in head_doc:
                val = head_doc[key]
                if type(val) is not dict:
                    sys.exit(1)
                if key == "package_overrides" and not all(
                    type(v) is dict for v in val.values()
                ):
                    sys.exit(1)
            if not _toml_exact_equal(base_doc.get(key), head_doc.get(key)):
                dynamic_changed = True
        else:
            if key not in base_doc or key not in head_doc:
                sys.exit(1)
            if not _toml_exact_equal(base_doc[key], head_doc[key]):
                sys.exit(1)
    if not dynamic_changed:
        sys.exit(1)
except Exception:
    sys.exit(1)
sys.exit(0)
' "$base_rev" "$head_rev"
}

is_surface4_dual_write_sync_only_change() {
  local target_path="$1"
  local slice_type="$2"
  local base_rev="$3"
  local head_rev="$4"
  case "$slice_type" in
    Dark|Adapter|Cutover|Bugfix|Chore) ;;
    *) return 1 ;;
  esac
  case "$target_path" in
    scripts/ci-required-scope.json|scripts/cargo-dev-architecture.json|scripts/ci-tests.sh|scripts/check-pr-boundaries.sh) ;;
    *) return 1 ;;
  esac
  command -v python3 >/dev/null 2>&1 || return 1
  python3 -I -c '
import copy
import hashlib
import json
import re
import subprocess
import sys

try:
    import tomllib
except ModuleNotFoundError:
    sys.exit(1)

MAX_BLOB_BYTES = 4_194_304
HEX64_RE = re.compile(r"^[0-9a-f]{64}$")
CRATE_DIR_RE = re.compile(r"^crates/[a-z0-9_]+$")
PKG_NAME_RE = re.compile(r"^[a-z0-9_]+$")
DEP_NAME_RE = re.compile(r"^[a-z0-9][a-z0-9_-]*$")
CI_TESTS_PKG_LINE_RE = re.compile(r"^    -p ([a-z0-9_]+) \\$")
CRATE_RING_FN_RE = re.compile(r"^crate_to_ring_static\(\)\s*\{([\s\S]*?)^\}", re.MULTILINE)
CRATE_RING_BODY_LINE_RE = re.compile(
    r"^(?:case\s+\x22\$1\x22\s+in|esac|;;|echo\s+(?:[0-3]|-1)"
    r"|(?:\*|[A-Za-z0-9_*.-]+(?:\s*\|\s*[A-Za-z0-9_*.-]+)*)\)(?:\s*echo\s+(?:[0-3]|-1)\s*;;)?)$"
)
CRATE_RING_ARM_RE = re.compile(r"(?:^|;;|\bin)\s*([^()\n;]+?)\)\s*echo\s+([0-3])\s*;;", re.MULTILINE)


def _reject_nonfinite(_token: str):
    raise ValueError("non-finite JSON constant forbidden")


def _json_exact_equal(a, b) -> bool:
    if type(a) is not type(b):
        return False
    if type(a) is dict:
        if a.keys() != b.keys():
            return False
        return all(_json_exact_equal(a[k], b[k]) for k in a)
    if type(a) is list:
        if len(a) != len(b):
            return False
        return all(_json_exact_equal(x, y) for x, y in zip(a, b))
    return a == b


def _load_blob_bytes(rev: str, rel_path: str, allowed_modes: tuple[str, ...]) -> bytes:
    ls_proc = subprocess.run(
        ["git", "ls-tree", "-z", rev, "--", rel_path],
        check=True,
        capture_output=True,
    )
    entries = [e for e in ls_proc.stdout.split(b"\x00") if e]
    if len(entries) != 1:
        raise ValueError("missing or ambiguous path")
    header, sep, path_bytes = entries[0].partition(b"\t")
    if not sep or path_bytes != rel_path.encode("utf-8"):
        raise ValueError("unexpected ls-tree path")
    parts = header.decode("ascii", errors="strict").split(" ")
    if len(parts) != 3:
        raise ValueError("unexpected ls-tree header")
    mode, obj_type, blob_sha = parts
    if mode not in allowed_modes or obj_type != "blob":
        raise ValueError("disallowed git entry mode or type")
    blob_proc = subprocess.run(
        ["git", "cat-file", "blob", blob_sha],
        check=True,
        capture_output=True,
    )
    if len(blob_proc.stdout) > MAX_BLOB_BYTES or b"\x00" in blob_proc.stdout:
        raise ValueError("blob exceeds cap or contains NUL")
    return blob_proc.stdout


def _no_dup_object_pairs(pairs: list[tuple[str, object]]) -> dict:
    obj = {}
    for k, v in pairs:
        if k in obj:
            raise ValueError(f"duplicate JSON key forbidden: {k}")
        obj[k] = v
    return obj


def _load_json_dict(rev: str, rel_path: str) -> dict:
    raw = _load_blob_bytes(rev, rel_path, ("100644",)).decode("utf-8", errors="strict")
    doc = json.loads(raw, parse_constant=_reject_nonfinite, object_pairs_hook=_no_dup_object_pairs)
    if type(doc) is not dict:
        raise ValueError("expected JSON object")
    return doc


def _changed_paths(base_rev: str, head_rev: str) -> set[str]:
    proc = subprocess.run(
        ["git", "-c", "core.quotePath=false", "diff", "--name-only", "--no-renames", "-z", f"{base_rev}...{head_rev}"],
        check=True,
        capture_output=True,
    )
    return {raw.decode("utf-8", errors="strict") for raw in proc.stdout.split(b"\x00") if raw}


def _newly_added_workspace_pkgs(base_rev: str, head_rev: str) -> set[str]:
    try:
        base_root = tomllib.loads(_load_blob_bytes(base_rev, "Cargo.toml", ("100644",)).decode("utf-8", errors="strict"))
        head_root = tomllib.loads(_load_blob_bytes(head_rev, "Cargo.toml", ("100644",)).decode("utf-8", errors="strict"))
    except Exception:
        return set()
    base_ws = base_root.get("workspace")
    head_ws = head_root.get("workspace")
    if type(base_ws) is not dict or type(head_ws) is not dict:
        return set()
    base_members = base_ws.get("members")
    head_members = head_ws.get("members")
    if type(base_members) is not list or type(head_members) is not list:
        return set()
    if not all(type(x) is str for x in base_members) or not all(type(x) is str for x in head_members):
        return set()
    base_pkg_names: set[str] = set()
    for bm in base_members:
        base_pkg_names.add(bm.rsplit("/", 1)[-1])
        try:
            bm_toml = tomllib.loads(_load_blob_bytes(base_rev, f"{bm}/Cargo.toml", ("100644",)).decode("utf-8", errors="strict"))
            bm_pkg = bm_toml.get("package")
            if type(bm_pkg) is dict and type(bm_pkg.get("name")) is str:
                base_pkg_names.add(bm_pkg["name"])
        except Exception:
            pass
    added_dirs = set(head_members) - set(base_members)
    new_pkgs: set[str] = set()
    for member_dir in added_dirs:
        if not CRATE_DIR_RE.fullmatch(member_dir):
            continue
        expected_pkg = member_dir.removeprefix("crates/")
        if not expected_pkg.startswith("oasis7_") or expected_pkg in base_pkg_names:
            continue
        manifest_rel = f"{member_dir}/Cargo.toml"
        ls_base = subprocess.run(["git", "ls-tree", "-z", base_rev, "--", manifest_rel], check=True, capture_output=True)
        if any(ls_base.stdout.split(b"\x00")):
            continue
        try:
            pkg_toml = tomllib.loads(_load_blob_bytes(head_rev, manifest_rel, ("100644",)).decode("utf-8", errors="strict"))
        except Exception:
            continue
        pkg_tbl = pkg_toml.get("package")
        if (
            type(pkg_tbl) is dict
            and type(pkg_tbl.get("name")) is str
            and pkg_tbl["name"] == expected_pkg
            and PKG_NAME_RE.fullmatch(pkg_tbl["name"])
        ):
            new_pkgs.add(pkg_tbl["name"])
    return new_pkgs


def _is_unprivileged_new_pkg_capability(entry) -> bool:
    if type(entry) is not dict:
        return False
    if entry.get("full_tier_requires_host_docker") is True:
        return False
    if bool(entry.get("host_docker_wasm_fixtures")):
        return False
    sp = entry.get("support_profile")
    if sp is not None:
        if type(sp) is not dict or sp.get("requires_host_runner") is True:
            return False
    return True


def _is_additive_subsequence(base_items: list, head_items: list, is_allowed_added) -> tuple[bool, bool]:
    bi = 0
    added = False
    for h_item in head_items:
        if bi < len(base_items) and _json_exact_equal(h_item, base_items[bi]):
            bi += 1
        else:
            if not is_allowed_added(h_item):
                return False, False
            added = True
    return bi == len(base_items), added


def _verify_scope_json(base_rev: str, head_rev: str, slice_type: str) -> bool:
    base_doc = _load_json_dict(base_rev, "scripts/ci-required-scope.json")
    head_doc = _load_json_dict(head_rev, "scripts/ci-required-scope.json")
    changed = _changed_paths(base_rev, head_rev)
    new_pkgs = _newly_added_workspace_pkgs(base_rev, head_rev)
    norm_base = copy.deepcopy(base_doc)
    norm_head = copy.deepcopy(head_doc)
    synced = False

    def _verify_pin(rel_path: str, old_sha, new_sha) -> bool:
        if type(rel_path) is not str or type(old_sha) is not str or type(new_sha) is not str:
            raise ValueError("invalid pin types")
        if old_sha == new_sha:
            return False
        if not HEX64_RE.fullmatch(new_sha) or rel_path not in changed:
            raise ValueError("pin update without matching modified target")
        actual = hashlib.sha256(_load_blob_bytes(head_rev, rel_path, ("100644", "100755"))).hexdigest()
        if actual != new_sha:
            raise ValueError("forged pin sha256")
        return True

    for list_key, path_field, sha_field in (
        ("generated_inputs", "producer", "producer_sha256"),
        ("reviewed_member_build_scripts", "script", "sha256"),
    ):
        b_list = norm_base.get(list_key)
        h_list = norm_head.get(list_key)
        if type(b_list) is list and type(h_list) is list and len(b_list) == len(h_list):
            for b_item, h_item in zip(b_list, h_list):
                if type(b_item) is dict and type(h_item) is dict and b_item.get(path_field) == h_item.get(path_field):
                    if sha_field in b_item and sha_field in h_item:
                        if _verify_pin(b_item[path_field], b_item[sha_field], h_item[sha_field]):
                            h_item[sha_field] = b_item[sha_field]
                            synced = True

    b_sc = norm_base.get("ordinary_scale_contract")
    h_sc = norm_head.get("ordinary_scale_contract")
    if type(b_sc) is dict and type(h_sc) is dict:
        b_anc = b_sc.get("anchors")
        h_anc = h_sc.get("anchors")
        if type(b_anc) is dict and type(h_anc) is dict and b_anc.keys() == h_anc.keys():
            for rel in list(b_anc.keys()):
                if _verify_pin(rel, b_anc[rel], h_anc[rel]):
                    h_anc[rel] = b_anc[rel]
                    synced = True

    b_fc = norm_base.get("ordinary_fast_support_contracts")
    h_fc = norm_head.get("ordinary_fast_support_contracts")
    if type(b_fc) is list and type(h_fc) is list and len(b_fc) == len(h_fc):
        for b_c, h_c in zip(b_fc, h_fc):
            if type(b_c) is dict and type(h_c) is dict:
                b_cal = b_c.get("callers")
                h_cal = h_c.get("callers")
                if type(b_cal) is dict and type(h_cal) is dict and b_cal.keys() == h_cal.keys():
                    for rel in list(b_cal.keys()):
                        if _verify_pin(rel, b_cal[rel], h_cal[rel]):
                            h_cal[rel] = b_cal[rel]
                            synced = True

    if new_pkgs:
        for map_key in ("package_capabilities", "package_groups"):
            b_map = norm_base.get(map_key)
            h_map = norm_head.get(map_key)
            if type(b_map) is dict and type(h_map) is dict:
                added_keys = set(h_map.keys()) - set(b_map.keys())
                if added_keys and added_keys <= new_pkgs and set(b_map.keys()) <= set(h_map.keys()):
                    if map_key == "package_capabilities" and not all(
                        _is_unprivileged_new_pkg_capability(h_map[k]) for k in added_keys
                    ):
                        return False
                    for k in added_keys:
                        del h_map[k]
                    synced = True
        for pkg_list_key in ("oasis7_required_packages", "native_default_test_packages"):
            b_pkgs = norm_base.get(pkg_list_key)
            h_pkgs = norm_head.get(pkg_list_key)
            if type(b_pkgs) is list and type(h_pkgs) is list and not _json_exact_equal(b_pkgs, h_pkgs):
                ok_sub, did_add = _is_additive_subsequence(
                    b_pkgs, h_pkgs, lambda item: type(item) is str and item in new_pkgs
                )
                if not ok_sub:
                    return False
                if did_add:
                    norm_head[pkg_list_key] = list(b_pkgs)
                    synced = True

    if slice_type == "Chore":
        if type(norm_base.get("ordinary_harness_costs")) is dict and type(norm_head.get("ordinary_harness_costs")) is dict:
            if not _json_exact_equal(norm_base["ordinary_harness_costs"], norm_head["ordinary_harness_costs"]):
                norm_head["ordinary_harness_costs"] = copy.deepcopy(norm_base["ordinary_harness_costs"])
                synced = True

    return synced and _json_exact_equal(norm_base, norm_head)


_FEATURE_FACT_LENS = {
    "feature": 4,
    "feature-token": 5,
    "internal-optional": 8,
    "internal-no-default": 8,
    "internal-dependency-feature": 9,
}
_FP_ENTRY_KEYS = {"fact", "state", "reason", "owner_role", "issue", "exit_condition"}
_FP_META_KEYS = ("reason", "owner_role", "issue", "exit_condition")


def _parse_feature_policy_entries(fp_doc):
    if (
        type(fp_doc) is not dict
        or fp_doc.keys() != {"revision", "entries"}
        or type(fp_doc["revision"]) is not int
        or fp_doc["revision"] != 1
        or type(fp_doc["entries"]) is not list
    ):
        return None
    by_fact = {}
    for entry in fp_doc["entries"]:
        if (
            type(entry) is not dict
            or entry.keys() != _FP_ENTRY_KEYS
            or entry["state"] not in ("active", "pending")
            or type(entry["issue"]) is not int
            or entry["issue"] <= 0
            or any(type(entry[k]) is not str or not entry[k].strip() for k in ("reason", "owner_role", "exit_condition"))
        ):
            return None
        fact_raw = entry["fact"]
        if (
            type(fact_raw) is not list
            or not fact_raw
            or any(type(v) is not str or not v or "*" in v for v in fact_raw)
            or _FEATURE_FACT_LENS.get(fact_raw[0]) != len(fact_raw)
        ):
            return None
        manifest_idxs = (2,) if fact_raw[0] in ("feature", "feature-token") else (2, 4)
        for idx in manifest_idxs:
            m_path = fact_raw[idx]
            parts = m_path.split("/")
            if (
                m_path.startswith("/")
                or "\\" in m_path
                or parts[-1] != "Cargo.toml"
                or any(not p or p in (".", "..") for p in parts)
            ):
                return None
        fact = tuple(fact_raw)
        if fact in by_fact:
            return None
        by_fact[fact] = entry
    return by_fact


def _fact_manifest_changed(fact, changed_set: set[str]) -> bool:
    if "Cargo.toml" in changed_set or fact[2] in changed_set:
        return True
    if len(fact) in (8, 9) and fact[4] in changed_set:
        return True
    return False


def _verify_feature_policy_sync(b_fp, h_fp, changed_set: set[str]) -> bool:
    base_by_fact = _parse_feature_policy_entries(b_fp)
    head_by_fact = _parse_feature_policy_entries(h_fp)
    if base_by_fact is None or head_by_fact is None:
        return False
    if head_by_fact.keys() - base_by_fact.keys():
        return False
    did_transition = False
    for fact in base_by_fact.keys() - head_by_fact.keys():
        if base_by_fact[fact]["state"] != "active" or not _fact_manifest_changed(fact, changed_set):
            return False
        did_transition = True
    for fact in base_by_fact.keys() & head_by_fact.keys():
        b_entry = base_by_fact[fact]
        h_entry = head_by_fact[fact]
        if _json_exact_equal(b_entry, h_entry):
            continue
        if (
            b_entry["state"] == "pending"
            and h_entry["state"] == "active"
            and all(_json_exact_equal(b_entry[k], h_entry[k]) for k in _FP_META_KEYS)
            and _fact_manifest_changed(fact, changed_set)
        ):
            did_transition = True
            continue
        return False
    return did_transition


def _is_valid_appended_new_pkg_arch_rule(rule, new_pkgs: set[str], existing_keys: set[str]) -> bool:
    if type(rule) is not dict:
        return False
    rkey = rule.get("key")
    if type(rkey) is not str or not rkey.strip() or rkey in existing_keys:
        return False
    roots = rule.get("roots")
    if (
        type(roots) is not list
        or not roots
        or not all(
            type(rt) is dict
            and type(rt.get("name")) is str
            and rt["name"] in new_pkgs
            and rt.get("source") is None
            for rt in roots
        )
    ):
        return False
    exceptions = rule.get("exceptions")
    if type(exceptions) is not list or len(exceptions) != 0:
        return False
    kinds = rule.get("kinds")
    if type(kinds) is not list or "normal" not in kinds:
        return False
    forb = rule.get("forbidden")
    if (
        type(forb) is not list
        or not forb
        or not all(
            type(item) is dict
            and item.keys() == {"name"}
            and type(item.get("name")) is str
            and DEP_NAME_RE.fullmatch(item["name"]) is not None
            for item in forb
        )
    ):
        return False
    existing_keys.add(rkey)
    return True


def _verify_arch_json(base_rev: str, head_rev: str, slice_type: str) -> bool:
    new_pkgs = _newly_added_workspace_pkgs(base_rev, head_rev)
    changed_set = set(_changed_paths(base_rev, head_rev))
    base_doc = _load_json_dict(base_rev, "scripts/cargo-dev-architecture.json")
    head_doc = _load_json_dict(head_rev, "scripts/cargo-dev-architecture.json")
    if _json_exact_equal(base_doc, head_doc):
        return False
    norm_base = copy.deepcopy(base_doc)
    norm_head = copy.deepcopy(head_doc)
    synced = False

    b_fp = norm_base.get("feature_policy")
    h_fp = norm_head.get("feature_policy")
    if not _json_exact_equal(b_fp, h_fp):
        if not _verify_feature_policy_sync(b_fp, h_fp, changed_set):
            return False
        norm_head["feature_policy"] = copy.deepcopy(b_fp)
        synced = True

    b_rules = norm_base.get("rules")
    h_rules = norm_head.get("rules")
    allow_monotonic_forb = (slice_type == "Chore")
    if type(b_rules) is list and type(h_rules) is list and len(h_rules) >= len(b_rules):
        if allow_monotonic_forb or new_pkgs:
            for b_rule, h_rule in zip(b_rules, h_rules[: len(b_rules)]):
                if type(b_rule) is dict and type(h_rule) is dict:
                    b_forb = b_rule.get("forbidden")
                    h_forb = h_rule.get("forbidden")
                    if type(b_forb) is list and type(h_forb) is list and not _json_exact_equal(b_forb, h_forb):
                        ok_sub, did_add = _is_additive_subsequence(
                            b_forb,
                            h_forb,
                            lambda item: (
                                type(item) is dict
                                and item.keys() == {"name"}
                                and type(item.get("name")) is str
                                and (
                                    (allow_monotonic_forb and DEP_NAME_RE.fullmatch(item["name"]) is not None)
                                    or item["name"] in new_pkgs
                                )
                            ),
                        )
                        if not ok_sub:
                            return False
                        if did_add:
                            h_rule["forbidden"] = copy.deepcopy(b_forb)
                            synced = True
        if len(h_rules) > len(b_rules):
            if not new_pkgs:
                return False
            existing_keys = {
                r.get("key") for r in b_rules if type(r) is dict and type(r.get("key")) is str
            }
            for new_rule in h_rules[len(b_rules) :]:
                if not _is_valid_appended_new_pkg_arch_rule(new_rule, new_pkgs, existing_keys):
                    return False
            norm_head["rules"] = norm_head["rules"][: len(b_rules)]
            synced = True

    return synced and _json_exact_equal(norm_base, norm_head)


def _verify_ci_tests_sh(base_rev: str, head_rev: str) -> bool:
    new_pkgs = _newly_added_workspace_pkgs(base_rev, head_rev)
    if not new_pkgs:
        return False
    base_txt = _load_blob_bytes(base_rev, "scripts/ci-tests.sh", ("100755", "100644")).decode("utf-8", errors="strict")
    head_txt = _load_blob_bytes(head_rev, "scripts/ci-tests.sh", ("100755",)).decode("utf-8", errors="strict")
    marker = "run_oasis7_workspace_support_crate_tests() {\n"
    if base_txt.count(marker) != 1 or head_txt.count(marker) != 1:
        return False
    b_pre, b_rest = base_txt.split(marker, 1)
    h_pre, h_rest = head_txt.split(marker, 1)
    if b_pre != h_pre or "\n}\n" not in b_rest or "\n}\n" not in h_rest:
        return False
    b_body, b_post = b_rest.split("\n}\n", 1)
    h_body, h_post = h_rest.split("\n}\n", 1)
    if b_post != h_post:
        return False
    b_lines = b_body.splitlines()
    h_lines = h_body.splitlines()
    bi = 0
    added = 0
    for hl in h_lines:
        if bi < len(b_lines) and hl == b_lines[bi]:
            bi += 1
        else:
            m = CI_TESTS_PKG_LINE_RE.fullmatch(hl)
            if not m or m.group(1) not in new_pkgs:
                return False
            added += 1
    return bi == len(b_lines) and added > 0


def _parse_static_ring_arms(fn_body: str):
    joined = re.sub(r"\\\r?\n\s*", "", fn_body)
    for raw_line in joined.splitlines():
        stripped = raw_line.strip()
        if not stripped or stripped.startswith("#"):
            continue
        if not CRATE_RING_BODY_LINE_RE.match(stripped):
            return None
    arms = []
    for arm in CRATE_RING_ARM_RE.finditer(joined):
        raw_pats = arm.group(1).strip()
        if raw_pats == "*":
            continue
        pats = [pt.strip() for pt in raw_pats.split("|") if pt.strip()]
        if not pats:
            return None
        arms.append((int(arm.group(2)), pats))
    if [r for r, _ in arms] != [0, 1, 2, 3]:
        return None
    return arms


def _verify_boundary_ring_table_sh(base_rev: str, head_rev: str) -> bool:
    new_pkgs = _newly_added_workspace_pkgs(base_rev, head_rev)
    if not new_pkgs:
        return False
    base_txt = _load_blob_bytes(base_rev, "scripts/check-pr-boundaries.sh", ("100755", "100644")).decode("utf-8", errors="strict")
    head_txt = _load_blob_bytes(head_rev, "scripts/check-pr-boundaries.sh", ("100755",)).decode("utf-8", errors="strict")
    b_matches = list(CRATE_RING_FN_RE.finditer(base_txt))
    h_matches = list(CRATE_RING_FN_RE.finditer(head_txt))
    if len(b_matches) != 1 or len(h_matches) != 1:
        return False
    if CRATE_RING_FN_RE.sub("__CRATE_TO_RING_STATIC__", base_txt) != CRATE_RING_FN_RE.sub("__CRATE_TO_RING_STATIC__", head_txt):
        return False
    b_arms = _parse_static_ring_arms(b_matches[0].group(1))
    h_arms = _parse_static_ring_arms(h_matches[0].group(1))
    if b_arms is None or h_arms is None:
        return False
    all_head_pats = [pt for _, pats in h_arms for pt in pats]
    if len(all_head_pats) != len(set(all_head_pats)):
        return False
    added_any = False
    for (b_ring, b_pats), (h_ring, h_pats) in zip(b_arms, h_arms):
        if b_ring != h_ring:
            return False
        if b_pats == h_pats:
            continue
        ok_sub, did_add = _is_additive_subsequence(
            b_pats,
            h_pats,
            lambda pat: PKG_NAME_RE.fullmatch(pat) is not None and pat in new_pkgs,
        )
        if not ok_sub:
            return False
        if did_add:
            added_any = True
    return added_any


try:
    target, sl, b_rev, h_rev = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]
    ok = False
    if target == "scripts/ci-required-scope.json":
        ok = _verify_scope_json(b_rev, h_rev, sl)
    elif target == "scripts/cargo-dev-architecture.json":
        ok = _verify_arch_json(b_rev, h_rev, sl)
    elif target == "scripts/ci-tests.sh":
        ok = _verify_ci_tests_sh(b_rev, h_rev)
    elif target == "scripts/check-pr-boundaries.sh":
        ok = _verify_boundary_ring_table_sh(b_rev, h_rev)
    sys.exit(0 if ok else 1)
except Exception:
    sys.exit(1)
' "$target_path" "$slice_type" "$base_rev" "$head_rev"
}

classify_ci_control_plane_surface() {
  local path="$1"
  local slice_type="${2:-}"
  case "$path" in
    .github/workflows/rust.yml|.github/workflows/rust-full.yml)
      echo "surface-1:generated-workflows"
      ;;
    third_party/oasis7-ci|third_party/oasis7-ci/*|docker/ci-base|docker/ci-base/*)
      echo "surface-2:frozen-ci-bundle"
      ;;
    ci/policy.toml)
      if is_ci_policy_dynamic_only_change "$MERGE_BASE" "$HEAD_REF"; then
        echo ""
      else
        echo "surface-3:policy-static-lock"
      fi
      ;;
    ci|ci/RELEASE_MANIFEST.json|ci/*)
      echo "surface-3:policy-static-lock"
      ;;
    scripts/ci-required-scope.json|\
    scripts/cargo-dev-architecture.json|\
    scripts/ci-tests.sh)
      if is_surface4_dual_write_sync_only_change "$path" "$slice_type" "$MERGE_BASE" "$HEAD_REF"; then
        echo ""
      else
        echo "surface-4:frozen-ci-engine-entrypoints"
      fi
      ;;
    scripts/plan-rust-required-scope.py|\
    scripts/cargo-dev-architecture.py|\
    scripts/ci-workspace-cache.py|\
    scripts/ci-test-artifacts.py|\
    scripts/ci-required-result.py|\
    scripts/ci-full-result.py|\
    scripts/ci-python-control-contracts.py|\
    scripts/check-ci-scope-paths.py|\
    scripts/check-local.py|\
    scripts/run-ci-authority-python.py|\
    scripts/ci_engine|scripts/ci_engine/*|\
    scripts/governance/ci_admission|scripts/governance/ci_admission/*|\
    scripts/governance/ci_launcher|scripts/governance/ci_launcher/*|\
    scripts/governance/ci_baseline/v0_manifest.py)
      echo "surface-4:frozen-ci-engine-entrypoints"
      ;;
    scripts/check-pr-boundaries.sh)
      if is_surface4_dual_write_sync_only_change "$path" "$slice_type" "$MERGE_BASE" "$HEAD_REF"; then
        echo ""
      else
        echo "surface-5:boundary-gate-self"
      fi
      ;;
    scripts/governance/pr-boundary-limits.sh|\
    .github/workflows/pr-boundary-gate.yml)
      echo "surface-5:boundary-gate-self"
      ;;
    tools/oasis7-ci|tools/oasis7-ci/*|\
    scripts/ci-ordinary-harness-costs.json|\
    .github/workflows|.github/workflows/*|\
    .github/actions|.github/actions/*)
      if [[ "$slice_type" == "Chore" ]]; then
        echo ""
      else
        echo "surface-4:ci-engineering-assets"
      fi
      ;;
    *)
      echo ""
      ;;
  esac
}

ci_control_plane_remediation_hint() {
  case "$1" in
    surface-1:*|surface-2:*|surface-3:*)
      echo "Use '[Slice: CI-Release]' or revert."
      ;;
    surface-4:ci-engineering-assets)
      echo "Use '[Slice: Chore]' for CI engineering assets or revert."
      ;;
    surface-4:frozen-ci-engine-entrypoints|surface-5:*)
      echo "Requires reviewed '[Slice: Chore]' with maintainer 'pr-boundary-override' or revert."
      ;;
    *)
      echo "Use '[Slice: CI-Release]' or revert."
      ;;
  esac
}

load_workspace_tool_members() {
  local ref members="," parsed=""
  local has_root_manifest=0
  for ref in "$MERGE_BASE" "$HEAD_REF"; do
    if git cat-file -e "${ref}:Cargo.toml" 2>/dev/null; then
      has_root_manifest=1
      parsed="$(git show "${ref}:Cargo.toml" | awk '
        /^\[workspace\]/ { in_ws = 1; next }
        /^\[/ { in_ws = 0; in_members = 0; next }
        in_ws && /^[[:space:]]*members[[:space:]]*=/ { in_members = 1 }
        in_members {
          line = $0
          sub(/#.*/, "", line)
          while (match(line, /"tools\/[^"\/]+"/)) {
            seg = substr(line, RSTART + 1, RLENGTH - 2)
            sub(/^tools\//, "", seg)
            print seg
            line = substr(line, RSTART + RLENGTH)
          }
          if (index(line, "]") > 0) { in_members = 0 }
        }
      ')"
      while IFS= read -r tool_name; do
        [[ -z "$tool_name" ]] && continue
        if [[ "$members" != *",${tool_name},"* ]]; then
          members="${members}${tool_name},"
        fi
      done <<< "$parsed"
    fi
  done
  if (( has_root_manifest == 1 )); then
    printf '%s' "$members"
  else
    printf '__no_manifest__'
  fi
}

crate_to_ring_static() {
  case "$1" in
    oasis7_private_fs|oasis7_local_wal|oasis7_proto|oasis7_transport_storage|oasis7_bft_protocol|oasis7_protected_bft|oasis7_node|oasis7_node_network|oasis7_node_replication|oasis7_node_types|oasis7_net|oasis7_net_core|oasis7_consensus|oasis7_distfs|\
    oasis7_domain_types|oasis7_formal_bft|oasis7_formal_execution|oasis7_formal_incremental|oasis7_formal_protocol|oasis7_formal_fixture_source|oasis7_formal_fixture_support|oasis7_test_support|oasis7_cas|oasis7_distfs_feedback|oasis7_distfs_formal_storage|oasis7_distfs_incremental|oasis7_distfs_replicated|oasis7_consensus_membership|oasis7_consensus_tendermint|oasis7_context|\
    oasis7_custody_core|oasis7_local_signer|oasis7_secure_envelope|\
    oasis7_signer_protocol|oasis7_observability)
      echo 0
      ;;
    oasis7|oasis7_simulator|oasis7_runtime|oasis7_runtime_kernel|oasis7_runtime_paged_plan|oasis7_runtime_paged_domain_steps|oasis7_wasm_*|\
    oasis7_builtin_wasm_modules|oasis7_executable_image|oasis7_provider_decision|oasis7_runtime_agent_host|oasis7_runtime_host|oasis7_runtime_world_host|\
    scenario_test_runner|wasm_build_suite|wasm_module_observe)
      echo 1
      ;;
    oasis7_world_state|oasis7_world_state_control|oasis7_world_state_effects|oasis7_world_state_owned_graph|oasis7_world_state_publications|oasis7_world_state_records|oasis7_world_state_rules|oasis7_world_incremental|oasis7_world_incremental_core|oasis7_world_incremental_domains|oasis7_world_incremental_runtime|oasis7_world_gameplay_projection|oasis7_world_projection|oasis7_world_service|oasis7_world_service_orthogonal_blob|\
    oasis7_chain_entry|oasis7_chain_runtime|oasis7_chain_execution_bridge|oasis7_chain_node_lifecycle|oasis7_chain_http_host|oasis7_chain_node_ops|oasis7_chain_host_services|oasis7_chain_live_services|oasis7_dev_test_worker|\
    oasis7_hosted_access|oasis7_provider_local_bridge)
      echo 2
      ;;
    oasis7_agent_*|oasis7_model_provider|oasis7_task_read_api|oasis7_client_*|oasis7_game_client|oasis7_game_client_formal|oasis7_game_client_formal_verifier|oasis7_game_client_identity|oasis7_game_client_sdk|oasis7_game_client_dev_test|\
    oasis7_browser_game_client|oasis7_launcher_*|oasis7_ops_tools|\
    oasis7_protocol_tools|oasis7_provider_tools|oasis7_viewer*|pixel_world_bridge|\
    action_seed_codegen)
      echo 3
      ;;
    *)
      echo -1
      ;;
  esac
}

resolve_crate_manifest_ring_fallback() {
  local crate_name="$1"
  local visited="${2:-,}"
  if [[ "$visited" == *",${crate_name},"* ]]; then
    echo -1
    return 0
  fi
  visited="${visited}${crate_name},"
  local ref rel blob meta_out val parent_ring
  for ref in "${HEAD_REF:-}" "${MERGE_BASE:-}"; do
    [[ -z "$ref" ]] && continue
    for rel in "crates/${crate_name}/Cargo.toml" "tools/${crate_name}/Cargo.toml"; do
      if git cat-file -e "${ref}:${rel}" 2>/dev/null; then
        blob="$(git show "${ref}:${rel}" 2>/dev/null || true)"
        [[ -z "$blob" ]] && continue
        meta_out="$(printf '%s\n' "$blob" | python3 -I -c '
import re, sys, tomllib
try:
    data = tomllib.loads(sys.stdin.read())
except Exception:
    sys.exit(0)
pkg = data.get("package")
meta = pkg.get("metadata") if isinstance(pkg, dict) else None
ci = meta.get("ci") if isinstance(meta, dict) else None
if isinstance(ci, dict):
    sr = ci.get("slice_ring")
    sf = ci.get("split_from")
    if isinstance(sr, str) and re.fullmatch(r"L[0-3]", sr.strip()):
        print("ring:" + sr.strip()[1])
    elif isinstance(sf, str) and re.fullmatch(r"[a-z0-9_]+", sf.strip()):
        print("parent:" + sf.strip())
')"
        if [[ "$meta_out" == ring:* ]]; then
          echo "${meta_out#ring:}"
          return 0
        elif [[ "$meta_out" == parent:* ]]; then
          val="${meta_out#parent:}"
          parent_ring="$(crate_to_ring_static "$val")"
          if (( parent_ring < 0 )); then
            parent_ring="$(resolve_crate_manifest_ring_fallback "$val" "$visited")"
          fi
          if (( parent_ring >= 0 )); then
            echo "$parent_ring"
            return 0
          fi
        fi
      fi
    done
  done
  echo -1
}

crate_to_ring() {
  local r
  r="$(crate_to_ring_static "$1")"
  if (( r >= 0 )); then
    echo "$r"
    return 0
  fi
  resolve_crate_manifest_ring_fallback "$1"
}

# 0. Merge-Hold Protection (must run BEFORE any override or bot exemption)
PR_LABELS_NORM="$(printf '%s' "$PR_LABELS" | tr '[:upper:]' '[:lower:]' | sed 's/[[:space:]]*,[[:space:]]*/,/g; s/^[[:space:]]*//; s/[[:space:]]*$//')"
for hold_label in do-not-merge hold implementation:paused; do
  if [[ ",${PR_LABELS_NORM}," == *",${hold_label},"* ]]; then
    echo "[FAIL] Merge hold active via PR label '${hold_label}'. Remove the hold label after authorized release." >&2
    exit 1
  fi
done

if has_active_merge_hold_in_body; then
  echo "[FAIL] Merge hold active via PR body ('Merge-Hold: active'). Clear or remove it after authorized release." >&2
  exit 1
fi

# 1. Automated Dependency Bot Exemption
case "${PR_AUTHOR:-}" in
  "dependabot[bot]"|"app/dependabot"|"renovate[bot]"|"app/renovate")
    echo "[PASS] Exempting automated dependency PR from ${PR_AUTHOR}."
    exit 0
    ;;
esac

HAS_BOUNDARY_OVERRIDE=0
if [[ ",${PR_LABELS}," == *",pr-boundary-override,"* ]]; then
  HAS_BOUNDARY_OVERRIDE=1
fi

# 1.5a English-Only PR Title (never bypassed by pr-boundary-override)
if [[ -n "$PR_TITLE" ]] && contains_cjk "$PR_TITLE"; then
  echo "[FAIL] PR title must be written in English (CJK characters detected): ${PR_TITLE}" >&2
  exit 1
fi

# 2. Parse & Validate PR Title / Body Slice-Type Contract (never bypassed by pr-boundary-override when metadata is supplied)
RAW_TITLE_SLICE=""
TITLE_SLICE=""
if [[ -n "${PR_TITLE:-}" ]]; then
  RAW_TITLE_SLICE="$(printf '%s\n' "$PR_TITLE" | awk '
    {
      line = $0
      sub(/\r$/, "", line)
      if (match(line, /\[[Ss][Ll][Ii][Cc][Ee]:[[:space:]]*[^]]+\]/)) {
        seg = substr(line, RSTART, RLENGTH)
        sub(/^\[[Ss][Ll][Ii][Cc][Ee]:[[:space:]]*/, "", seg)
        sub(/[[:space:]]*\]$/, "", seg)
        print seg
        exit
      }
    }
  ')"
  if [[ -n "$RAW_TITLE_SLICE" ]]; then
    CANDIDATE_TITLE_SLICE="$(normalize_slice_name "$RAW_TITLE_SLICE")"
    case "$CANDIDATE_TITLE_SLICE" in
      Dark|Adapter|Cutover|Bugfix|Docs|Chore|CI-Release)
        TITLE_SLICE="$CANDIDATE_TITLE_SLICE"
        ;;
      *)
        if [[ -z "$CLI_SLICE" ]]; then
          echo "[FAIL] Unsupported PR title slice tag '[Slice: ${RAW_TITLE_SLICE}]' (expected: Dark|Adapter|Cutover|Bugfix|Docs|Chore|CI-Release)." >&2
          exit 1
        fi
        ;;
    esac
  fi
fi

RAW_BODY_SLICE=""
BODY_SLICE=""
if [[ -n "${PR_BODY:-}" ]]; then
  RAW_BODY_SLICE="$(extract_body_field "Slice-Type" | awk '{ print $1 }')"
  if [[ -n "$RAW_BODY_SLICE" ]]; then
    CANDIDATE_BODY_SLICE="$(normalize_slice_name "$RAW_BODY_SLICE")"
    case "$CANDIDATE_BODY_SLICE" in
      Dark|Adapter|Cutover|Bugfix|Docs|Chore|CI-Release)
        BODY_SLICE="$CANDIDATE_BODY_SLICE"
        ;;
      *)
        if [[ -z "$CLI_SLICE" ]]; then
          echo "[FAIL] Unsupported Slice-Type '${RAW_BODY_SLICE}' in PR body (expected: Dark|Adapter|Cutover|Bugfix|Docs|Chore|CI-Release)." >&2
          exit 1
        fi
        ;;
    esac
  fi
fi

if [[ -z "$CLI_SLICE" && -n "$TITLE_SLICE" && -n "$BODY_SLICE" && "$TITLE_SLICE" != "$BODY_SLICE" ]]; then
  echo "[FAIL] PR title slice '[Slice: ${TITLE_SLICE}]' does not match PR body 'Slice-Type: ${BODY_SLICE}'." >&2
  exit 1
fi

if [[ -z "$CLI_SLICE" && -n "${GITHUB_ACTIONS:-}" ]]; then
  if (( HAS_BOUNDARY_OVERRIDE == 0 )); then
    if [[ -z "$TITLE_SLICE" ]]; then
      if [[ -n "$BODY_SLICE" ]]; then
        echo "[FAIL] Missing Slice Type in PR title! Non-bot PR titles must include '[Slice: ${BODY_SLICE}]' matching PR body 'Slice-Type: ${BODY_SLICE}'." >&2
      else
        echo "[FAIL] Missing Slice Type in PR title! Add '[Slice: Dark|Adapter|Cutover|Bugfix|Docs|Chore|CI-Release]' to PR title and 'Slice-Type: <Type>' in PR body." >&2
      fi
      exit 1
    fi
    if [[ -n "${PR_BODY//[[:space:]]/}" && -z "$BODY_SLICE" ]]; then
      echo "[FAIL] Missing 'Slice-Type:' in PR body! Non-bot PR body must declare '- Slice-Type: ${TITLE_SLICE}' matching PR title '[Slice: ${TITLE_SLICE}]'." >&2
      exit 1
    fi
  else
    if [[ -n "${PR_TITLE//[[:space:]]/}" && -z "$TITLE_SLICE" ]]; then
      if [[ -n "$BODY_SLICE" ]]; then
        echo "[FAIL] Missing Slice Type in PR title! Even with 'pr-boundary-override', non-bot PR titles must include '[Slice: ${BODY_SLICE}]' matching PR body 'Slice-Type: ${BODY_SLICE}'." >&2
      else
        echo "[FAIL] Missing Slice Type in PR title! Even with 'pr-boundary-override', non-bot PR titles must include '[Slice: Dark|Adapter|Cutover|Bugfix|Docs|Chore|CI-Release]'." >&2
      fi
      exit 1
    fi
    if [[ -n "${PR_BODY//[[:space:]]/}" && -z "$BODY_SLICE" ]]; then
      echo "[FAIL] Missing 'Slice-Type:' in PR body! Even with 'pr-boundary-override', non-bot PR body must declare '- Slice-Type: ${TITLE_SLICE:-<Type>}'." >&2
      exit 1
    fi
  fi
fi

if (( HAS_BOUNDARY_OVERRIDE == 1 )); then
  echo "[WARN] Label 'pr-boundary-override' detected. Bypassing boundary checks by maintainer override."
  exit 0
fi

if ! git rev-parse --verify "${BASE_REF}^{commit}" >/dev/null 2>&1; then
  if git rev-parse --verify "main^{commit}" >/dev/null 2>&1; then
    BASE_REF="main"
  else
    echo "[ERROR] Cannot resolve base reference '$BASE_REF' or 'main'. Fetch main first." >&2
    exit 1
  fi
fi

if ! git rev-parse --verify "${HEAD_REF}^{commit}" >/dev/null 2>&1; then
  echo "[ERROR] Cannot resolve head reference '$HEAD_REF'." >&2
  exit 1
fi

MERGE_BASE="$(git merge-base -- "$BASE_REF" "$HEAD_REF")"

# 1.5b English-Only Commit Messages (stripping standard attribution trailers)
while IFS= read -r commit_sha; do
  [[ -z "$commit_sha" ]] && continue
  commit_body_filtered="$(git show -s --format=%B "$commit_sha" | strip_commit_trailers)"
  if contains_cjk "$commit_body_filtered"; then
    short_sha="$(git rev-parse --short "$commit_sha")"
    commit_subject="$(git show -s --format=%s "$commit_sha")"
    echo "[FAIL] Commit ${short_sha} message must be written in English (CJK characters detected): ${commit_subject}" >&2
    exit 1
  fi
done < <(git rev-list --reverse "${MERGE_BASE}..${HEAD_REF}")

SLICE_TYPE=""
if [[ -n "$CLI_SLICE" ]]; then
  SLICE_TYPE="$(normalize_slice_name "$CLI_SLICE")"
elif [[ -n "$TITLE_SLICE" ]]; then
  SLICE_TYPE="$TITLE_SLICE"
elif [[ -n "$BODY_SLICE" ]]; then
  SLICE_TYPE="$BODY_SLICE"
elif [[ -z "${GITHUB_ACTIONS:-}" ]]; then
  echo "[INFO] No --slice provided in local mode; defaulting to 'Dark' threshold check."
  SLICE_TYPE="Dark"
fi

case "$SLICE_TYPE" in
  Dark|Adapter|Cutover|Bugfix|Docs|Chore|CI-Release) ;;
  *)
    echo "[FAIL] Unsupported Slice-Type '$SLICE_TYPE'." >&2
    exit 1
    ;;
esac

if [[ -z "$CLI_SLICE" && "$SLICE_TYPE" == "Bugfix" && -n "${PR_TITLE:-}" ]]; then
  if printf '%s\n' "$PR_TITLE" | awk '
    {
      line = $0
      sub(/\r$/, "", line)
      sub(/^[[:space:]]*(\[[Ss][Ll][Ii][Cc][Ee]:[[:space:]]*[^]]+\][[:space:]]*)*/, "", line)
      if (tolower(line) ~ /^feat(\([^)]*\))?!?:[[:space:]]*/) {
        exit 0
      }
      exit 1
    }
  '; then
    echo "[FAIL] Semantic slice mismatch: '[Slice: Bugfix]' cannot be used with a 'feat' PR title ('${PR_TITLE}'). Use '[Slice: Dark|Adapter|Cutover]' (with 'Trace-Refs:') for feature additions, or 'fix(...):' for genuine bug fixes." >&2
    exit 1
  fi
fi

ALLOWED_CRATES_RAW="$CLI_ALLOWED_CRATES"
if [[ -z "$ALLOWED_CRATES_RAW" && -n "$PR_BODY" ]]; then
  ALLOWED_CRATES_RAW="$(extract_body_field "Allowed-Crates")"
fi

if [[ -n "${GITHUB_ACTIONS:-}" && "$SLICE_TYPE" =~ ^(Dark|Adapter|Cutover|Bugfix|CI-Release)$ && -z "$ALLOWED_CRATES_RAW" ]]; then
  echo "[FAIL] Missing 'Allowed-Crates:' scope contract in PR body (lock target crates or 'none' at Draft PR creation)." >&2
  exit 1
fi

case "$SLICE_TYPE" in
  Dark)       MAX_LOC="$MAX_LOC_DARK" ;;
  Adapter)    MAX_LOC="$MAX_LOC_ADAPTER" ;;
  Cutover)    MAX_LOC="$MAX_LOC_CUTOVER" ;;
  Bugfix)     MAX_LOC="$MAX_LOC_BUGFIX" ;;
  Docs|Chore) MAX_LOC="$MAX_LOC_CHORE" ;;
  CI-Release) MAX_LOC="$MAX_LOC_CI_RELEASE" ;;
esac

ALLOWED_NORM=""
if [[ -n "$ALLOWED_CRATES_RAW" ]]; then
  ALLOWED_COMPACT="$(printf '%s' "$ALLOWED_CRATES_RAW" | tr -d '[:space:]')"
  ALLOWED_LOWER="$(printf '%s' "$ALLOWED_COMPACT" | tr '[:upper:]' '[:lower:]')"
  if [[ "$ALLOWED_LOWER" == "none" ]]; then
    ALLOWED_NORM=",__none__,"
  else
    ALLOWED_NORM=",${ALLOWED_COMPACT},"
    if [[ "$SLICE_TYPE" == "CI-Release" ]]; then
      echo "[FAIL] [Slice: CI-Release] must declare 'Allowed-Crates: none' (zero workspace crates allowed; got '${ALLOWED_CRATES_RAW}')." >&2
      exit 1
    fi
    # Validate declared Allowed-Crates upfront (including Zero-Diff Contract Draft PRs)
    DECLARED_COUNT=0
    DECLARED_MIN_RING=99
    DECLARED_MAX_RING=-1
    DECLARED_SEEN=","
    OLD_IFS="$IFS"
    IFS=','
    set -f
    for decl_crate in $ALLOWED_COMPACT; do
      [[ -z "$decl_crate" ]] && continue
      if [[ "$DECLARED_SEEN" == *",${decl_crate},"* ]]; then
        continue
      fi
      DECLARED_SEEN="${DECLARED_SEEN}${decl_crate},"
      DECLARED_COUNT=$((DECLARED_COUNT + 1))
      decl_ring="$(crate_to_ring "$decl_crate")"
      if (( decl_ring >= 0 )); then
        (( decl_ring < DECLARED_MIN_RING )) && DECLARED_MIN_RING=$decl_ring
        (( decl_ring > DECLARED_MAX_RING )) && DECLARED_MAX_RING=$decl_ring
      fi
    done
    set +f
    IFS="$OLD_IFS"
    if (( DECLARED_COUNT > MAX_CRATES )); then
      echo "[FAIL] Declared Allowed-Crates lists ${DECLARED_COUNT} crates (limit: ${MAX_CRATES}). Split across Dark/Adapter/Cutover PRs." >&2
      exit 1
    fi
    if (( DECLARED_MAX_RING >= 0 && DECLARED_MIN_RING <= 3 && (DECLARED_MAX_RING - DECLARED_MIN_RING) > MAX_RING_SPAN )); then
      echo "[FAIL] Declared Allowed-Crates spans L${DECLARED_MIN_RING} -> L${DECLARED_MAX_RING} (span $((DECLARED_MAX_RING - DECLARED_MIN_RING)) > ${MAX_RING_SPAN})." >&2
      exit 1
    fi
  fi
fi

# 3. Scan Changed Paths (core.quotePath=false + -z + --no-renames prevents C-quote & rename bypasses)
WORKSPACE_TOOL_MEMBERS="$(load_workspace_tool_members)"
CHANGED_FILES_COUNT=0
CI_CONTROL_PLANE_ADVISORY_COUNT=0
CI_CONTROL_PLANE_LOCK_FAILED=0
TOUCHED_CRATES=()
while IFS= read -r -d '' path; do
  [[ -z "$path" ]] && continue
  CHANGED_FILES_COUNT=$((CHANGED_FILES_COUNT + 1))
  if [[ "$SLICE_TYPE" == "CI-Release" ]]; then
    if ! is_allowed_ci_release_path "$path"; then
      echo "[FAIL] [Slice: CI-Release] cannot modify path outside release whitelist ('$path')." >&2
      exit 1
    fi
  else
    if [[ "$CONTROL_PLANE_LOCK_MODE" != "off" ]]; then
      ci_surface="$(classify_ci_control_plane_surface "$path" "$SLICE_TYPE")"
      if [[ -n "$ci_surface" ]]; then
        if [[ "$CONTROL_PLANE_LOCK_MODE" == "advisory" ]]; then
          CI_CONTROL_PLANE_ADVISORY_COUNT=$((CI_CONTROL_PLANE_ADVISORY_COUNT + 1))
          echo "[ADVISORY][CI-CONTROL-PLANE-LOCK] Non-CI-Release slice '${SLICE_TYPE}' modified '${ci_surface}' ('${path}'); allowed during Phase 4 Step 4.1 advisory observation."
        elif [[ "$CONTROL_PLANE_LOCK_MODE" == "blocking" ]]; then
          ci_remediation="$(ci_control_plane_remediation_hint "$ci_surface")"
          echo "[FAIL][CI-CONTROL-PLANE-LOCK] Non-CI-Release slice '${SLICE_TYPE}' cannot modify locked CI control-plane '${ci_surface}' ('${path}'). ${ci_remediation}" >&2
          CI_CONTROL_PLANE_LOCK_FAILED=1
        fi
      fi
    fi
    if [[ "$path" == "third_party" || "$path" == third_party/* ]]; then
      echo "[FAIL] 'third_party/' is read-only ('$path'). Revert or request maintainer 'pr-boundary-override'." >&2
      exit 1
    fi
  fi
  if [[ "$SLICE_TYPE" == "Docs" ]]; then
    if [[ "$path" == crates/* ]]; then
      echo "[FAIL] [Slice: Docs] cannot modify Rust/Viewer crate files ('$path')." >&2
      exit 1
    fi
    if is_disallowed_docs_path "$path"; then
      echo "[FAIL] [Slice: Docs] cannot modify code, script, build, or workflow file ('$path')." >&2
      exit 1
    fi
  fi
  crate_name=""
  if [[ "$path" == */Cargo.lock ]]; then
    crate_name=""
  elif [[ "$path" =~ ^crates/([^/]+)/ ]]; then
    crate_name="${BASH_REMATCH[1]}"
  elif [[ "$path" =~ ^tools/([^/]+)/ ]]; then
    candidate_tool="${BASH_REMATCH[1]}"
    if [[ "$WORKSPACE_TOOL_MEMBERS" == "__no_manifest__" ]]; then
      if [[ "$candidate_tool" != "oasis7-command-center" && "$candidate_tool" != "oasis7-ci" ]] \
        && (git cat-file -e "${HEAD_REF}:tools/${candidate_tool}/Cargo.toml" 2>/dev/null \
            || git cat-file -e "${MERGE_BASE}:tools/${candidate_tool}/Cargo.toml" 2>/dev/null); then
        crate_name="$candidate_tool"
      fi
    elif [[ "$WORKSPACE_TOOL_MEMBERS" == *",${candidate_tool},"* ]]; then
      crate_name="$candidate_tool"
    fi
  fi
  if [[ -n "$crate_name" ]]; then
    already_seen=0
    for existing in ${TOUCHED_CRATES[@]+"${TOUCHED_CRATES[@]}"}; do
      if [[ "$existing" == "$crate_name" ]]; then
        already_seen=1
        break
      fi
    done
    if (( already_seen == 0 )); then
      TOUCHED_CRATES+=("$crate_name")
    fi
  fi
done < <(git -c core.quotePath=false diff --name-only --no-renames -z "${MERGE_BASE}...${HEAD_REF}")

if (( CI_CONTROL_PLANE_LOCK_FAILED != 0 )); then
  exit 1
fi

TRACE_REFS_ADVISORY_COUNT=0
validate_pr_body_trace_refs() {
  command -v python3 >/dev/null 2>&1 || return 0
  [[ -z "${PR_BODY:-}" ]] && return 0
  local trace_out trace_rc
  set +e
  trace_out="$(python3 -I -c '
import re
import subprocess
import sys

slice_type, trace_mode, pr_body, head_ref, base_ref = sys.argv[1:6]
ID_BODY = r"O7-REQ-[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}"
COMMENT_BLOCK_RE = re.compile(r"<!--.*?-->", re.DOTALL)
EXAMPLE_TRACE_ID = "O7-REQ-7b97fe34-2be1-4b6c-9e8a-54fb03b52c16"
VALID_TRACE_RE = re.compile(r"^" + ID_BODY + r"$")
CANDIDATE_TRACE_RE = re.compile(r"(?<![A-Za-z0-9-])O7-REQ-[A-Za-z0-9][A-Za-z0-9-]*")
TRACE_NA_INLINE_RE = re.compile(r"Trace[- ]refs[^\n:]*:\s*[`*_]*(?:N/A|none)\b", re.IGNORECASE)
EXAMPLE_HEADING_RE = re.compile(r"示例|模板|样例|代码样本|\b(?:examples?|templates?|samples?)\b", re.I)
TRACE_ID_FIELD_RE = re.compile(r"Trace ID\s*[:：]\s*")
EXCLUDED_DOC_DIRS = {
    ".git", "node_modules", "target", ".venv", "venv", "third_party",
    "__pycache__", "vendor", "archive", "evidence", "templates", "examples", "fixtures",
}

def extract_md_fields(body_text: str, names: tuple[str, ...]) -> list[str]:
    targets = {n.lower() for n in names}
    out: list[str] = []
    for raw_line in body_text.splitlines():
        s = re.sub(r"^\s*(?:(?:[-*+>]|\d+\.|#+)\s+)*", "", raw_line)
        colon_idx = s.find(":")
        if colon_idx < 0:
            continue
        key_clean = re.sub(r"[*_`]+", "", s[:colon_idx]).strip().lower()
        if key_clean in targets:
            val_clean = re.sub(r"^[\s*_`]+|[\s*_`]+$", "", s[colon_idx + 1:])
            if val_clean:
                out.append(val_clean)
    return out

def blob_declared_trace_ids(text: str, rel_path: str, targets: set[str]) -> set[str]:
    found: set[str] = set()
    parts = rel_path.split("/")
    if not parts or parts[0] != "doc" or not parts[-1].lower().endswith(".md"):
        return found
    if any(part.lower() in EXCLUDED_DOC_DIRS for part in parts[:-1]):
        return found
    if parts[-1].lower() in ("pull_request_template.md", "issue_template.md"):
        return found
    text = re.sub(r"<!--.*?(?:-->|\Z)", lambda m: "\n" * m.group().count("\n"), text, flags=re.S)
    lines, fence = [], None
    for raw in text.splitlines():
        m_f = re.match(r"^ {0,3}(`{3,}|~{3,})", raw)
        if fence:
            if m_f and m_f[1][0] == fence[0] and len(m_f[1]) >= len(fence) and not raw[m_f.end():].strip():
                fence = None
            lines.append("")
        elif m_f:
            fence = m_f[1]
            lines.append("")
        elif raw.startswith(("    ", "\t")):
            lines.append("")
        else:
            lines.append(raw)
    headings = []
    table_id_cols = None
    for i, line in enumerate(lines):
        h = re.match(r"^ {0,3}(#{1,6})\s+(.+?)\s*#*$", line)
        if h:
            lvl, title = len(h[1]), h[2]
            while headings and headings[-1][0] >= lvl:
                headings.pop()
            headings.append((lvl, title))
            table_id_cols = None
        excluded = any(
            EXAMPLE_HEADING_RE.search(title)
            and (lvl > 1 or re.fullmatch(r"(?:examples?|templates?|samples?|示例|模板|样例)(?:\s*[:：].*)?", title, re.I))
            for lvl, title in headings
        )
        if excluded or not line.strip() or line.lstrip().startswith(">"):
            if not line.strip():
                table_id_cols = None
            continue
        cells = [c.strip() for c in line.strip().strip("|").split("|")] if "|" in line else None
        payloads = []
        if cells and i + 1 < len(lines) and re.match(r"^\s*\|?\s*:?-{3,}", lines[i + 1]):
            table_id_cols = [
                j for j, c in enumerate(cells)
                if re.fullmatch(r"Trace ID\s*[:：]?", c.strip("`* "))
            ]
            continue
        if cells and all(re.fullmatch(r":?-+:?", c) for c in cells):
            continue
        if table_id_cols and cells:
            for j in table_id_cols:
                if j < len(cells):
                    payloads.append(cells[j])
        candidates = cells if cells else [re.sub(r"^\s*(?:[-*+]\s+|\d+[.)]\s+)?", "", line)]
        for cand in candidates:
            cand = re.sub(r"^`(Trace (?:ID|refs)\s*[:：])`\s*", r"\1 ", cand)
            m_field = TRACE_ID_FIELD_RE.match(cand)
            if m_field:
                payloads.append(cand[m_field.end():])
        for payload in payloads:
            payload = re.sub(r"\[(" + ID_BODY + r")\]\([^)]*\)", r"\1", payload).strip()
            ids = []
            rem = payload
            while rem:
                m_id = re.match(r"`?(" + ID_BODY + r")`?(?![\w-])", rem)
                if not m_id:
                    break
                ids.append(m_id[1])
                rem = rem[m_id.end():]
                sep = re.match(r"\s*[,;，；、]\s*|\s+(?=`?O7-REQ-)", rem)
                if not sep:
                    break
                rem = rem[sep.end():]
            if len(ids) == 1 and ids[0] in targets:
                found.add(ids[0])
    return found

def find_undeclared_trace_ids(refs: list[str], target_ids: list[str]) -> list[str]:
    remaining = set(target_ids)
    if not remaining:
        return []
    seen_refs = []
    for r in refs:
        if r and r not in seen_refs:
            seen_refs.append(r)
    for ref in seen_refs:
        if not remaining:
            break
        cmd = ["git", "-c", "core.quotePath=false", "grep", "-l", "-F"]
        for tid in sorted(remaining):
            cmd.extend(["-e", tid])
        cmd.extend([ref, "--", "doc"])
        gp = subprocess.run(cmd, capture_output=True, text=True, check=False)
        if gp.returncode != 0:
            continue
        for entry in gp.stdout.splitlines():
            parts = entry.split(":", 1)
            if len(parts) != 2:
                continue
            _, rel_path = parts
            if not rel_path.lower().endswith(".md"):
                continue
            sp = subprocess.run(
                ["git", "show", f"{ref}:{rel_path}"],
                capture_output=True,
                text=True,
                errors="replace",
                check=False,
            )
            if sp.returncode == 0:
                remaining -= blob_declared_trace_ids(sp.stdout, rel_path, remaining)
                if not remaining:
                    break
    return [tid for tid in dict.fromkeys(target_ids) if tid in remaining]

clean_body = COMMENT_BLOCK_RE.sub("", pr_body or "")
failed = False
advisory_count = 0
valid_trace_ids = []
if clean_body.strip():
    for m_tr in CANDIDATE_TRACE_RE.finditer(clean_body):
        tok = m_tr.group(0)
        next_ch = clean_body[m_tr.end():m_tr.end() + 1]
        prev_ch = clean_body[m_tr.start() - 1:m_tr.start()] if m_tr.start() > 0 else ""
        if not VALID_TRACE_RE.fullmatch(tok) and tok != EXAMPLE_TRACE_ID:
            if next_ch == "<" or (next_ch == "*" and prev_ch != "*"):
                continue
        if tok == EXAMPLE_TRACE_ID:
            print(f"[FAIL][TRACE-REFS] PR body uses reserved specification example Trace ID \x27{tok}\x27.", file=sys.stderr)
            failed = True
        elif not VALID_TRACE_RE.fullmatch(tok):
            print(f"[FAIL][TRACE-REFS] Malformed Trace ID \x27{tok}\x27 in PR body (expected lowercase UUID v4 \x27O7-REQ-<uuid>\x27).", file=sys.stderr)
            failed = True
        else:
            valid_trace_ids.append(tok)

    undeclared_ids = find_undeclared_trace_ids([head_ref, base_ref], valid_trace_ids)
    for undecl_id in undeclared_ids:
        print(
            f"[FAIL][TRACE-REFS] Undeclared Trace ID \x27{undecl_id}\x27 in PR body "
            f"(no formal \x27Trace ID: {undecl_id}\x27 declaration found under doc/**/*.md in HEAD or base; "
            "declare it in the owning .prd.md/.design.md first).",
            file=sys.stderr,
        )
        failed = True

    undeclared_set = set(undeclared_ids)
    declared_trace_ids = [tid for tid in valid_trace_ids if tid not in undeclared_set]
    if trace_mode != "off" and slice_type in ("Dark", "Adapter", "Cutover"):
        if not declared_trace_ids and not failed:
            trace_fields = extract_md_fields(clean_body, ("trace refs", "trace-refs", "requirement trace"))
            used_na = bool(TRACE_NA_INLINE_RE.search(clean_body)) or any(
                re.match(r"^(?:N/A|none)\b", v, re.IGNORECASE) for v in trace_fields
            )
            if used_na:
                msg = (
                    f"Business slice \x27{slice_type}\x27 does not allow \x27Trace-Refs: N/A\x27 or \x27none\x27; "
                    "cite at least one declared product or professional \x27O7-REQ-<uuid>\x27 from doc/**/*.md "
                    "(pure mechanical maintenance without requirement contracts must use \x27[Slice: Chore]\x27)."
                )
            else:
                msg = (
                    f"Business slice \x27{slice_type}\x27 PR body must cite at least one declared \x27O7-REQ-<uuid>\x27 "
                    "from doc/**/*.md in \x27Trace-Refs:\x27."
                )
            if trace_mode == "blocking":
                print(f"[FAIL][TRACE-REFS] {msg}", file=sys.stderr)
                failed = True
            else:
                advisory_count += 1
                print(f"[ADVISORY][TRACE-REFS] {msg}")

print(f"__TRACE_ADVISORY_COUNT__={advisory_count}")
sys.exit(1 if failed else 0)
' "$SLICE_TYPE" "$TRACE_REFS_MODE" "$PR_BODY" "$HEAD_REF" "$BASE_REF")"
  trace_rc=$?
  set -e
  local trace_line
  while IFS= read -r trace_line; do
    [[ -z "$trace_line" ]] && continue
    if [[ "$trace_line" == __TRACE_ADVISORY_COUNT__=* ]]; then
      TRACE_REFS_ADVISORY_COUNT="${trace_line#__TRACE_ADVISORY_COUNT__=}"
    else
      printf '%s
' "$trace_line"
    fi
  done <<< "$trace_out"
  return "$trace_rc"
}

# Zero-Diff Contract Draft PR Short-Circuit (Empty Commit Scope-Lock Mode)
if (( CHANGED_FILES_COUNT == 0 )); then
  validate_pr_body_trace_refs || exit 1
  echo "[PASS] Zero-diff Contract Draft PR verified (Slice: ${SLICE_TYPE}, Allowed-Crates: ${ALLOWED_CRATES_RAW:-unspecified})."
  echo "       Scope is locked; skipping line-churn and staleness checks until code is pushed."
  exit 0
fi

if [[ -n "${GITHUB_ACTIONS:-}" && "$SLICE_TYPE" =~ ^(Dark|Adapter|Cutover|Bugfix)$ ]]; then
  IMPACT_VAL="$(extract_body_field "Active-Path-Impact" | tr -d '[:space:]')"
  if [[ -z "$IMPACT_VAL" ]]; then
    echo "[FAIL] Missing 'Active-Path-Impact:' declaration in PR body." >&2
    exit 1
  fi
fi

if [[ -n "${GITHUB_ACTIONS:-}" && "$SLICE_TYPE" == "Chore" && ${#TOUCHED_CRATES[@]} -gt 0 && -z "$ALLOWED_CRATES_RAW" ]]; then
  echo "[FAIL] [Slice: Chore] touches workspace crates (${TOUCHED_CRATES[*]}) without an explicit 'Allowed-Crates:' contract." >&2
  exit 1
fi

# 4. Branch drift advisory (commit count alone is not a merge blocker)
BEHIND_COUNT="$(git rev-list --count "${HEAD_REF}..${BASE_REF}")"
if (( BEHIND_COUNT > STRONG_WARN_BEHIND_COMMITS )); then
  echo "[WARN] High branch drift: ${BEHIND_COUNT} commits behind ${BASE_REF} (> ${STRONG_WARN_BEHIND_COMMITS}). Check affected inputs and integration risks; verify the actual merge combination when needed."
elif (( BEHIND_COUNT > WARN_BEHIND_COMMITS )); then
  echo "[WARN] Branch is ${BEHIND_COUNT} commits behind ${BASE_REF}. Check relevant integration changes; count alone does not require rebase."
fi

# 5. Calculate Effective LOC Churn (NUL-delimited -M -z guards cross-exclusion-boundary renames)
TOTAL_ADDED=0
TOTAL_DELETED=0
while IFS= read -r -d '' record; do
  [[ -z "$record" ]] && continue
  IFS=$'\t' read -r added deleted path <<< "$record"
  if [[ -z "$path" ]]; then
    IFS= read -r -d '' old_path || break
    IFS= read -r -d '' new_path || break
    old_excl=0
    new_excl=0
    is_excluded_churn_path "$old_path" && old_excl=1
    is_excluded_churn_path "$new_path" && new_excl=1
    if (( old_excl == 1 && new_excl == 1 )); then
      continue
    elif (( old_excl == 1 && new_excl == 0 )); then
      # File moved from excluded directory (e.g. fixtures/*) into active tree: count full target lines
      if git cat-file -e "${HEAD_REF}:${new_path}" 2>/dev/null; then
        entered_lines="$(git cat-file -p "${HEAD_REF}:${new_path}" | awk 'END { print NR + 0 }')"
        TOTAL_ADDED=$((TOTAL_ADDED + entered_lines))
      fi
      continue
    elif (( old_excl == 0 && new_excl == 1 )); then
      # File moved from active tree into excluded path (e.g. *.snap / fixtures/*): count full removed lines
      if git cat-file -e "${MERGE_BASE}:${old_path}" 2>/dev/null; then
        removed_lines="$(git cat-file -p "${MERGE_BASE}:${old_path}" | awk 'END { print NR + 0 }')"
        TOTAL_DELETED=$((TOTAL_DELETED + removed_lines))
      fi
      continue
    fi
    [[ "$added" == "-" || "$deleted" == "-" ]] && continue
    TOTAL_ADDED=$((TOTAL_ADDED + added))
    TOTAL_DELETED=$((TOTAL_DELETED + deleted))
  else
    [[ "$added" == "-" || "$deleted" == "-" ]] && continue
    if is_excluded_churn_path "$path"; then
      continue
    fi
    TOTAL_ADDED=$((TOTAL_ADDED + added))
    TOTAL_DELETED=$((TOTAL_DELETED + deleted))
  fi
done < <(git -c core.quotePath=false diff --numstat -M -z "${MERGE_BASE}...${HEAD_REF}")

TOTAL_CHURN=$((TOTAL_ADDED + TOTAL_DELETED))

# 6. Map Touched Crates to Architecture Rings & Enforce Allowed-Crates Whitelist
CRATE_COUNT=0
MIN_RING=99
MAX_RING=-1
RING_SUMMARY=""
FAILED=0

for crate in ${TOUCHED_CRATES[@]+"${TOUCHED_CRATES[@]}"}; do
  CRATE_COUNT=$((CRATE_COUNT + 1))
  ring="$(crate_to_ring "$crate")"
  if (( ring >= 0 )); then
    (( ring < MIN_RING )) && MIN_RING=$ring
    (( ring > MAX_RING )) && MAX_RING=$ring
    RING_SUMMARY="${RING_SUMMARY} ${crate}(L${ring})"
  else
    RING_SUMMARY="${RING_SUMMARY} ${crate}(L?)"
    echo "[WARN] Crate '$crate' is not mapped in scripts/check-pr-boundaries.sh; please assign it to L0..L3."
  fi

  if [[ -n "$ALLOWED_NORM" && "$ALLOWED_NORM" != *",${crate},"* ]]; then
    echo "[FAIL] Scope Drift Detected! Touched crate '$crate' is outside locked Allowed-Crates ($ALLOWED_CRATES_RAW)." >&2
    echo "       Implementation deviated from Draft PR design contract. Revert out-of-scope changes or re-plan." >&2
    FAILED=1
  fi
done

# 6.5 Deterministic Cross-Layer Trace Refs & Dark-Marker Lifecycle Checks (zero network)
if ! validate_pr_body_trace_refs; then
  FAILED=1
fi
if command -v python3 >/dev/null 2>&1; then
  TOUCHED_CSV=""
  for tc in ${TOUCHED_CRATES[@]+"${TOUCHED_CRATES[@]}"}; do
    TOUCHED_CSV="${TOUCHED_CSV:+${TOUCHED_CSV},}${tc}"
  done
  set +e
  GATE_EXTRA_OUT="$(python3 -I -c '
import re
import subprocess
import sys

slice_type, merge_base, head_ref, touched_csv, pr_body = sys.argv[1:6]
touched_crates = [c for c in touched_csv.split(",") if c]

COMMENT_BLOCK_RE = re.compile(r"<!--.*?-->", re.DOTALL)
ISSUE_NUM_RE = re.compile(r"(?<![A-Za-z0-9_])#(\d+)\b")
DARK_MARKER_RE = re.compile(r"^//(?![/!])\s*dark\s*:", re.IGNORECASE)
PLANNED_RATIO_RE = re.compile(r"(?:PR\s*)?(\d+)\s*/\s*(\d+)", re.IGNORECASE)
CHAR_LIT_RE = re.compile(r"^[\x27](?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|.)|[^\x27\\\n])[\x27]")

def extract_md_fields(body_text: str, names: tuple[str, ...]) -> list[str]:
    targets = {n.lower() for n in names}
    out: list[str] = []
    for raw_line in body_text.splitlines():
        s = re.sub(r"^\s*(?:(?:[-*+>]|\d+\.|#+)\s+)*", "", raw_line)
        colon_idx = s.find(":")
        if colon_idx < 0:
            continue
        key_clean = re.sub(r"[*_`]+", "", s[:colon_idx]).strip().lower()
        if key_clean in targets:
            val_clean = re.sub(r"^[\s*_`]+|[\s*_`]+$", "", s[colon_idx + 1:])
            if val_clean:
                out.append(val_clean)
    return out

clean_body = COMMENT_BLOCK_RE.sub("", pr_body or "")
failed = False

# 1) Full-file Rust lexical dark-marker scanner & test-source parity with check-rust-hygiene.py
def is_test_rs(rel: str) -> bool:
    parts = rel.split("/")
    if "tests" in parts or "benches" in parts or "examples" in parts:
        return True
    base = parts[-1]
    if base in ("tests.rs", "test.rs", "test_support.rs"):
        return True
    return base.startswith("tests_") or base.endswith(
        ("_test.rs", "_tests.rs", "_test_support.rs", "_test_stub.rs")
    )

def scan_rust_dark_comments(src: str) -> list[tuple[int, str]]:
    out: list[tuple[int, str]] = []
    i = 0
    n = len(src)
    line_no = 1
    while i < n:
        ch = src[i]
        if ch == "\n":
            line_no += 1
            i += 1
            continue
        if ch == "/" and i + 1 < n and src[i + 1] == "/":
            eol = src.find("\n", i)
            end = n if eol == -1 else eol
            comment = src[i:end]
            if DARK_MARKER_RE.search(comment):
                out.append((line_no, comment))
            i = end
            continue
        if ch == "/" and i + 1 < n and src[i + 1] == "*":
            depth = 1
            i += 2
            while i < n and depth > 0:
                if src[i] == "\n":
                    line_no += 1
                    i += 1
                elif src[i] == "/" and i + 1 < n and src[i + 1] == "*":
                    depth += 1
                    i += 2
                elif src[i] == "*" and i + 1 < n and src[i + 1] == "/":
                    depth -= 1
                    i += 2
                else:
                    i += 1
            continue
        prev_is_ident = i > 0 and (src[i - 1].isalnum() or src[i - 1] == "_")
        if not prev_is_ident:
            r_idx = -1
            if ch == "r":
                r_idx = i
            elif ch in ("b", "c") and i + 1 < n and src[i + 1] == "r":
                r_idx = i + 1
            if r_idx >= 0:
                j = r_idx + 1
                hashes = 0
                while j < n and src[j] == "#":
                    hashes += 1
                    j += 1
                if j < n and src[j] == "\x22":
                    i = j + 1
                    closing = "\x22" + ("#" * hashes)
                    clen = len(closing)
                    while i < n:
                        if src.startswith(closing, i):
                            i += clen
                            break
                        if src[i] == "\n":
                            line_no += 1
                        i += 1
                    continue
        q_idx = -1
        if ch == "\x22":
            q_idx = i
        elif not prev_is_ident and ch in ("b", "c") and i + 1 < n and src[i + 1] == "\x22":
            q_idx = i + 1
        if q_idx >= 0:
            i = q_idx + 1
            esc = False
            while i < n:
                c2 = src[i]
                if c2 == "\n":
                    line_no += 1
                if esc:
                    esc = False
                elif c2 == "\\":
                    esc = True
                elif c2 == "\x22":
                    i += 1
                    break
                i += 1
            continue
        c_idx = -1
        if ch == "\x27":
            c_idx = i
        elif not prev_is_ident and ch == "b" and i + 1 < n and src[i + 1] == "\x27":
            c_idx = i + 1
        if c_idx >= 0:
            m_ch = CHAR_LIT_RE.match(src[c_idx:c_idx + 16])
            if m_ch:
                i = c_idx + m_ch.end()
                continue
        i += 1
    return out

blob_cache: dict[tuple[str, str], list[tuple[int, str]]] = {}
def file_dark_comments(git_ref: str, rel_path: str) -> list[tuple[int, str]]:
    k = (git_ref, rel_path)
    if k in blob_cache:
        return blob_cache[k]
    proc = subprocess.run(
        ["git", "show", f"{git_ref}:{rel_path}"],
        capture_output=True,
        text=True,
        errors="replace",
        check=False,
    )
    res = scan_rust_dark_comments(proc.stdout) if proc.returncode == 0 else []
    blob_cache[k] = res
    return res

def dark_marker_key(comment: str) -> tuple:
    issues = tuple(sorted(set(ISSUE_NUM_RE.findall(comment))))
    if issues:
        return ("issues", issues)
    return ("raw", " ".join(comment.split()).lower())

ns_proc = subprocess.run(
    [
        "git",
        "-c",
        "core.quotePath=false",
        "diff",
        "--name-status",
        "-M",
        "--diff-filter=ACMR",
        f"{merge_base}...{head_ref}",
        "--",
        ":(glob)crates/*/src/**/*.rs",
        ":(glob)tools/*/src/**/*.rs",
    ],
    capture_output=True,
    text=True,
    check=False,
)
for ns_line in ns_proc.stdout.splitlines():
    cols = ns_line.split("\t")
    if len(cols) < 2:
        continue
    st = cols[0]
    if (st.startswith("R") or st.startswith("C")) and len(cols) >= 3:
        base_rel, head_rel = cols[1], cols[2]
    else:
        base_rel = head_rel = cols[1]
    if is_test_rs(head_rel):
        continue
    base_counts: dict[tuple, int] = {}
    if not st.startswith("A") and not is_test_rs(base_rel):
        for _, b_comment in file_dark_comments(merge_base, base_rel):
            bk = dark_marker_key(b_comment)
            base_counts[bk] = base_counts.get(bk, 0) + 1
    for h_line, h_comment in file_dark_comments(head_ref, head_rel):
        hk = dark_marker_key(h_comment)
        if base_counts.get(hk, 0) > 0:
            base_counts[hk] -= 1
            continue
        if slice_type in ("Cutover", "Bugfix"):
            print(
                f"[FAIL][DARK-MARKER] [Slice: {slice_type}] cannot introduce new `// dark:` transitional markers "
                f"({head_rel}:{h_line}); wire active code cleanly or use [Slice: Dark]/[Slice: Adapter].",
                file=sys.stderr,
            )
            failed = True
        elif not ISSUE_NUM_RE.search(h_comment):
            print(
                f"[FAIL][DARK-MARKER] Added `// dark:` marker at {head_rel}:{h_line} must reference `#<issue>`.",
                file=sys.stderr,
            )
            failed = True

# 3) Final [Slice: Cutover] retirement check for Related-Issue `#<N>` inside touched crates
if slice_type == "Cutover" and clean_body.strip():
    is_intermediate = False
    for ps_val in extract_md_fields(clean_body, ("planned-slice", "planned slice")):
        m_ps = PLANNED_RATIO_RE.search(ps_val)
        if m_ps and int(m_ps.group(1)) < int(m_ps.group(2)):
            is_intermediate = True
            break
    rel_nums = []
    for ri_val in extract_md_fields(clean_body, ("related-issue", "related issue")):
        for n in ISSUE_NUM_RE.findall(ri_val):
            if n not in rel_nums:
                rel_nums.append(n)
    if rel_nums and not is_intermediate:
        rel_set = set(rel_nums)
        grep_proc = subprocess.run(
            ["git", "-c", "core.quotePath=false", "grep", "-l", "-i", "-E", "//[[:space:]]*dark[[:space:]]*:", head_ref, "--", "crates", "tools"],
            capture_output=True,
            text=True,
            check=False,
        )
        for gentry in grep_proc.stdout.splitlines():
            parts = gentry.split(":", 1)
            if len(parts) < 2:
                continue
            _, gpath = parts
            if not gpath.endswith(".rs") or "/src/" not in gpath or is_test_rs(gpath):
                continue
            seg = gpath.split("/")
            owner_crate = seg[1] if len(seg) > 2 else ""
            for glno, gcomment in file_dark_comments(head_ref, gpath):
                if not rel_set.intersection(ISSUE_NUM_RE.findall(gcomment)):
                    continue
                if owner_crate in touched_crates:
                    print(
                        f"[FAIL][DARK-MARKER] Final [Slice: Cutover] for Related-Issue retains `{gcomment.strip()}` "
                        f"inside touched crate \x27{owner_crate}\x27 ({gpath}:{glno}); retire transitional marker in Cutover.",
                        file=sys.stderr,
                    )
                    failed = True
                else:
                    print(
                        f"[WARN][DARK-MARKER] Untouched crate \x27{owner_crate}\x27 still retains `{gcomment.strip()}` "
                        f"({gpath}:{glno}); schedule a follow-up Chore cleanup before closing the issue."
                    )

# 4) Final business slice (Dark/Adapter/Cutover) issue-closing upper-layer backfill check
trace_mode = sys.argv[6] if len(sys.argv) > 6 else "blocking"
CLOSING_ISSUE_RE = re.compile(
    r"\b(?:close[sd]?|fix(?:e[sd])?|resolve[sd]?)(?:\s*:\s*|\s+)"
    r"(?:https?://github\.com/nil-studio/oasis7/issues/(\d+)|(?<![A-Za-z0-9_./-])(?:nil-studio/oasis7)?#(\d+))\b",
    re.IGNORECASE,
)
FOLLOWUP_ISSUE_REF_RE = re.compile(
    r"(?:https?://github\.com/nil-studio/oasis7/issues/(\d+)|(?<![A-Za-z0-9_./-])(?:nil-studio/oasis7)?#(\d+))\b",
    re.IGNORECASE,
)
ID_BODY_BF = r"O7-REQ-[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}"
VALID_TRACE_BF_RE = re.compile(r"^" + ID_BODY_BF + r"$")
CANDIDATE_TRACE_BF_RE = re.compile(r"(?<![A-Za-z0-9-])O7-REQ-[A-Za-z0-9][A-Za-z0-9-]*")
EXAMPLE_TRACE_BF_ID = "O7-REQ-7b97fe34-2be1-4b6c-9e8a-54fb03b52c16"
EXAMPLE_HEADING_BF_RE = re.compile(r"示例|模板|样例|代码样本|\b(?:examples?|templates?|samples?)\b", re.I)
TRACE_ID_FIELD_BF_RE = re.compile(r"Trace ID\s*[:：]\s*")
EXCLUDED_DOC_BF_DIRS = {
    ".git", "node_modules", "target", ".venv", "venv", "third_party",
    "__pycache__", "vendor", "archive", "evidence", "templates", "examples", "fixtures",
}

def strip_fenced_blocks(md_text: str) -> str:
    out_lines: list[str] = []
    fence: str | None = None
    for raw in md_text.splitlines():
        m_f = re.match(r"^ {0,3}(`{3,}|~{3,})", raw)
        if fence is not None:
            if m_f and m_f.group(1)[0] == fence[0] and len(m_f.group(1)) >= len(fence) and not raw[m_f.end():].strip():
                fence = None
            continue
        if m_f:
            fence = m_f.group(1)
            continue
        out_lines.append(raw)
    return "\n".join(out_lines)

def strip_inline_code_spans(md_text: str) -> str:
    return re.sub(r"(`+)[^`\n]*?\1", " ", md_text)

def doc_declared_ids_for_backfill(text: str, rel_path: str, targets: set[str]) -> set[str]:
    found: set[str] = set()
    parts = rel_path.split("/")
    if not parts or parts[0] != "doc" or not parts[-1].lower().endswith(".md"):
        return found
    if any(part.lower() in EXCLUDED_DOC_BF_DIRS for part in parts[:-1]):
        return found
    if parts[-1].lower() in ("pull_request_template.md", "issue_template.md"):
        return found
    text = re.sub(r"<!--.*?(?:-->|\Z)", lambda m: "\n" * m.group().count("\n"), text, flags=re.S)
    lines, fence = [], None
    for raw in text.splitlines():
        m_f = re.match(r"^ {0,3}(`{3,}|~{3,})", raw)
        if fence:
            if m_f and m_f[1][0] == fence[0] and len(m_f[1]) >= len(fence) and not raw[m_f.end():].strip():
                fence = None
            lines.append("")
        elif m_f:
            fence = m_f[1]
            lines.append("")
        elif raw.startswith(("    ", "\t")):
            lines.append("")
        else:
            lines.append(raw)
    headings = []
    table_id_cols = None
    for idx_line, line in enumerate(lines):
        h = re.match(r"^ {0,3}(#{1,6})\s+(.+?)\s*#*$", line)
        if h:
            lvl, title = len(h[1]), h[2]
            while headings and headings[-1][0] >= lvl:
                headings.pop()
            headings.append((lvl, title))
            table_id_cols = None
        excluded = any(
            EXAMPLE_HEADING_BF_RE.search(title)
            and (lvl > 1 or re.fullmatch(r"(?:examples?|templates?|samples?|示例|模板|样例)(?:\s*[:：].*)?", title, re.I))
            for lvl, title in headings
        )
        if excluded or not line.strip() or line.lstrip().startswith(">"):
            if not line.strip():
                table_id_cols = None
            continue
        cells = [c.strip() for c in line.strip().strip("|").split("|")] if "|" in line else None
        payloads = []
        if cells and idx_line + 1 < len(lines) and re.match(r"^\s*\|?\s*:?-{3,}", lines[idx_line + 1]):
            table_id_cols = [
                j for j, c in enumerate(cells)
                if re.fullmatch(r"Trace ID\s*[:：]?", c.strip("`* "))
            ]
            continue
        if cells and all(re.fullmatch(r":?-+:?", c) for c in cells):
            continue
        if table_id_cols and cells:
            for j in table_id_cols:
                if j < len(cells):
                    payloads.append(cells[j])
        candidates = cells if cells else [re.sub(r"^\s*(?:[-*+]\s+|\d+[.)]\s+)?", "", line)]
        for cand in candidates:
            cand = re.sub(r"^`(Trace (?:ID|refs)\s*[:：])`\s*", r"\1 ", cand)
            m_field = TRACE_ID_FIELD_BF_RE.match(cand)
            if m_field:
                payloads.append(cand[m_field.end():])
        for payload in payloads:
            payload = re.sub(r"\[(" + ID_BODY_BF + r")\]\([^)]*\)", r"\1", payload).strip()
            ids = []
            rem = payload
            while rem:
                m_id = re.match(r"`?(" + ID_BODY_BF + r")`?(?![\w-])", rem)
                if not m_id:
                    break
                ids.append(m_id[1])
                rem = rem[m_id.end():]
                sep = re.match(r"\s*[,;，；、]\s*|\s+(?=`?O7-REQ-)", rem)
                if not sep:
                    break
                rem = rem[sep.end():]
            if len(ids) == 1 and ids[0] in targets:
                found.add(ids[0])
    return found

if slice_type in ("Dark", "Adapter", "Cutover") and trace_mode != "off" and clean_body.strip():
    unfeathered_body = strip_fenced_blocks(clean_body)
    is_interm_slice = False
    for ps_val in extract_md_fields(unfeathered_body, ("planned-slice", "planned slice")):
        m_ps = PLANNED_RATIO_RE.search(ps_val)
        if m_ps and int(m_ps.group(1)) < int(m_ps.group(2)):
            is_interm_slice = True
            break
    prose_without_code = strip_inline_code_spans(unfeathered_body)
    closing_nums = sorted({
        (m.group(1) or m.group(2))
        for m in CLOSING_ISSUE_RE.finditer(prose_without_code)
        if (m.group(1) or m.group(2))
    })
    if closing_nums and not is_interm_slice:
        closing_set = set(closing_nums)
        followup_raw = extract_md_fields(unfeathered_body, ("docs-followup-issue", "docs followup issue"))
        followup_nums: list[str] = []
        for fv in followup_raw:
            for mf in FOLLOWUP_ISSUE_REF_RE.finditer(fv):
                fn = mf.group(1) or mf.group(2)
                if fn and fn not in followup_nums:
                    followup_nums.append(fn)
        self_ref_nums = [fn for fn in followup_nums if fn in closing_set]
        valid_followup_nums = [fn for fn in followup_nums if fn not in closing_set]
        if followup_raw and not followup_nums:
            msg_bf = (
                "Docs-Followup-Issue is declared without a valid `#<issue>` reference; "
                "cite an open `type:document` tracking issue (e.g. `- Docs-Followup-Issue: #12345`)."
            )
            if trace_mode == "blocking":
                print(f"[FAIL][CLOSEOUT-BACKFILL] {msg_bf}", file=sys.stderr)
                failed = True
            else:
                print(f"[ADVISORY][CLOSEOUT-BACKFILL] {msg_bf}")
        elif self_ref_nums:
            closed_list = ", ".join(f"#{n}" for n in self_ref_nums)
            msg_bf = (
                f"Docs-Followup-Issue ({closed_list}) cannot reference the same issue being closed by this [Slice: {slice_type}] PR; "
                "either update the owning requirement status card in this PR or cite a separate `type:document` follow-up issue."
            )
            if trace_mode == "blocking":
                print(f"[FAIL][CLOSEOUT-BACKFILL] {msg_bf}", file=sys.stderr)
                failed = True
            else:
                print(f"[ADVISORY][CLOSEOUT-BACKFILL] {msg_bf}")
        elif not valid_followup_nums:
            pr_trace_ids: list[str] = []
            trace_field_vals = extract_md_fields(unfeathered_body, ("trace refs", "trace-refs", "requirement trace"))
            trace_scan_sources = trace_field_vals if trace_field_vals else [unfeathered_body]
            for src_chunk in trace_scan_sources:
                for m_tr in CANDIDATE_TRACE_BF_RE.finditer(src_chunk):
                    tok = m_tr.group(0)
                    if VALID_TRACE_BF_RE.fullmatch(tok) and tok != EXAMPLE_TRACE_BF_ID and tok not in pr_trace_ids:
                        pr_trace_ids.append(tok)
            if not pr_trace_ids and trace_field_vals:
                for m_tr in CANDIDATE_TRACE_BF_RE.finditer(unfeathered_body):
                    tok = m_tr.group(0)
                    if VALID_TRACE_BF_RE.fullmatch(tok) and tok != EXAMPLE_TRACE_BF_ID and tok not in pr_trace_ids:
                        pr_trace_ids.append(tok)
            if pr_trace_ids:
                target_set = set(pr_trace_ids)
                owning_docs: dict[str, set[str]] = {tid: set() for tid in pr_trace_ids}
                cmd_gp = ["git", "-c", "core.quotePath=false", "grep", "-l", "-F"]
                for tid in pr_trace_ids:
                    cmd_gp.extend(["-e", tid])
                cmd_gp.extend([head_ref, "--", "doc"])
                gp_bf = subprocess.run(cmd_gp, capture_output=True, text=True, check=False)
                if gp_bf.returncode == 0:
                    for entry in gp_bf.stdout.splitlines():
                        parts = entry.split(":", 1)
                        if len(parts) != 2 or not parts[1].lower().endswith(".md"):
                            continue
                        rel_doc = parts[1]
                        sp_bf = subprocess.run(
                            ["git", "show", f"{head_ref}:{rel_doc}"],
                            capture_output=True,
                            text=True,
                            errors="replace",
                            check=False,
                        )
                        if sp_bf.returncode == 0:
                            for hit_id in doc_declared_ids_for_backfill(sp_bf.stdout, rel_doc, target_set):
                                owning_docs[hit_id].add(rel_doc)
                diff_docs_proc = subprocess.run(
                    [
                        "git",
                        "-c",
                        "core.quotePath=false",
                        "diff",
                        "--name-only",
                        "--diff-filter=ACMR",
                        f"{merge_base}...{head_ref}",
                        "--",
                        "doc",
                    ],
                    capture_output=True,
                    text=True,
                    check=False,
                )
                changed_docs = {
                    ln.strip()
                    for ln in diff_docs_proc.stdout.splitlines()
                    if ln.strip().lower().endswith(".md")
                }
                unupdated: list[tuple[str, list[str]]] = []
                for tid in pr_trace_ids:
                    owners = sorted(owning_docs.get(tid, set()))
                    if owners and not (set(owners) & changed_docs):
                        unupdated.append((tid, owners))
                if unupdated:
                    closing_str = ", ".join(f"#{n}" for n in closing_nums)
                    details = "; ".join(tid + " (" + ", ".join(paths) + ")" for tid, paths in unupdated)
                    msg_bf = (
                        f"Final [Slice: {slice_type}] closing {closing_str} did not update owning requirement status/contract doc(s) "
                        f"for Trace-Refs [{details}]. Update the owning status card in this PR or declare "
                        "`- Docs-Followup-Issue: #<open-doc-issue>` in PR body."
                    )
                    if trace_mode == "blocking":
                        print(f"[FAIL][CLOSEOUT-BACKFILL] {msg_bf}", file=sys.stderr)
                        failed = True
                    else:
                        print(f"[ADVISORY][CLOSEOUT-BACKFILL] {msg_bf}")

sys.exit(1 if failed else 0)
' "$SLICE_TYPE" "$MERGE_BASE" "$HEAD_REF" "$TOUCHED_CSV" "$PR_BODY" "$TRACE_REFS_MODE")"
  GATE_EXTRA_RC=$?
  set -e
  if [[ -n "$GATE_EXTRA_OUT" ]]; then
    printf '%s
' "$GATE_EXTRA_OUT"
  fi
  if (( GATE_EXTRA_RC != 0 )); then
    FAILED=1
  fi
fi

echo "=== PR Boundary Gate Summary ==="
echo "  Slice Type      : ${SLICE_TYPE}"
echo "  Allowed Crates  : ${ALLOWED_CRATES_RAW:-<unconstrained-local>}"
echo "  Commits Behind  : ${BEHIND_COUNT} (warn > ${WARN_BEHIND_COMMITS}, strong warn > ${STRONG_WARN_BEHIND_COMMITS}; advisory only)"
echo "  Effective Churn : ${TOTAL_CHURN} lines (+${TOTAL_ADDED} / -${TOTAL_DELETED}, limit <= ${MAX_LOC})"
echo "  Touched Crates  : ${CRATE_COUNT} (limit <= ${MAX_CRATES}) ->${RING_SUMMARY:- none}"
echo "  CI Lock Mode    : ${CONTROL_PLANE_LOCK_MODE} (advisories: ${CI_CONTROL_PLANE_ADVISORY_COUNT})"
echo "  Trace Gate Mode : ${TRACE_REFS_MODE} (advisories: ${TRACE_REFS_ADVISORY_COUNT})"

if (( TOTAL_CHURN > MAX_LOC )); then
  echo "[FAIL] Effective line churn (${TOTAL_CHURN}) exceeds '${SLICE_TYPE}' cap (${MAX_LOC})." >&2
  FAILED=1
fi

if (( CRATE_COUNT > MAX_CRATES )); then
  echo "[FAIL] Touched ${CRATE_COUNT} workspace crates (limit: ${MAX_CRATES}). Split across Dark/Adapter/Cutover PRs." >&2
  FAILED=1
fi

if (( MAX_RING >= 0 && MIN_RING <= 3 )); then
  RING_SPAN=$((MAX_RING - MIN_RING))
  if (( RING_SPAN > MAX_RING_SPAN )); then
    echo "[FAIL] Architecture ring jump too wide: L${MIN_RING} -> L${MAX_RING} (span ${RING_SPAN} > ${MAX_RING_SPAN})." >&2
    echo "       Single PR may only touch at most 2 adjacent rings (e.g., L1+L2 or L2+L3)." >&2
    FAILED=1
  fi
fi

if (( FAILED != 0 )); then
  echo "================================"
  echo "[CIRCUIT BREAKER TRIGGERED] Do NOT pile more commits onto this branch." >&2
  echo "See doc/engineering/workflow/pr-slicing-and-circuit-breaker.md for slicing & salvage steps." >&2
  exit 1
fi

echo "[PASS] PR boundaries and scope-lock contract within safe limits."
