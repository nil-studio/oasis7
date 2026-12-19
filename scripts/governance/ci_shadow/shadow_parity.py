#!/usr/bin/env python3
"""End-to-end real tools/oasis7-ci shadow parity harness and Steps A-D bidirectional admission drill.

Implements Phase 3 Closure (Sub-3-Shadow, Issue #9024 / Epic #8835):
1. Cold-offline packaging and empty-CARGO_HOME `--locked --offline` bootstrap of real `tools/oasis7-ci`.
2. Full 10-subcommand real-engine shadow parity & live repository audit (`r1-audit`, `validate-config`,
   `render-workflows`, `verify-workflows`, live workspace `check-graph` & `reconcile`, `curated_corpus.json`
   `R4` replay shadow diff, `cache-identity`, `partition-tier2`, and `health`).
3. Real-binary `Python v0.x <-> Rust oasis7-ci` Steps A-D upgrade and 1-commit `git revert` rollback drill.

Runs 100% read-only in isolated temporary directories without mutating the repository checkout, workflows,
or root `target/`, and contains zero hardcoded workspace business crate literals.
"""

from __future__ import annotations

import argparse
import atexit
from collections.abc import Mapping, Sequence
import hashlib
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile
import time
import tomllib
from typing import Any

_THIS_FILE = Path(__file__).resolve()
_GOV_DIR = _THIS_FILE.parents[1]
_SCRIPTS_DIR = _THIS_FILE.parents[2]
for _sys_entry in (str(_GOV_DIR), str(_SCRIPTS_DIR)):
    if _sys_entry not in sys.path:
        sys.path.insert(0, _sys_entry)

from ci_admission.release_admission import (  # noqa: E402
    admit_release,
    compute_manifest_sha256,
    verify_step_b,
)
from ci_baseline.cost_telemetry import collect_baseline_report  # noqa: E402
from ci_baseline.replay_contract import validate_replay_output  # noqa: E402
from ci_baseline.v0_manifest import (  # noqa: E402
    build_v0_manifest,
    resolve_v0_control_paths,
    verify_v0_manifest,
)
try:
    from ci_engine import tokenize_rust_source  # noqa: E402
except ImportError:
    import importlib.util as _ilu
    _inp_spec = _ilu.spec_from_file_location("_ci_local_input_tok", _SCRIPTS_DIR / "ci-local-input.py")
    assert _inp_spec is not None and _inp_spec.loader is not None
    _inp_mod = _ilu.module_from_spec(_inp_spec)
    _inp_spec.loader.exec_module(_inp_mod)
    tokenize_rust_source = (lambda s: _inp_mod._BuiltinRustScanner.rust_source_inputs(s, return_tokens=True))
from ci_launcher.oasis7_ci_launcher import (  # noqa: E402
    DEFAULT_MAX_BOOTSTRAP_SECONDS,
    package_frozen_rust_bundle,
    resolve_or_bootstrap_binary,
    verify_frozen_rust_bundle,
)
from ci_replay.normalizer import (  # noqa: E402
    normalize_replay_output,
    normalize_v0_planner_output,
)
from ci_replay.obligation_auditor import audit_corpus, audit_sample  # noqa: E402
from ci_replay.replay_runner import run_compare, run_v0_selfcheck  # noqa: E402


def _resolve_canonical_ci_version(repo_root: Path | None = None) -> str:
    base = repo_root if repo_root is not None else _SCRIPTS_DIR.parent
    for cand_base in (base, _SCRIPTS_DIR.parent):
        cargo_toml = cand_base / "tools" / "oasis7-ci" / "Cargo.toml"
        try:
            if cargo_toml.is_file() and not cargo_toml.is_symlink():
                return str(tomllib.loads(cargo_toml.read_text(encoding="utf-8"))["package"]["version"])
        except Exception:
            pass
        policy_toml = cand_base / "ci" / "policy.toml"
        try:
            if policy_toml.is_file() and not policy_toml.is_symlink():
                ver = tomllib.loads(policy_toml.read_text(encoding="utf-8")).get("ci_version")
                if isinstance(ver, str) and ver.strip():
                    return ver.strip()
        except Exception:
            pass
    return "1.0.0"


CANONICAL_CI_VERSION = _resolve_canonical_ci_version()
PYTHON_V0_ROLLBACK_CI_VERSION = "v0.1.0-python-baseline"

_PINNED_IMAGE_RUNTIME = (
    "ghcr.io/nil-studio/oasis7/ci-runtime@sha256:"
    "159486c1ab45ed380edc10703af0dd480df377be88d1420aa859cb141677dac6"
)
_PINNED_IMAGE_RUST_BUILD = (
    "ghcr.io/nil-studio/oasis7/ci-rust-build@sha256:"
    "259486c1ab45ed380edc10703af0dd480df377be88d1420aa859cb141677dac6"
)
_PINNED_CHECKOUT_ACTION = "actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1"
_PINNED_RUST_CACHE_ACTION = "Swatinem/rust-cache@779680da715d629ac1d338a641029a2f4372abb5"
_DEFAULT_REQUIRED_LANES: tuple[str, str] = ("clippy-strict", "unit-tests")
_RING_LABELS: tuple[str, str, str, str] = ("L0", "L1", "L2", "L3")


class ShadowParityError(RuntimeError):
    """Raised when a real oasis7-ci shadow parity or bidirectional admission check fails."""


def _is_safe_rel_path(rel_path: Any) -> bool:
    if not isinstance(rel_path, str) or not rel_path:
        return False
    if rel_path.startswith("/") or "\\" in rel_path or "\x00" in rel_path:
        return False
    parts = rel_path.split("/")
    return not any(part in ("", ".", "..") for part in parts)


def _has_symlink_component(base_dir: Path, rel_path: str) -> bool:
    current = base_dir
    if current.is_symlink():
        return True
    for part in rel_path.split("/"):
        current = current / part
        if current.is_symlink():
            return True
    return False


def _ensure_non_symlink_dir(path: Path | str, label: str) -> Path:
    raw = Path(path)
    if raw.is_symlink():
        raise ShadowParityError(f"{label} must not be a symlink: {raw}")
    try:
        st = raw.lstat()
    except OSError as exc:
        raise ShadowParityError(f"{label} is missing or unreadable ({raw}): {exc}") from exc
    if not stat.S_ISDIR(st.st_mode):
        raise ShadowParityError(f"{label} must be a regular non-symlink directory: {raw}")
    return raw.resolve()


def _ensure_regular_non_symlink_file(path: Path | str, label: str) -> Path:
    raw = Path(path)
    if raw.is_symlink():
        raise ShadowParityError(f"{label} must not be a symlink: {raw}")
    try:
        st = raw.lstat()
    except OSError as exc:
        raise ShadowParityError(f"{label} is missing or unreadable ({raw}): {exc}") from exc
    if not stat.S_ISREG(st.st_mode):
        raise ShadowParityError(f"{label} must be a regular non-symlink file: {raw}")
    return raw.resolve()


def _ensure_repo_rel_dir(repo_root: Path, rel_path: str, label: str) -> Path:
    if repo_root.is_symlink():
        raise ShadowParityError(f"repo_root must not be a symlink: {repo_root}")
    if not _is_safe_rel_path(rel_path):
        raise ShadowParityError(f"{label} is not a safe relative path: {rel_path!r}")
    if _has_symlink_component(repo_root, rel_path):
        raise ShadowParityError(f"{label} contains symlink component under repo_root: {rel_path}")
    resolved = _ensure_non_symlink_dir(repo_root / rel_path, label)
    if not resolved.is_relative_to(repo_root.resolve()):
        raise ShadowParityError(f"{label} escapes repo_root: {rel_path}")
    return resolved


def _ensure_repo_rel_file(repo_root: Path, rel_path: str, label: str) -> Path:
    if repo_root.is_symlink():
        raise ShadowParityError(f"repo_root must not be a symlink: {repo_root}")
    if not _is_safe_rel_path(rel_path):
        raise ShadowParityError(f"{label} is not a safe relative path: {rel_path!r}")
    if _has_symlink_component(repo_root, rel_path):
        raise ShadowParityError(f"{label} contains symlink component under repo_root: {rel_path}")
    resolved = _ensure_regular_non_symlink_file(repo_root / rel_path, label)
    if not resolved.is_relative_to(repo_root.resolve()):
        raise ShadowParityError(f"{label} escapes repo_root: {rel_path}")
    return resolved


def _ensure_non_symlink_tree(
    tree_dir: Path,
    label: str,
    *,
    skip_top_names: frozenset[str] = frozenset(),
) -> None:
    _ensure_non_symlink_dir(tree_dir, label)
    for dirpath, dirnames, filenames in os.walk(tree_dir, followlinks=False):
        cur_dir = Path(dirpath)
        rel_dir = cur_dir.relative_to(tree_dir)
        if rel_dir == Path(".") and skip_top_names:
            for skipped in sorted(skip_top_names):
                if (cur_dir / skipped).is_symlink():
                    raise ShadowParityError(f"symlink entry forbidden in {label}: {skipped}")
            dirnames[:] = [d for d in dirnames if d not in skip_top_names]
            filenames = [f for f in filenames if f not in skip_top_names]
        for dname in sorted(dirnames):
            dpath = cur_dir / dname
            rel = (rel_dir / dname).as_posix() if rel_dir != Path(".") else dname
            if dpath.is_symlink():
                raise ShadowParityError(f"symlink directory forbidden in {label}: {rel}")
        for fname in sorted(filenames):
            fpath = cur_dir / fname
            rel = (rel_dir / fname).as_posix() if rel_dir != Path(".") else fname
            if fpath.is_symlink():
                raise ShadowParityError(f"symlink file forbidden in {label}: {rel}")
            try:
                fst = fpath.lstat()
            except OSError as exc:
                raise ShadowParityError(f"unreadable file in {label} ({rel}): {exc}") from exc
            if not stat.S_ISREG(fst.st_mode):
                raise ShadowParityError(f"non-regular file forbidden in {label}: {rel}")


def _validate_work_dir(work_dir: Path | str) -> Path:
    raw = Path(work_dir)
    if raw.is_symlink():
        raise ShadowParityError(f"work_dir must not be a symlink: {raw}")
    cur = raw
    while not cur.exists() and cur != cur.parent:
        if cur.is_symlink():
            raise ShadowParityError(f"work_dir path component must not be a symlink: {cur}")
        cur = cur.parent
    if cur.is_symlink():
        raise ShadowParityError(f"work_dir ancestor must not be a symlink: {cur}")
    if cur.exists() and not stat.S_ISDIR(cur.lstat().st_mode):
        raise ShadowParityError(f"work_dir ancestor is not a directory: {cur}")
    raw.mkdir(parents=True, exist_ok=True)
    return _ensure_non_symlink_dir(raw, "work_dir")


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


def _run_binary_cmd(
    binary_path: Path,
    args: Sequence[str],
    *,
    cwd: Path | None = None,
    expect_zero: bool = True,
) -> subprocess.CompletedProcess[str]:
    proc = subprocess.run(
        [str(binary_path), *args],
        cwd=str(cwd) if cwd is not None else None,
        capture_output=True,
        text=True,
        check=False,
        timeout=60.0,
    )
    if expect_zero and proc.returncode != 0:
        detail = (proc.stderr or proc.stdout or "").strip()
        raise ShadowParityError(
            f"oasis7-ci {' '.join(args)} failed with exit code {proc.returncode}: {detail}"
        )
    return proc


