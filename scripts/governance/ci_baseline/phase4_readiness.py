#!/usr/bin/env python3
"""5-surface CI control-plane classification and surface-4 dual-write sync guard.

Strictly uses Python 3.11+ stdlib only and contains zero hardcoded workspace business crate literals.
"""

from __future__ import annotations

from collections.abc import Mapping
import copy
import hashlib
import json
from pathlib import Path
import re
import subprocess
import tomllib
from typing import Any

ORDINARY_BUSINESS_SLICES = frozenset({"Dark", "Adapter", "Cutover", "Bugfix", "Docs", "Unlabeled"})
CONTROLLED_GOVERNANCE_SLICES = frozenset({"Chore", "CI-Release"})

_SLICE_SUBJECT_RE = re.compile(
    r"\[Slice:\s*(Dark|Adapter|Cutover|Bugfix|Docs|Chore|CI-Release)\]",
    re.IGNORECASE,
)
_CANONICAL_SLICE_NAMES = {
    "dark": "Dark",
    "adapter": "Adapter",
    "cutover": "Cutover",
    "bugfix": "Bugfix",
    "docs": "Docs",
    "chore": "Chore",
    "ci-release": "CI-Release",
}

_SURFACE_4_FROZEN_ENTRYPOINTS = frozenset(
    {
        "scripts/ci-required-scope.json",
        "scripts/cargo-dev-architecture.json",
        "scripts/ci-workspace-cache.py",
        "scripts/ci-test-artifacts.py",
        "scripts/ci-full-result.py",
        "scripts/ci-tests.sh",
        "scripts/check-ci-scope-paths.py",
        "scripts/check-local.py",
        "scripts/governance/ci_baseline/v0_manifest.py",
    }
)
_SURFACE_4_FROZEN_PREFIXES = (
    "scripts/ci_engine/",
    "scripts/governance/ci_admission/",
    "scripts/governance/ci_launcher/",
)
_SURFACE_5_BOUNDARY_SELF = frozenset(
    {
        "scripts/check-pr-boundaries.sh",
        "scripts/governance/pr-boundary-limits.sh",
        ".github/workflows/pr-boundary-gate.yml",
    }
)
_DYNAMIC_POLICY_KEYS = frozenset({"routing", "package_overrides"})
_MAX_POLICY_BYTES = 1_048_576
_I64_MIN = -(1 << 63)
_I64_MAX = (1 << 63) - 1


def parse_slice_from_subject(subject: str) -> str:
    """Extract canonical Slice-Type from a commit subject, or 'Unlabeled' when absent."""
    match = _SLICE_SUBJECT_RE.search(subject or "")
    if not match:
        return "Unlabeled"
    return _CANONICAL_SLICE_NAMES[match.group(1).lower()]


def _is_valid_toml_lite_value(val: Any) -> bool:
    t = type(val)
    if t is str or t is bool:
        return True
    if t is int:
        return _I64_MIN <= val <= _I64_MAX
    if t is list:
        return all(_is_valid_toml_lite_value(item) for item in val)
    if t is dict:
        return all(type(k) is str and _is_valid_toml_lite_value(v) for k, v in val.items())
    return False


def _toml_exact_equal(lhs: Any, rhs: Any) -> bool:
    if type(lhs) is not type(rhs):
        return False
    if isinstance(lhs, dict):
        return set(lhs.keys()) == set(rhs.keys()) and all(
            _toml_exact_equal(lhs[k], rhs[k]) for k in lhs
        )
    if isinstance(lhs, list):
        return len(lhs) == len(rhs) and all(_toml_exact_equal(a, b) for a, b in zip(lhs, rhs))
    return lhs == rhs


