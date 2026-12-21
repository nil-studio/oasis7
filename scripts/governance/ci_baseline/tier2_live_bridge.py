#!/usr/bin/env python3
"""Live Tier-2 dual-pool suite inventory extractor and `oasis7-ci partition-tier2` dark bridge.

Dynamically extracts timing/lease/membership-sensitive full-profile suites and parallel suites
from `scripts/ci-required-scope.json` without any hardcoded workspace business crate literals,
reads `enable_tier2_dual_pool` from `ci/policy.toml` (default `false`), and invokes the frozen
`third_party/oasis7-ci` binary (`partition-tier2 --enforce-budget --json`) to verify
`--test-threads=1` serial-timing-pool isolation, disjoint conservation, and `<= 90m` wall-clock
budget readiness for `Sub-3c PR 2/2`.
"""

from __future__ import annotations

import argparse
from collections.abc import Mapping, Sequence
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import tomllib
from typing import Any

_GOV_DIR = Path(__file__).resolve().parents[1]
if str(_GOV_DIR) not in sys.path:
    sys.path.insert(0, str(_GOV_DIR))

from ci_launcher.oasis7_ci_launcher import package_frozen_rust_bundle, resolve_or_bootstrap_binary  # type: ignore[import-not-found]

DEFAULT_PARALLEL_SHARDS = 4
DEFAULT_MAX_WALL_CLOCK_MINUTES = 90