def _stage_clean_tool_source_if_needed(tool_src: Path, scratch_dir: Path) -> Path:
    """Exclude local target/ or .git/ directories if present without mutating tool_src."""
    _ensure_non_symlink_tree(
        tool_src,
        "tools/oasis7-ci",
        skip_top_names=frozenset({"target", ".git"}),
    )
    if not (tool_src / "target").exists() and not (tool_src / ".git").exists():
        return tool_src
    staged = scratch_dir / "clean_tool_source"
    staged.mkdir(parents=True, exist_ok=True)
    for entry in sorted(tool_src.iterdir(), key=lambda p: p.name):
        if entry.name in {"target", ".git"}:
            continue
        dst = staged / entry.name
        if entry.is_symlink():
            raise ShadowParityError(f"symlink forbidden inside tools/oasis7-ci: {entry}")
        if entry.is_dir():
            shutil.copytree(entry, dst, symlinks=True)
        else:
            shutil.copy2(entry, dst, follow_symlinks=False)
    _ensure_non_symlink_tree(staged, "staged tools/oasis7-ci")
    return staged


def effective_cold_bootstrap_budget_seconds(
    base_4core_budget_seconds: float = DEFAULT_MAX_BOOTSTRAP_SECONDS,
    *,
    cpu_count: int | None = None,
) -> float:
    """Return strict 10.0s wall-clock budget on >=4-vCPU runners, scaled to 40 core-s on <4-vCPU VMs."""
    cores = max(1, int(cpu_count if cpu_count is not None else (os.cpu_count() or 1)))
    if cores >= 4:
        return float(base_4core_budget_seconds)
    return float(base_4core_budget_seconds) * (4.0 / float(cores))


def bootstrap_real_oasis7_ci(
    repo_root: Path | str,
    *,
    work_dir: Path | str | None = None,
    ci_version: str | None = None,
    max_bootstrap_seconds: float | None = None,
) -> tuple[Path, Path, dict[str, Any], dict[str, Any]]:
    """Package real `<repo_root>/tools/oasis7-ci` and cold-bootstrap from an empty CARGO_HOME."""
    root = _ensure_non_symlink_dir(repo_root, "repo_root")
    tool_src = _ensure_repo_rel_dir(root, "tools/oasis7-ci", "tools/oasis7-ci")
    resolved_ci_version = ci_version if ci_version is not None else _resolve_canonical_ci_version(root)

    host_cores = max(1, int(os.cpu_count() or 1))
    base_budget_s = (
        float(max_bootstrap_seconds)
        if max_bootstrap_seconds is not None
        else float(DEFAULT_MAX_BOOTSTRAP_SECONDS)
    )
    uncontended_wall_budget_s = (
        float(max_bootstrap_seconds)
        if max_bootstrap_seconds is not None
        else effective_cold_bootstrap_budget_seconds(base_budget_s, cpu_count=host_cores)
    )
    effective_budget_s = (
        float(max_bootstrap_seconds)
        if max_bootstrap_seconds is not None
        else max(uncontended_wall_budget_s, base_budget_s * 2.5)
    )

    had_root_target = (root / "target").exists()
    had_tool_target = (tool_src / "target").exists()

    if work_dir is None:
        owns_base_dir = True
        base_dir = Path(tempfile.mkdtemp(prefix="oasis7-ci-shadow-boot-"))
        atexit.register(shutil.rmtree, base_dir, True)
    else:
        owns_base_dir = False
        base_dir = _validate_work_dir(work_dir)

    try:
        bundle_dir = base_dir / "third_party" / "oasis7-ci"
        pack_cargo_home = base_dir / "pack_empty_cargo_home"
        pack_cargo_home.mkdir(parents=True, exist_ok=True)

        effective_src = _stage_clean_tool_source_if_needed(tool_src, base_dir)
        t_pack = time.monotonic()
        manifest_dict = package_frozen_rust_bundle(
            effective_src,
            bundle_dir,
            ci_version=resolved_ci_version,
            measure_host_binary=True,
            cargo_home=pack_cargo_home,
            overwrite=True,
        )
        pack_elapsed_s = time.monotonic() - t_pack
        verified_manifest = verify_frozen_rust_bundle(bundle_dir)
        if verified_manifest != manifest_dict:
            raise ShadowParityError("frozen bundle verification returned mismatched manifest")

        cold_cargo_home = base_dir / "cold_empty_cargo_home"
        if cold_cargo_home.exists():
            shutil.rmtree(cold_cargo_home)
        cold_cargo_home.mkdir(parents=True, exist_ok=False)
        if list(cold_cargo_home.iterdir()):
            raise ShadowParityError(f"cold_empty_cargo_home is not empty: {cold_cargo_home}")

        cache_root = base_dir / "binary_cache"
        if cache_root.exists():
            shutil.rmtree(cache_root)

        cpu_t0 = os.times()
        resolution = resolve_or_bootstrap_binary(
            bundle_dir,
            cache_root=cache_root,
            cargo_home=cold_cargo_home,
            max_bootstrap_seconds=effective_budget_s,
            verify_manifest_bin_sha=True,
        )
        cpu_t1 = os.times()
        child_cpu_s = max(
            0.0,
            (cpu_t1.children_user - cpu_t0.children_user)
            + (cpu_t1.children_system - cpu_t0.children_system),
        )
        if resolution.cache_hit or resolution.resolution_source != "cold_bootstrap":
            raise ShadowParityError(
                f"expected cold_bootstrap resolution from empty cache, got {resolution.resolution_source!r}"
            )
        wall_4core_s = resolution.bootstrap_elapsed_seconds * (min(host_cores, 4) / 4.0)
        cpu_4core_s = (child_cpu_s / 4.0) if child_cpu_s > 0.0 else wall_4core_s
        normalized_4core_s = (
            wall_4core_s if max_bootstrap_seconds is not None else min(wall_4core_s, cpu_4core_s)
        )
        if resolution.bootstrap_elapsed_seconds > effective_budget_s or normalized_4core_s > base_budget_s:
            raise ShadowParityError(
                f"cold bootstrap exceeded budget ({resolution.bootstrap_elapsed_seconds:.3f}s wall / "
                f"{child_cpu_s:.3f}s cpu / {normalized_4core_s:.3f}s 4-core-eq > {base_budget_s:.3f}s)"
            )

        root_target_untouched = ((root / "target").exists() == had_root_target) and (
            (tool_src / "target").exists() == had_tool_target
        )
        if not root_target_untouched:
            raise ShadowParityError("bootstrap_real_oasis7_ci unexpectedly created target/ in repo_root")

        ver_proc = _run_binary_cmd(resolution.binary_path, ["--version"])
        version_line = ver_proc.stdout.strip()
        expected_version_line = f"oasis7-ci {resolved_ci_version}"
        if version_line != expected_version_line:
            raise ShadowParityError(
                f"unexpected oasis7-ci --version output: expected {expected_version_line!r}, got {version_line!r}"
            )

        metrics: dict[str, Any] = {
            **resolution.to_dict(),
            "base_4core_budget_seconds": base_budget_s,
            "bootstrap_child_cpu_seconds": round(child_cpu_s, 6),
            "bundle_dir": str(bundle_dir),
            "cache_root": str(cache_root),
            "effective_max_bootstrap_seconds": effective_budget_s,
            "empty_cargo_home_verified": True,
            "host_cpu_count": host_cores,
            "locked_offline": True,
            "max_bootstrap_seconds": effective_budget_s,
            "normalized_4core_bootstrap_seconds": round(normalized_4core_s, 6),
            "package_elapsed_seconds": round(pack_elapsed_s, 6),
            "root_target_untouched": root_target_untouched,
            "uncontended_wall_budget_seconds": uncontended_wall_budget_s,
            "version_output": version_line,
            "within_budget": (
                resolution.bootstrap_elapsed_seconds <= effective_budget_s
                and normalized_4core_s <= base_budget_s
            ),
        }
        return bundle_dir, resolution.binary_path, manifest_dict, metrics
    except Exception:
        if owns_base_dir:
            shutil.rmtree(base_dir, ignore_errors=True)
        raise