def is_dynamic_only_policy_toml_change(base_toml_text: str | None, head_toml_text: str | None) -> bool:
    """Return True iff ci/policy.toml exists in both revisions and only routing/package_overrides changed."""
    if not base_toml_text or not head_toml_text:
        return False
    if (
        "\x00" in base_toml_text
        or "\x00" in head_toml_text
        or len(base_toml_text.encode("utf-8")) > _MAX_POLICY_BYTES
        or len(head_toml_text.encode("utf-8")) > _MAX_POLICY_BYTES
    ):
        return False
    try:
        base_doc = tomllib.loads(base_toml_text)
        head_doc = tomllib.loads(head_toml_text)
    except Exception:
        return False
    for doc in (base_doc, head_doc):
        if type(doc) is not dict or "ci_version" not in doc or not _is_valid_toml_lite_value(doc):
            return False
    all_keys = set(base_doc.keys()) | set(head_doc.keys())
    dynamic_changed = False
    for key in all_keys:
        if key in _DYNAMIC_POLICY_KEYS:
            for doc in (base_doc, head_doc):
                if key not in doc:
                    continue
                val = doc[key]
                if type(val) is not dict:
                    return False
                if key == "package_overrides" and not all(type(v) is dict for v in val.values()):
                    return False
            if not _toml_exact_equal(base_doc.get(key), head_doc.get(key)):
                dynamic_changed = True
        else:
            if key not in base_doc or key not in head_doc:
                return False
            if not _toml_exact_equal(base_doc[key], head_doc[key]):
                return False
    return dynamic_changed


def classify_ci_control_plane_surface(
    path: str,
    slice_type: str = "",
    *,
    dynamic_only_policy_change: bool = False,
    surface4_sync_only_change: bool = False,
    surface5_ring_sync_only_change: bool = False,
) -> str:
    """Classify a repo-relative path into one of the 5 CI control-plane lock surfaces (or '' if unlocked)."""
    norm = path.strip("/")
    if not norm:
        return ""
    if slice_type == "CI-Release":
        return ""
    if norm in (".github/workflows/rust.yml", ".github/workflows/rust-full.yml"):
        return "surface-1:generated-workflows"
    if (
        norm in ("third_party/oasis7-ci", "docker/ci-base")
        or norm.startswith("third_party/oasis7-ci/")
        or norm.startswith("docker/ci-base/")
    ):
        return "surface-2:frozen-ci-bundle"
    if norm == "ci/policy.toml":
        return "" if dynamic_only_policy_change else "surface-3:policy-static-lock"
    if norm == "ci" or norm.startswith("ci/"):
        return "surface-3:policy-static-lock"
    if norm in ("scripts/ci-required-scope.json", "scripts/cargo-dev-architecture.json", "scripts/ci-tests.sh"):
        return "" if surface4_sync_only_change else "surface-4:frozen-ci-engine-entrypoints"
    if (
        norm in _SURFACE_4_FROZEN_ENTRYPOINTS
        or norm in ("scripts/ci_engine", "scripts/governance/ci_admission", "scripts/governance/ci_launcher")
        or norm.startswith(_SURFACE_4_FROZEN_PREFIXES)
    ):
        return "surface-4:frozen-ci-engine-entrypoints"
    if norm == "scripts/check-pr-boundaries.sh" and (surface4_sync_only_change or surface5_ring_sync_only_change):
        return ""
    if norm in _SURFACE_5_BOUNDARY_SELF:
        return "surface-5:boundary-gate-self"
    if (
        norm in ("tools/oasis7-ci", "scripts/ci-ordinary-harness-costs.json", ".github/workflows", ".github/actions")
        or norm.startswith(("tools/oasis7-ci/", ".github/workflows/", ".github/actions/"))
    ):
        return "" if slice_type == "Chore" else "surface-4:ci-engineering-assets"
    return ""


_MAX_SURFACE4_BLOB_BYTES = 4_194_304
_HEX64_PIN_RE = re.compile(r"^[0-9a-f]{64}$")
_CRATE_DIR_RE = re.compile(r"^crates/[a-z0-9_]+$")
_PKG_NAME_RE = re.compile(r"^[a-z0-9_]+$")
_DEP_NAME_RE = re.compile(r"^[a-z0-9][a-z0-9_-]*$")
_CI_TESTS_PKG_LINE_RE = re.compile(r"^    -p ([a-z0-9_]+) \\$")
_CRATE_RING_FN_RE = re.compile(r"^crate_to_ring_static\(\)\s*\{([\s\S]*?)^\}", re.MULTILINE)
_CRATE_RING_BODY_LINE_RE = re.compile(
    r'^(?:case\s+"\$1"\s+in|esac|;;|echo\s+(?:[0-3]|-1)'
    r'|(?:\*|[A-Za-z0-9_*.-]+(?:\s*\|\s*[A-Za-z0-9_*.-]+)*)\)(?:\s*echo\s+(?:[0-3]|-1)\s*;;)?)$'
)
_CRATE_RING_ARM_RE = re.compile(r"(?:^|;;|\bin)\s*([^()\n;]+?)\)\s*echo\s+([0-3])\s*;;", re.MULTILINE)