_TIMING_KEYWORDS: tuple[str, ...] = (
    "wire3_membership",
    "wire3_four_live",
    "wire3_node",
    "lease",
    "quorum",
    "timeout",
    "deadline",
    "rollback",
    "failed_start",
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


def read_tier2_dual_pool_flag(repo_root: Path) -> bool:
    """Read `[feature_flags].enable_tier2_dual_pool` from `ci/policy.toml` (default `False`)."""
    policy_path = repo_root / "ci" / "policy.toml"
    if not policy_path.is_file() or policy_path.is_symlink():
        return False
    doc = tomllib.loads(policy_path.read_text(encoding="utf-8"))
    ff = doc.get("feature_flags")
    if not isinstance(ff, Mapping):
        return False
    return bool(ff.get("enable_tier2_dual_pool") is True)


def extract_live_tier2_suites(
    repo_root: Path | str,
    *,
    scope_config_rel_path: str = "scripts/ci-required-scope.json",
) -> list[dict[str, Any]]:
    """Extract Tier-2 suite inventory dynamically from `scripts/ci-required-scope.json`."""
    root = Path(repo_root)
    if root.is_symlink():
        raise ValueError(f"repo_root must not be a symlink: {root}")
    root = root.resolve()
    cfg_path = root / scope_config_rel_path
    if cfg_path.is_symlink() or not cfg_path.is_file():
        raise ValueError(f"missing or symlink scope config: {cfg_path}")

    cfg = json.loads(cfg_path.read_text(encoding="utf-8"))
    seen_ids: set[str] = set()
    suites: list[dict[str, Any]] = []

    # 1) Deferred formal/BFT multi-node full-profile cases -> serial timing-sensitive suites
    deferred = cfg.get("formal_deferred_ordinary_cases")
    if isinstance(deferred, Mapping):
        for binary_name, selectors in sorted(deferred.items()):
            if not isinstance(binary_name, str) or not isinstance(selectors, Sequence):
                continue
            for idx, sel in enumerate(selectors):
                if not isinstance(sel, str) or not sel.strip():
                    continue
                leaf = sel.rsplit("::", 1)[-1]
                suite_id = f"serial_timing_{binary_name}_{idx}_{leaf}"
                if suite_id in seen_ids:
                    continue
                seen_ids.add(suite_id)
                suites.append(
                    {
                        "binary_name": binary_name,
                        "estimated_duration_ms": 90_000,
                        "suite_id": suite_id,
                        "tags": ["timing-bft", "quorum-lease"],
                        "timing_sensitive": True,
                    }
                )

    # 2) Registered ordinary/full scale contract targets -> classify timing vs parallel CPU-bound
    hc_fallback: Mapping[str, Any] | None = None
    if "ordinary_harness_costs" not in cfg:
        hc_sibling = (root / scope_config_rel_path).with_name("ci-ordinary-harness-costs.json")
        if hc_sibling.is_file() and not hc_sibling.is_symlink():
            try:
                loaded_hc = json.loads(hc_sibling.read_text(encoding="utf-8"))
                if isinstance(loaded_hc, Mapping):
                    cand_hc = loaded_hc.get("ordinary_harness_costs")
                    hc_fallback = cand_hc if isinstance(cand_hc, Mapping) else loaded_hc
            except (OSError, ValueError, TypeError):
                hc_fallback = None
    target_rows: list[Any] = []
    for section_key in ("ordinary_harness_costs", "ordinary_scale_contract"):
        sec_obj = cfg.get(section_key)
        if sec_obj is None and section_key == "ordinary_harness_costs":
            sec_obj = hc_fallback
        if isinstance(sec_obj, Mapping):
            for cand_rows in sec_obj.values():
                if (
                    isinstance(cand_rows, Sequence)
                    and not isinstance(cand_rows, (str, bytes))
                    and cand_rows
                    and isinstance(cand_rows[0], Mapping)
                ):
                    target_rows.extend(cand_rows)
    if not target_rows:
        cand_hd = cfg.get("ordinary_host_docker_targets")
        if isinstance(cand_hd, Sequence) and not isinstance(cand_hd, (str, bytes)):
            target_rows = cand_hd

    for idx, row in enumerate(target_rows):
        if not isinstance(row, Mapping):
            continue
        pkg = str(row.get("package") or "pkg")
        t_name = str(row.get("target_name") or pkg)
        variant = str(row.get("variant") or "required")
        selector = str(row.get("selector") or "")
        raw_ms = row.get("elapsed_ms", 15_000)
        dur_ms = max(1_000, min(600_000, int(raw_ms) if isinstance(raw_ms, (int, float)) else 15_000))

        haystack = f"{t_name}::{selector}".lower()
        is_timing = any(kw in haystack for kw in _TIMING_KEYWORDS)
        sel_slug = selector.rsplit("::", 1)[-1] if selector else "all"
        prefix = "serial_timing" if is_timing else "parallel_suite"
        suite_id = f"{prefix}_{idx}_{pkg}_{t_name}_{variant}_{sel_slug}"
        suite_id = "".join(ch if (ch.isalnum() or ch in "_-:") else "_" for ch in suite_id)
        if suite_id in seen_ids:
            continue
        seen_ids.add(suite_id)
        suites.append(
            {
                "binary_name": t_name,
                "estimated_duration_ms": dur_ms,
                "suite_id": suite_id,
                "tags": ["timing-lease"] if is_timing else ["cpu-bound"],
                "timing_sensitive": is_timing,
            }
        )

    if not suites:
        raise ValueError(f"no Tier-2 suites extracted from {cfg_path}")
    return suites


def build_live_tier2_input_toml(
    suites: Sequence[Mapping[str, Any]],
    *,
    enable_tier2_dual_pool: bool = False,
    execution_mode: str = "default",
    parallel_shard_count: int = DEFAULT_PARALLEL_SHARDS,
    max_wall_clock_minutes: int = DEFAULT_MAX_WALL_CLOCK_MINUTES,
) -> str:
    """Serialize extracted suites into `oasis7-ci partition-tier2` TOML input."""
    if not suites:
        raise ValueError("suites must not be empty")
    lines = [
        "[policy]",
        f"enable_tier2_dual_pool = {'true' if enable_tier2_dual_pool else 'false'}",
        f"execution_mode = {_toml_quote(execution_mode)}",
        'serial_timing_tag_patterns = ["timing-*", "quorum-lease"]',
        'serial_timing_prefix_patterns = ["serial_timing_"]',
        f"parallel_shard_count = {int(parallel_shard_count)}",
        f"max_wall_clock_minutes = {int(max_wall_clock_minutes)}",
        "require_nonempty_serial_matches = true",
    ]
    for item in suites:
        lines.extend(
            [
                "",
                "[[suites]]",
                f"suite_id = {_toml_quote(str(item['suite_id']))}",
                f"binary_name = {_toml_quote(str(item['binary_name']))}",
                f"estimated_duration_ms = {int(item['estimated_duration_ms'])}",
                f"timing_sensitive = {'true' if item.get('timing_sensitive') else 'false'}",
                f"tags = {_toml_str_list([str(t) for t in (item.get('tags') or ())])}",
            ]
        )
    return "\n".join(lines) + "\n"


def _resolve_tier2_oasis7_ci_binary(
    repo_root: Path,
    *,
    binary_path: Path | None = None,
    cache_root: Path | None = None,
    prebuilt_bin_dir: Path | None = Path("/opt/oasis7-ci"),
) -> Path:
    if binary_path is not None:
        return binary_path.resolve()
    bundle_dir = repo_root / "third_party" / "oasis7-ci"
    eff_cache = cache_root or (Path(tempfile.gettempdir()) / "oasis7-ci-tier2-bridge-cache")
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


def run_live_tier2_partition_bridge(
    repo_root: Path | str,
    *,
    candidate_preview: bool = False,
    enable_dual_pool_override: bool | None = None,
    execution_mode: str = "default",
    parallel_shard_count: int = DEFAULT_PARALLEL_SHARDS,
    max_wall_clock_minutes: int = DEFAULT_MAX_WALL_CLOCK_MINUTES,
    binary_path: Path | None = None,
    cache_root: Path | None = None,
) -> dict[str, Any]:
    """Extract live Tier-2 suites and run `oasis7-ci partition-tier2 --enforce-budget --json`."""
    root = Path(repo_root)
    if root.is_symlink():
        raise ValueError(f"repo_root must not be a symlink: {root}")
    root = root.resolve()

    eff_enable = (
        read_tier2_dual_pool_flag(root)
        if enable_dual_pool_override is None
        else bool(enable_dual_pool_override)
    )
    suites = extract_live_tier2_suites(root)
    toml_text = build_live_tier2_input_toml(
        suites,
        enable_tier2_dual_pool=eff_enable,
        execution_mode=execution_mode,
        parallel_shard_count=parallel_shard_count,
        max_wall_clock_minutes=max_wall_clock_minutes,
    )

    bin_file = _resolve_tier2_oasis7_ci_binary(root, binary_path=binary_path, cache_root=cache_root)

    with tempfile.TemporaryDirectory(prefix="oasis7-ci-tier2-live-") as tmp_str:
        in_path = Path(tmp_str) / "live_tier2_suites.toml"
        in_path.write_text(toml_text, encoding="utf-8")
        cmd = [str(bin_file), "partition-tier2", "--input", str(in_path), "--enforce-budget", "--json"]
        if candidate_preview:
            cmd.insert(2, "--candidate-preview")
        proc = subprocess.run(cmd, capture_output=True, text=True, check=False, timeout=60.0)

    if proc.returncode != 0 or not proc.stdout.strip():
        detail = (proc.stderr or proc.stdout or "partition-tier2 failed").strip()
        raise RuntimeError(f"oasis7-ci partition-tier2 failed ({proc.returncode}): {detail}")

    plan = json.loads(proc.stdout)
    return {
        "extracted_suite_count": len(suites),
        "partition_plan": plan,
        "policy_enable_tier2_dual_pool": eff_enable,
        "schema_version": 1,
    }


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo-root", type=Path, default=Path.cwd())
    parser.add_argument("--candidate-preview", action="store_true")
    parser.add_argument("--execution-mode", choices=("default", "shadow", "candidate-full"), default="default")
    parser.add_argument("--parallel-shards", type=int, default=DEFAULT_PARALLEL_SHARDS)
    parser.add_argument("--max-wall-clock-minutes", type=int, default=DEFAULT_MAX_WALL_CLOCK_MINUTES)
    parser.add_argument("--output", type=Path, default=None)
    args = parser.parse_args(list(argv) if argv is not None else None)

    report = run_live_tier2_partition_bridge(
        args.repo_root,
        candidate_preview=args.candidate_preview,
        execution_mode=args.execution_mode,
        parallel_shard_count=args.parallel_shards,
        max_wall_clock_minutes=args.max_wall_clock_minutes,
    )
    encoded = json.dumps(report, sort_keys=True, indent=2) + "\n"
    if args.output is not None:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(encoded, encoding="utf-8")
    else:
        sys.stdout.write(encoded)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