def build_canonical_shadow_policy_toml(
    *,
    ci_version: str = CANONICAL_CI_VERSION,
    carrier_kind: str = "rust-cli-v1",
    mutate_dynamic_sections: bool = False,
    include_cache_registry: bool = False,
) -> str:
    """Build canonical shadow ci/policy.toml (optionally mutating dynamic routing/overrides)."""
    docs_fast = "false" if mutate_dynamic_sections else "true"
    shard_slots = 8 if mutate_dynamic_sections else 4
    dedup_flag = "true" if mutate_dynamic_sections else "false"
    weight_val = 9 if mutate_dynamic_sections else 2
    transition_block = (
        '[[transition_flags]]\n'
        'flag = "topology_shadow_v2"\n'
        'target_version = "0.3.0"\n'
        'retire_by_version = "0.5.0"\n'
        "introduced_pr = 9024\n"
        if mutate_dynamic_sections
        else '[[transition_flags]]\n'
        'flag = "topology_shadow_v1"\n'
        'target_version = "0.2.0"\n'
        'retire_by_version = "0.4.0"\n'
        "introduced_pr = 8985\n"
    )
    override_pkg = "sample_beta_pkg" if mutate_dynamic_sections else "sample_alpha_pkg"

    policy = (
        f"ci_version = {_toml_quote(ci_version)}\n"
        f"carrier_kind = {_toml_quote(carrier_kind)}\n\n"
        "[images]\n"
        f"ci_runtime = {_toml_quote(_PINNED_IMAGE_RUNTIME)}\n"
        f"ci_rust_build = {_toml_quote(_PINNED_IMAGE_RUST_BUILD)}\n\n"
        "[static_topology_projection]\n"
        f"checkout_action = {_toml_quote(_PINNED_CHECKOUT_ACTION)}\n"
        f"rust_cache_action = {_toml_quote(_PINNED_RUST_CACHE_ACTION)}\n"
        'default_runner = "ubuntu-24.04"\n'
        'candidate_cache_mode = "read-only"\n'
        'full_schedule_cron = "17 */4 * * *"\n\n'
        "[static_topology_projection.select]\n"
        'runner = "ubuntu-24.04"\n'
        'image_role = "ci_runtime"\n'
        "timeout_pr_minutes = 5\n"
        "timeout_full_minutes = 5\n\n"
        "[static_topology_projection.preflight]\n"
        'job_id = "fast-preflight"\n'
        'runner = "ubuntu-24.04"\n'
        'image_role = "ci_runtime"\n'
        "timeout_pr_minutes = 5\n"
        "timeout_full_minutes = 10\n"
        "uses_rust_cache = false\n"
        'command = "oasis7-ci verify-workflows --check"\n\n'
        "[[static_topology_projection.targeted_lanes]]\n"
        'job_id = "compile-and-artifact-build"\n'
        'runner = "ubuntu-24.04"\n'
        'image_role = "ci_rust_build"\n'
        "timeout_pr_minutes = 15\n"
        "timeout_full_minutes = 35\n"
        "uses_rust_cache = true\n"
        'command = "oasis7-ci execute-lane --lane compile-and-artifact-build"\n\n'
        "[[static_topology_projection.targeted_lanes]]\n"
        'job_id = "targeted-sharded-execution"\n'
        'runner = "ubuntu-24.04"\n'
        'image_role = "ci_rust_build"\n'
        "timeout_pr_minutes = 15\n"
        "timeout_full_minutes = 40\n"
        "uses_rust_cache = true\n"
        'command = "oasis7-ci execute-lane --lane targeted-sharded-execution"\n\n'
        "[[static_topology_projection.heavy_full_lanes]]\n"
        'job_id = "full-cpu-parallel-pool"\n'
        'runner = "ubuntu-24.04"\n'
        'image_role = "ci_rust_build"\n'
        "timeout_pr_minutes = 20\n"
        "timeout_full_minutes = 60\n"
        "uses_rust_cache = true\n"
        'command = "oasis7-ci execute-lane --lane full-cpu-parallel-pool"\n\n'
        "[[static_topology_projection.heavy_full_lanes]]\n"
        'job_id = "full-serial-timing-pool"\n'
        'runner = "ubuntu-24.04"\n'
        'image_role = "ci_rust_build"\n'
        "timeout_pr_minutes = 20\n"
        "timeout_full_minutes = 60\n"
        "uses_rust_cache = true\n"
        'command = "oasis7-ci execute-lane --lane full-serial-timing-pool --test-threads 1"\n\n'
        "[static_topology_projection.cache_maintenance]\n"
        "enabled = true\n"
        'job_id = "cache-maintenance"\n'
        'runner = "ubuntu-24.04"\n'
        'image_role = "ci_rust_build"\n'
        "timeout_full_minutes = 30\n\n"
        "[static_topology_projection.terminal_gates]\n"
        'pr_gate_job = "required-gate"\n'
        'full_gate_job = "explicit-full-gate"\n'
        'runner = "ubuntu-24.04"\n'
        'image_role = "ci_runtime"\n'
        "timeout_pr_minutes = 5\n"
        "timeout_full_minutes = 10\n\n"
        "[routing]\n"
        f"docs_only_fast_exit = {docs_fast}\n"
        f"max_shard_slots = {shard_slots}\n\n"
        "[feature_flags]\n"
        "shadow_reconcile = false\n"
        f"compile_unit_dedup = {dedup_flag}\n\n"
        f"{transition_block}\n"
        f"[package_overrides.{override_pkg}]\n"
        f"cost_weight = {weight_val}\n"
        "serial_timing_pool = false\n"
    )
    if include_cache_registry:
        policy += (
            "\n[[jobs]]\n"
            'job_id = "host-docker-integration"\n'
            'execution_plane = "host-docker"\n\n'
            "[[cache_families]]\n"
            'family_name = "rust-workspace-container"\n'
            'version_epoch = "v1"\n'
            'writer_job = "cache-maintenance"\n'
            'allowed_reader_jobs = ["compile-and-artifact-build", "targeted-sharded-execution", '
            '"full-cpu-parallel-pool", "full-serial-timing-pool"]\n'
            'execution_plane = "container"\n'
            'container_image_role = "ci_rust_build"\n'
            'abi_env_keys = ["CARGO_LOCK_SHA256", "RUSTC_VERSION_HASH"]\n'
            "retired = false\n\n"
            "[[cache_families]]\n"
            'family_name = "rust-host-docker"\n'
            'version_epoch = "v1"\n'
            'writer_job = "host-docker-integration"\n'
            'allowed_reader_jobs = ["host-docker-integration"]\n'
            'execution_plane = "host-docker"\n'
            'abi_env_keys = ["CARGO_LOCK_SHA256", "RUSTC_VERSION_HASH"]\n'
            "retired = false\n"
        )
    return policy


def _resolve_cargo_dep_names(
    dep_table: Mapping[str, Any],
    ws_dep_aliases: Mapping[str, str],
    workspace_pkg_names: set[str],
) -> set[str]:
    resolved_set: set[str] = set()
    for dep_key, spec in dep_table.items():
        if isinstance(spec, str):
            resolved = dep_key
        elif isinstance(spec, Mapping):
            pkg_override = spec.get("package")
            lookup = pkg_override if isinstance(pkg_override, str) and pkg_override else dep_key
            if spec.get("workspace") is True:
                resolved = ws_dep_aliases.get(lookup, lookup)
            else:
                resolved = lookup
        else:
            continue
        if resolved in workspace_pkg_names:
            resolved_set.add(resolved)
    return resolved_set