def _reject_nonfinite_json(_token: str) -> Any:
    raise ValueError("non-finite JSON constant forbidden")


def _json_exact_equal(lhs: Any, rhs: Any) -> bool:
    if type(lhs) is not type(rhs):
        return False
    if type(lhs) is dict:
        return lhs.keys() == rhs.keys() and all(_json_exact_equal(lhs[k], rhs[k]) for k in lhs)
    if type(lhs) is list:
        return len(lhs) == len(rhs) and all(_json_exact_equal(a, b) for a, b in zip(lhs, rhs))
    return lhs == rhs


def _run_git(repo_root: Path, *args: str) -> subprocess.CompletedProcess[bytes]:
    return subprocess.run(
        ["git", "-C", str(repo_root), *args],
        capture_output=True,
        check=False,
    )


def _git_blob_bytes(
    repo_root: Path,
    rev: str,
    path: str,
    *,
    allowed_modes: tuple[str, ...] = ("100644",),
    max_bytes: int = _MAX_POLICY_BYTES,
) -> bytes | None:
    ls_proc = _run_git(repo_root, "ls-tree", "-z", rev, "--", path)
    if ls_proc.returncode != 0:
        return None
    entries = [e for e in ls_proc.stdout.split(b"\x00") if e]
    if len(entries) != 1:
        return None
    header, sep, path_bytes = entries[0].partition(b"\t")
    if not sep or path_bytes != path.encode("utf-8"):
        return None
    parts = header.decode("ascii", errors="replace").split(" ")
    if len(parts) != 3 or parts[0] not in allowed_modes or parts[1] != "blob":
        return None
    blob_proc = _run_git(repo_root, "cat-file", "blob", parts[2])
    if blob_proc.returncode != 0 or b"\x00" in blob_proc.stdout or len(blob_proc.stdout) > max_bytes:
        return None
    return blob_proc.stdout


def _git_regular_blob_text(repo_root: Path, rev: str, path: str) -> str | None:
    raw = _git_blob_bytes(repo_root, rev, path, allowed_modes=("100644",), max_bytes=_MAX_POLICY_BYTES)
    if raw is None:
        return None
    try:
        return raw.decode("utf-8", errors="strict")
    except UnicodeDecodeError:
        return None


