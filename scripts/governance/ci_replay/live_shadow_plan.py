#!/usr/bin/env python3
"""Live repository Git-diff -> `oasis7-ci plan`, downstream projection, & Rolling-PR reconciliation.

Builds `plan_request.toml` (including `[projection]` downstream scheduling contracts) dynamically
from trusted `policy_ref` Git blobs without any hardcoded workspace business crate literals,
invokes `oasis7-ci plan` (supporting both frozen `third_party/oasis7-ci` `v1.0.0` baseline and
candidate `tools/oasis7-ci` binaries), and reconciles obligations against frozen `oasis7-ci v1.0.0`
or optional legacy `python-v0` during pre-cutover shadow diffing.
"""

from __future__ import annotations

import argparse
from collections.abc import Mapping, Sequence
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time
import tomllib
from typing import Any

_GOV_DIR = Path(__file__).resolve().parents[1]
if str(_GOV_DIR) not in sys.path:
    sys.path.insert(0, str(_GOV_DIR))

from ci_launcher.oasis7_ci_launcher import package_frozen_rust_bundle, resolve_or_bootstrap_binary  # type: ignore[import-not-found]

if __package__ in (None, ""):
    from ci_replay.normalizer import (  # type: ignore[import-not-found]
        normalize_replay_output,
        normalize_v0_planner_output,
    )
    from ci_replay.obligation_auditor import audit_corpus, audit_sample  # type: ignore[import-not-found]
    from ci_replay.replay_runner import (  # type: ignore[import-not-found]
        _changed_paths_from_git,
        _invoke_v0_planner,
        extract_rolling_corpus,
    )
else:
    from .normalizer import normalize_replay_output, normalize_v0_planner_output
    from .obligation_auditor import audit_corpus, audit_sample
    from .replay_runner import _changed_paths_from_git, _invoke_v0_planner, extract_rolling_corpus

_RING_LABELS: tuple[str, str, str, str] = ("L0", "L1", "L2", "L3")
_FALLBACK_RUST_BUILD_IMAGE = (
    "ghcr.io/nil-studio/oasis7/ci-rust-build@sha256:"
    "307e0ed9db69dc7376f18350b2c9d1d3ddc85bad4b30475e4845795fd7b028ad"
)
_FLEET_HEALTH_OSES: tuple[str, ...] = ("ubuntu-24.04", "windows-2022", "macos-15")
_FLEET_HEALTH_CHECKS: tuple[str, ...] = ("fleet_script", "hosted_access", "macos_signer", "host_cleanup")
_FLEET_HEALTH_CHECK_OSES: Mapping[str, tuple[str, ...]] = {
    "fleet_script": _FLEET_HEALTH_OSES,
    "hosted_access": _FLEET_HEALTH_OSES,
    "macos_signer": ("macos-15",),
    "host_cleanup": ("ubuntu-24.04", "macos-15"),
}
_FLEET_HEALTH_NON_CRATE_GLOBS: Mapping[str, tuple[str, ...]] = {
    "fleet_script": (
        "scripts/p2p-public-testnet-fleet-health*",
        "scripts/public-testnet-validator-triad-inventory.v1.json",
        "doc/p2p/blockchain/public-testnet-governed-bootstrap.runbook.md",
        "doc/testing/evidence/public-testnet-*",
    ),
    "macos_signer": (
        "scripts/ci-local-signer-tests.py",
        "scripts/local-signer/**",
    ),
    "host_cleanup": (
        "scripts/ci-runner-hygiene*",
    ),
}


def _bootstrap_budget_seconds(default: float = 30.0) -> float:
    raw = os.environ.get("OASIS7_CI_MAX_BOOTSTRAP_SECONDS", "").strip()
    if raw:
        try:
            val = float(raw)
            if val > 0:
                return val
        except ValueError:
            pass
    return default


def _toml_quote(text: str) -> str:
    escaped = (
        text.replace("\\", "\\\\")
        .replace('"', '\\"')
        .replace("\n", "\\n")
        .replace("\r", "\\r")
        .replace("\t", "\\t")
    )
    return f'"{escaped}"'


def _toml_str_list(items: Sequence[str]) -> str:
    return "[" + ", ".join(_toml_quote(item) for item in items) + "]"


def _toml_nested_str_list(rows: Sequence[Sequence[str]]) -> str:
    return "[" + ", ".join(_toml_str_list(row) for row in rows) + "]"


def _run_git(repo_root: Path, *args: str) -> subprocess.CompletedProcess[bytes]:
    return subprocess.run(
        ["git", "-C", str(repo_root), *args],
        capture_output=True,
        check=False,
        timeout=30.0,
    )


def _resolve_commit_hex(repo_root: Path, ref: str | None, fallback: str | None = None) -> str:
    for cand in (ref, fallback):
        if not cand:
            continue
        if len(cand) == 40 and all(ch in "0123456789abcdef" for ch in cand):
            return cand
        proc = _run_git(repo_root, "rev-parse", "--verify", f"{cand}^{{commit}}")
        if proc.returncode == 0:
            oid = proc.stdout.decode("ascii", errors="replace").strip()
            if len(oid) == 40:
                return oid
    return "0" * 40


def _git_blob_text(repo_root: Path, rev: str, rel_path: str) -> str | None:
    proc = _run_git(repo_root, "show", f"{rev}:{rel_path}")
    if proc.returncode != 0:
        return None
    return proc.stdout.decode("utf-8", errors="replace")


def read_phase3b_flags_from_policy(repo_root: Path) -> dict[str, bool]:
    """Read the three Sub-3b rollout flags from ci/policy.toml (all defaulting to False)."""
    defaults = {
        "enable_evidence_compile_dedup": False,
        "enable_inline_container_cache": False,
        "enable_rust_planner": False,
    }
    policy_path = repo_root / "ci" / "policy.toml"
    if not policy_path.is_file() or policy_path.is_symlink():
        return defaults
    doc = tomllib.loads(policy_path.read_text(encoding="utf-8"))
    ff = doc.get("feature_flags")
    if not isinstance(ff, Mapping):
        return defaults
    return {key: bool(ff.get(key) is True) for key in defaults}


def _resolve_pinned_rust_build_image(repo_root: Path) -> str:
    policy_path = repo_root / "ci" / "policy.toml"
    if policy_path.is_file() and not policy_path.is_symlink():
        doc = tomllib.loads(policy_path.read_text(encoding="utf-8"))
        images = doc.get("images")
        if isinstance(images, Mapping) and isinstance(images.get("ci_rust_build"), str):
            return images["ci_rust_build"]
    return _FALLBACK_RUST_BUILD_IMAGE


_CROSS_READER_CACHE: dict[tuple[str, str, tuple[tuple[str, str], ...]], dict[str, set[str]]] = {}


def _discover_cross_member_source_readers(
    repo_root: Path,
    policy_ref: str,
    member_path_by_pkg: Mapping[str, str],
) -> dict[str, set[str]]:
    """Discover cross-crate `.rs` source/test file readers (`include_str!`/`CARGO_MANIFEST_DIR`) at `policy_ref`."""
    rev_proc = subprocess.run(
        ["git", "-C", str(repo_root), "rev-parse", "--verify", f"{policy_ref}^{{commit}}"],
        capture_output=True,
        text=True,
        check=False,
    )
    commit_key = rev_proc.stdout.strip() if rev_proc.returncode == 0 else policy_ref
    sig = tuple(sorted(member_path_by_pkg.items()))
    cache_key = (str(repo_root), commit_key, sig)
    cached = _CROSS_READER_CACHE.get(cache_key)
    if cached is not None:
        return {k: set(v) for k, v in cached.items()}

    dir_to_pkg = {m_dir: pkg for pkg, m_dir in sig if m_dir}
    top_roots = sorted({m_dir.split("/", 1)[0] for m_dir in dir_to_pkg if "/" in m_dir})
    if not dir_to_pkg or not top_roots:
        return {}
    roots_alt = "|".join(re.escape(r) for r in top_roots)
    pattern = rf'"(\.\./)*(({roots_alt})/[A-Za-z0-9_-]+|[A-Za-z0-9_-]+)/(src|tests|Cargo\.toml|build\.rs)'
    grep_proc = subprocess.run(
        [
            "git",
            "-C",
            str(repo_root),
            "grep",
            "-I",
            "--no-color",
            "-E",
            pattern,
            commit_key,
            "--",
            "*.rs",
        ],
        capture_output=True,
        text=True,
        check=False,
    )
    edges: dict[str, set[str]] = {}
    if grep_proc.returncode == 0:
        sorted_dirs = sorted(dir_to_pkg.items(), key=lambda kv: -len(kv[0]))
        for raw_line in grep_proc.stdout.splitlines():
            parts = raw_line.split(":", 2)
            if len(parts) < 3:
                continue
            _, rel_file, content = parts
            if content.lstrip().startswith("//"):
                continue
            owner_pkg: str | None = None
            for m_dir, pkg in sorted_dirs:
                if rel_file.startswith(m_dir + "/"):
                    owner_pkg = pkg
                    break
            if owner_pkg is None:
                continue
            for m_dir, target_pkg in sorted_dirs:
                if target_pkg == owner_pkg:
                    continue
                leaf = m_dir.rsplit("/", 1)[-1]
                if f'"{m_dir}/' in content or f"/{m_dir}/" in content or f"../{leaf}/" in content:
                    edges.setdefault(owner_pkg, set()).add(target_pkg)

    _CROSS_READER_CACHE[cache_key] = {k: set(v) for k, v in edges.items()}
    return edges