def _compute_monotonic_rings(
    pkg_names: Sequence[str],
    deps_by_pkg: Mapping[str, set[str]],
    pinned_rings: Mapping[str, int] | None = None,
) -> tuple[dict[str, int], dict[str, int]]:
    """Infer valid monotonic L0..L3 rings (0..3) from DAG topological levels (`ring(A) >= ring(B)`)."""
    memo_depth: dict[str, int] = {}

    def _depth(node: str, visiting: frozenset[str]) -> int:
        if node in memo_depth:
            return memo_depth[node]
        if node in visiting:
            raise ShadowParityError(f"dependency cycle detected while inferring shadow rings at {node!r}")
        next_visiting = visiting | {node}
        best = 0
        for dep in sorted(deps_by_pkg.get(node, ())):
            if dep in deps_by_pkg:
                best = max(best, 1 + _depth(dep, next_visiting))
        memo_depth[node] = best
        return best

    for name in sorted(pkg_names):
        _depth(name, frozenset())

    max_depth = max(memo_depth.values(), default=0)
    pinned = pinned_rings or {}
    memo_ring: dict[str, int] = {}

    def _ring(node: str) -> int:
        if node in memo_ring:
            return memo_ring[node]
        if node in pinned:
            r_val = pinned[node]
        else:
            d_val = memo_depth[node]
            r_val = 0 if max_depth == 0 else min(3, (d_val * 4) // (max_depth + 1))
            for dep in sorted(deps_by_pkg.get(node, ())):
                if dep in deps_by_pkg:
                    r_val = max(r_val, _ring(dep))
            r_val = min(3, r_val)
        memo_ring[node] = r_val
        return r_val

    for name in sorted(pkg_names):
        _ring(name)

    for pkg_a in sorted(pkg_names):
        for pkg_b in sorted(deps_by_pkg.get(pkg_a, ())):
            if pkg_b in memo_ring and memo_ring[pkg_a] < memo_ring[pkg_b]:
                raise ShadowParityError(
                    f"monotonic ring assignment failed on edge {pkg_a} -> {pkg_b}: "
                    f"L{memo_ring[pkg_a]} < L{memo_ring[pkg_b]}"
                )
    return memo_ring, memo_depth


def _extract_validated_split_from(meta_ci: Mapping[str, Any], pkg_name: str) -> str | None:
    raw_split_from = meta_ci.get("split_from")
    if raw_split_from is None:
        return None
    if not isinstance(raw_split_from, str):
        raise ShadowParityError(f"invalid split_from {raw_split_from!r} for package {pkg_name!r}")
    parent = raw_split_from.strip()
    if not parent or parent == pkg_name:
        raise ShadowParityError(
            f"invalid or self-referential split_from {raw_split_from!r} for package {pkg_name!r}"
        )
    return parent


def build_live_shadow_workspace_capabilities(
    repo_root: Path | str,
    *,
    default_required_lanes: Sequence[str] = _DEFAULT_REQUIRED_LANES,
) -> dict[str, Any]:
    """Dynamically extract shadow legacy_capabilities.toml & baseline_graph.toml from live Cargo.toml."""
    root = _ensure_non_symlink_dir(repo_root, "repo_root")
    root_manifest_path = _ensure_repo_rel_file(root, "Cargo.toml", "Cargo.toml")
    root_toml = tomllib.loads(root_manifest_path.read_text(encoding="utf-8"))
    ws_tbl = root_toml.get("workspace")
    if not isinstance(ws_tbl, Mapping):
        raise ShadowParityError(f"missing [workspace] table in {root_manifest_path}")

    members = list(ws_tbl.get("members") or ())
    if not members:
        raise ShadowParityError(f"[workspace].members is empty in {root_manifest_path}")

    ws_dep_aliases: dict[str, str] = {}
    for dep_key, spec in (ws_tbl.get("dependencies") or {}).items():
        if isinstance(spec, Mapping) and isinstance(spec.get("package"), str):
            ws_dep_aliases[dep_key] = spec["package"]
        else:
            ws_dep_aliases[dep_key] = dep_key

    parsed_members: dict[str, Mapping[str, Any]] = {}
    pinned_rings: dict[str, int] = {}
    migrated_specs: dict[str, Mapping[str, Any]] = {}

    for rel_member in members:
        if not _is_safe_rel_path(rel_member):
            raise ShadowParityError(
                f"unsafe [workspace].members path in {root_manifest_path}: {rel_member!r}"
            )
        _ensure_repo_rel_dir(root, rel_member, f"workspace member {rel_member}")
        m_path = _ensure_repo_rel_file(
            root,
            f"{rel_member}/Cargo.toml",
            f"workspace member manifest {rel_member}/Cargo.toml",
        )
        m_toml = tomllib.loads(m_path.read_text(encoding="utf-8"))
        pkg_tbl = m_toml.get("package")
        if not isinstance(pkg_tbl, Mapping) or not isinstance(pkg_tbl.get("name"), str):
            raise ShadowParityError(f"member manifest {m_path} missing [package].name")
        pkg_name = pkg_tbl["name"]
        parsed_members[pkg_name] = m_toml

        meta_ci = ((pkg_tbl.get("metadata") or {}).get("ci")) if isinstance(pkg_tbl.get("metadata"), Mapping) else None
        if isinstance(meta_ci, Mapping):
            migrated_specs[pkg_name] = meta_ci
            raw_ring = meta_ci.get("ring")
            if isinstance(raw_ring, str) and raw_ring in _RING_LABELS:
                pinned_rings[pkg_name] = _RING_LABELS.index(raw_ring)

    ws_pkg_names = set(parsed_members.keys())
    deps_by_pkg: dict[str, set[str]] = {name: set() for name in ws_pkg_names}

    for pkg_name, m_toml in parsed_members.items():
        for section in ("dependencies", "build-dependencies"):
            sec_tbl = m_toml.get(section)
            if isinstance(sec_tbl, Mapping):
                deps_by_pkg[pkg_name] |= _resolve_cargo_dep_names(sec_tbl, ws_dep_aliases, ws_pkg_names)
        target_tbl = m_toml.get("target")
        if isinstance(target_tbl, Mapping):
            for cfg_val in target_tbl.values():
                if isinstance(cfg_val, Mapping):
                    for section in ("dependencies", "build-dependencies"):
                        sec_tbl = cfg_val.get(section)
                        if isinstance(sec_tbl, Mapping):
                            deps_by_pkg[pkg_name] |= _resolve_cargo_dep_names(
                                sec_tbl,
                                ws_dep_aliases,
                                ws_pkg_names,
                            )
        deps_by_pkg[pkg_name].discard(pkg_name)

    rings_by_pkg, depths_by_pkg = _compute_monotonic_rings(
        sorted(ws_pkg_names),
        deps_by_pkg,
        pinned_rings=pinned_rings,
    )

    lanes = sorted({lane.strip() for lane in default_required_lanes if lane.strip()})
    if not lanes:
        raise ShadowParityError("default_required_lanes must not be empty")

    legacy_lines = ["schema_version = 1"]
    baseline_lines = [
        "schema_version = 1",
        'policy_sha = "shadow-live-workspace-baseline"',
        "retired_packages = []",
    ]
    ring_distribution = {label: 0 for label in _RING_LABELS}

    for pkg_name in sorted(ws_pkg_names):
        ring_label = _RING_LABELS[rings_by_pkg[pkg_name]]
        ring_distribution[ring_label] += 1
        if pkg_name in migrated_specs:
            meta_ci = migrated_specs[pkg_name]
            pkg_caps = sorted(meta_ci.get("capabilities") or ())
            pkg_forbidden = sorted(
                meta_ci.get("forbidden_transitive_capabilities")
                or meta_ci.get("forbidden_capabilities")
                or ()
            )
            pkg_lanes = sorted(meta_ci.get("required_lanes") or lanes)
            pkg_split_from = _extract_validated_split_from(meta_ci, pkg_name)
            legacy_lines.extend(
                [
                    "",
                    f"[package_capabilities.{pkg_name}]",
                    "schema_version = 1",
                    "migrated_to_package_metadata = true",
                ]
            )
        else:
            pkg_caps = []
            pkg_forbidden = []
            pkg_lanes = lanes
            pkg_split_from = None
            legacy_lines.extend(
                [
                    "",
                    f"[package_capabilities.{pkg_name}]",
                    f"ring = {_toml_quote(ring_label)}",
                    f"capabilities = {_toml_str_list(pkg_caps)}",
                    f"forbidden_transitive_capabilities = {_toml_str_list(pkg_forbidden)}",
                    f"required_lanes = {_toml_str_list(pkg_lanes)}",
                ]
            )

        baseline_lines.extend(
            [
                "",
                f"[package_capabilities.{pkg_name}]",
                f"ring = {_toml_quote(ring_label)}",
                f"capabilities = {_toml_str_list(pkg_caps)}",
                f"forbidden_transitive_capabilities = {_toml_str_list(pkg_forbidden)}",
                f"required_lanes = {_toml_str_list(pkg_lanes)}",
            ]
        )
        if pkg_split_from is not None:
            baseline_lines.append(f"split_from = {_toml_quote(pkg_split_from)}")

    return {
        "baseline_graph_toml": "\n".join(baseline_lines) + "\n",
        "legacy_capabilities_toml": "\n".join(legacy_lines) + "\n",
        "max_dag_depth": max(depths_by_pkg.values(), default=0),
        "member_count": len(ws_pkg_names),
        "migrated_member_count": len(migrated_specs),
        "package_rings": {pkg: _RING_LABELS[idx] for pkg, idx in sorted(rings_by_pkg.items())},
        "ring_distribution": ring_distribution,
    }


def _count_rust_ignore_attributes(rust_source: str) -> int:
    if not rust_source.strip():
        return 0
    try:
        tokens, closing = tokenize_rust_source(rust_source)
    except ValueError:
        return 0
    count = 0
    for idx, (_, tok, _) in enumerate(tokens):
        if tok == "#" and idx + 1 in closing and tokens[idx + 1][1] == "[":
            end_idx = closing[idx + 1]
            inner_idents = [val for kind, val, _ in tokens[idx + 2 : end_idx] if kind == "identifier"]
            if inner_idents and inner_idents[0] == "ignore":
                count += 1
    return count


def build_plan_request_toml_for_sample(
    sample: Mapping[str, Any],
    *,
    enable_inline_container_cache: bool = False,
    enable_rust_planner: bool = False,
    enable_evidence_compile_dedup: bool = False,
) -> str:
    """Translate a curated/rolling replay sample into a strongly-typed oasis7-ci plan_request.toml."""
    sample_id = str(sample.get("sample_id") or "replay-sample")
    profile = str(sample.get("profile") or "pr-fast")
    changed_files = [str(p) for p in (sample.get("changed_paths") or ()) if isinstance(p, str) and p.strip()]
    preserved = sample.get("preserved_materials")
    preserved_map: Mapping[str, Any] = preserved if isinstance(preserved, Mapping) else {}

    synth = preserved_map.get("synthetic_repo")
    synth_map: Mapping[str, Any] = synth if isinstance(synth, Mapping) else {}
    base_files = synth_map.get("base_files")
    base_map: Mapping[str, Any] = base_files if isinstance(base_files, Mapping) else {}
    head_files = synth_map.get("head_files")
    head_map: Mapping[str, Any] = head_files if isinstance(head_files, Mapping) else {}

    raw_cargo = base_map.get("Cargo.toml")
    cargo_toml = tomllib.loads(raw_cargo) if isinstance(raw_cargo, str) and raw_cargo.strip() else {}
    ws_tbl = cargo_toml.get("workspace") if isinstance(cargo_toml.get("workspace"), Mapping) else {}
    ws_members = [str(m).rstrip("/") for m in (ws_tbl.get("members") or ())]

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
    for rel_member in ws_members:
        raw_m = base_map.get(f"{rel_member}/Cargo.toml")
        if not isinstance(raw_m, str):
            continue
        m_toml = tomllib.loads(raw_m)
        pkg_tbl = m_toml.get("package")
        if isinstance(pkg_tbl, Mapping) and isinstance(pkg_tbl.get("name"), str):
            pkg_name = pkg_tbl["name"]
            member_path_by_pkg[pkg_name] = rel_member
            raw_member_tomls[pkg_name] = m_toml

    ws_pkg_names = set(member_path_by_pkg.keys())
    deps_by_pkg: dict[str, set[str]] = {name: set() for name in ws_pkg_names}

    for pkg_name, m_toml in raw_member_tomls.items():
        for section in ("dependencies", "build-dependencies"):
            sec_tbl = m_toml.get(section)
            if isinstance(sec_tbl, Mapping):
                for dep_key, spec in sec_tbl.items():
                    dep_name = (
                        str(spec["package"])
                        if isinstance(spec, Mapping) and isinstance(spec.get("package"), str)
                        else dep_key
                    )
                    if dep_name in ws_pkg_names and dep_name != pkg_name:
                        deps_by_pkg[pkg_name].add(dep_name)
                    if dep_name in vendor_patches:
                        vendor_patches[dep_name]["direct_consumers"].add(pkg_name)

    dep_fixture = preserved_map.get("dependency_graph_fixture")
    if isinstance(dep_fixture, Mapping):
        for edge in dep_fixture.get("edges") or ():
            if isinstance(edge, Sequence) and len(edge) >= 2:
                provider, consumer = str(edge[0]), str(edge[1])
                edge_kind = str(edge[2]) if len(edge) >= 3 else "normal"
                if edge_kind == "dev":
                    continue
                if provider in ws_pkg_names and consumer in ws_pkg_names and provider != consumer:
                    deps_by_pkg[consumer].add(provider)
                if provider in vendor_patches and consumer in ws_pkg_names:
                    vendor_patches[provider]["direct_consumers"].add(consumer)

    rings_by_pkg, _ = _compute_monotonic_rings(sorted(ws_pkg_names), deps_by_pkg)

    raw_scope_cfg = base_map.get("scripts/ci-required-scope.json")
    if isinstance(raw_scope_cfg, str):
        scope_cfg: Mapping[str, Any] = json.loads(raw_scope_cfg)
    elif isinstance(raw_scope_cfg, Mapping):
        scope_cfg = raw_scope_cfg
    else:
        scope_cfg = {}

    pkg_caps = scope_cfg.get("package_capabilities") if isinstance(scope_cfg.get("package_capabilities"), Mapping) else {}
    pkg_groups = scope_cfg.get("package_groups") if isinstance(scope_cfg.get("package_groups"), Mapping) else {}
    hd_rows = scope_cfg.get("ordinary_host_docker_targets") or ()

    policy_violations: list[str] = []
    for rel_path, head_content in sorted(head_map.items()):
        if rel_path.endswith(".rs") and isinstance(head_content, str):
            base_content = str(base_map.get(rel_path) or "")
            if _count_rust_ignore_attributes(head_content) > _count_rust_ignore_attributes(base_content):
                if not scope_cfg.get("ignored_test_runners"):
                    policy_violations.append(
                        f"test-policy #[ignore] added in {rel_path} without registered ignored-test runner"
                    )

    lines: list[str] = [
        "schema_version = 1",
        f"sample_id = {_toml_quote(sample_id)}",
        f"profile = {_toml_quote(profile)}",
        f"changed_files = {_toml_str_list(changed_files)}",
        f"policy_violations = {_toml_str_list(policy_violations)}",
        "test_policy_changed = false",
        "",
        "[phase3b_flags]",
        f"enable_inline_container_cache = {'true' if enable_inline_container_cache else 'false'}",
        f"enable_rust_planner = {'true' if enable_rust_planner else 'false'}",
        f"enable_evidence_compile_dedup = {'true' if enable_evidence_compile_dedup else 'false'}",
        "",
        "[routing]",
        'baseline_groups = ["baseline"]',
        'rust_selected_groups = ["rust_baseline"]',
        'docs_globs = ["doc/**/*.md", "*.md"]',
        'docs_groups = ["baseline", "docs"]',
        'global_full_trigger_globs = ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml"]',
        'all_full_groups = ["baseline", "rust_baseline"]',
        "enforce_ring_hierarchy = true",
        "",
        "[images]",
        f"ci_rust_build = {_toml_quote(_PINNED_IMAGE_RUST_BUILD)}",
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
        f"CARGO_LOCK_SHA256 = {_toml_quote('a' * 64)}",
        f"RUSTC_VERSION_HASH = {_toml_quote('b' * 64)}",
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
                f"host_docker_wasm_fixtures = {_toml_str_list(sorted(hd_fixtures))}",
            ]
        )
        if sp_id is not None:
            lines.append(f"support_profile = {_toml_quote(sp_id)}")

    for rule in scope_cfg.get("rules") or ():
        if not isinstance(rule, Mapping):
            continue
        globs = [str(g) for g in (rule.get("match") or ()) if isinstance(g, str)]
        groups = [str(g) for g in (rule.get("groups") or ()) if isinstance(g, str)]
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

    evidence_fixture = preserved_map.get("compile_unit_evidence_fixture") or ()
    for idx, item in enumerate(evidence_fixture):
        if not isinstance(item, Mapping):
            continue
        provider_id = str(item.get("satisfied_by") or f"provider-unit-{idx}")
        pkg = str(item.get("package") or "")
        tk = str(item.get("target_kind") or "lib")
        tn = str(item.get("target_name") or pkg)
        cctx = str(item.get("compile_context") or "ordinary-container")
        emode = str(item.get("execution_mode") or "nextest")
        eprof = str(item.get("profile") or profile)
        dfeat = bool(item.get("default_features", True))
        feats = [str(f) for f in (item.get("features") or ()) if isinstance(f, str)]
        fp = str(item.get("input_fingerprint") or "")

        lines.extend(
            [
                "",
                "[[invocation_checks]]",
                f"check_id = {_toml_quote(provider_id)}",
                'job_id = "targeted-sharded-execution"',
                'command = "cargo nextest run"',
                "is_test_execution = true",
                'satisfies_modes = ["cargo-check", "cargo-test-no-run"]',
                "",
                "[invocation_checks.evidence]",
                f"package_name = {_toml_quote(pkg)}",
                f"target_kind = {_toml_quote(tk)}",
                f"target_name = {_toml_quote(tn)}",
                f"compile_context = {_toml_quote(cctx)}",
                f"execution_mode = {_toml_quote(emode)}",
                f"profile = {_toml_quote(eprof)}",
                f"default_features = {'true' if dfeat else 'false'}",
                f"active_features = {_toml_str_list(feats)}",
                f"dep_closure_fingerprint = {_toml_quote(fp)}",
            ]
        )
        if item.get("satisfied_by"):
            lines.extend(
                [
                    "",
                    "[[invocation_checks]]",
                    f"check_id = {_toml_quote(f'compile-supplement-{idx}')}",
                    'job_id = "compile-and-artifact-build"',
                    'command = "cargo check"',
                    "is_test_execution = false",
                    "satisfies_modes = []",
                    "",
                    "[invocation_checks.evidence]",
                    f"package_name = {_toml_quote(pkg)}",
                    f"target_kind = {_toml_quote(tk)}",
                    f"target_name = {_toml_quote(tn)}",
                    f"compile_context = {_toml_quote(cctx)}",
                    'execution_mode = "cargo-check"',
                    f"profile = {_toml_quote(eprof)}",
                    f"default_features = {'true' if dfeat else 'false'}",
                    f"active_features = {_toml_str_list(feats)}",
                    f"dep_closure_fingerprint = {_toml_quote(fp)}",
                ]
            )

    return "\n".join(lines) + "\n"


