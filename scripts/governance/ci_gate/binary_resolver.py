#!/usr/bin/env python3
"""Canonical `ci/policy.toml`-driven `oasis7-ci` version and binary resolver (#10246).

Eliminates hardcoded `/opt/oasis7-ci/1.x.y` version ladders, mixed-version
container resolution, and unoptimized worktree `target/debug` fallback builds
across outer CI Python helpers.
"""

from __future__ import annotations

import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import tomllib
from typing import Callable

DEFAULT_FALLBACK_CI_VERSION = "1.6.0"
_SEMVER_RE = re.compile(r"\A[0-9]+\.[0-9]+\.[0-9]+\Z", re.ASCII)


def _candidate_roots(*roots: Path | str | None) -> list[Path]:
    ordered: list[Path] = []
    seen: set[Path] = set()
    ws_env = os.environ.get("GITHUB_WORKSPACE", "")
    raw_items: list[Path | str | None] = [*roots, Path(ws_env) if ws_env else None, Path.cwd()]
    for item in raw_items:
        if item is None:
            continue
        p = Path(item).resolve()
        if p not in seen:
            seen.add(p)
            ordered.append(p)
    return ordered


def read_policy_ci_version(*roots: Path | str | None, fallback: str = DEFAULT_FALLBACK_CI_VERSION) -> str:
    for base in _candidate_roots(*roots):
        pol = base / "ci/policy.toml"
        if pol.is_file() and not pol.is_symlink():
            try:
                doc = tomllib.loads(pol.read_text(encoding="utf-8"))
            except (OSError, tomllib.TOMLDecodeError):
                continue
            ver = doc.get("ci_version")
            if isinstance(ver, str) and _SEMVER_RE.fullmatch(ver):
                return ver
    return fallback


def shared_release_target_dir(ci_version: str) -> Path:
    runner_tmp = os.environ.get("RUNNER_TEMP") or tempfile.gettempdir()
    return Path(runner_tmp) / f"oasis7-ci-{ci_version}-{os.getuid()}"


def binary_matches_version(cand: Path, expected_version: str) -> bool:
    if not cand.is_file() or not os.access(cand, os.X_OK):
        return False
    try:
        proc = subprocess.run(
            [str(cand), "--version"],
            capture_output=True,
            text=True,
            timeout=10,
        )
    except (OSError, subprocess.SubprocessError):
        return False
    return proc.returncode == 0 and proc.stdout.strip() == f"oasis7-ci {expected_version}"


def resolve_policy_oasis7_ci_bin(
    *roots: Path | str | None,
    check_fn: Callable[[Path], bool] | None = None,
    subprocess_run: Callable[..., subprocess.CompletedProcess] = subprocess.run,
    required_source_rel: str | None = None,
) -> Path:
    def _usable(cand: Path, *, require_exact_version: bool = False, ci_ver: str = "") -> bool:
        if not cand.is_file() or not os.access(cand, os.X_OK):
            return False
        if require_exact_version and ci_ver and not binary_matches_version(cand, ci_ver):
            return False
        if check_fn is not None and not check_fn(cand):
            return False
        return True

    env_bin = os.environ.get("OASIS7_CI_BIN", "")
    if env_bin:
        env_path = Path(env_bin)
        if _usable(env_path):
            return env_path

    cand_roots = _candidate_roots(*roots)
    ci_version = read_policy_ci_version(*cand_roots)
    temp_target = shared_release_target_dir(ci_version)

    prebuilt = Path(f"/opt/oasis7-ci/{ci_version}/bin/oasis7-ci")
    if _usable(prebuilt):
        return prebuilt

    if sys.platform == "linux" and os.uname().machine in ("x86_64", "amd64"):
        for base in cand_roots:
            bundled = base / "third_party/oasis7-ci/bin/linux-x86_64/oasis7-ci"
            if _usable(bundled, require_exact_version=True, ci_ver=ci_version):
                return bundled

    temp_built = temp_target / "release/oasis7-ci"
    if _usable(temp_built):
        return temp_built

    for base in cand_roots:
        for prof in ("release", "debug"):
            wt_bin = base / f"tools/oasis7-ci/target/{prof}/oasis7-ci"
            if _usable(wt_bin, require_exact_version=(check_fn is None), ci_ver=ci_version):
                return wt_bin

    build_env = {k: v for k, v in os.environ.items() if k != "RUSTC_WRAPPER"}
    for base in cand_roots:
        for rel_manifest in ("third_party/oasis7-ci/Cargo.toml", "tools/oasis7-ci/Cargo.toml"):
            manifest = base / rel_manifest
            if not manifest.is_file():
                continue
            if required_source_rel and not (manifest.parent / required_source_rel).is_file():
                continue
            proc = subprocess_run(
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
            if getattr(proc, "returncode", 0) == 0 and _usable(temp_built):
                return temp_built

    raise RuntimeError(f"unable to resolve native oasis7-ci {ci_version} binary")