def _compute_monotonic_rings(
    pkg_names: Sequence[str],
    deps_by_pkg: Mapping[str, set[str]],
    pinned_rings: Mapping[str, int],
) -> dict[str, int]:
    memo_ring: dict[str, int] = {}

    def _ring(node: str, visiting: frozenset[str]) -> int:
        if node in memo_ring:
            return memo_ring[node]
        if node in visiting:
            return pinned_rings.get(node, 0)
        nxt = visiting | {node}
        r_val = pinned_rings.get(node, 0)
        for dep in sorted(deps_by_pkg.get(node, ())):
            if dep in deps_by_pkg:
                r_val = max(r_val, _ring(dep, nxt))
        memo_ring[node] = min(3, r_val)
        return memo_ring[node]

    for name in sorted(pkg_names):
        _ring(name, frozenset())
    return memo_ring


_COMMENT_OR_STR_RE = re.compile(
    r"//[^\n]*|/\*[\s\S]*?\*/|\"(?:\\.|[^\"\\])*\"",
    re.MULTILINE,
)
_ATTR_OR_MOD_SIG_RE = re.compile(
    r"#\s*!?\s*\[[^\]]*\](?:\s*(?:pub(?:\s*\([^)]*\))?\s+|async\s+|unsafe\s+|const\s+)*(?:fn|mod|struct|enum|impl|use|type|trait)\s+[A-Za-z0-9_#]+)?"
    r"|\bmod\s+[A-Za-z0-9_#]+\s*;"
    r"|\binclude\s*!\s*\([^)]*\)",
    re.MULTILINE,
)
_CFG_OR_IGNORE_RE = re.compile(r"#\s*!?\s*\[\s*(?:cfg|cfg_attr|ignore)\b")


def _rust_test_policy_signature(source_text: str) -> tuple[tuple[str, ...], bool]:
    stripped = _COMMENT_OR_STR_RE.sub(" ", source_text)
    has_cfg_or_ignore = bool(_CFG_OR_IGNORE_RE.search(stripped))
    tokens = tuple(" ".join(m.group(0).split()) for m in _ATTR_OR_MOD_SIG_RE.finditer(stripped))
    return tokens, has_cfg_or_ignore


def _rust_test_policy_paths(
    repo_root: Path,
    base_ref: str | None,
    head_ref: str | None,
    changed_paths: Sequence[str],
    member_path_by_pkg: Mapping[str, str],
    vendor_patches: Mapping[str, Mapping[str, Any]],
) -> list[str]:
    if not base_ref or not head_ref:
        return []
    valid_prefixes = tuple(f"{p.rstrip('/')}/" for p in member_path_by_pkg.values() if p) + tuple(
        f"{str(vp.get('path_prefix', '')).rstrip('/')}/"
        for vp in vendor_patches.values()
        if vp.get("path_prefix")
    )
    if not valid_prefixes:
        return []
    matched: list[str] = []
    for rel_path in changed_paths:
        if not (rel_path.endswith(".rs") and rel_path.startswith(valid_prefixes)):
            continue
        before = _git_blob_text(repo_root, base_ref, rel_path) or ""
        after = _git_blob_text(repo_root, head_ref, rel_path) or ""
        if before == after:
            continue
        sig_before, cfg_before = _rust_test_policy_signature(before)
        sig_after, cfg_after = _rust_test_policy_signature(after)
        if sig_before != sig_after or cfg_before or cfg_after:
            matched.append(rel_path)
    return matched


def _workspace_member_feature_paths(
    root: Path,
    changed_paths: Sequence[str],
    member_paths: Sequence[str],
    comparisons: Sequence[tuple[str, str]],
) -> set[str]:
    manifests = {f"{path}/Cargo.toml" for path in member_paths}
    affected = set()
    for path in manifests.intersection(changed_paths):
        for before_ref, after_ref in comparisons:
            before = _git_blob_text(root, before_ref, path)
            after = _git_blob_text(root, after_ref, path)
            if before == after:
                continue
            try:
                same_features = (
                    before is not None
                    and after is not None
                    and tomllib.loads(before).get("features", {}) == tomllib.loads(after).get("features", {})
                )
            except tomllib.TOMLDecodeError:
                same_features = False
            if not same_features:
                affected.add(path)
                break
    return affected