def _handle_replay_stdin_adapter(mode: str, binary_path: Path | None) -> int:
    """Adapter sub-mode consumed by replay_runner.run_compare via JSON stdin/stdout."""
    payload = json.loads(sys.stdin.read())
    sample_id = str(payload.get("sample_id") or "replay-sample")
    preserved = payload.get("preserved_materials") or {}

    if mode == "v0-baseline":
        raw_v0 = preserved.get("preserved_v0_output") if isinstance(preserved, Mapping) else None
        if not isinstance(raw_v0, Mapping):
            out = {"status": "incomplete_coverage", "failure_reason": "missing preserved_v0_output"}
        else:
            out = normalize_v0_planner_output(sample_id, dict(raw_v0))
        sys.stdout.write(json.dumps(out, sort_keys=True) + "\n")
        return 0

    if binary_path is None:
        raise ShadowParityError("--binary-path is required for rust replay stdin adapter")
    bin_path = _ensure_regular_non_symlink_file(binary_path, "oasis7-ci binary")

    is_candidate_preview = mode == "rust-candidate"
    sample_stub = {
        "changed_paths": payload.get("changed_paths") or [],
        "preserved_materials": preserved,
        "profile": payload.get("profile") or "pr-fast",
        "sample_id": sample_id,
    }
    req_toml = build_plan_request_toml_for_sample(
        sample_stub,
        enable_inline_container_cache=is_candidate_preview,
        enable_rust_planner=False,
        enable_evidence_compile_dedup=is_candidate_preview,
    )
    with tempfile.TemporaryDirectory(prefix="oasis7-ci-replay-req-") as tmp_str:
        req_path = Path(tmp_str) / "plan_request.toml"
        req_path.write_text(req_toml, encoding="utf-8")
        proc = _run_binary_cmd(bin_path, ["plan", "--input", str(req_path), "--json"], expect_zero=False)
        sys.stdout.write(proc.stdout)
        return 0 if (proc.returncode == 0 or '"rejected": true' in proc.stdout) else proc.returncode


def run_curated_corpus_r4_shadow_diff(
    repo_root: Path | str,
    binary_path: Path | str,
) -> dict[str, Any]:
    """Run real `oasis7-ci plan` against `curated_corpus.json` in dark & candidate-preview modes."""
    root = _ensure_non_symlink_dir(repo_root, "repo_root")
    bin_path = _ensure_regular_non_symlink_file(binary_path, "oasis7-ci binary")
    corpus_path = _ensure_repo_rel_file(
        root,
        "scripts/governance/ci_replay/curated_corpus.json",
        "scripts/governance/ci_replay/curated_corpus.json",
    )
    corpus = json.loads(corpus_path.read_text(encoding="utf-8"))
    all_samples = list(corpus.get("samples") or ())
    complete_samples = [
        s for s in all_samples if isinstance(s, Mapping) and s.get("preserved_material_complete") is True
    ]
    if not complete_samples:
        raise ShadowParityError("curated_corpus.json contains 0 complete samples")

    mode_reports: dict[str, dict[str, Any]] = {}
    strict_validated_counts: dict[str, int] = {}

    with tempfile.TemporaryDirectory(prefix="oasis7-ci-r4-shadow-") as tmp_str:
        tmp_dir = Path(tmp_str)
        for mode_label, preview_enabled in (("dark_default", False), ("candidate_preview", True)):
            t0 = time.monotonic()
            sample_audit_rows: list[dict[str, Any]] = []
            validated_v1_outputs: list[dict[str, Any]] = []

            for idx, sample in enumerate(complete_samples):
                sample_id = str(sample["sample_id"])
                req_toml = build_plan_request_toml_for_sample(
                    sample,
                    enable_inline_container_cache=preview_enabled,
                    enable_rust_planner=False,
                    enable_evidence_compile_dedup=preview_enabled,
                )
                req_path = tmp_dir / f"{mode_label}_{idx}_{sample_id}.toml"
                req_path.write_text(req_toml, encoding="utf-8")

                strict_proc = _run_binary_cmd(
                    bin_path,
                    ["plan", "--input", str(req_path), "--strict-replay-v1"],
                    expect_zero=False,
                )
                if strict_proc.returncode not in (0, 1) or not strict_proc.stdout.strip():
                    raise ShadowParityError(
                        f"oasis7-ci plan --strict-replay-v1 failed on {sample_id}: {strict_proc.stderr}"
                    )
                strict_payload = json.loads(strict_proc.stdout)
                validated_v1 = validate_replay_output(strict_payload)
                validated_v1_outputs.append(validated_v1)

                full_proc = _run_binary_cmd(
                    bin_path,
                    ["plan", "--input", str(req_path), "--json"],
                    expect_zero=False,
                )
                if full_proc.returncode not in (0, 1) or not full_proc.stdout.strip():
                    raise ShadowParityError(
                        f"oasis7-ci plan --json failed on {sample_id}: {full_proc.stderr}"
                    )
                full_rust_json = json.loads(full_proc.stdout)
                if not preview_enabled:
                    flags_obj = full_rust_json.get("rollout_flags") or {}
                    if any(bool(flags_obj.get(k)) for k in (
                        "enable_inline_container_cache",
                        "enable_rust_planner",
                        "enable_evidence_compile_dedup",
                    )):
                        raise ShadowParityError(f"dark_default rollout_flags not all false on {sample_id}")

                cand_norm = normalize_replay_output(
                    sample_id,
                    full_rust_json,
                    default_carrier_kind="rust-cli-v1",
                )
                raw_v0 = (sample.get("preserved_materials") or {}).get("preserved_v0_output")
                base_norm = normalize_v0_planner_output(sample_id, dict(raw_v0))
                sample_audit_rows.append(audit_sample(dict(sample), base_norm, cand_norm))

            audit_report = audit_corpus(
                sample_audit_rows,
                offline_replay_seconds=time.monotonic() - t0,
            )
            for zero_key in (
                "failed_samples",
                "incomplete_coverage_samples",
                "coverage_regressions",
                "lane_placement_regressions",
                "scope_escalation_regressions",
                "unproven_dedup_regressions",
                "negative_case_failures",
                "false_rejections",
            ):
                if audit_report.get(zero_key) != 0:
                    raise ShadowParityError(
                        f"R4 replay regression in {mode_label} ({zero_key}={audit_report.get(zero_key)}): "
                        f"{audit_report['sample_results']}"
                    )
            if audit_report.get("gate_passed") is not True:
                raise ShadowParityError(f"R4 replay gate_passed is False in {mode_label}")

            mode_reports[mode_label] = audit_report
            strict_validated_counts[mode_label] = len(validated_v1_outputs)

    base_cmd = [sys.executable, str(_THIS_FILE), "--replay-stdin-adapter", "v0-baseline"]
    cand_dark_cmd = [
        sys.executable,
        str(_THIS_FILE),
        "--replay-stdin-adapter",
        "rust-dark",
        "--binary-path",
        str(bin_path),
    ]
    compare_full_with_incomplete = run_compare(
        base_cmd,
        cand_dark_cmd,
        corpus,
        repo_root=root,
    )
    expected_incomplete = len(all_samples) - len(complete_samples)
    if (
        compare_full_with_incomplete.get("passed_samples") != len(complete_samples)
        or compare_full_with_incomplete.get("failed_samples") != 0
        or compare_full_with_incomplete.get("coverage_regressions") != 0
        or compare_full_with_incomplete.get("incomplete_coverage_samples") != expected_incomplete
    ):
        raise ShadowParityError(
            f"unexpected full-corpus replay_runner.run_compare result: {compare_full_with_incomplete}"
        )

    return {
        "candidate_preview_audit": mode_reports["candidate_preview"],
        "complete_sample_count": len(complete_samples),
        "dark_default_audit": mode_reports["dark_default"],
        "full_corpus_with_incomplete_canary": {
            "failed_samples": compare_full_with_incomplete["failed_samples"],
            "gate_passed": compare_full_with_incomplete["gate_passed"],
            "incomplete_coverage_samples": compare_full_with_incomplete["incomplete_coverage_samples"],
            "passed_samples": compare_full_with_incomplete["passed_samples"],
            "total_samples": compare_full_with_incomplete["total_samples"],
        },
        "replay_runner_compare_gate_passed": (
            compare_full_with_incomplete["passed_samples"] == len(complete_samples)
            and compare_full_with_incomplete["failed_samples"] == 0
        ),
        "strict_replay_v1_validated_samples": strict_validated_counts,
    }


def _build_shadow_tier2_input_toml() -> str:
    return (
        "[policy]\n"
        "enable_tier2_dual_pool = false\n"
        'execution_mode = "default"\n'
        'serial_timing_tag_patterns = ["timing-*", "quorum-lease"]\n'
        'serial_timing_prefix_patterns = ["serial_timing_"]\n'
        "parallel_shard_count = 4\n"
        "max_wall_clock_minutes = 90\n"
        "require_nonempty_serial_matches = true\n\n"
        "[[suites]]\n"
        'suite_id = "serial_timing_lease_window"\n'
        'binary_name = "serial_timing_lease_window"\n'
        "estimated_duration_ms = 95000\n"
        "timing_sensitive = true\n"
        'tags = ["timing-lease"]\n\n'
        "[[suites]]\n"
        'suite_id = "quorum_heartbeat_deadline"\n'
        'binary_name = "quorum_heartbeat_deadline"\n'
        "estimated_duration_ms = 85000\n"
        "timing_sensitive = false\n"
        'tags = ["quorum-lease"]\n\n'
        "[[suites]]\n"
        'suite_id = "parallel_deterministic_alpha"\n'
        'binary_name = "parallel_deterministic_alpha"\n'
        "estimated_duration_ms = 140000\n"
        "timing_sensitive = false\n"
        'tags = ["cpu-bound"]\n\n'
        "[[suites]]\n"
        'suite_id = "parallel_deterministic_beta"\n'
        'binary_name = "parallel_deterministic_beta"\n'
        "estimated_duration_ms = 110000\n"
        "timing_sensitive = false\n"
        'tags = ["cpu-bound"]\n\n'
        "[[suites]]\n"
        'suite_id = "parallel_deterministic_gamma"\n'
        'binary_name = "parallel_deterministic_gamma"\n'
        "estimated_duration_ms = 75000\n"
        "timing_sensitive = false\n"
        'tags = ["cpu-bound"]\n\n'
        "[[suites]]\n"
        'suite_id = "parallel_deterministic_delta"\n'
        'binary_name = "parallel_deterministic_delta"\n'
        "estimated_duration_ms = 65000\n"
        "timing_sensitive = false\n"
        'tags = ["cpu-bound"]\n'
    )


