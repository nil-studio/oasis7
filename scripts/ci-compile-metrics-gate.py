#!/usr/bin/env python3
"""Thin CLI wrapper delegating compile-metrics regression gating to `oasis7-ci compile-metrics-gate`."""
from __future__ import annotations

import argparse
import math
import os
from pathlib import Path
import subprocess
import sys
import tempfile

IDENTITY_FIELDS = (
    "package",
    "binary",
    "check_only",
    "no_default_features",
    "warm_check_enabled",
)
LEGACY_IDENTITY_FIELDS = IDENTITY_FIELDS[:-1]
KNOWN_METRICS = (
    "package_count",
    "cargo_check_seconds",
    "cargo_build_release_seconds",
    "release_binary_bytes",
    "cargo_check_warm_seconds",
)

REPOSITORY_ROOT = Path(__file__).resolve().parent.parent
_SCRIPT_REPO_ROOT = REPOSITORY_ROOT
_REAL_SUBPROCESS_RUN = subprocess.run
_BIN_CACHE: Path | None = None


def parse_regression_threshold(raw_value: str) -> float:
    try:
        value = float(raw_value)
    except ValueError as exc:
        raise argparse.ArgumentTypeError("must be a number") from exc
    if not math.isfinite(value) or value < 0:
        raise argparse.ArgumentTypeError("must be finite and non-negative")
    return value


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Enforce compile-metrics regression thresholds from comparison.json."
    )
    parser.add_argument("--comparison", required=True, help="Path to comparison.json")
    parser.add_argument("--max-package-count-regression-pct", type=parse_regression_threshold, default=None)
    parser.add_argument("--max-cargo-check-regression-pct", type=parse_regression_threshold, default=None)
    parser.add_argument("--max-cargo-build-release-regression-pct", type=parse_regression_threshold, default=None)
    parser.add_argument("--max-release-binary-bytes-regression-pct", type=parse_regression_threshold, default=None)
    parser.add_argument("--max-cargo-check-warm-regression-pct", type=parse_regression_threshold, default=None)
    parser.add_argument("--require-wasmtime-absent", action="store_true")
    return parser.parse_args(argv)


def _supports_compile_metrics_gate(cand: Path) -> bool:
    if not cand.is_file() or not os.access(cand, os.X_OK):
        return False
    try:
        proc = _REAL_SUBPROCESS_RUN([str(cand), "compile-metrics-gate", "--help"], capture_output=True, text=True)
        return proc.returncode == 0
    except OSError:
        return False


def _resolve_oasis7_ci_bin() -> Path:
    global _BIN_CACHE
    env_bin = os.environ.get("OASIS7_CI_BIN", "")
    if env_bin and _supports_compile_metrics_gate(Path(env_bin)):
        return Path(env_bin)
    if _BIN_CACHE is not None and _supports_compile_metrics_gate(_BIN_CACHE):
        return _BIN_CACHE
    runner_tmp = os.environ.get("RUNNER_TEMP") or tempfile.gettempdir()
    temp_target = Path(runner_tmp) / f"oasis7-ci-cmg-{os.getuid()}"
    roots = list(dict.fromkeys((_SCRIPT_REPO_ROOT, REPOSITORY_ROOT, Path.cwd())))
    candidates = [
        Path("/opt/oasis7-ci/1.6.0/bin/oasis7-ci"),
        Path("/opt/oasis7-ci/1.5.0/bin/oasis7-ci"),
        temp_target / "release/oasis7-ci",
        *(base / f"tools/oasis7-ci/target/{prof}/oasis7-ci" for base in roots for prof in ("release", "debug")),
    ]
    for cand in candidates:
        if _supports_compile_metrics_gate(cand):
            _BIN_CACHE = cand
            return cand
    build_env = {k: v for k, v in os.environ.items() if k != "RUSTC_WRAPPER"}
    for base in roots:
        for rel in ("third_party/oasis7-ci/Cargo.toml", "tools/oasis7-ci/Cargo.toml"):
            manifest = base / rel
            if manifest.is_file() and (manifest.parent / 'src/compile_metrics_gate.rs').is_file():
                proc = _REAL_SUBPROCESS_RUN(
                    [
                        "cargo",
                        "build",
                        "--release",
                        "--locked",
                        "--offline",
                        "--manifest-path",
                        str(manifest),
                        "--target-dir",
                        str(temp_target),
                    ],
                    capture_output=True,
                    text=True,
                    env=build_env,
                )
                built = temp_target / "release/oasis7-ci"
                if proc.returncode == 0 and _supports_compile_metrics_gate(built):
                    _BIN_CACHE = built
                    return built
    raise RuntimeError("unable to resolve native oasis7-ci compile-metrics-gate binary")


def _prepare_comparison_input(path: Path, tmp_stack: tempfile.TemporaryDirectory | None = None) -> tuple[str, tempfile.TemporaryDirectory | None]:
    try:
        raw = path.read_text(encoding="utf-8")
    except OSError:
        return str(path), None
    if "NaN" not in raw and "Infinity" not in raw:
        return str(path), None
    import itertools, json
    seq = itertools.count()
    seen = False
    def _on_const(_token: str) -> str:
        nonlocal seen
        seen = True
        return f"__NON_FINITE_{next(seq)}__"
    try:
        doc = json.loads(raw, parse_constant=_on_const)
    except ValueError:
        return str(path), None
    if not seen:
        return str(path), None
    td = tempfile.TemporaryDirectory(prefix="oasis7-cmg-norm-")
    norm_path = Path(td.name) / "comparison.json"
    norm_path.write_text(json.dumps(doc), encoding="utf-8")
    return str(norm_path), td


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    comp_arg, norm_td = _prepare_comparison_input(Path(args.comparison))
    cmd = [
        str(_resolve_oasis7_ci_bin()),
        "compile-metrics-gate",
        "--repo-root",
        str(REPOSITORY_ROOT),
        "--comparison",
        comp_arg,
    ]
    if args.require_wasmtime_absent:
        cmd.append("--require-wasmtime-absent")
    for flag, val in (
        ("--max-package-count-regression-pct", args.max_package_count_regression_pct),
        ("--max-cargo-check-regression-pct", args.max_cargo_check_regression_pct),
        ("--max-cargo-build-release-regression-pct", args.max_cargo_build_release_regression_pct),
        ("--max-release-binary-bytes-regression-pct", args.max_release_binary_bytes_regression_pct),
        ("--max-cargo-check-warm-regression-pct", args.max_cargo_check_warm_regression_pct),
    ):
        if val is not None:
            cmd.extend([flag, repr(val)])
    try:
        proc = _REAL_SUBPROCESS_RUN(cmd, capture_output=True, text=True)
    finally:
        if norm_td is not None:
            norm_td.cleanup()
    if proc.stdout:
        sys.stdout.write(proc.stdout)
    if proc.stderr:
        if proc.returncode == 1 and not proc.stdout:
            msg = proc.stderr.strip().removeprefix("compile-metrics-gate: ").removeprefix("error: ")
            sys.stdout.write(f"gate: FAIL: {msg}\n")
        elif proc.returncode != 1:
            sys.stderr.write(proc.stderr)
    return proc.returncode


if __name__ == "__main__":
    raise SystemExit(main())
