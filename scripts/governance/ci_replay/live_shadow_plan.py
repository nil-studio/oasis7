#!/usr/bin/env python3
"""Live repository Git-diff -> `oasis7-ci plan` & Rolling-PR shadow diff bridge (`Sub-3b` Dark).

Builds `plan_request.toml` dynamically from trusted `policy_ref` Git blobs (root `Cargo.toml`,
member `[package.metadata.ci]` manifests, and `scripts/ci-required-scope.json`) without any
hardcoded workspace business crate literals, invokes frozen `oasis7-ci plan` with all three
`Sub-3b` rollout flags defaulting to `false` (or read from `ci/policy.toml`), and audits
obligations against `plan-rust-required-scope.py` in read-only shadow mode.
"""

from __future__ import annotations

import argparse
from collections.abc import Mapping, Sequence
import hashlib
import json
from pathlib import Path
import re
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


def _run_git(repo_root: Path, *args: str) -> subprocess.CompletedProcess[bytes]:
    return subprocess.run(
        ["git", "-C", str(repo_root), *args],
        capture_output=True,
        check=False,
        timeout=30.0,
    )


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
    return {
        key: bool(ff.get(key) is True)
        for key in defaults
    }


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
                if (
                    f'"{m_dir}/' in content
                    or f"/{m_dir}/" in content
                    or f"../{leaf}/" in content
                ):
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