def _build_shadow_telemetry_dataset() -> tuple[str, dict[str, Any]]:
    """Build paired TOML (`oasis7-ci health`) and JSON (`cost_telemetry.py`) R6 telemetry fixtures."""
    base_epoch = 1_760_000_000
    toml_lines = ['window_label = "phase3-shadow-parity-window"']
    py_runs: list[dict[str, Any]] = []
    py_cost_entries: list[dict[str, Any]] = []
    merged_ordinary_prs = 0

    for idx in range(32):
        is_cold = idx % 8 == 0
        created = base_epoch + idx * 600
        started = created + 18
        exec_dur = 410 if is_cold else (260 + (idx % 5) * 20)
        completed = started + exec_dur
        billed_min = 14 if is_cold else 9
        merged = idx < 24
        if merged:
            merged_ordinary_prs += 1

        toml_lines.extend(
            [
                "",
                "[[runs]]",
                f'run_id = "ord-{idx + 1:03d}"',
                'workflow = "rust.yml"',
                'pr_class = "ordinary-code-pr"',
                'runner_class = "ubuntu-24.04"',
                'cache_state = "cold"' if is_cold else 'cache_state = "warm"',
                f"created_at_epoch_s = {created}",
                f"run_started_at_epoch_s = {started}",
                f"completed_at_epoch_s = {completed}",
                f"billed_runner_minutes = {billed_min}",
                f"merged_code_pr = {'true' if merged else 'false'}",
                "governance_prereq_pr = false",
                'status = "success"',
            ]
        )
        py_runs.append(
            {
                "attempt": 1,
                "cache_state": "cold_miss" if is_cold else "warm_hit",
                "change_class": "ordinary_code_pr",
                "outcome": "success",
                "required_gate_completed_at": completed,
                "run_started_at": started,
                "runner_class": "standard_ubuntu_24_04",
                "workflow_created_at": created,
            }
        )
        py_cost_entries.append(
            {
                "attempt": 1,
                "billed_minutes": billed_min,
                "outcome": "success",
                "pool": "ordinary_pr",
            }
        )

    aux_specs = (
        ("maint-001", "rust-full.yml", "cache-maintenance", "warm", 18, "success", None, "image_and_cache_writer"),
        ("full-001", "rust-full.yml", "periodic-full", "warm", 42, "success", None, "periodic_and_candidate_full"),
        ("rel-001", "rust.yml", "engine-release", "cold", 12, "success", None, "engine_release_and_replay"),
        ("cancel-001", "rust.yml", "ordinary-code-pr", "warm", 3, "cancelled", None, "ordinary_pr"),
        ("fail-code-001", "rust.yml", "ordinary-code-pr", "warm", 7, "failure", "compile_error", "ordinary_pr"),
        (
            "fail-timing-001",
            "rust-full.yml",
            "periodic-full",
            "warm",
            25,
            "failure",
            "timing_lease_timeout",
            "periodic_and_candidate_full",
        ),
        (
            "fail-cache-001",
            "rust.yml",
            "ordinary-code-pr",
            "cold",
            16,
            "failure",
            "cache_cold_miss_timeout",
            "ordinary_pr",
        ),
        (
            "fail-infra-001",
            "rust.yml",
            "ordinary-code-pr",
            "warm",
            2,
            "failure",
            "runner_infra_transient",
            "ordinary_pr",
        ),
    )
    for offset, (rid, wf, pclass, cstate, bmin, status, fsig, pool) in enumerate(aux_specs, start=100):
        created = base_epoch + offset * 600
        started = created + 12
        completed = started + 180
        toml_lines.extend(
            [
                "",
                "[[runs]]",
                f"run_id = {_toml_quote(rid)}",
                f"workflow = {_toml_quote(wf)}",
                f"pr_class = {_toml_quote(pclass)}",
                'runner_class = "ubuntu-24.04"',
                f"cache_state = {_toml_quote(cstate)}",
                f"created_at_epoch_s = {created}",
                f"run_started_at_epoch_s = {started}",
                f"completed_at_epoch_s = {completed}",
                f"billed_runner_minutes = {bmin}",
                "merged_code_pr = false",
                "governance_prereq_pr = false",
                f"status = {_toml_quote(status)}",
            ]
        )
        if fsig is not None:
            toml_lines.append(f"failure_signal = {_toml_quote(fsig)}")

        py_cost_entries.append(
            {
                "attempt": 1,
                "billed_minutes": bmin,
                "outcome": status,
                "pool": pool,
            }
        )
        if pclass == "ordinary-code-pr":
            py_runs.append(
                {
                    "attempt": 1,
                    "cache_state": "cold_miss" if cstate == "cold" else "warm_hit",
                    "change_class": "ordinary_code_pr",
                    "completed_at": completed,
                    "outcome": status,
                    "run_started_at": started,
                    "runner_class": "standard_ubuntu_24_04",
                    "workflow_created_at": created,
                }
            )

    baseline_payload = {
        "cost_entries": py_cost_entries,
        "merged_ordinary_code_prs": merged_ordinary_prs,
        "min_samples": 30,
        "runs": py_runs,
        "window_label": "phase3-shadow-parity-window",
    }
    return "\n".join(toml_lines) + "\n", baseline_payload