def _append_projection_toml_sections(
    lines: list[str],
    *,
    root: Path,
    policy_ref: str,
    base_ref: str | None,
    head_ref: str | None,
    tested_ref: str | None,
    clean_changed: Sequence[str],
    test_policy_paths: Sequence[str],
    member_path_by_pkg: Mapping[str, str],
    scope_cfg: Mapping[str, Any],
) -> None:
    policy_sha = _resolve_commit_hex(root, policy_ref)
    source_sha = _resolve_commit_hex(root, head_ref, policy_sha)
    tested_sha = _resolve_commit_hex(root, tested_ref or head_ref, source_sha)
    base_sha = _resolve_commit_hex(root, base_ref, policy_sha)

    configured_groups = [
        str(g) for g in (scope_cfg.get("groups") or ()) if isinstance(g, str) and g.strip()
    ]
    policy_stays_req = bool(
        scope_cfg.get("ordinary_required_tier_lock_version") == 1
        or scope_cfg.get("ordinary_unconditional_test_policy_version") == 1
    )
    pure_rust_source_diff = bool(clean_changed) and all(
        not (
            p in {"Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "build.rs"}
            or p.endswith(("/Cargo.toml", "/Cargo.lock", "/build.rs"))
            or p.startswith((".github/", "scripts/", "ci/", "docker/"))
        )
        for p in clean_changed
    )

    lines.extend(
        [
            "",
            "[projection]",
            f"base_sha = {_toml_quote(base_sha)}",
            f"source_sha = {_toml_quote(source_sha)}",
            f"tested_sha = {_toml_quote(tested_sha)}",
            f"policy_sha = {_toml_quote(policy_sha)}",
            f"configured_groups = {_toml_str_list(configured_groups)}",
            f"test_policy_paths = {_toml_str_list(sorted(set(test_policy_paths)))}",
            f"policy_stays_in_required_tier = {'true' if policy_stays_req else 'false'}",
        ]
    )

    int_keys = (
        ("ordinary_required_tier_lock_version", "ordinary_required_tier_lock_version"),
        ("ordinary_artifact_partition_version", "ordinary_artifact_partition_version"),
        ("ordinary_artifact_delivery_version", "ordinary_artifact_delivery_version"),
        ("ordinary_dynamic_partition_version", "ordinary_dynamic_partition_version"),
        ("ordinary_controls_in_rust_baseline_version", "ordinary_controls_in_rust_baseline_version"),
        ("ordinary_universal_sharding_version", "ordinary_universal_sharding_version"),
        ("ordinary_main_fast_cache_writer_version", "ordinary_main_fast_cache_writer_version"),
        ("contract_job_consolidation_version", "contract_job_consolidation_version"),
        ("command_center_offline_version", "command_center_offline_version"),
        ("native_domain_consolidation_version", "native_domain_consolidation_version"),
        ("workspace_support_partition_version", "workspace_support_partition_version"),
        ("workspace_support_direct_gate_version", "workspace_support_direct_gate_version"),
        ("fleet_health_subcontracts_version", "fleet_health_subcontracts_version"),
        ("python_control_contract_version", "python_control_contract_version"),
        ("formal_full_profiles_only_version", "formal_full_profiles_only_version"),
        ("fast_test_inventory_version", "full_fast_test_inventory_version"),
        ("ordinary_case_prefix_contract_version", "ordinary_case_prefix_contract_version"),
    )
    for src_k, dst_k in int_keys:
        val = scope_cfg.get(src_k)
        if type(val) is int and val > 0:
            lines.append(f"{dst_k} = {val}")

    pkg_caps_check = scope_cfg.get("package_capabilities") if isinstance(scope_cfg.get("package_capabilities"), Mapping) else {}
    touches_non_ord_or_wasm = any(
        (not bool(cap_e.get("ordinary_package", True)) or bool(cap_e.get("required_wasm_build", False)))
        for pkg_n, m_dir in member_path_by_pkg.items()
        if m_dir and any(cp == m_dir or cp.startswith(m_dir + "/") for cp in clean_changed)
        for cap_e in [pkg_caps_check.get(pkg_n) if isinstance(pkg_caps_check.get(pkg_n), Mapping) else {}]
    )
    if (
        scope_cfg.get("architecture_artifact_build_policy_version") == 1
        and pure_rust_source_diff
        and not test_policy_paths
        and not touches_non_ord_or_wasm
    ):
        # Candidate capability hint only; oasis7-ci plan enforces full post-selection eligibility
        # (targeted scope, empty required_wasm & formal_suites, and bounded ordinary group set).
        lines.append('architecture_build_policy = "ordinary-targets"')
        lines.append("architecture_build_policy_version = 2")

    cc_fast = [str(p) for p in (scope_cfg.get("command_center_fast_paths") or ()) if isinstance(p, str)]
    if cc_fast:
        lines.append(f"command_center_fast_globs = {_toml_str_list(cc_fast)}")

    signer_sets = [
        [str(item) for item in row if isinstance(item, str)]
        for row in (scope_cfg.get("workspace_support_signer_image_profile_sets") or ())
        if isinstance(row, Sequence) and not isinstance(row, (str, bytes))
    ]
    if signer_sets:
        lines.append(f"signer_image_profile_sets = {_toml_nested_str_list(signer_sets)}")

    res_map = scope_cfg.get("resources")
    if isinstance(res_map, Mapping) and res_map:
        lines.extend(["", "[projection.group_resources]"])
        for grp in sorted(res_map.keys()):
            r_vals = res_map[grp]
            if isinstance(grp, str) and isinstance(r_vals, Sequence) and not isinstance(r_vals, (str, bytes)):
                lines.append(f"{grp} = {_toml_str_list([str(x) for x in r_vals if isinstance(x, str)])}")

    pkg_caps = scope_cfg.get("package_capabilities") if isinstance(scope_cfg.get("package_capabilities"), Mapping) else {}
    for pkg_name in sorted(set(pkg_caps.keys()) | set(member_path_by_pkg.keys())):
        cap = pkg_caps.get(pkg_name) if isinstance(pkg_caps.get(pkg_name), Mapping) else {}
        sp = cap.get("support_profile") if isinstance(cap.get("support_profile"), Mapping) else {}
        split = cap.get("splittable_lib_harness") if isinstance(cap.get("splittable_lib_harness"), Mapping) else {}
        m_dir = member_path_by_pkg.get(pkg_name, "")
        is_root_pkg = m_dir in {"", "."}
        compact_excl = bool(cap.get("compact_non_runtime_excluded")) or is_root_pkg
        alias = split.get("logical_alias") if isinstance(split.get("logical_alias"), str) else None
        v2_anchor = bool(split.get("universal_v2_anchor"))
        part = str(sp.get("partition", "other")) if sp else "other"
        extra_feats = [str(f) for f in (sp.get("extra_features") or ()) if isinstance(f, str)]
        wasm_sets = [
            [str(f) for f in fset if isinstance(f, str)]
            for fset in (sp.get("wasm_compile_feature_sets") or ())
            if isinstance(fset, Sequence) and not isinstance(fset, (str, bytes))
        ]
        if alias or v2_anchor or compact_excl or sp:
            lines.extend(
                [
                    "",
                    "[[projection.package_meta]]",
                    f"name = {_toml_quote(pkg_name)}",
                    f"support_partition = {_toml_quote(part if part in {'other', 'custody'} else 'other')}",
                    f"support_extra_features = {_toml_str_list(extra_feats)}",
                    f"support_wasm_compile_feature_sets = {_toml_nested_str_list(wasm_sets)}",
                    f"universal_v2_anchor = {'true' if v2_anchor else 'false'}",
                    f"compact_non_runtime_excluded = {'true' if compact_excl else 'false'}",
                ]
            )
            if alias:
                lines.append(f"logical_harness_alias = {_toml_quote(alias)}")

    hc = scope_cfg.get("ordinary_harness_costs")
    if isinstance(hc, Mapping):
        hc_ver = int(hc.get("version", 1))
        fb_ms = int(hc.get("fallback_ms", 15000))
        raw_hc_json = json.dumps(hc, separators=(",", ":"), sort_keys=True, ensure_ascii=True)
        lines.extend(
            [
                "",
                "[projection.harness_costs]",
                f"version = {hc_ver}",
                f"fallback_ms = {fb_ms}",
                "compact_budget_ms = 60000",
                f"raw_json = {_toml_quote(raw_hc_json)}",
            ]
        )
        for row in hc.get("harnesses") or ():
            if not isinstance(row, Mapping):
                continue
            pkg_v = str(row.get("package") or "")
            tk_v = str(row.get("target_kind") or "")
            tn_v = str(row.get("target_name") or "")
            var_v = str(row.get("variant") or "")
            mode_v = str(row.get("mode") or "")
            sel_v = str(row.get("selector") or "")
            el_v = row.get("elapsed_ms")
            if pkg_v and tk_v and tn_v and var_v and mode_v and isinstance(el_v, int) and el_v >= 0:
                lines.extend(
                    [
                        "",
                        "[[projection.harness_costs.harnesses]]",
                        f"package = {_toml_quote(pkg_v)}",
                        f"target_kind = {_toml_quote(tk_v)}",
                        f"target_name = {_toml_quote(tn_v)}",
                        f"variant = {_toml_quote(var_v)}",
                        f"mode = {_toml_quote(mode_v)}",
                        f"selector = {_toml_quote(sel_v)}",
                        f"elapsed_ms = {el_v}",
                    ]
                )

    if scope_cfg.get("fleet_health_subcontracts_version") == 1:
        fh_pkgs = scope_cfg.get("fleet_health_subcontract_packages")
        fh_map = fh_pkgs if isinstance(fh_pkgs, Mapping) else {}
        lines.extend(
            [
                "",
                "[projection.fleet_health]",
                'group_name = "fleet_health"',
                f"all_checks = {_toml_str_list(_FLEET_HEALTH_CHECKS)}",
                f"all_oses = {_toml_str_list(_FLEET_HEALTH_OSES)}",
                'windows_rollout_group = "windows_rollout"',
                'windows_rollout_os = "windows-2022"',
                "",
                "[projection.fleet_health.check_oses]",
            ]
        )
        for chk, os_tuple in _FLEET_HEALTH_CHECK_OSES.items():
            lines.append(f"{chk} = {_toml_str_list(os_tuple)}")
        if fh_map:
            lines.extend(["", "[projection.fleet_health.package_checks]"])
            for chk in sorted(fh_map.keys()):
                vals = fh_map[chk]
                if isinstance(chk, str) and isinstance(vals, Sequence) and not isinstance(vals, (str, bytes)):
                    lines.append(f"{chk} = {_toml_str_list([str(x) for x in vals if isinstance(x, str)])}")
        for chk, base_globs in _FLEET_HEALTH_NON_CRATE_GLOBS.items():
            globs_list = list(base_globs)
            for pkg_n in fh_map.get(chk) or ():
                if isinstance(pkg_n, str) and pkg_n in member_path_by_pkg:
                    globs_list.append(f"{member_path_by_pkg[pkg_n]}/**")
            lines.extend(
                [
                    "",
                    "[[projection.fleet_health.path_rules]]",
                    f"check = {_toml_quote(chk)}",
                    f"globs = {_toml_str_list(globs_list)}",
                ]
            )

    raw_formal = _git_blob_text(root, policy_ref, "scripts/ci-formal-process-suites.json")
    formal_cfg: Mapping[str, Any] = json.loads(raw_formal) if raw_formal else {}
    suites_dict = formal_cfg.get("suites") if isinstance(formal_cfg.get("suites"), Mapping) else {}
    all_suites = sorted(str(s) for s in suites_dict.keys())
    if all_suites:
        overrides = formal_cfg.get("case_shards") if isinstance(formal_cfg.get("case_shards"), Mapping) else {}
        env_batches = (
            formal_cfg.get("environment_formal_batches")
            if isinstance(formal_cfg.get("environment_formal_batches"), Mapping)
            else {}
        )
        explicit_by_bin: dict[str, set[str]] = {}
        for entries in suites_dict.values():
            if isinstance(entries, Sequence):
                for ent in entries:
                    if isinstance(ent, Mapping) and isinstance(ent.get("binary"), str) and isinstance(ent.get("name"), str):
                        explicit_by_bin.setdefault(ent["binary"], set()).add(ent["name"])
        suite_shards: dict[str, set[str]] = {s: {s} for s in all_suites}
        for s_name, entries in suites_dict.items():
            if isinstance(entries, Sequence):
                for ent in entries:
                    if isinstance(ent, Mapping):
                        b_name = str(ent.get("binary") or "")
                        c_name = str(ent.get("name") or "")
                        dest = (overrides.get(b_name) or {}).get(c_name, s_name) if isinstance(overrides.get(b_name), Mapping) else s_name
                        if isinstance(dest, str) and dest in suite_shards:
                            suite_shards[str(s_name)].add(dest)
        for b_name, s_owner in env_batches.items():
            if isinstance(s_owner, str) and s_owner in suite_shards and isinstance(overrides.get(b_name), Mapping):
                exp = explicit_by_bin.get(str(b_name), set())
                for c_name, dest in overrides[b_name].items():
                    if c_name not in exp and isinstance(dest, str) and dest in suite_shards:
                        suite_shards[s_owner].add(dest)

        def_cases = scope_cfg.get("formal_deferred_ordinary_cases")
        def_cases_json = json.dumps(def_cases if isinstance(def_cases, Mapping) else {}, separators=(",", ":"), sort_keys=True)
        fast_targets_map = scope_cfg.get("ordinary_fast_targets")
        fft_list = (
            [fast_targets_map[k] for k in sorted(fast_targets_map.keys())]
            if isinstance(fast_targets_map, Mapping)
            else []
        )
        fft_json = json.dumps(fft_list, separators=(",", ":"), sort_keys=True)
        lines.extend(
            [
                "",
                "[projection.formal]",
                'group_name = "formal_process"',
                f"all_suites = {_toml_str_list(all_suites)}",
                f"deferred_ordinary_cases_json = {_toml_quote(def_cases_json)}",
                f"full_fast_targets_json = {_toml_quote(fft_json)}",
                "",
                "[projection.formal.suite_shards]",
            ]
        )
        for s_key in sorted(suite_shards.keys()):
            lines.append(f"{s_key} = {_toml_str_list(sorted(suite_shards[s_key]))}")
        for rr in scope_cfg.get("formal_risk_rules") or ():
            if isinstance(rr, Mapping):
                m_globs = [str(g) for g in (rr.get("match") or ()) if isinstance(g, str)]
                m_suites = [str(s) for s in (rr.get("suites") or ()) if isinstance(s, str)]
                m_reason = str(rr.get("reason") or "")
                if m_globs:
                    lines.extend(
                        [
                            "",
                            "[[projection.formal.risk_rules]]",
                            f"globs = {_toml_str_list(m_globs)}",
                            f"suites = {_toml_str_list(m_suites)}",
                            f"reason = {_toml_quote(m_reason)}",
                        ]
                    )

    py_contracts = scope_cfg.get("python_control_contracts")
    if isinstance(py_contracts, Mapping):
        for c_path in sorted(py_contracts.keys()):
            spec = py_contracts[c_path]
            if isinstance(c_path, str) and isinstance(spec, Mapping):
                c_grp = str(spec.get("group") or "")
                c_tests = [str(t) for t in (spec.get("tests") or ()) if isinstance(t, str)]
                if c_grp and c_tests:
                    lines.extend(
                        [
                            "",
                            "[[projection.python_control_contracts]]",
                            f"path = {_toml_quote(c_path)}",
                            f"group = {_toml_quote(c_grp)}",
                            f"tests = {_toml_str_list(c_tests)}",
                        ]
                    )

    pg = scope_cfg.get("postgres_test_contract")
    if isinstance(pg, Mapping) and isinstance(pg.get("target"), Mapping):
        pg_target = pg["target"]
        proof_refs = sorted({r for r in (base_sha, source_sha, tested_sha, policy_sha) if r != "0" * 40}) or [policy_sha]
        pg_mod = str(pg.get("module") or "")
        pg_src = str(pg.get("source") or "")
        present_any = False
        for ref_oid in proof_refs:
            ls_proc = _run_git(root, "ls-tree", "--name-only", ref_oid, "--", pg_mod, pg_src)
            if ls_proc.returncode == 0 and ls_proc.stdout.strip():
                present_any = True
                break
        if pg_mod and pg_src:
            lines.extend(
                [
                    "",
                    "[projection.postgres_contract]",
                    f"version = {int(pg.get('version', 1))}",
                    f"group = {_toml_quote(str(pg.get('group', 'distfs')))}",
                    f"runner = {_toml_quote(str(pg.get('runner', 'scripts/ci-postgres.py')))}",
                    f"server_version_num = {int(pg.get('server_version_num', 170000))}",
                    f"module = {_toml_quote(pg_mod)}",
                    f"source = {_toml_quote(pg_src)}",
                    f"case = {_toml_quote(str(pg.get('case', '')))}",
                    f"target_package = {_toml_quote(str(pg_target.get('package', '')))}",
                    f"target_kind = {_toml_quote(str(pg_target.get('target_kind', 'lib')))}",
                    f"target_name = {_toml_quote(str(pg_target.get('target_name', '')))}",
                    f"required = {'true' if present_any else 'false'}",
                    f"proof_refs = {_toml_str_list(proof_refs)}",
                ]
            )


def build_live_plan_request_toml(
    repo_root: Path | str,
    *,
    policy_ref: str = "HEAD",
    changed_files: Sequence[str],
    sample_id: str = "live-diff",
    profile: str = "pr-fast",
    flags: Mapping[str, bool] | None = None,
    base_ref: str | None = None,
    head_ref: str | None = None,
    tested_ref: str | None = None,
    include_projection: bool = False,
    snapshot_comparisons: Sequence[tuple[str, str]] | None = None,
) -> str:
    """Build a strongly-typed `oasis7-ci plan` request TOML from trusted `policy_ref` blobs."""
    root = Path(repo_root)
    if root.is_symlink():
        raise ValueError(f"repo_root must not be a symlink: {root}")
    root = root.resolve()

    eff_flags = read_phase3b_flags_from_policy(root)
    if flags is not None:
        for k in tuple(eff_flags.keys()):
            if k in flags:
                eff_flags[k] = bool(flags[k])

    raw_root_cargo = _git_blob_text(root, policy_ref, "Cargo.toml")
    if not raw_root_cargo:
        raise ValueError(f"cannot read Cargo.toml at policy_ref={policy_ref!r}")
    cargo_toml = tomllib.loads(raw_root_cargo)
    ws_tbl = cargo_toml.get("workspace") if isinstance(cargo_toml.get("workspace"), Mapping) else {}
    ws_members = [str(m).rstrip("/") for m in (ws_tbl.get("members") or ())]

    ws_dep_aliases: dict[str, str] = {}
    for dep_key, spec in (ws_tbl.get("dependencies") or {}).items():
        if isinstance(spec, Mapping) and isinstance(spec.get("package"), str):
            ws_dep_aliases[dep_key] = spec["package"]
        else:
            ws_dep_aliases[dep_key] = dep_key

    vendor_patches: dict[str, dict[str, Any]] = {}
    patch_root = cargo_toml.get("patch")
    if isinstance(patch_root, Mapping):
        for source_tbl in patch_root.values():
            if isinstance(source_tbl, Mapping):
                for dep_key, spec in source_tbl.items():
                    if isinstance(spec, Mapping) and isinstance(spec.get("path"), str):
                        crate_name = str(spec.get("package") or dep_key)
                        vendor_patches[crate_name] = {
                            "crate_name": crate_name,
                            "direct_consumers": set(),
                            "groups": [],
                            "path_prefix": spec["path"].rstrip("/"),
                        }

    member_path_by_pkg: dict[str, str] = {}
    raw_member_tomls: dict[str, Mapping[str, Any]] = {}
    pinned_rings: dict[str, int] = {}

    for rel_member in ws_members:
        raw_m = _git_blob_text(root, policy_ref, f"{rel_member}/Cargo.toml")
        if not raw_m:
            continue
        m_toml = tomllib.loads(raw_m)
        pkg_tbl = m_toml.get("package")
        if isinstance(pkg_tbl, Mapping) and isinstance(pkg_tbl.get("name"), str):
            pkg_name = pkg_tbl["name"]
            member_path_by_pkg[pkg_name] = rel_member
            raw_member_tomls[pkg_name] = m_toml
            meta_ci = (
                (pkg_tbl.get("metadata") or {}).get("ci")
                if isinstance(pkg_tbl.get("metadata"), Mapping)
                else None
            )
            if isinstance(meta_ci, Mapping) and meta_ci.get("ring") in _RING_LABELS:
                pinned_rings[pkg_name] = _RING_LABELS.index(meta_ci["ring"])

    ws_pkg_names = set(member_path_by_pkg.keys())
    normal_deps_by_pkg: dict[str, set[str]] = {name: set() for name in ws_pkg_names}
    deps_by_pkg: dict[str, set[str]] = {name: set() for name in ws_pkg_names}

    for pkg_name, m_toml in raw_member_tomls.items():
        normal_sections: list[Mapping[str, Any]] = []
        dev_sections: list[Mapping[str, Any]] = []
        for sec_name in ("dependencies", "build-dependencies"):
            sec_tbl = m_toml.get(sec_name)
            if isinstance(sec_tbl, Mapping):
                normal_sections.append(sec_tbl)
        dev_tbl = m_toml.get("dev-dependencies")
        if isinstance(dev_tbl, Mapping):
            dev_sections.append(dev_tbl)
        target_tbl = m_toml.get("target")
        if isinstance(target_tbl, Mapping):
            for cfg_tbl in target_tbl.values():
                if isinstance(cfg_tbl, Mapping):
                    for sec_name in ("dependencies", "build-dependencies"):
                        sec_tbl = cfg_tbl.get(sec_name)
                        if isinstance(sec_tbl, Mapping):
                            normal_sections.append(sec_tbl)
                    cfg_dev_tbl = cfg_tbl.get("dev-dependencies")
                    if isinstance(cfg_dev_tbl, Mapping):
                        dev_sections.append(cfg_dev_tbl)

        for is_normal, sec_group in ((True, normal_sections), (False, dev_sections)):
            for sec_tbl in sec_group:
                for dep_key, spec in sec_tbl.items():
                    if isinstance(spec, Mapping):
                        lookup = str(spec.get("package") or dep_key)
                        dep_name = ws_dep_aliases.get(lookup, lookup) if spec.get("workspace") is True else lookup
                    else:
                        dep_name = dep_key
                    if dep_name in ws_pkg_names and dep_name != pkg_name:
                        deps_by_pkg[pkg_name].add(dep_name)
                        if is_normal:
                            normal_deps_by_pkg[pkg_name].add(dep_name)
                    if dep_name in vendor_patches:
                        vendor_patches[dep_name]["direct_consumers"].add(pkg_name)

    for reader_pkg, read_targets in _discover_cross_member_source_readers(
        root, policy_ref, member_path_by_pkg
    ).items():
        if reader_pkg in deps_by_pkg:
            deps_by_pkg[reader_pkg].update(t for t in read_targets if t in ws_pkg_names and t != reader_pkg)

    rings_by_pkg = _compute_monotonic_rings(sorted(ws_pkg_names), normal_deps_by_pkg, pinned_rings)

    raw_scope_cfg = _git_blob_text(root, policy_ref, "scripts/ci-required-scope.json")
    scope_cfg: Mapping[str, Any] = json.loads(raw_scope_cfg) if raw_scope_cfg else {}
    pkg_caps = scope_cfg.get("package_capabilities") if isinstance(scope_cfg.get("package_capabilities"), Mapping) else {}
    pkg_groups = scope_cfg.get("package_groups") if isinstance(scope_cfg.get("package_groups"), Mapping) else {}
    hd_rows = scope_cfg.get("ordinary_host_docker_targets") or ()

    cargo_lock_raw = _git_blob_text(root, policy_ref, "Cargo.lock") or ""
    lock_sha = hashlib.sha256(cargo_lock_raw.encode("utf-8")).hexdigest()
    toolchain_raw = _git_blob_text(root, policy_ref, "rust-toolchain.toml") or ""
    rustc_hash = hashlib.sha256(toolchain_raw.encode("utf-8")).hexdigest()
    rust_build_img = _resolve_pinned_rust_build_image(root)

    all_groups = sorted(
        {
            "baseline",
            "rust_baseline",
            "macos_package_contract",
            *(
                str(g)
                for g in ((scope_cfg.get("groups") or scope_cfg.get("known_groups") or ()))
                if isinstance(g, str) and g.strip()
            ),
        }
    )
    clean_changed = [p for p in changed_files if p.strip()]
    direct_policy_hits = [
        p
        for p in clean_changed
        if p
        in {
            "Cargo.toml",
            "Cargo.lock",
            "rust-toolchain.toml",
            "scripts/ci-required-scope.json",
            "scripts/plan-rust-required-scope.py",
            "scripts/ci-test-artifacts.py",
            "scripts/ci-tests.sh",
        }
        or p.endswith("/Cargo.toml")
        or p.startswith(".github/workflows/")
    ]
    comparisons = (
        list(snapshot_comparisons)
        if snapshot_comparisons is not None
        else ([(base_ref, head_ref)] if (base_ref and head_ref) else [])
    )
    # A known member manifest with a changed [features] table needs the
    # same full fallback that the trusted Python planner requires.
    full_triggers = ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml"]
    full_triggers.extend(sorted(_workspace_member_feature_paths(
        root, clean_changed, list(member_path_by_pkg.values()), comparisons
    )))
    rs_policy_set: set[str] = set()
    for cmp_before, cmp_after in comparisons:
        rs_policy_set.update(
            _rust_test_policy_paths(
                root,
                cmp_before,
                cmp_after,
                clean_changed,
                member_path_by_pkg,
                vendor_patches,
            )
        )
    rs_policy_hits = sorted(rs_policy_set)
    test_policy_paths = sorted(set(direct_policy_hits) | set(rs_policy_hits))
    inferred_test_policy = bool(test_policy_paths)

    lines: list[str] = [
        "schema_version = 1",
        f"sample_id = {_toml_quote(sample_id)}",
        f"profile = {_toml_quote(profile)}",
        f"changed_files = {_toml_str_list(clean_changed)}",
        "policy_violations = []",
        f"test_policy_changed = {'true' if inferred_test_policy else 'false'}",
        "",
        "[phase3b_flags]",
        f"enable_inline_container_cache = {'true' if eff_flags['enable_inline_container_cache'] else 'false'}",
        f"enable_rust_planner = {'true' if eff_flags['enable_rust_planner'] else 'false'}",
        f"enable_evidence_compile_dedup = {'true' if eff_flags['enable_evidence_compile_dedup'] else 'false'}",
        "",
        "[routing]",
        'baseline_groups = ["baseline"]',
        'rust_selected_groups = ["rust_baseline"]',
        'docs_globs = ["doc/**/*.md", "*.md"]',
        'docs_groups = ["baseline"]',
        f"global_full_trigger_globs = {_toml_str_list(full_triggers)}",
        f"all_full_groups = {_toml_str_list(all_groups)}",
        "enforce_ring_hierarchy = false",
        "",
        "[images]",
        f"ci_rust_build = {_toml_quote(rust_build_img)}",
        "",
        "[[jobs]]",
        'job_id = "cache-maintenance"',
        'execution_plane = "container"',
        'container_image_role = "ci_rust_build"',
        "",
        "[[jobs]]",
        'job_id = "compile-and-artifact-build"',
        'execution_plane = "container"',
        'container_image_role = "ci_rust_build"',
        "",
        "[[cache_families]]",
        'family_name = "rust-workspace-container"',
        'version_epoch = "v1"',
        'writer_job = "cache-maintenance"',
        'allowed_reader_jobs = ["compile-and-artifact-build"]',
        'execution_plane = "container"',
        'container_image_role = "ci_rust_build"',
        'abi_env_keys = ["CARGO_LOCK_SHA256", "RUSTC_VERSION_HASH"]',
        "retired = false",
        "",
        "[abi_env]",
        f"CARGO_LOCK_SHA256 = {_toml_quote(lock_sha)}",
        f"RUSTC_VERSION_HASH = {_toml_quote(rustc_hash)}",
    ]

    for pkg_name in sorted(ws_pkg_names):
        cap = pkg_caps.get(pkg_name) if isinstance(pkg_caps.get(pkg_name), Mapping) else {}
        ordinary = bool(cap.get("ordinary_package", True))
        groups = [str(g) for g in (pkg_groups.get(pkg_name) or ()) if isinstance(g, str)]
        sp_raw = cap.get("support_profile")
        sp_id: str | None = None
        sp_host = False
        if isinstance(sp_raw, Mapping) and isinstance(sp_raw.get("profile_id"), str):
            sp_id = sp_raw["profile_id"]
            sp_host = bool(sp_raw.get("requires_host_runner", False))

        hd_targets = [
            f"{pkg_name}:{row.get('target_kind', 'test')}:{row.get('target_name', pkg_name)}"
            for row in hd_rows
            if isinstance(row, Mapping) and row.get("package") == pkg_name
        ]
        hd_fixtures = [str(fx) for fx in (cap.get("host_docker_wasm_fixtures") or ()) if isinstance(fx, str)]
        needs_hd = bool(cap.get("full_tier_requires_host_docker", False) or hd_targets or hd_fixtures)
        if inferred_test_policy and (cap.get("full_tier_requires_host_docker", False) or hd_fixtures):
            hd_partitions = ["native-0", "native-1", "native-2", "native-3"]
        elif hd_targets:
            hd_partitions = ["native-0"]
        else:
            hd_partitions = []
        req_wasm = bool(cap.get("required_wasm_build", False))

        lines.extend(
            [
                "",
                "[[packages]]",
                f"name = {_toml_quote(pkg_name)}",
                f"path_prefix = {_toml_quote(member_path_by_pkg[pkg_name])}",
                f"ring = {_toml_quote(_RING_LABELS[rings_by_pkg[pkg_name]])}",
                f"deps = {_toml_str_list(sorted(deps_by_pkg[pkg_name]))}",
                f"ordinary_package = {'true' if ordinary else 'false'}",
                f"groups = {_toml_str_list(groups)}",
                f"support_requires_host = {'true' if sp_host else 'false'}",
                f"required_wasm = {'true' if req_wasm else 'false'}",
                f"needs_host_docker = {'true' if needs_hd else 'false'}",
                f"host_docker_targets = {_toml_str_list(sorted(hd_targets))}",
                f"host_docker_partitions = {_toml_str_list(hd_partitions)}",
                f"host_docker_wasm_fixtures = {_toml_str_list(sorted(hd_fixtures))}",
            ]
        )
        if sp_id is not None:
            lines.append(f"support_profile = {_toml_quote(sp_id)}")

    sp_owner_by_id: dict[str, str] = {}
    for pkg_name in sorted(ws_pkg_names):
        cap = pkg_caps.get(pkg_name) if isinstance(pkg_caps.get(pkg_name), Mapping) else {}
        sp_raw = cap.get("support_profile")
        if isinstance(sp_raw, Mapping) and isinstance(sp_raw.get("profile_id"), str):
            sp_owner_by_id[sp_raw["profile_id"]] = pkg_name

    sp_paths_map = scope_cfg.get("workspace_support_profile_paths")
    if isinstance(sp_paths_map, Mapping):
        for prof_id, prof_globs in sorted(sp_paths_map.items()):
            owner_pkg = sp_owner_by_id.get(str(prof_id))
            if owner_pkg and isinstance(prof_globs, Sequence) and not isinstance(prof_globs, (str, bytes)):
                g_items = [
                    str(g)
                    for g in prof_globs
                    if isinstance(g, str) and g not in {"Cargo.toml", "Cargo.lock", "rust-toolchain.toml"}
                ]
                if g_items:
                    lines.extend(
                        [
                            "",
                            "[[route_rules]]",
                            f"globs = {_toml_str_list(g_items)}",
                            'groups = ["workspace_support"]',
                            f"packages = {_toml_str_list([owner_pkg])}",
                            "test_policy = false",
                        ]
                    )

    scoped_ctrl = scope_cfg.get("scoped_control_paths")
    if isinstance(scoped_ctrl, Mapping):
        for ctrl_path, ctrl_groups in sorted(scoped_ctrl.items()):
            if isinstance(ctrl_path, str) and isinstance(ctrl_groups, Sequence):
                g_list = [str(g) for g in ctrl_groups if isinstance(g, str)]
                if g_list:
                    lines.extend(
                        [
                            "",
                            "[[route_rules]]",
                            f"globs = {_toml_str_list([ctrl_path])}",
                            f"groups = {_toml_str_list(g_list)}",
                            "packages = []",
                            "test_policy = false",
                        ]
                    )

    for rule in scope_cfg.get("rules") or ():
        if not isinstance(rule, Mapping):
            continue
        globs = [str(g) for g in (rule.get("match") or ()) if isinstance(g, str)]
        groups = [str(g) for g in (rule.get("groups") or ()) if isinstance(g, str)]
        if "packaging_contracts" in groups and "macos_package_contract" not in groups:
            groups.append("macos_package_contract")
        rule_pkgs = [str(p) for p in (rule.get("packages") or ()) if isinstance(p, str)]
        if globs and (groups or rule_pkgs):
            lines.extend(
                [
                    "",
                    "[[route_rules]]",
                    f"globs = {_toml_str_list(globs)}",
                    f"groups = {_toml_str_list(groups)}",
                    f"packages = {_toml_str_list(rule_pkgs)}",
                    f"test_policy = {'true' if rule.get('test_policy') is True else 'false'}",
                ]
            )

    for crate_name in sorted(vendor_patches):
        vp = vendor_patches[crate_name]
        lines.extend(
            [
                "",
                "[[vendor_patches]]",
                f"path_prefix = {_toml_quote(vp['path_prefix'])}",
                f"crate_name = {_toml_quote(vp['crate_name'])}",
                f"direct_consumers = {_toml_str_list(sorted(vp['direct_consumers']))}",
                f"groups = {_toml_str_list(vp['groups'])}",
            ]
        )

    if include_projection:
        _append_projection_toml_sections(
            lines,
            root=root,
            policy_ref=policy_ref,
            base_ref=base_ref,
            head_ref=head_ref,
            tested_ref=tested_ref,
            clean_changed=clean_changed,
            test_policy_paths=test_policy_paths,
            member_path_by_pkg=member_path_by_pkg,
            scope_cfg=scope_cfg,
        )

    return "\n".join(lines) + "\n"


def _build_candidate_tool_binary(repo_root: Path, cache_root: Path) -> Path:
    staged_bundle = cache_root / "candidate_tool_bundle"
    budget = _bootstrap_budget_seconds(30.0)
    if not (staged_bundle / "RELEASE_MANIFEST.json").is_file():
        tool_src = repo_root / "tools" / "oasis7-ci"
        ci_ver = str(tomllib.loads((tool_src / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"])
        with tempfile.TemporaryDirectory(prefix="oasis7-ci-clean-src-") as clean_tmp:
            clean_src = Path(clean_tmp) / "oasis7-ci"
            clean_src.mkdir(parents=True, exist_ok=True)
            for entry in sorted(tool_src.iterdir(), key=lambda p: p.name):
                if entry.name in {"target", ".git"}:
                    continue
                if entry.is_symlink():
                    raise RuntimeError(f"symlink forbidden in tools/oasis7-ci: {entry}")
                dst_entry = clean_src / entry.name
                if entry.is_dir():
                    shutil.copytree(entry, dst_entry, symlinks=True)
                else:
                    shutil.copy2(entry, dst_entry, follow_symlinks=False)
            package_frozen_rust_bundle(
                clean_src,
                staged_bundle,
                ci_version=ci_ver,
                measure_host_binary=True,
                overwrite=True,
            )
    res = resolve_or_bootstrap_binary(
        staged_bundle,
        cache_root=cache_root,
        max_bootstrap_seconds=budget,
        verify_manifest_bin_sha=True,
    )
    return res.binary_path


def _resolve_frozen_binary(
    repo_root: Path,
    *,
    binary_path: Path | None = None,
    cache_root: Path | None = None,
    prebuilt_bin_dir: Path | None = Path("/opt/oasis7-ci"),
    prefer_candidate_source: bool = False,
) -> Path:
    if binary_path is not None:
        return binary_path.resolve()
    eff_cache = cache_root or (Path(tempfile.gettempdir()) / "oasis7-ci-plan-bridge-cache")
    eff_cache.mkdir(parents=True, exist_ok=True)
    if prefer_candidate_source:
        debug_bin = repo_root / "tools" / "oasis7-ci" / "target" / "debug" / "oasis7-ci"
        if debug_bin.is_file() and not debug_bin.is_symlink() and os.access(debug_bin, os.X_OK):
            return debug_bin.resolve()
        return _build_candidate_tool_binary(repo_root, eff_cache)

    bundle_dir = repo_root / "third_party" / "oasis7-ci"
    eff_prebuilt = prebuilt_bin_dir if (prebuilt_bin_dir is not None and prebuilt_bin_dir.is_dir()) else None
    budget = _bootstrap_budget_seconds(30.0)
    if (bundle_dir / "RELEASE_MANIFEST.json").is_file():
        try:
            res = resolve_or_bootstrap_binary(
                bundle_dir,
                cache_root=eff_cache,
                prebuilt_bin_dir=eff_prebuilt,
                max_bootstrap_seconds=budget,
                verify_manifest_bin_sha=True,
            )
            return res.binary_path
        except Exception:
            pass
    return _build_candidate_tool_binary(repo_root, eff_cache)


def _parse_github_outputs_txt(raw_text: str) -> dict[str, str]:
    parsed: dict[str, str] = {}
    for line in raw_text.splitlines():
        if "=" in line:
            k, v = line.split("=", 1)
            parsed[k] = v
    return parsed


def run_live_plan_for_diff(
    repo_root: Path | str,
    *,
    base_ref: str | None = None,
    head_ref: str = "HEAD",
    tested_ref: str | None = None,
    policy_ref: str | None = None,
    profile: str = "pr-fast",
    sample_id: str = "live-diff",
    flags: Mapping[str, bool] | None = None,
    binary_path: Path | None = None,
    cache_root: Path | None = None,
    include_selection_projection: bool = False,
    output_selection_path: Path | None = None,
    github_output_path: Path | None = None,
    prefer_candidate_source: bool = False,
) -> dict[str, Any]:
    """Execute `oasis7-ci plan` on a live `(base_ref, head_ref)` diff or full profile."""
    root = Path(repo_root)
    if root.is_symlink():
        raise ValueError(f"repo_root must not be a symlink: {root}")
    root = root.resolve()
    is_full_profile = profile in {"periodic-full", "candidate-full"}
    eff_policy_ref = policy_ref or base_ref or head_ref

    if is_full_profile:
        changed_paths: list[str] = []
    else:
        if not base_ref:
            return {
                "failure_reason": "base_ref is required for fast profiles",
                "sample_id": sample_id,
                "status": "incomplete_coverage",
            }
        changed_paths, diff_err = _changed_paths_from_git(root, base_ref, head_ref)
        if diff_err is not None:
            return {
                "failure_reason": diff_err,
                "sample_id": sample_id,
                "status": "incomplete_coverage",
            }

    wants_proj = (
        include_selection_projection
        or output_selection_path is not None
        or github_output_path is not None
    )
    req_toml = build_live_plan_request_toml(
        root,
        policy_ref=eff_policy_ref,
        changed_files=changed_paths,
        sample_id=sample_id,
        profile=profile,
        flags=flags,
        base_ref=base_ref,
        head_ref=head_ref,
        tested_ref=tested_ref or head_ref,
        include_projection=wants_proj,
    )
    bin_file = _resolve_frozen_binary(
        root,
        binary_path=binary_path,
        cache_root=cache_root,
        prefer_candidate_source=prefer_candidate_source or wants_proj,
    )

    with tempfile.TemporaryDirectory(prefix="oasis7-ci-live-plan-") as tmp_str:
        tmp_dir = Path(tmp_str)
        req_path = tmp_dir / "plan_request.toml"
        req_path.write_text(req_toml, encoding="utf-8")
        sel_file = output_selection_path or (tmp_dir / "selection.json")
        gh_file = github_output_path or (tmp_dir / "selection-outputs.txt")
        cmd = [str(bin_file), "plan", "--input", str(req_path), "--json"]
        if wants_proj:
            cmd.extend(["--output-selection", str(sel_file), "--github-output", str(gh_file)])
        proc = subprocess.run(
            cmd,
            capture_output=True,
            text=True,
            check=False,
            timeout=60.0,
        )
        proj_payload: dict[str, Any] | None = None
        if wants_proj and proc.returncode == 0 and sel_file.is_file() and gh_file.is_file():
            raw_sel = sel_file.read_text(encoding="utf-8")
            raw_gh = gh_file.read_text(encoding="utf-8")
            proj_payload = {
                "github_outputs": _parse_github_outputs_txt(raw_gh),
                "raw_github_outputs": raw_gh,
                "raw_selection_json": raw_sel,
                "selection": json.loads(raw_sel),
            }

    if not proc.stdout.strip():
        return {
            "failure_reason": (proc.stderr or "empty stdout from oasis7-ci plan").strip(),
            "sample_id": sample_id,
            "status": "incomplete_coverage",
        }
    raw_json = json.loads(proc.stdout)
    out: dict[str, Any] = {
        "changed_paths": changed_paths,
        "normalized": normalize_replay_output(
            sample_id,
            raw_json,
            default_carrier_kind="rust-cli-v1",
        ),
        "raw_rust_plan": raw_json,
        "returncode": proc.returncode,
        "sample_id": sample_id,
    }
    if proj_payload is not None:
        out["selection_projection"] = proj_payload
    return out


def compare_selection_projection_shadow(
    v0_selection: Mapping[str, Any],
    rust_selection: Mapping[str, Any],
) -> dict[str, Any]:
    """Compare scheduling-critical invariants between v0 and Rust `selection.json` outputs."""
    mismatches: list[dict[str, Any]] = []
    v0_groups = set(v0_selection.get("groups") or ())
    rust_groups = set(rust_selection.get("groups") or ())
    missing_groups = sorted(v0_groups - rust_groups)
    if missing_groups:
        mismatches.append({"field": "groups", "missing": missing_groups})

    v0_pkgs = set(v0_selection.get("oasis7_required_packages") or ())
    rust_pkgs = set(rust_selection.get("oasis7_required_packages") or ())
    missing_pkgs = sorted(v0_pkgs - rust_pkgs)
    if missing_pkgs:
        mismatches.append({"field": "oasis7_required_packages", "missing": missing_pkgs})

    v0_wasm = set(v0_selection.get("oasis7_required_wasm_packages") or ())
    rust_wasm = set(rust_selection.get("oasis7_required_wasm_packages") or ())
    missing_wasm = sorted(v0_wasm - rust_wasm)
    if missing_wasm:
        mismatches.append({"field": "oasis7_required_wasm_packages", "missing": missing_wasm})

    v0_sup = set(v0_selection.get("workspace_support_profiles") or ())
    rust_sup = set(rust_selection.get("workspace_support_profiles") or ())
    missing_sup = sorted(v0_sup - rust_sup)
    if missing_sup:
        mismatches.append({"field": "workspace_support_profiles", "missing": missing_sup})

    for exact_key in ("execution_profile", "fast_plan_version", "check_inventory_version", "source_sha", "tested_sha", "policy_sha"):
        if v0_selection.get(exact_key) != rust_selection.get(exact_key):
            mismatches.append(
                {
                    "field": exact_key,
                    "rust": rust_selection.get(exact_key),
                    "v0": v0_selection.get(exact_key),
                }
            )

    v0_ord_c = v0_selection.get("ordinary_execution_contract")
    rust_ord_c = rust_selection.get("ordinary_execution_contract")
    if isinstance(v0_ord_c, Mapping) and isinstance(rust_ord_c, Mapping):
        if v0_ord_c.get("candidate_container_eligible") is False and rust_ord_c.get("candidate_container_eligible") is not False:
            mismatches.append(
                {
                    "field": "ordinary_execution_contract.candidate_container_eligible",
                    "rust": rust_ord_c.get("candidate_container_eligible"),
                    "v0": False,
                }
            )

    return {
        "mismatches": mismatches,
        "parity_passed": len(mismatches) == 0,
        "rust_group_count": len(rust_groups),
        "rust_scope": rust_selection.get("scope"),
        "v0_group_count": len(v0_groups),
        "v0_scope": v0_selection.get("scope"),
    }


def run_rolling_shadow_plan_audit(
    repo_root: Path | str,
    *,
    count: int = 10,
    flags: Mapping[str, bool] | None = None,
    binary_path: Path | None = None,
    baseline_binary_path: Path | None = None,
    baseline_carrier: str = "rust-cli-v1",
    cache_root: Path | None = None,
) -> dict[str, Any]:
    """Run `oasis7-ci plan` across recent first-parent merged PRs and reconcile against stable baseline.

    Defaults `baseline_carrier` to `"rust-cli-v1"` (reconciling against frozen `third_party/oasis7-ci`
    `v1.0.0` without calling `scripts/plan-rust-required-scope.py`); also accepts `"python-v0"` or `"auto"`.
    """
    if baseline_carrier not in {"rust-cli-v1", "python-v0", "auto"}:
        raise ValueError(f"unsupported baseline_carrier: {baseline_carrier!r}")
    root = Path(repo_root)
    if root.is_symlink():
        raise ValueError(f"repo_root must not be a symlink: {root}")
    root = root.resolve()

    cand_bin = _resolve_frozen_binary(
        root,
        binary_path=binary_path,
        cache_root=cache_root,
        prefer_candidate_source=(binary_path is None),
    )
    planner_script = root / "scripts" / "plan-rust-required-scope.py"
    eff_baseline_carrier = baseline_carrier
    if eff_baseline_carrier == "auto":
        eff_baseline_carrier = (
            "rust-cli-v1"
            if (root / "third_party" / "oasis7-ci" / "RELEASE_MANIFEST.json").is_file() or not planner_script.is_file()
            else "python-v0"
        )
    if eff_baseline_carrier == "python-v0" and not planner_script.is_file():
        raise FileNotFoundError(f"missing legacy python-v0 planner script: {planner_script}")

    base_rust_bin: Path | None = None
    if eff_baseline_carrier == "rust-cli-v1":
        base_rust_bin = _resolve_frozen_binary(
            root,
            binary_path=baseline_binary_path,
            cache_root=cache_root,
            prefer_candidate_source=False,
        )

    rolling = extract_rolling_corpus(root, count=count, first_parent_all=True)

    t0 = time.monotonic()
    sample_rows: list[dict[str, Any]] = []
    evaluated: list[dict[str, Any]] = []

    for sample in rolling["samples"]:
        sid = str(sample["sample_id"])
        if not sample.get("preserved_material_complete"):
            sample_rows.append(audit_sample(sample, None, None))
            continue
        res = run_live_plan_for_diff(
            root,
            base_ref=sample["base_sha"],
            head_ref=sample["head_sha"],
            policy_ref="HEAD",
            profile=sample["profile"],
            sample_id=sid,
            flags=flags,
            binary_path=cand_bin,
        )
        cand_norm = res.get("normalized")
        if eff_baseline_carrier == "rust-cli-v1":
            assert base_rust_bin is not None
            base_res = run_live_plan_for_diff(
                root,
                base_ref=sample["base_sha"],
                head_ref=sample["head_sha"],
                policy_ref="HEAD",
                profile=sample["profile"],
                sample_id=sid,
                flags=flags,
                binary_path=base_rust_bin,
            )
            base_norm = base_res.get("normalized") or {}
        else:
            v0_raw = _invoke_v0_planner(
                planner_script,
                root,
                base_ref=sample["base_sha"],
                head_ref=sample["head_sha"],
                policy_ref="HEAD",
                profile=sample["profile"],
            )
            base_norm = normalize_v0_planner_output(sid, v0_raw)

        aud_row = audit_sample(sample, base_norm, cand_norm)
        sample_rows.append(aud_row)
        evaluated.append(
            {
                "audit_status": aud_row["status"],
                "baseline_carrier": eff_baseline_carrier,
                "baseline_scope": base_norm.get("scope") if isinstance(base_norm, Mapping) else None,
                "candidate_scope": cand_norm.get("scope") if isinstance(cand_norm, Mapping) else None,
                "candidate_status": cand_norm.get("status") if isinstance(cand_norm, Mapping) else "incomplete_coverage",
                "changed_path_count": len(sample["changed_paths"]),
                "regressions": aud_row.get("regressions", []),
                "rollout_flags": (res.get("raw_rust_plan") or {}).get("rollout_flags"),
                "sample_id": sid,
            }
        )

    elapsed = time.monotonic() - t0
    corpus_audit = audit_corpus(sample_rows, offline_replay_seconds=elapsed)
    all_planned = all(item["candidate_status"] in ("ok", "rejected") for item in evaluated)
    return {
        "all_samples_planned": all_planned and rolling["incomplete_coverage_count"] == 0,
        "baseline_carrier": eff_baseline_carrier,
        "elapsed_seconds": round(elapsed, 6),
        "evaluated_count": len(evaluated),
        "incomplete_coverage_count": rolling["incomplete_coverage_count"],
        "obligation_audit": corpus_audit,
        "obligation_gate_passed": bool(corpus_audit.get("gate_passed") is True),
        "requested_count": count,
        "samples": evaluated,
        "schema_version": 1,
    }


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)

    p_diff = sub.add_parser("plan-diff", help="Run oasis7-ci plan on a live git diff.")
    p_diff.add_argument("--repo-root", type=Path, default=Path.cwd())
    p_diff.add_argument("--base-ref", default=None)
    p_diff.add_argument("--head-ref", default="HEAD")
    p_diff.add_argument("--tested-ref", default=None)
    p_diff.add_argument("--policy-ref", default=None)
    p_diff.add_argument("--profile", default="pr-fast")
    p_diff.add_argument("--include-projection", action="store_true")
    p_diff.add_argument("--output-selection", type=Path, default=None)
    p_diff.add_argument("--github-output", type=Path, default=None)
    p_diff.add_argument("--output", type=Path, default=None)

    p_roll = sub.add_parser("rolling-shadow", help="Run oasis7-ci plan across recent first-parent merged PRs.")
    p_roll.add_argument("--repo-root", type=Path, default=Path.cwd())
    p_roll.add_argument("--count", type=int, default=10)
    p_roll.add_argument("--baseline-carrier", choices=("rust-cli-v1", "python-v0", "auto"), default="rust-cli-v1")
    p_roll.add_argument("--output", type=Path, default=None)

    args = parser.parse_args(list(argv) if argv is not None else None)
    if args.command == "plan-diff":
        out = run_live_plan_for_diff(
            args.repo_root,
            base_ref=args.base_ref,
            head_ref=args.head_ref,
            tested_ref=args.tested_ref,
            policy_ref=args.policy_ref,
            profile=args.profile,
            include_selection_projection=args.include_projection,
            output_selection_path=args.output_selection,
            github_output_path=args.github_output,
        )
    else:
        out = run_rolling_shadow_plan_audit(
            args.repo_root,
            count=args.count,
            baseline_carrier=args.baseline_carrier,
        )

    encoded = json.dumps(out, sort_keys=True, indent=2) + "\n"
    if args.output is not None:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(encoded, encoding="utf-8")
    else:
        sys.stdout.write(encoded)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