def _no_dup_json_pairs(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    obj: dict[str, Any] = {}
    for k, v in pairs:
        if k in obj:
            raise ValueError(f"duplicate JSON key forbidden: {k}")
        obj[k] = v
    return obj


def _newly_added_workspace_pkgs_between(repo_root: Path, base_sha: str, head_sha: str) -> set[str]:
    base_raw = _git_blob_bytes(repo_root, base_sha, "Cargo.toml", max_bytes=_MAX_SURFACE4_BLOB_BYTES)
    head_raw = _git_blob_bytes(repo_root, head_sha, "Cargo.toml", max_bytes=_MAX_SURFACE4_BLOB_BYTES)
    if base_raw is None or head_raw is None:
        return set()
    try:
        base_root = tomllib.loads(base_raw.decode("utf-8", errors="strict"))
        head_root = tomllib.loads(head_raw.decode("utf-8", errors="strict"))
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
        bm_raw = _git_blob_bytes(repo_root, base_sha, f"{bm}/Cargo.toml", max_bytes=_MAX_SURFACE4_BLOB_BYTES)
        if bm_raw is not None:
            try:
                bm_toml = tomllib.loads(bm_raw.decode("utf-8", errors="strict"))
                bm_pkg = bm_toml.get("package")
                if type(bm_pkg) is dict and type(bm_pkg.get("name")) is str:
                    base_pkg_names.add(bm_pkg["name"])
            except Exception:
                pass
    added_dirs = set(head_members) - set(base_members)
    new_pkgs: set[str] = set()
    for member_dir in added_dirs:
        if not _CRATE_DIR_RE.fullmatch(member_dir):
            continue
        expected_pkg = member_dir.removeprefix("crates/")
        if not expected_pkg.startswith("oasis7_") or expected_pkg in base_pkg_names:
            continue
        manifest_rel = f"{member_dir}/Cargo.toml"
        ls_base = _run_git(repo_root, "ls-tree", "-z", base_sha, "--", manifest_rel)
        if ls_base.returncode != 0 or any(ls_base.stdout.split(b"\x00")):
            continue
        pkg_raw = _git_blob_bytes(repo_root, head_sha, manifest_rel, max_bytes=_MAX_SURFACE4_BLOB_BYTES)
        if pkg_raw is None:
            continue
        try:
            pkg_toml = tomllib.loads(pkg_raw.decode("utf-8", errors="strict"))
        except Exception:
            continue
        pkg_tbl = pkg_toml.get("package")
        if (
            type(pkg_tbl) is dict
            and type(pkg_tbl.get("name")) is str
            and pkg_tbl["name"] == expected_pkg
            and _PKG_NAME_RE.fullmatch(pkg_tbl["name"])
        ):
            new_pkgs.add(pkg_tbl["name"])
    return new_pkgs


def _is_unprivileged_new_pkg_capability(entry: Any) -> bool:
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


def _is_additive_subsequence(
    base_items: list[Any], head_items: list[Any], is_allowed_added: Any
) -> tuple[bool, bool]:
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


_FEATURE_FACT_LENS = {
    "feature": 4,
    "feature-token": 5,
    "internal-optional": 8,
    "internal-no-default": 8,
    "internal-dependency-feature": 9,
}
_FP_ENTRY_KEYS = {"fact", "state", "reason", "owner_role", "issue", "exit_condition"}
_FP_META_KEYS = ("reason", "owner_role", "issue", "exit_condition")


def _parse_feature_policy_entries(fp_doc: Any) -> dict[tuple[str, ...], dict[str, Any]] | None:
    if (
        type(fp_doc) is not dict
        or fp_doc.keys() != {"revision", "entries"}
        or type(fp_doc["revision"]) is not int
        or fp_doc["revision"] != 1
        or type(fp_doc["entries"]) is not list
    ):
        return None
    by_fact: dict[tuple[str, ...], dict[str, Any]] = {}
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


def _fact_manifest_changed(fact: tuple[str, ...], changed_set: set[str]) -> bool:
    if "Cargo.toml" in changed_set or fact[2] in changed_set:
        return True
    if len(fact) in (8, 9) and fact[4] in changed_set:
        return True
    return False


def _verify_feature_policy_sync(b_fp: Any, h_fp: Any, changed_set: set[str]) -> bool:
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


def is_surface4_dual_write_sync_only_change(
    repo_root: Path,
    base_sha: str,
    head_sha: str,
    path: str,
    slice_type: str,
    *,
    changed_paths: set[str] | None = None,
    new_pkgs: set[str] | None = None,
) -> bool:
    """Return True iff a surface-4 transitional dual-write file has only verified pin/new-crate/LPT-cost syncs."""
    if slice_type not in ("Dark", "Adapter", "Cutover", "Bugfix", "Chore"):
        return False
    norm = path.strip("/")
    if norm not in (
        "scripts/ci-required-scope.json",
        "scripts/cargo-dev-architecture.json",
        "scripts/ci-tests.sh",
        "scripts/check-pr-boundaries.sh",
    ):
        return False
    eff_changed = changed_paths if changed_paths is not None else set(_changed_paths_between(repo_root, base_sha, head_sha))
    eff_new_pkgs = new_pkgs if new_pkgs is not None else _newly_added_workspace_pkgs_between(repo_root, base_sha, head_sha)

    if norm == "scripts/ci-required-scope.json":
        b_raw = _git_blob_bytes(repo_root, base_sha, norm, max_bytes=_MAX_SURFACE4_BLOB_BYTES)
        h_raw = _git_blob_bytes(repo_root, head_sha, norm, max_bytes=_MAX_SURFACE4_BLOB_BYTES)
        if b_raw is None or h_raw is None:
            return False
        try:
            base_doc = json.loads(
                b_raw.decode("utf-8", errors="strict"),
                parse_constant=_reject_nonfinite_json,
                object_pairs_hook=_no_dup_json_pairs,
            )
            head_doc = json.loads(
                h_raw.decode("utf-8", errors="strict"),
                parse_constant=_reject_nonfinite_json,
                object_pairs_hook=_no_dup_json_pairs,
            )
        except Exception:
            return False
        if type(base_doc) is not dict or type(head_doc) is not dict:
            return False
        norm_base = copy.deepcopy(base_doc)
        norm_head = copy.deepcopy(head_doc)
        synced = False

        def _verify_pin(rel_path: Any, old_sha: Any, new_sha: Any) -> bool:
            if type(rel_path) is not str or type(old_sha) is not str or type(new_sha) is not str:
                raise ValueError("invalid pin types")
            if old_sha == new_sha:
                return False
            if not _HEX64_PIN_RE.fullmatch(new_sha) or rel_path not in eff_changed:
                raise ValueError("pin update without matching modified target")
            t_raw = _git_blob_bytes(
                repo_root, head_sha, rel_path, allowed_modes=("100644", "100755"), max_bytes=_MAX_SURFACE4_BLOB_BYTES
            )
            if t_raw is None or hashlib.sha256(t_raw).hexdigest() != new_sha:
                raise ValueError("forged pin sha256")
            return True

        try:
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
        except ValueError:
            return False

        if eff_new_pkgs:
            for map_key in ("package_capabilities", "package_groups"):
                b_map = norm_base.get(map_key)
                h_map = norm_head.get(map_key)
                if type(b_map) is dict and type(h_map) is dict:
                    added_keys = set(h_map.keys()) - set(b_map.keys())
                    if added_keys and added_keys <= eff_new_pkgs and set(b_map.keys()) <= set(h_map.keys()):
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
                        b_pkgs, h_pkgs, lambda item: type(item) is str and item in eff_new_pkgs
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

    if norm == "scripts/cargo-dev-architecture.json":
        b_raw = _git_blob_bytes(repo_root, base_sha, norm, max_bytes=_MAX_SURFACE4_BLOB_BYTES)
        h_raw = _git_blob_bytes(repo_root, head_sha, norm, max_bytes=_MAX_SURFACE4_BLOB_BYTES)
        if b_raw is None or h_raw is None:
            return False
        try:
            base_doc = json.loads(
                b_raw.decode("utf-8", errors="strict"),
                parse_constant=_reject_nonfinite_json,
                object_pairs_hook=_no_dup_json_pairs,
            )
            head_doc = json.loads(
                h_raw.decode("utf-8", errors="strict"),
                parse_constant=_reject_nonfinite_json,
                object_pairs_hook=_no_dup_json_pairs,
            )
        except Exception:
            return False
        if type(base_doc) is not dict or type(head_doc) is not dict or _json_exact_equal(base_doc, head_doc):
            return False
        norm_base = copy.deepcopy(base_doc)
        norm_head = copy.deepcopy(head_doc)
        synced = False

        b_fp = norm_base.get("feature_policy")
        h_fp = norm_head.get("feature_policy")
        if not _json_exact_equal(b_fp, h_fp):
            if not _verify_feature_policy_sync(b_fp, h_fp, eff_changed):
                return False
            norm_head["feature_policy"] = copy.deepcopy(b_fp)
            synced = True

        b_rules = norm_base.get("rules")
        h_rules = norm_head.get("rules")
        allow_monotonic_forb = (slice_type == "Chore")
        if type(b_rules) is list and type(h_rules) is list and len(h_rules) >= len(b_rules):
            if allow_monotonic_forb or eff_new_pkgs:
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
                                        (allow_monotonic_forb and _DEP_NAME_RE.fullmatch(item["name"]) is not None)
                                        or item["name"] in eff_new_pkgs
                                    )
                                ),
                            )
                            if not ok_sub:
                                return False
                            if did_add:
                                h_rule["forbidden"] = copy.deepcopy(b_forb)
                                synced = True
            if len(h_rules) > len(b_rules):
                if not eff_new_pkgs:
                    return False
                existing_keys = {
                    r.get("key") for r in b_rules if type(r) is dict and type(r.get("key")) is str
                }
                for new_rule in h_rules[len(b_rules) :]:
                    if (
                        type(new_rule) is not dict
                        or type(new_rule.get("key")) is not str
                        or not new_rule["key"].strip()
                        or new_rule["key"] in existing_keys
                        or type(new_rule.get("roots")) is not list
                        or not new_rule["roots"]
                        or not all(
                            type(rt) is dict
                            and type(rt.get("name")) is str
                            and rt["name"] in eff_new_pkgs
                            and rt.get("source") is None
                            for rt in new_rule["roots"]
                        )
                        or type(new_rule.get("exceptions")) is not list
                        or len(new_rule["exceptions"]) != 0
                        or type(new_rule.get("kinds")) is not list
                        or "normal" not in new_rule["kinds"]
                        or type(new_rule.get("forbidden")) is not list
                        or not new_rule["forbidden"]
                        or not all(
                            type(x) is dict
                            and x.keys() == {"name"}
                            and type(x.get("name")) is str
                            and _DEP_NAME_RE.fullmatch(x["name"]) is not None
                            for x in new_rule["forbidden"]
                        )
                    ):
                        return False
                    existing_keys.add(new_rule["key"])
                norm_head["rules"] = norm_head["rules"][: len(b_rules)]
                synced = True

        return synced and _json_exact_equal(norm_base, norm_head)

    if norm == "scripts/ci-tests.sh":
        if not eff_new_pkgs:
            return False
        b_raw = _git_blob_bytes(
            repo_root, base_sha, norm, allowed_modes=("100755", "100644"), max_bytes=_MAX_SURFACE4_BLOB_BYTES
        )
        h_raw = _git_blob_bytes(
            repo_root, head_sha, norm, allowed_modes=("100755",), max_bytes=_MAX_SURFACE4_BLOB_BYTES
        )
        if b_raw is None or h_raw is None:
            return False
        try:
            base_txt = b_raw.decode("utf-8", errors="strict")
            head_txt = h_raw.decode("utf-8", errors="strict")
        except UnicodeDecodeError:
            return False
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
                m = _CI_TESTS_PKG_LINE_RE.fullmatch(hl)
                if not m or m.group(1) not in eff_new_pkgs:
                    return False
                added += 1
        return bi == len(b_lines) and added > 0

    if norm == "scripts/check-pr-boundaries.sh":
        if not eff_new_pkgs:
            return False
        b_raw = _git_blob_bytes(
            repo_root, base_sha, norm, allowed_modes=("100755", "100644"), max_bytes=_MAX_SURFACE4_BLOB_BYTES
        )
        h_raw = _git_blob_bytes(
            repo_root, head_sha, norm, allowed_modes=("100755",), max_bytes=_MAX_SURFACE4_BLOB_BYTES
        )
        if b_raw is None or h_raw is None:
            return False
        try:
            base_txt = b_raw.decode("utf-8", errors="strict")
            head_txt = h_raw.decode("utf-8", errors="strict")
        except UnicodeDecodeError:
            return False
        b_matches = list(_CRATE_RING_FN_RE.finditer(base_txt))
        h_matches = list(_CRATE_RING_FN_RE.finditer(head_txt))
        if len(b_matches) != 1 or len(h_matches) != 1:
            return False
        if _CRATE_RING_FN_RE.sub("__CRATE_TO_RING_STATIC__", base_txt) != _CRATE_RING_FN_RE.sub("__CRATE_TO_RING_STATIC__", head_txt):
            return False

        def _parse_arms(fn_body: str) -> list[tuple[int, list[str]]] | None:
            joined = re.sub(r"\\\r?\n\s*", "", fn_body)
            for raw_line in joined.splitlines():
                stripped = raw_line.strip()
                if not stripped or stripped.startswith("#"):
                    continue
                if not _CRATE_RING_BODY_LINE_RE.match(stripped):
                    return None
            arms: list[tuple[int, list[str]]] = []
            for arm in _CRATE_RING_ARM_RE.finditer(joined):
                raw_pats = arm.group(1).strip()
                if raw_pats == "*":
                    continue
                pats = [pt.strip() for pt in raw_pats.split("|") if pt.strip()]
                if not pats:
                    return None
                arms.append((int(arm.group(2)), pats))
            return arms if [r for r, _ in arms] == [0, 1, 2, 3] else None

        b_arms = _parse_arms(b_matches[0].group(1))
        h_arms = _parse_arms(h_matches[0].group(1))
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
                lambda pat: _PKG_NAME_RE.fullmatch(pat) is not None and pat in eff_new_pkgs,
            )
            if not ok_sub:
                return False
            if did_add:
                added_any = True
        return added_any

    return False


def _changed_paths_between(repo_root: Path, base_sha: str, head_sha: str) -> list[str]:
    proc = _run_git(
        repo_root,
        "-c",
        "core.quotePath=false",
        "diff",
        "--name-only",
        "--no-renames",
        "-z",
        base_sha,
        head_sha,
    )
    if proc.returncode != 0:
        raise RuntimeError(proc.stderr.decode("utf-8", errors="replace").strip() or "git diff failed")
    return [raw.decode("utf-8", errors="surrogateescape") for raw in proc.stdout.split(b"\0") if raw]