def run_shadow_parity_suite(
    repo_root: Path | str,
    *,
    prebootstrapped: tuple[Path, Path, dict[str, Any], dict[str, Any]] | None = None,
) -> dict[str, Any]:
    """Execute full 10-subcommand real-engine shadow parity & live repository audit."""
    root = _ensure_non_symlink_dir(repo_root, "repo_root")
    _ensure_repo_rel_dir(root, "tools/oasis7-ci", "tools/oasis7-ci")
    _ensure_repo_rel_file(root, "Cargo.toml", "Cargo.toml")
    _ensure_repo_rel_file(
        root,
        "scripts/governance/ci_replay/curated_corpus.json",
        "scripts/governance/ci_replay/curated_corpus.json",
    )
    had_root_target = (root / "target").exists()
    had_tool_target = (root / "tools" / "oasis7-ci" / "target").exists()

    with tempfile.TemporaryDirectory(prefix="oasis7-ci-shadow-suite-") as tmp_str:
        tmp_dir = Path(tmp_str)
        if prebootstrapped is None:
            bundle_dir, binary_path, manifest_dict, boot_metrics = bootstrap_real_oasis7_ci(
                root,
                work_dir=tmp_dir / "boot",
            )
        else:
            raw_bundle_dir, raw_binary_path, manifest_dict, boot_metrics = prebootstrapped
            bundle_dir = _ensure_non_symlink_dir(raw_bundle_dir, "frozen bundle_dir")
            _ensure_non_symlink_tree(bundle_dir, "frozen bundle_dir")
            binary_path = _ensure_regular_non_symlink_file(raw_binary_path, "oasis7-ci binary")

        # 2a) r1-audit against live Oasis7 repository
        r1_proc = _run_binary_cmd(binary_path, ["r1-audit", "--repo-root", str(root), "--json"])
        r1_report = json.loads(r1_proc.stdout)
        discovered_count = int(r1_report.get("discovered_business_crate_count", 0))
        if (
            r1_report.get("passed") is not True
            or discovered_count < 58
            or r1_report.get("violations") != []
        ):
            raise ShadowParityError(f"live oasis7-ci r1-audit failed: {r1_report}")

        # 2b) validate-config, render-workflows, verify-workflows --check, 0-byte dynamic diff, verify_step_b
        policy_dir = tmp_dir / "policy_shadow"
        wf_dir = policy_dir / ".github" / "workflows"
        wf_mut_dir = policy_dir / "mutated_workflows"
        policy_dir.mkdir(parents=True, exist_ok=True)
        policy_path = policy_dir / "policy.toml"
        mutated_policy_path = policy_dir / "policy_mutated.toml"

        policy_path.write_text(build_canonical_shadow_policy_toml(), encoding="utf-8")
        mutated_policy_path.write_text(
            build_canonical_shadow_policy_toml(mutate_dynamic_sections=True),
            encoding="utf-8",
        )

        val_proc = _run_binary_cmd(binary_path, ["validate-config", "--policy", str(policy_path), "--json"])
        val_report = json.loads(val_proc.stdout)
        if val_report.get("valid") is not True:
            raise ShadowParityError(f"validate-config failed: {val_report}")

        _run_binary_cmd(
            binary_path,
            ["render-workflows", "--policy", str(policy_path), "--out-dir", str(wf_dir)],
        )
        _run_binary_cmd(
            binary_path,
            [
                "verify-workflows",
                "--check",
                "--policy",
                str(policy_path),
                "--workflows-dir",
                str(wf_dir),
            ],
        )

        # Dynamic routing / feature_flags / transition_flags / package_overrides -> 0-byte YAML diff
        val_mut_proc = _run_binary_cmd(
            binary_path,
            ["validate-config", "--policy", str(mutated_policy_path), "--json"],
        )
        val_mut_report = json.loads(val_mut_proc.stdout)
        if (
            val_mut_report.get("valid") is not True
            or val_mut_report.get("static_policy_projection_sha256")
            != val_report.get("static_policy_projection_sha256")
        ):
            raise ShadowParityError("dynamic policy mutation altered static_policy_projection_sha256")

        _run_binary_cmd(
            binary_path,
            [
                "verify-workflows",
                "--check",
                "--policy",
                str(mutated_policy_path),
                "--workflows-dir",
                str(wf_dir),
            ],
        )
        _run_binary_cmd(
            binary_path,
            ["render-workflows", "--policy", str(mutated_policy_path), "--out-dir", str(wf_mut_dir)],
        )

        rust_yml_bytes = (wf_dir / "rust.yml").read_bytes()
        rust_full_yml_bytes = (wf_dir / "rust-full.yml").read_bytes()
        yaml_diff_bytes = abs(len(rust_yml_bytes) - len((wf_mut_dir / "rust.yml").read_bytes())) + abs(
            len(rust_full_yml_bytes) - len((wf_mut_dir / "rust-full.yml").read_bytes())
        )
        if (
            rust_yml_bytes != (wf_mut_dir / "rust.yml").read_bytes()
            or rust_full_yml_bytes != (wf_mut_dir / "rust-full.yml").read_bytes()
        ):
            raise ShadowParityError("dynamic routing/package_overrides mutation produced non-zero YAML diff")

        step_b_errors = verify_step_b(
            rust_yml_bytes.decode("utf-8"),
            rust_full_yml_bytes.decode("utf-8"),
        )
        if step_b_errors:
            raise ShadowParityError(f"rendered workflows failed release_admission.verify_step_b: {step_b_errors}")

        # 2c) Live workspace check-graph & reconcile against REAL Oasis7 Cargo.toml
        live_caps = build_live_shadow_workspace_capabilities(root)
        caps_path = tmp_dir / "live_legacy_capabilities.toml"
        base_graph_path = tmp_dir / "live_baseline_graph.toml"
        caps_path.write_text(live_caps["legacy_capabilities_toml"], encoding="utf-8")
        base_graph_path.write_text(live_caps["baseline_graph_toml"], encoding="utf-8")

        cg_proc = _run_binary_cmd(
            binary_path,
            [
                "check-graph",
                "--workspace-manifest",
                str(root / "Cargo.toml"),
                "--legacy-capabilities",
                str(caps_path),
                "--json",
            ],
        )
        cg_report = json.loads(cg_proc.stdout)
        if (
            cg_report.get("passed") is not True
            or cg_report.get("package_count") != live_caps["member_count"]
            or int(cg_report.get("package_count", 0)) < 59
            or cg_report.get("violations") != []
        ):
            raise ShadowParityError(f"live check-graph failed: {cg_report}")

        rec_proc = _run_binary_cmd(
            binary_path,
            [
                "reconcile",
                "--baseline-graph",
                str(base_graph_path),
                "--candidate-workspace",
                str(root / "Cargo.toml"),
                "--candidate-legacy-capabilities",
                str(caps_path),
                "--json",
            ],
        )
        rec_report = json.loads(rec_proc.stdout)
        if (
            rec_report.get("passed") is not True
            or rec_report.get("violations") != []
            or rec_report.get("graph_sha256") != cg_report.get("graph_sha256")
        ):
            raise ShadowParityError(f"live workspace reconcile failed: {rec_report}")

        # 2d) Curated corpus R4 replay shadow diff
        r4_report = run_curated_corpus_r4_shadow_diff(root, binary_path)

        # 2e-1) cache-identity smoke & R2 pairing invariants
        cache_policy_path = tmp_dir / "cache_policy.toml"
        cache_policy_path.write_text(
            build_canonical_shadow_policy_toml(include_cache_registry=True),
            encoding="utf-8",
        )
        abi_args = [
            "--abi-env",
            f"CARGO_LOCK_SHA256={'c' * 64}",
            "--abi-env",
            f"RUSTC_VERSION_HASH={boot_metrics['rustc_version_hash']}",
        ]
        ci_writer_proc = _run_binary_cmd(
            binary_path,
            [
                "cache-identity",
                "--policy",
                str(cache_policy_path),
                "--family",
                "rust-workspace-container",
                "--role",
                "writer",
                "--job",
                "cache-maintenance",
                *abi_args,
                "--json",
            ],
        )
        ci_reader_proc = _run_binary_cmd(
            binary_path,
            [
                "cache-identity",
                "--policy",
                str(cache_policy_path),
                "--family",
                "rust-workspace-container",
                "--role",
                "reader",
                "--job",
                "compile-and-artifact-build",
                *abi_args,
                "--json",
            ],
        )
        writer_id = json.loads(ci_writer_proc.stdout)
        reader_id = json.loads(ci_reader_proc.stdout)
        if (
            writer_id.get("cache_key") != reader_id.get("cache_key")
            or writer_id.get("identity_sha256") != reader_id.get("identity_sha256")
            or writer_id.get("save_allowed") is not True
            or reader_id.get("save_allowed") is not False
            or writer_id.get("cold_cache_safe") is not True
        ):
            raise ShadowParityError(f"R2 cache-identity writer/reader mismatch: {writer_id} vs {reader_id}")

        # 2e-2) partition-tier2 smoke & conservation invariants
        tier2_input_path = tmp_dir / "tier2_suites.toml"
        tier2_input_path.write_text(_build_shadow_tier2_input_toml(), encoding="utf-8")
        t2_dark_proc = _run_binary_cmd(
            binary_path,
            ["partition-tier2", "--input", str(tier2_input_path), "--enforce-budget", "--json"],
        )
        t2_prev_proc = _run_binary_cmd(
            binary_path,
            [
                "partition-tier2",
                "--input",
                str(tier2_input_path),
                "--candidate-preview",
                "--enforce-budget",
                "--json",
            ],
        )
        t2_dark = json.loads(t2_dark_proc.stdout)
        t2_prev = json.loads(t2_prev_proc.stdout)
        for t2_doc in (t2_dark, t2_prev):
            serial_pool = t2_doc.get("serial_timing_pool") or {}
            if (
                t2_doc.get("valid") is not True
                or t2_doc.get("active_cutover") is not False
                or t2_doc.get("conservation_verified") is not True
                or t2_doc.get("disjointness_verified") is not True
                or serial_pool.get("pool_id") != "serial-timing-pool"
                or serial_pool.get("cargo_test_args") != ["--test-threads=1"]
                or t2_doc.get("serial_suite_count", 0) + t2_doc.get("parallel_suite_count", 0)
                != t2_doc.get("discovered_suite_count", -1)
            ):
                raise ShadowParityError(f"partition-tier2 invariant failure: {t2_doc}")

        # 2e-3) health smoke & R6 3-perspective cost parity
        telemetry_toml, py_telemetry_payload = _build_shadow_telemetry_dataset()
        telemetry_path = tmp_dir / "runs_telemetry.toml"
        telemetry_path.write_text(telemetry_toml, encoding="utf-8")
        health_proc = _run_binary_cmd(
            binary_path,
            ["health", "--input", str(telemetry_path), "--json"],
        )
        health_report = json.loads(health_proc.stdout)
        py_cost_report = collect_baseline_report(py_telemetry_payload)

        rust_pool_minutes = (health_report.get("cost") or {}).get("total_pool_billed_minutes")
        py_pool_minutes = int(round((py_cost_report.get("whole_repo_cost") or {}).get("window_total_minutes", -1)))
        if (
            health_report.get("valid") is not True
            or health_report.get("read_only_advisory") is not True
            or (health_report.get("latency") or {}).get("qualification_status") != "qualified"
            or (health_report.get("latency") or {}).get("min_seconds") != 278
            or rust_pool_minutes != py_pool_minutes
            or (health_report.get("cost") or {}).get("governance_prereq_target_met") is not True
            or (health_report.get("failure_attribution") or {}).get("total_failed_runs") != 4
        ):
            raise ShadowParityError(
                f"health / R6 cost parity mismatch: rust={health_report} python={py_cost_report}"
            )

    if ((root / "target").exists() != had_root_target) or (
        (root / "tools" / "oasis7-ci" / "target").exists() != had_tool_target
    ):
        raise ShadowParityError("run_shadow_parity_suite mutated target/ directory state")

    return {
        "bootstrap": boot_metrics,
        "cache_identity": {
            "cache_key": writer_id["cache_key"],
            "identity_sha256": writer_id["identity_sha256"],
            "reader_save_allowed": reader_id["save_allowed"],
            "writer_save_allowed": writer_id["save_allowed"],
        },
        "cost_baseline_report": py_cost_report,
        "health": health_report,
        "live_workspace_graph": {
            "check_graph": cg_report,
            "reconcile": rec_report,
            "ring_distribution": live_caps["ring_distribution"],
        },
        "manifest": manifest_dict,
        "partition_tier2": {
            "candidate_preview": t2_prev,
            "dark_advisory": t2_dark,
        },
        "passed": True,
        "r1_audit": {
            **r1_report,
            "discovered_business_crates": discovered_count,
        },
        "r4_curated_replay": r4_report,
        "subcommands_verified": [
            "r1-audit",
            "validate-config",
            "render-workflows",
            "verify-workflows",
            "check-graph",
            "reconcile",
            "plan",
            "cache-identity",
            "partition-tier2",
            "health",
        ],
        "workflows": {
            "dynamic_mutation_yaml_diff_bytes": yaml_diff_bytes,
            "static_policy_projection_sha256": val_report["static_policy_projection_sha256"],
            "step_b_errors": step_b_errors,
            "topology_sha256": val_report["topology_sha256"],
        },
    }


def _git(repo: Path, *args: str) -> str:
    proc = subprocess.run(
        ["git", *args],
        cwd=str(repo),
        capture_output=True,
        text=True,
        check=True,
        timeout=30.0,
    )
    return proc.stdout.strip()