def _has_rust_test_policy_diff(
    repo_root: Path,
    base_ref: str | None,
    head_ref: str | None,
    changed_paths: Sequence[str],
    member_path_by_pkg: Mapping[str, str],
    vendor_patches: Mapping[str, Mapping[str, Any]],
) -> bool:
    if not base_ref or not head_ref:
        return False
    valid_prefixes = tuple(f"{p.rstrip('/')}/" for p in member_path_by_pkg.values()) + tuple(
        f"{str(vp.get('path_prefix', '')).rstrip('/')}/"
        for vp in vendor_patches.values()
        if vp.get("path_prefix")
    )
    if not valid_prefixes:
        return False
    rs_paths = [p for p in changed_paths if p.endswith(".rs") and p.startswith(valid_prefixes)]
    for rel_path in rs_paths:
        before = _git_blob_text(repo_root, base_ref, rel_path) or ""
        after = _git_blob_text(repo_root, head_ref, rel_path) or ""
        if before == after:
            continue
        sig_before, cfg_before = _rust_test_policy_signature(before)
        sig_after, cfg_after = _rust_test_policy_signature(after)
        if sig_before != sig_after or cfg_before or cfg_after:
            return True
    return False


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
    inferred_test_policy = any(
        p in {"Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "scripts/ci-required-scope.json", "scripts/plan-rust-required-scope.py", "scripts/ci-test-artifacts.py", "scripts/ci-tests.sh"}
        or p.endswith("/Cargo.toml")
        or p.startswith(".github/workflows/")
        for p in clean_changed
    ) or _has_rust_test_policy_diff(
        root,
        base_ref,
        head_ref,
        clean_changed,
        member_path_by_pkg,
        vendor_patches,
    )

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
        'global_full_trigger_globs = ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml"]',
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
                g_items = [str(g) for g in prof_globs if isinstance(g, str) and g not in {"Cargo.toml", "Cargo.lock", "rust-toolchain.toml"}]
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

    return "\n".join(lines) + "\n"


def _resolve_frozen_binary(
    repo_root: Path,
    *,
    binary_path: Path | None = None,
    cache_root: Path | None = None,
    prebuilt_bin_dir: Path | None = Path("/opt/oasis7-ci"),
) -> Path:
    if binary_path is not None:
        return binary_path.resolve()
    bundle_dir = repo_root / "third_party" / "oasis7-ci"
    eff_cache = cache_root or (Path(tempfile.gettempdir()) / "oasis7-ci-plan-bridge-cache")
    eff_prebuilt = prebuilt_bin_dir if (prebuilt_bin_dir is not None and prebuilt_bin_dir.is_dir()) else None
    if (bundle_dir / "RELEASE_MANIFEST.json").is_file():
        try:
            res = resolve_or_bootstrap_binary(
                bundle_dir,
                cache_root=eff_cache,
                prebuilt_bin_dir=eff_prebuilt,
                max_bootstrap_seconds=30.0,
                verify_manifest_bin_sha=True,
            )
            return res.binary_path
        except Exception:
            pass
    staged_bundle = eff_cache / "staged_bundle"
    if not (staged_bundle / "RELEASE_MANIFEST.json").is_file():
        tool_src = repo_root / "tools" / "oasis7-ci"
        ci_ver = str(
            tomllib.loads((tool_src / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
        )
        with tempfile.TemporaryDirectory(prefix="oasis7-ci-clean-src-") as clean_tmp:
            import shutil as _shutil
            clean_src = Path(clean_tmp) / "oasis7-ci"
            clean_src.mkdir(parents=True, exist_ok=True)
            for entry in sorted(tool_src.iterdir(), key=lambda p: p.name):
                if entry.name in {"target", ".git"}:
                    continue
                if entry.is_symlink():
                    raise RuntimeError(f"symlink forbidden in tools/oasis7-ci: {entry}")
                dst_entry = clean_src / entry.name
                if entry.is_dir():
                    _shutil.copytree(entry, dst_entry, symlinks=True)
                else:
                    _shutil.copy2(entry, dst_entry, follow_symlinks=False)
            package_frozen_rust_bundle(
                clean_src,
                staged_bundle,
                ci_version=ci_ver,
                measure_host_binary=True,
                overwrite=True,
            )
    res = resolve_or_bootstrap_binary(
        staged_bundle,
        cache_root=eff_cache,
        max_bootstrap_seconds=30.0,
        verify_manifest_bin_sha=True,
    )
    return res.binary_path


def run_live_plan_for_diff(
    repo_root: Path | str,
    *,
    base_ref: str,
    head_ref: str,
    policy_ref: str | None = None,
    profile: str = "pr-fast",
    sample_id: str = "live-diff",
    flags: Mapping[str, bool] | None = None,
    binary_path: Path | None = None,
    cache_root: Path | None = None,
) -> dict[str, Any]:
    """Execute `oasis7-ci plan` on a live `(base_ref, head_ref)` git diff."""
    root = Path(repo_root)
    if root.is_symlink():
        raise ValueError(f"repo_root must not be a symlink: {root}")
    root = root.resolve()
    eff_policy_ref = policy_ref or base_ref

    changed_paths, diff_err = _changed_paths_from_git(root, base_ref, head_ref)
    if diff_err is not None:
        return {
            "failure_reason": diff_err,
            "sample_id": sample_id,
            "status": "incomplete_coverage",
        }

    req_toml = build_live_plan_request_toml(
        root,
        policy_ref=eff_policy_ref,
        changed_files=changed_paths,
        sample_id=sample_id,
        profile=profile,
        flags=flags,
        base_ref=base_ref,
        head_ref=head_ref,
    )
    bin_file = _resolve_frozen_binary(root, binary_path=binary_path, cache_root=cache_root)

    with tempfile.TemporaryDirectory(prefix="oasis7-ci-live-plan-") as tmp_str:
        req_path = Path(tmp_str) / "plan_request.toml"
        req_path.write_text(req_toml, encoding="utf-8")
        proc = subprocess.run(
            [str(bin_file), "plan", "--input", str(req_path), "--json"],
            capture_output=True,
            text=True,
            check=False,
            timeout=60.0,
        )
    if not proc.stdout.strip():
        return {
            "failure_reason": (proc.stderr or "empty stdout from oasis7-ci plan").strip(),
            "sample_id": sample_id,
            "status": "incomplete_coverage",
        }
    raw_json = json.loads(proc.stdout)
    return {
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


def run_rolling_shadow_plan_audit(
    repo_root: Path | str,
    *,
    count: int = 10,
    flags: Mapping[str, bool] | None = None,
    binary_path: Path | None = None,
    cache_root: Path | None = None,
) -> dict[str, Any]:
    """Run `oasis7-ci plan` across the latest `count` first-parent merged PRs and verify valid outputs."""
    root = Path(repo_root)
    if root.is_symlink():
        raise ValueError(f"repo_root must not be a symlink: {root}")
    root = root.resolve()
    bin_file = _resolve_frozen_binary(root, binary_path=binary_path, cache_root=cache_root)
    rolling = extract_rolling_corpus(root, count=count, first_parent_all=True)

    t0 = time.monotonic()
    planner_script = root / "scripts" / "plan-rust-required-scope.py"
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
            binary_path=bin_file,
        )
        cand_norm = res.get("normalized")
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
                "baseline_scope": base_norm.get("scope"),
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
    p_diff.add_argument("--base-ref", required=True)
    p_diff.add_argument("--head-ref", default="HEAD")
    p_diff.add_argument("--policy-ref", default=None)
    p_diff.add_argument("--profile", default="pr-fast")
    p_diff.add_argument("--output", type=Path, default=None)

    p_roll = sub.add_parser("rolling-shadow", help="Run oasis7-ci plan across recent first-parent merged PRs.")
    p_roll.add_argument("--repo-root", type=Path, default=Path.cwd())
    p_roll.add_argument("--count", type=int, default=10)
    p_roll.add_argument("--output", type=Path, default=None)

    args = parser.parse_args(list(argv) if argv is not None else None)
    if args.command == "plan-diff":
        out = run_live_plan_for_diff(
            args.repo_root,
            base_ref=args.base_ref,
            head_ref=args.head_ref,
            policy_ref=args.policy_ref,
            profile=args.profile,
        )
    else:
        out = run_rolling_shadow_plan_audit(args.repo_root, count=args.count)

    encoded = json.dumps(out, sort_keys=True, indent=2) + "\n"
    if args.output is not None:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(encoded, encoding="utf-8")
    else:
        sys.stdout.write(encoded)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