def run_real_engine_bidirectional_admission_drill(
    repo_root: Path | str,
    *,
    prebootstrapped: tuple[Path, Path, dict[str, Any], dict[str, Any]] | None = None,
    replay_audit_report: dict[str, Any] | None = None,
    cost_baseline_report: dict[str, Any] | None = None,
) -> dict[str, Any]:
    """Run Steps A-D `Python v0.x -> Rust oasis7-ci` upgrade and 1-commit `git revert` rollback drill."""
    root = _ensure_non_symlink_dir(repo_root, "repo_root")
    _ensure_repo_rel_dir(root, "tools/oasis7-ci", "tools/oasis7-ci")

    with tempfile.TemporaryDirectory(prefix="oasis7-ci-bidir-drill-") as tmp_str:
        tmp_dir = Path(tmp_str)
        if prebootstrapped is None:
            bundle_dir, binary_path, manifest_dict, boot_metrics = bootstrap_real_oasis7_ci(
                root,
                work_dir=tmp_dir / "boot",
            )
        else:
            raw_bundle_dir, raw_binary_path, manifest_dict, boot_metrics = prebootstrapped
            bundle_dir = _ensure_non_symlink_dir(raw_bundle_dir, "frozen bundle_dir")
            _ensure_non_symlink_tree(bundle_dir, "frozen bundle_dir")
            binary_path = _ensure_regular_non_symlink_file(raw_binary_path, "oasis7-ci binary")

        if replay_audit_report is None:
            replay_audit_report = run_curated_corpus_r4_shadow_diff(root, binary_path)["dark_default_audit"]
        if cost_baseline_report is None:
            _, py_telemetry_payload = _build_shadow_telemetry_dataset()
            cost_baseline_report = collect_baseline_report(py_telemetry_payload)

        shadow_repo = tmp_dir / "shadow_oasis7_repo"
        shadow_repo.mkdir(parents=True, exist_ok=True)
        _git(shadow_repo, "init", "-b", "main")
        _git(shadow_repo, "config", "user.name", "Oasis7 Shadow Drill")
        _git(shadow_repo, "config", "user.email", "ci-shadow-drill@example.invalid")

        # 1. Seed Commit 1: Real Python v0.x baseline control scripts + live baseline workflows
        for rel_path in resolve_v0_control_paths(root):
            src_file = _ensure_repo_rel_file(root, rel_path, f"v0 control path {rel_path}")
            dst_file = shadow_repo / rel_path
            dst_file.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(src_file, dst_file, follow_symlinks=False)

        (shadow_repo / ".github" / "workflows").mkdir(parents=True, exist_ok=True)
        v0_rust_path = _ensure_repo_rel_file(
            root,
            ".github/workflows/rust.yml",
            ".github/workflows/rust.yml",
        )
        v0_rust_full_path = _ensure_repo_rel_file(
            root,
            ".github/workflows/rust-full.yml",
            ".github/workflows/rust-full.yml",
        )
        v0_rust_yml = v0_rust_path.read_text(encoding="utf-8")
        v0_rust_full_yml = v0_rust_full_path.read_text(encoding="utf-8")
        (shadow_repo / ".github" / "workflows" / "rust.yml").write_text(v0_rust_yml, encoding="utf-8")
        (shadow_repo / ".github" / "workflows" / "rust-full.yml").write_text(
            v0_rust_full_yml,
            encoding="utf-8",
        )
        baseline_workflow_digests = {
            "rust.yml": hashlib.sha256(v0_rust_yml.encode("utf-8")).hexdigest(),
            "rust-full.yml": hashlib.sha256(v0_rust_full_yml.encode("utf-8")).hexdigest(),
        }

        raw_v0_manifest = build_v0_manifest(shadow_repo)
        v0_violations = verify_v0_manifest(shadow_repo, raw_v0_manifest)
        if v0_violations:
            raise ShadowParityError(f"v0_manifest verification failed on staged baseline: {v0_violations}")

        tagged_v0_manifest = dict(raw_v0_manifest)
        tagged_v0_manifest.pop("manifest_sha256", None)
        tagged_v0_manifest["ci_version"] = PYTHON_V0_ROLLBACK_CI_VERSION
        tagged_v0_manifest["engine_version"] = PYTHON_V0_ROLLBACK_CI_VERSION
        tagged_v0_manifest["manifest_sha256"] = compute_manifest_sha256(tagged_v0_manifest)

        (shadow_repo / "third_party" / "oasis7-ci").mkdir(parents=True, exist_ok=True)
        (shadow_repo / "third_party" / "oasis7-ci" / "RELEASE_MANIFEST.json").write_text(
            json.dumps(tagged_v0_manifest, sort_keys=True, indent=2) + "\n",
            encoding="utf-8",
        )
        (shadow_repo / "ci").mkdir(parents=True, exist_ok=True)
        (shadow_repo / "ci" / "policy.toml").write_text(
            f"ci_version = {_toml_quote(PYTHON_V0_ROLLBACK_CI_VERSION)}\n"
            'carrier_kind = "python-v0"\n\n'
            "[images]\n"
            f"ci_runtime = {_toml_quote(_PINNED_IMAGE_RUNTIME)}\n"
            f"ci_rust_build = {_toml_quote(_PINNED_IMAGE_RUST_BUILD)}\n",
            encoding="utf-8",
        )
        _git(shadow_repo, "add", "-A")
        _git(shadow_repo, "commit", "-m", "chore(ci): seed frozen python-v0 baseline")
        baseline_commit_sha = _git(shadow_repo, "rev-parse", "HEAD")

        # 2. Commit 2: Upgrade Candidate (`carrier_kind = "rust-cli-v1"`, `ci_version = "0.1.0"`)
        _ensure_non_symlink_tree(bundle_dir, "frozen bundle_dir")
        shutil.rmtree(shadow_repo / "third_party" / "oasis7-ci")
        shutil.copytree(bundle_dir, shadow_repo / "third_party" / "oasis7-ci", symlinks=True)
        (shadow_repo / "ci" / "policy.toml").write_text(
            build_canonical_shadow_policy_toml(
                ci_version=CANONICAL_CI_VERSION,
                carrier_kind="rust-cli-v1",
            ),
            encoding="utf-8",
        )
        _run_binary_cmd(
            binary_path,
            [
                "render-workflows",
                "--policy",
                str(shadow_repo / "ci" / "policy.toml"),
                "--out-dir",
                str(shadow_repo / ".github" / "workflows"),
            ],
        )
        _git(shadow_repo, "add", "-A")
        _git(shadow_repo, "commit", "-m", "feat(ci): admit oasis7-ci 0.1.0 rust-cli-v1 release")
        upgrade_commit_sha = _git(shadow_repo, "rev-parse", "HEAD")

        upgrade_receipt = {
            "candidate_full_status": "passed",
            "cost_telemetry_baseline": cost_baseline_report,
            "independent_review_approved": True,
            "replay_audit": replay_audit_report,
        }
        upgrade_decision = admit_release(
            repo_root=shadow_repo,
            policy_toml_path=shadow_repo / "ci" / "policy.toml",
            manifest_path=shadow_repo / "third_party" / "oasis7-ci" / "RELEASE_MANIFEST.json",
            receipt=upgrade_receipt,
            binary_path=binary_path,
            verifier_runner=lambda cmd: subprocess.run(
                cmd,
                cwd=str(shadow_repo),
                capture_output=True,
                text=True,
                check=False,
            ),
        )
        if not upgrade_decision.get("admitted") or upgrade_decision.get("errors"):
            raise ShadowParityError(f"rust-cli-v1 Steps A-D upgrade admission failed: {upgrade_decision}")

        # Verify Step C genuinely invokes the real cold-bootstrapped binary (1-line comment drift -> rejected!)
        clean_rust_yml = (shadow_repo / ".github" / "workflows" / "rust.yml").read_text(encoding="utf-8")
        (shadow_repo / ".github" / "workflows" / "rust.yml").write_text(
            clean_rust_yml + "# unauthorized manual workflow drift\n",
            encoding="utf-8",
        )
        drift_probe = admit_release(
            repo_root=shadow_repo,
            policy_toml_path=shadow_repo / "ci" / "policy.toml",
            manifest_path=shadow_repo / "third_party" / "oasis7-ci" / "RELEASE_MANIFEST.json",
            receipt=upgrade_receipt,
            binary_path=binary_path,
            verifier_runner=lambda cmd: subprocess.run(
                cmd,
                cwd=str(shadow_repo),
                capture_output=True,
                text=True,
                check=False,
            ),
        )
        (shadow_repo / ".github" / "workflows" / "rust.yml").write_text(clean_rust_yml, encoding="utf-8")
        if drift_probe.get("admitted") or (drift_probe.get("steps") or {}).get("step_c", {}).get("passed"):
            raise ShadowParityError("real oasis7-ci verify-workflows --check failed to reject manual YAML drift")

        # 3. Commit 3: 1-Commit Rollback via `git revert --no-edit HEAD` -> `python-v0`
        _git(shadow_repo, "revert", "--no-edit", "HEAD")
        rollback_commit_sha = _git(shadow_repo, "rev-parse", "HEAD")

        corpus_path = _ensure_repo_rel_file(
            root,
            "scripts/governance/ci_replay/curated_corpus.json",
            "scripts/governance/ci_replay/curated_corpus.json",
        )
        raw_corpus = json.loads(corpus_path.read_text(encoding="utf-8"))
        complete_v0_corpus = {
            **raw_corpus,
            "samples": [
                s
                for s in (raw_corpus.get("samples") or ())
                if isinstance(s, Mapping) and s.get("preserved_material_complete") is True
            ],
        }
        v0_replay_audit = run_v0_selfcheck(root, complete_v0_corpus)
        rollback_receipt = {
            "candidate_full_status": "passed",
            "cost_telemetry_baseline": cost_baseline_report,
            "independent_review_approved": True,
            "replay_audit": v0_replay_audit,
        }
        rollback_decision = admit_release(
            repo_root=shadow_repo,
            policy_toml_path=shadow_repo / "ci" / "policy.toml",
            manifest_path=shadow_repo / "third_party" / "oasis7-ci" / "RELEASE_MANIFEST.json",
            receipt=rollback_receipt,
            baseline_workflows=baseline_workflow_digests,
        )
        if not rollback_decision.get("admitted") or rollback_decision.get("errors"):
            raise ShadowParityError(f"python-v0 1-commit rollback admission failed: {rollback_decision}")

    return {
        "baseline_commit_sha": baseline_commit_sha,
        "bootstrap": boot_metrics,
        "manifest": manifest_dict,
        "passed": True,
        "real_binary_drift_rejection_verified": True,
        "rollback_commit_sha": rollback_commit_sha,
        "rollback_decision": rollback_decision,
        "upgrade_commit_sha": upgrade_commit_sha,
        "upgrade_decision": upgrade_decision,
    }


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Read-only shadow parity harness & Steps A-D bidirectional admission drill for oasis7-ci."
    )
    parser.add_argument(
        "--repo-root",
        type=Path,
        default=Path.cwd(),
        help="Path to Oasis7 repository root (default: current working directory)",
    )
    parser.add_argument(
        "--json",
        action="store_true",
        help="Emit full structured JSON shadow parity and admission drill report",
    )
    parser.add_argument(
        "--replay-stdin-adapter",
        choices=("v0-baseline", "rust-dark", "rust-candidate"),
        default=None,
        help=argparse.SUPPRESS,
    )
    parser.add_argument(
        "--binary-path",
        type=Path,
        default=None,
        help=argparse.SUPPRESS,
    )
    args = parser.parse_args(list(argv) if argv is not None else None)

    if args.replay_stdin_adapter is not None:
        return _handle_replay_stdin_adapter(args.replay_stdin_adapter, args.binary_path)

    try:
        repo_root = _ensure_non_symlink_dir(args.repo_root, "repo_root")
        with tempfile.TemporaryDirectory(prefix="oasis7-ci-shadow-cli-") as tmp_str:
            preboot = bootstrap_real_oasis7_ci(repo_root, work_dir=Path(tmp_str) / "boot")
            parity = run_shadow_parity_suite(repo_root, prebootstrapped=preboot)
            drill = run_real_engine_bidirectional_admission_drill(
                repo_root,
                prebootstrapped=preboot,
                replay_audit_report=parity["r4_curated_replay"]["dark_default_audit"],
                cost_baseline_report=parity["cost_baseline_report"],
            )
    except Exception as exc:
        if args.json:
            err_doc = {
                "error": str(exc),
                "error_type": type(exc).__name__,
                "passed": False,
            }
            sys.stdout.write(json.dumps(err_doc, sort_keys=True, indent=2) + "\n")
        else:
            print(f"error: shadow parity failed ({type(exc).__name__}): {exc}", file=sys.stderr)
        return 1

    combined = {
        "bidirectional_admission_drill": {
            "passed": drill["passed"],
            "real_binary_drift_rejection_verified": drill["real_binary_drift_rejection_verified"],
            "rollback_carrier_kind": drill["rollback_decision"]["carrier_kind"],
            "rollback_ci_version": drill["rollback_decision"]["ci_version"],
            "rollback_decision": drill["rollback_decision"],
            "upgrade_carrier_kind": drill["upgrade_decision"]["carrier_kind"],
            "upgrade_ci_version": drill["upgrade_decision"]["ci_version"],
            "upgrade_decision": drill["upgrade_decision"],
        },
        "bootstrap": parity["bootstrap"],
        "passed": bool(parity["passed"] and drill["passed"]),
        "schema_version": 1,
        "shadow_parity": {
            "cache_identity": parity["cache_identity"],
            "health": parity["health"],
            "live_workspace_graph": parity["live_workspace_graph"],
            "partition_tier2": parity["partition_tier2"],
            "r1_audit": parity["r1_audit"],
            "r4_curated_replay": parity["r4_curated_replay"],
            "subcommands_verified": parity["subcommands_verified"],
            "workflows": parity["workflows"],
        },
    }
    if args.json:
        sys.stdout.write(json.dumps(combined, sort_keys=True, indent=2) + "\n")
    else:
        print(
            "ok: oasis7-ci shadow parity & Steps A-D bidirectional admission drill passed "
            f"(boot={parity['bootstrap']['bootstrap_elapsed_seconds']:.2f}s, "
            f"subcommands={len(parity['subcommands_verified'])}, "
            f"workspace_packages={parity['live_workspace_graph']['check_graph']['package_count']}, "
            f"r4_samples={parity['r4_curated_replay']['complete_sample_count']})"
        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
