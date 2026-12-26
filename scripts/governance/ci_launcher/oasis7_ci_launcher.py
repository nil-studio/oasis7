#!/usr/bin/env python3
"""Frozen pure-text offline release bundle packager and content-addressed binary cache launcher.

Implements Phase 2 Sub-2C of the versioned CI foundation package design (ADR-1, §4.1, §7.2):
1. Pure-text frozen Rust snapshot packaging with full offline Cargo vendor source-replacement closure
   (including deterministic zero-dependency vendor anchor compatibility with release_admission.py).
2. Fail-closed frozen bundle integrity verification (non-symlink tree, UTF-8/TOML checks,
   .cargo-checksum.json file coverage, zero compiled binaries, exact source_tree_sha256 parity).
3. Prebuilt container binary & local content-addressed binary cache fast path (<10ms warm hit,
   zero cargo invocation) plus empty-CARGO_HOME `--locked --offline` isolated cold bootstrap (<=10s).
"""

from __future__ import annotations

import argparse
from dataclasses import dataclass
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import platform
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import time
import tomllib
from typing import Any, Sequence


CARRIER_KIND_RUST_CLI_V1 = "rust-cli-v1"
DEFAULT_BINARY_NAME = "oasis7-ci"
OFFLINE_ANCHOR_CRATE_NAME = "oasis7_ci_offline_anchor"
CACHE_META_FILENAME = ".meta.json"
CACHE_META_SCHEMA_VERSION = 1
DEFAULT_MAX_BOOTSTRAP_SECONDS = 10.0

_HEX64_RE = re.compile(r"^[0-9a-f]{64}$")
_SAFE_VERSION_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$")
_SAFE_TOKEN_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$")

_OFFLINE_CARGO_CONFIG_TOML = (
    "[source.crates-io]\n"
    'replace-with = "vendored-sources"\n'
    "\n"
    "[source.vendored-sources]\n"
    'directory = "vendor"\n'
)

_OFFLINE_ANCHOR_CARGO_TOML = (
    "[package]\n"
    f'name = "{OFFLINE_ANCHOR_CRATE_NAME}"\n'
    'version = "0.1.0"\n'
    'edition = "2024"\n'
    "publish = false\n"
    "\n"
    "[lib]\n"
    'path = "src/lib.rs"\n'
)

_OFFLINE_ANCHOR_LIB_RS = (
    "//! Pure-text offline vendor closure anchor for zero-dependency oasis7-ci bundles.\n"
)


class LauncherError(RuntimeError):
    """Base error for fail-closed oasis7-ci bundle packaging and cached launcher failures."""


class BundleVerificationError(LauncherError, ValueError):
    """Raised when a frozen source bundle or source workspace violates pure-text integrity."""

    def __init__(self, errors: Sequence[str]) -> None:
        self.errors = tuple(errors)
        super().__init__("; ".join(self.errors))


class CacheIntegrityError(LauncherError):
    """Raised when a prebuilt or cached binary/receipt fails zero-trust integrity verification."""


class ToolchainUnavailableError(LauncherError):
    """Raised when host rustc or cargo is missing or unusable."""


class BootstrapBuildError(LauncherError):
    """Raised when cold-offline cargo build fails."""


class BootstrapBudgetExceededError(LauncherError):
    """Raised when cold-offline bootstrap exceeds the configured wall-clock budget."""


@dataclass(frozen=True)
class RustToolchainInfo:
    rustc_bin: str
    rustc_version: str
    release: str
    host_triple: str
    commit_hash: str | None
    rustc_version_hash: str
    cargo_version: str | None = None

    def to_dict(self) -> dict[str, Any]:
        return {
            "cargo_version": self.cargo_version,
            "commit_hash": self.commit_hash,
            "host_triple": self.host_triple,
            "release": self.release,
            "rustc_bin": self.rustc_bin,
            "rustc_version": self.rustc_version,
            "rustc_version_hash": self.rustc_version_hash,
        }


@dataclass(frozen=True)
class BootstrapResolution:
    binary_path: Path
    binary_sha256: str
    ci_version: str
    source_tree_sha256: str
    host_triple: str
    rustc_version: str
    rustc_version_hash: str
    cache_key: str
    cache_hit: bool
    resolution_source: str
    elapsed_ms: float
    bootstrap_elapsed_ms: float
    bootstrap_elapsed_seconds: float

    def to_dict(self) -> dict[str, Any]:
        return {
            "binary_path": str(self.binary_path),
            "binary_sha256": self.binary_sha256,
            "bootstrap_elapsed_ms": round(self.bootstrap_elapsed_ms, 3),
            "bootstrap_elapsed_seconds": round(self.bootstrap_elapsed_seconds, 6),
            "cache_hit": self.cache_hit,
            "cache_key": self.cache_key,
            "ci_version": self.ci_version,
            "elapsed_ms": round(self.elapsed_ms, 3),
            "host_triple": self.host_triple,
            "resolution_source": self.resolution_source,
            "rustc_version": self.rustc_version,
            "rustc_version_hash": self.rustc_version_hash,
            "source_tree_sha256": self.source_tree_sha256,
        }


def _load_release_admission_helpers() -> tuple[Any, Any]:
    try:
        from ci_admission.release_admission import (  # type: ignore[import-not-found]
            compute_source_tree_sha256 as _compute,
            scan_for_compiled_binaries as _scan,
        )

        return _compute, _scan
    except ImportError:
        pass

    here = Path(__file__)
    if here.is_symlink():
        raise LauncherError(f"launcher module must not be a symlink: {here}")
    gov_dir = here.resolve().parents[1]
    adm_dir = gov_dir / "ci_admission"
    adm_file = adm_dir / "release_admission.py"
    if gov_dir.is_symlink() or adm_dir.is_symlink() or adm_file.is_symlink() or not adm_file.is_file():
        raise LauncherError(f"trusted sibling release_admission.py missing or invalid: {adm_file}")
    spec = importlib.util.spec_from_file_location("_oasis7_ci_release_admission", adm_file)
    if spec is None or spec.loader is None:
        raise LauncherError(f"unable to load release_admission helper from {adm_file}")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod.compute_source_tree_sha256, mod.scan_for_compiled_binaries


compute_source_tree_sha256, scan_for_compiled_binaries = _load_release_admission_helpers()

_TOOLCHAIN_PROBE_CACHE: dict[tuple[str, str], RustToolchainInfo] = {}


def _reject_nonfinite_json_constant(token: str) -> Any:
    raise ValueError(f"non-finite JSON constant is not allowed: {token}")


def _strict_json_loads(raw: str) -> Any:
    return json.loads(raw, parse_constant=_reject_nonfinite_json_constant)


def _canonical_pretty_json(obj: Any) -> str:
    return json.dumps(obj, sort_keys=True, indent=2, allow_nan=False, ensure_ascii=False) + "\n"


def _sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _sha256_file(path: Path) -> str:
    hasher = hashlib.sha256()
    with path.open("rb") as handle:
        while True:
            chunk = handle.read(65536)
            if not chunk:
                break
            hasher.update(chunk)
    return hasher.hexdigest()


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
        if not part or part == ".":
            continue
        current = current / part
        if current.is_symlink():
            return True
    return False


_STRIPPED_TOOLCHAIN_ENV_EXACT = frozenset(
    {
        "CARGO_ENCODED_RUSTDOCFLAGS",
        "CARGO_ENCODED_RUSTFLAGS",
        "CARGO_INSTALL_ROOT",
        "CARGO_TARGET_DIR",
        "RUSTC",
        "RUSTC_WORKSPACE_WRAPPER",
        "RUSTC_WRAPPER",
        "RUSTDOC",
        "RUSTDOCFLAGS",
        "RUSTFLAGS",
    }
)
_STRIPPED_TOOLCHAIN_ENV_PREFIXES = (
    "CARGO_ALIAS_",
    "CARGO_BUILD_",
    "CARGO_ENV_",
    "CARGO_NET_",
    "CARGO_PROFILE_",
    "CARGO_REGISTRIES_",
    "CARGO_SOURCE_",
)
_STRIPPED_CARGO_TARGET_ENV_RE = re.compile(
    r"^CARGO_TARGET_[A-Z0-9_]+_(?:LINKER|RUNNER|RUSTDOCFLAGS|RUSTFLAGS)$"
)


def _is_safe_workspace_glob_rel_path(rel_pattern: Any) -> bool:
    if not isinstance(rel_pattern, str) or not rel_pattern:
        return False
    if rel_pattern.startswith("/") or "\\" in rel_pattern or "\x00" in rel_pattern:
        return False
    if rel_pattern == ".":
        return True
    parts = rel_pattern.split("/")
    return not any(part in ("", ".", "..") for part in parts)


def _ensure_regular_non_symlink_file(path: Path, label: str) -> str | None:
    if path.is_symlink():
        return f"{label} must not be a symlink: {path}"
    try:
        st = path.lstat()
    except OSError as exc:
        return f"{label} is missing or unreadable ({path}): {exc}"
    if not stat.S_ISREG(st.st_mode):
        return f"{label} must be a regular file: {path}"
    return None


def _ensure_non_symlink_tree(tree_dir: Path, label: str) -> list[str]:
    errors: list[str] = []
    if tree_dir.is_symlink():
        return [f"{label} directory must not be a symlink: {tree_dir}"]
    try:
        st = tree_dir.lstat()
    except OSError as exc:
        return [f"{label} directory is missing or unreadable ({tree_dir}): {exc}"]
    if not stat.S_ISDIR(st.st_mode):
        return [f"{label} is not a directory: {tree_dir}"]

    for dirpath, dirnames, filenames in os.walk(tree_dir, followlinks=False):
        cur_dir = Path(dirpath)
        rel_dir = cur_dir.relative_to(tree_dir)
        for dname in sorted(dirnames):
            dpath = cur_dir / dname
            rel = (rel_dir / dname).as_posix() if rel_dir != Path(".") else dname
            if dpath.is_symlink():
                errors.append(f"symlink directory forbidden in {label}: {rel}")
        for fname in sorted(filenames):
            fpath = cur_dir / fname
            rel = (rel_dir / fname).as_posix() if rel_dir != Path(".") else fname
            if fpath.is_symlink():
                errors.append(f"symlink file forbidden in {label}: {rel}")
                continue
            try:
                fst = fpath.lstat()
            except OSError as exc:
                errors.append(f"unreadable file in {label} ({rel}): {exc}")
                continue
            if not stat.S_ISREG(fst.st_mode):
                errors.append(f"non-regular file forbidden in {label}: {rel}")
    return errors


def _read_pure_utf8_text(path: Path, label: str) -> tuple[str | None, str | None]:
    ferr = _ensure_regular_non_symlink_file(path, label)
    if ferr:
        return None, ferr
    try:
        raw = path.read_bytes()
    except OSError as exc:
        return None, f"failed to read {label} ({path}): {exc}"
    if b"\x00" in raw:
        return None, f"binary NUL byte forbidden in pure-text {label}: {path}"
    try:
        return raw.decode("utf-8"), None
    except UnicodeDecodeError as exc:
        return None, f"non-UTF-8 content forbidden in pure-text {label} ({path}): {exc}"


def _validate_manifest_no_escaping_paths(cargo_toml: dict[str, Any], bundle_label: str) -> list[str]:
    errors: list[str] = []

    pkg_tbl = cargo_toml.get("package")
    if isinstance(pkg_tbl, dict) and "build" in pkg_tbl:
        build_val = pkg_tbl["build"]
        if isinstance(build_val, bool):
            pass
        elif isinstance(build_val, str):
            if not _is_safe_rel_path(build_val):
                errors.append(
                    f"{bundle_label} Cargo.toml declares unsafe/escaping [package].build path: {build_val!r}"
                )
        elif isinstance(build_val, list):
            if not build_val or any(not _is_safe_rel_path(item) for item in build_val):
                errors.append(
                    f"{bundle_label} Cargo.toml declares unsafe/escaping [package].build list: {build_val!r}"
                )
        else:
            errors.append(
                f"{bundle_label} Cargo.toml has invalid [package].build value: {build_val!r}"
            )

    ws_tbl = cargo_toml.get("workspace")
    if isinstance(ws_tbl, dict):
        for ws_key in ("members", "exclude", "default-members"):
            if ws_key in ws_tbl:
                ws_list = ws_tbl[ws_key]
                if not isinstance(ws_list, list) or any(
                    not _is_safe_workspace_glob_rel_path(item) for item in ws_list
                ):
                    errors.append(
                        f"{bundle_label} Cargo.toml declares unsafe/escaping [workspace].{ws_key}: {ws_list!r}"
                    )

    def walk_table(obj: Any, trail: str) -> None:
        if isinstance(obj, dict):
            for key, val in obj.items():
                next_trail = f"{trail}.{key}" if trail else str(key)
                if key == "path" and isinstance(val, str):
                    if not _is_safe_rel_path(val):
                        errors.append(
                            f"{bundle_label} Cargo.toml declares unsafe/escaping path at {next_trail}: {val!r}"
                        )
                elif key == "git" and isinstance(val, str):
                    errors.append(
                        f"{bundle_label} Cargo.toml declares non-offline git dependency at {next_trail}: {val!r}"
                    )
                else:
                    walk_table(val, next_trail)
        elif isinstance(obj, list):
            for idx, item in enumerate(obj):
                walk_table(item, f"{trail}[{idx}]")

    walk_table(cargo_toml, "")
    return errors


def _should_strip_toolchain_env_key(key: str) -> bool:
    upper = key.upper()
    if upper in _STRIPPED_TOOLCHAIN_ENV_EXACT:
        return True
    if upper.startswith(_STRIPPED_TOOLCHAIN_ENV_PREFIXES):
        return True
    return bool(_STRIPPED_CARGO_TARGET_ENV_RE.fullmatch(upper))


def _clean_toolchain_env(*, cargo_home: Path | str | None = None, offline: bool = False) -> dict[str, str]:
    env = {
        k: v
        for k, v in os.environ.items()
        if not _should_strip_toolchain_env_key(k)
    }
    env["CARGO_INCREMENTAL"] = "0"
    if offline:
        env["CARGO_NET_OFFLINE"] = "true"
    if cargo_home is not None:
        ch_path = Path(cargo_home)
        if ch_path.is_symlink():
            raise LauncherError(f"cargo_home must not be a symlink: {ch_path}")
        ch_path.mkdir(parents=True, exist_ok=True)
        if ch_path.is_symlink() or not ch_path.is_dir():
            raise LauncherError(f"cargo_home must be a non-symlink directory: {ch_path}")
        env["CARGO_HOME"] = str(ch_path.resolve())
    return env


def probe_rust_toolchain(
    *,
    rustc_bin: str | Path = "rustc",
    cargo_bin: str | Path | None = None,
    require_cargo: bool = False,
    use_cache: bool = True,
) -> RustToolchainInfo:
    """Probe host rustc (and optionally cargo) cleanly without RUSTC_WRAPPER."""
    rustc_str = str(rustc_bin)
    toolchain_pin = os.environ.get("RUSTUP_TOOLCHAIN", "")
    cache_key = (rustc_str, toolchain_pin)

    info: RustToolchainInfo | None = _TOOLCHAIN_PROBE_CACHE.get(cache_key) if use_cache else None
    env = _clean_toolchain_env()

    if info is None:
        try:
            proc = subprocess.run(
                [rustc_str, "-vV"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
                timeout=15.0,
            )
        except (OSError, subprocess.SubprocessError) as exc:
            raise ToolchainUnavailableError(
                f"Rust compiler '{rustc_str}' is unavailable ({exc}). "
                "Remediation: install the supported Rust toolchain (rustc + cargo) or provide prebuilt oasis7-ci."
            ) from exc
        if proc.returncode != 0:
            detail = (proc.stderr or proc.stdout or "").strip()
            raise ToolchainUnavailableError(
                f"Rust compiler '{rustc_str} -vV' failed with exit code {proc.returncode}"
                + (f": {detail}" if detail else "")
                + ". Remediation: verify RUSTUP_HOME / PATH and supported rustc installation."
            )

        raw_vv = proc.stdout.strip()
        lines = [line.strip() for line in raw_vv.splitlines() if line.strip()]
        if not lines:
            raise ToolchainUnavailableError(f"Rust compiler '{rustc_str} -vV' returned empty output")

        rustc_version = lines[0]
        kv: dict[str, str] = {}
        for line in lines[1:]:
            if ":" in line:
                k, v = line.split(":", 1)
                kv[k.strip().lower()] = v.strip()

        host_triple = kv.get("host", "")
        release = kv.get("release", "")
        if not host_triple or not _SAFE_TOKEN_RE.fullmatch(host_triple):
            raise ToolchainUnavailableError(
                f"Rust compiler '{rustc_str} -vV' did not report a valid 'host:' triple (got {host_triple!r})"
            )
        commit_hash = kv.get("commit-hash")
        if commit_hash == "unknown":
            commit_hash = None

        info = RustToolchainInfo(
            rustc_bin=rustc_str,
            rustc_version=rustc_version,
            release=release or rustc_version,
            host_triple=host_triple,
            commit_hash=commit_hash,
            rustc_version_hash=_sha256_bytes(raw_vv.encode("utf-8")),
        )
        if use_cache:
            _TOOLCHAIN_PROBE_CACHE[cache_key] = info

    if require_cargo:
        cargo_str = str(cargo_bin if cargo_bin is not None else "cargo")
        try:
            cproc = subprocess.run(
                [cargo_str, "--version"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
                timeout=15.0,
            )
        except (OSError, subprocess.SubprocessError) as exc:
            raise ToolchainUnavailableError(
                f"Cargo executable '{cargo_str}' is unavailable ({exc}). "
                "Remediation: install cargo alongside rustc to enable cold-offline bootstrap of oasis7-ci."
            ) from exc
        if cproc.returncode != 0:
            detail = (cproc.stderr or cproc.stdout or "").strip()
            raise ToolchainUnavailableError(
                f"Cargo '{cargo_str} --version' failed with exit code {cproc.returncode}"
                + (f": {detail}" if detail else "")
                + ". Remediation: install supported cargo toolchain."
            )
        cargo_ver = cproc.stdout.strip().splitlines()[0] if cproc.stdout.strip() else "cargo"
        return RustToolchainInfo(
            rustc_bin=info.rustc_bin,
            rustc_version=info.rustc_version,
            release=info.release,
            host_triple=info.host_triple,
            commit_hash=info.commit_hash,
            rustc_version_hash=info.rustc_version_hash,
            cargo_version=cargo_ver,
        )

    return info


def compute_cache_key(
    ci_version: str,
    source_tree_sha256: str,
    host_triple: str,
    rustc_version_hash: str,
    cargo_profile: str = "release",
) -> str:
    """Compute deterministic content-addressed directory key for cached oasis7-ci binaries."""
    if not isinstance(ci_version, str) or not _SAFE_VERSION_RE.fullmatch(ci_version):
        raise ValueError(f"invalid ci_version for cache key: {ci_version!r}")
    if not isinstance(source_tree_sha256, str) or not _HEX64_RE.fullmatch(source_tree_sha256):
        raise ValueError(f"invalid 64-hex source_tree_sha256 for cache key: {source_tree_sha256!r}")
    if not isinstance(host_triple, str) or not _SAFE_TOKEN_RE.fullmatch(host_triple):
        raise ValueError(f"invalid host_triple for cache key: {host_triple!r}")
    if not isinstance(rustc_version_hash, str) or not _HEX64_RE.fullmatch(rustc_version_hash):
        raise ValueError(f"invalid 64-hex rustc_version_hash for cache key: {rustc_version_hash!r}")
    if not isinstance(cargo_profile, str) or not _SAFE_TOKEN_RE.fullmatch(cargo_profile):
        raise ValueError(f"invalid cargo_profile for cache key: {cargo_profile!r}")
    base = f"{ci_version}-{source_tree_sha256[:16]}-{host_triple}-{rustc_version_hash[:12]}"
    return base if cargo_profile == "release" else f"{base}-{cargo_profile}"


def _materialize_offline_anchor_crate(vendor_dir: Path) -> None:
    anchor_dir = vendor_dir / OFFLINE_ANCHOR_CRATE_NAME
    (anchor_dir / "src").mkdir(parents=True, exist_ok=True)
    cargo_bytes = _OFFLINE_ANCHOR_CARGO_TOML.encode("utf-8")
    lib_bytes = _OFFLINE_ANCHOR_LIB_RS.encode("utf-8")
    (anchor_dir / "Cargo.toml").write_bytes(cargo_bytes)
    (anchor_dir / "src/lib.rs").write_bytes(lib_bytes)
    checksum_doc = {
        "files": {
            "Cargo.toml": _sha256_bytes(cargo_bytes),
            "src/lib.rs": _sha256_bytes(lib_bytes),
        },
        "package": None,
    }
    (anchor_dir / ".cargo-checksum.json").write_text(
        json.dumps(checksum_doc, sort_keys=True, separators=(",", ":"), allow_nan=False) + "\n",
        encoding="utf-8",
    )


def _verify_vendor_closure(pkg_dir: Path, cargo_cfg_path: Path) -> list[str]:
    errors: list[str] = []
    dot_cargo_dir = cargo_cfg_path.parent
    if dot_cargo_dir.is_symlink() or not dot_cargo_dir.is_dir():
        return [f"missing or invalid .cargo directory: {dot_cargo_dir}"]
    dot_cargo_entries = sorted(p.name for p in dot_cargo_dir.iterdir())
    if dot_cargo_entries != [cargo_cfg_path.name]:
        return [
            f".cargo directory must contain only {cargo_cfg_path.name!r} "
            f"(found {dot_cargo_entries!r})"
        ]

    cfg_text, cfg_err = _read_pure_utf8_text(cargo_cfg_path, ".cargo/config.toml")
    if cfg_err or cfg_text is None:
        return [cfg_err or "missing .cargo/config.toml"]

    try:
        cargo_cfg = tomllib.loads(cfg_text)
    except tomllib.TOMLDecodeError as exc:
        return [f"invalid .cargo/config.toml: {exc}"]

    if not isinstance(cargo_cfg, dict) or set(cargo_cfg.keys()) != {"source"}:
        extra_top = sorted(set(cargo_cfg.keys()) - {"source"}) if isinstance(cargo_cfg, dict) else []
        return [
            ".cargo/config.toml must contain only top-level [source] table"
            + (f" (forbidden keys: {extra_top!r})" if extra_top else "")
        ]

    source_tbl = cargo_cfg.get("source")
    if not isinstance(source_tbl, dict):
        return [".cargo/config.toml [source] must be a TOML table"]

    crates_io_tbl = source_tbl.get("crates-io")
    if not isinstance(crates_io_tbl, dict) or set(crates_io_tbl.keys()) != {"replace-with"}:
        return [".cargo/config.toml [source.crates-io] must declare only 'replace-with'"]

    replace_with = crates_io_tbl.get("replace-with")
    if not isinstance(replace_with, str) or not replace_with or replace_with == "crates-io":
        return [".cargo/config.toml must configure a valid [source.crates-io].replace-with target"]

    expected_source_keys = {"crates-io", replace_with}
    if set(source_tbl.keys()) != expected_source_keys:
        extra_sources = sorted(set(source_tbl.keys()) - expected_source_keys)
        return [
            f".cargo/config.toml [source] must contain only 'crates-io' and {replace_with!r} "
            f"(unexpected: {extra_sources!r})"
        ]

    vendor_tbl = source_tbl.get(replace_with)
    if not isinstance(vendor_tbl, dict) or set(vendor_tbl.keys()) != {"directory"}:
        return [f".cargo/config.toml [source.{replace_with}] must declare only 'directory'"]

    vendor_rel = vendor_tbl.get("directory")
    if not _is_safe_rel_path(vendor_rel):
        return [f".cargo/config.toml [source.{replace_with}].directory must be a safe relative path"]
    if _has_symlink_component(pkg_dir, vendor_rel):
        return [f"vendor directory contains symlink component: {vendor_rel}"]

    vendor_dir = pkg_dir / vendor_rel
    if not vendor_dir.is_dir() or vendor_dir.is_symlink():
        return [f"vendored dependency directory missing or invalid: {vendor_rel}"]

    crate_dirs: list[Path] = []
    for child in sorted(vendor_dir.iterdir(), key=lambda p: p.name):
        if child.is_symlink():
            errors.append(f"symlink entry forbidden in vendor directory: {child.name}")
        elif child.is_dir() and not child.name.startswith("."):
            crate_dirs.append(child)
        elif not child.is_dir():
            errors.append(f"unexpected non-directory file in vendor root: {child.name}")

    if not crate_dirs:
        errors.append(f"vendored dependency directory contains no crate directories: {vendor_dir}")

    for crate_dir in crate_dirs:
        checksum_path = crate_dir / ".cargo-checksum.json"
        chk_text, chk_err = _read_pure_utf8_text(
            checksum_path, f"vendor/{crate_dir.name}/.cargo-checksum.json"
        )
        if chk_err or chk_text is None:
            errors.append(chk_err or f"missing .cargo-checksum.json in {crate_dir.name}")
            continue
        try:
            chk = _strict_json_loads(chk_text)
        except ValueError as exc:
            errors.append(f"invalid .cargo-checksum.json in {crate_dir.name}: {exc}")
            continue
        if not isinstance(chk, dict) or not isinstance(chk.get("files"), dict):
            errors.append(f".cargo-checksum.json in {crate_dir.name} missing 'files' object")
            continue
        files_map: dict[str, Any] = chk["files"]
        if not files_map:
            errors.append(f".cargo-checksum.json in {crate_dir.name} must declare non-empty 'files' object")
            continue
        if "Cargo.toml" not in files_map:
            errors.append(f".cargo-checksum.json in {crate_dir.name} must record 'Cargo.toml' in 'files'")
        pkg_hash = chk.get("package")
        if pkg_hash is not None and (not isinstance(pkg_hash, str) or not _HEX64_RE.fullmatch(pkg_hash)):
            errors.append(f".cargo-checksum.json in {crate_dir.name} has invalid 'package' digest")

        for rel_file, expected_sha in sorted(files_map.items()):
            if not _is_safe_rel_path(rel_file):
                errors.append(f".cargo-checksum.json in {crate_dir.name} has unsafe path {rel_file!r}")
                continue
            if not isinstance(expected_sha, str) or not _HEX64_RE.fullmatch(expected_sha):
                errors.append(f".cargo-checksum.json in {crate_dir.name} has invalid digest for {rel_file}")
                continue
            if _has_symlink_component(crate_dir, rel_file):
                errors.append(f"vendored file path contains symlink: {crate_dir.name}/{rel_file}")
                continue
            target_file = crate_dir / rel_file
            ferr = _ensure_regular_non_symlink_file(target_file, f"vendored file {crate_dir.name}/{rel_file}")
            if ferr:
                errors.append(ferr)
                continue
            actual_sha = _sha256_file(target_file)
            if actual_sha != expected_sha:
                errors.append(
                    f"vendored file checksum mismatch for {crate_dir.name}/{rel_file}: "
                    f"expected {expected_sha}, got {actual_sha}"
                )

        for dirpath, dirnames, filenames in os.walk(crate_dir, followlinks=False):
            dirnames.sort()
            cur_dir = Path(dirpath)
            rel_dir = cur_dir.relative_to(crate_dir)
            for fname in sorted(filenames):
                rel = (rel_dir / fname).as_posix() if rel_dir != Path(".") else fname
                if rel == ".cargo-checksum.json":
                    continue
                if rel not in files_map:
                    errors.append(
                        f"unrecorded file in vendored crate {crate_dir.name} "
                        f"not listed in .cargo-checksum.json: {rel}"
                    )

    return errors


def verify_frozen_rust_bundle(
    bundle_dir: Path | str,
    *,
    repo_root: Path | str | None = None,
) -> dict[str, Any]:
    """Fail-closed verifier for a pure-text frozen rust-cli-v1 bundle directory."""
    pkg_dir = Path(bundle_dir)
    errors: list[str] = []

    if repo_root is not None:
        r_root = Path(repo_root)
        if r_root.is_symlink() or not r_root.is_dir():
            errors.append(f"repo_root must be a non-symlink directory: {r_root}")
        else:
            abs_repo = Path(os.path.abspath(r_root))
            abs_pkg = Path(os.path.abspath(pkg_dir))
            if abs_pkg.is_relative_to(abs_repo):
                rel_pkg = abs_pkg.relative_to(abs_repo).as_posix()
                if rel_pkg != "." and _has_symlink_component(abs_repo, rel_pkg):
                    errors.append(f"bundle_dir contains symlink component under repo_root: {rel_pkg}")
            try:
                if not pkg_dir.resolve().is_relative_to(r_root.resolve()):
                    errors.append(f"bundle_dir escapes repo_root: {pkg_dir}")
            except OSError as exc:
                errors.append(f"cannot resolve bundle_dir ({pkg_dir}): {exc}")

    tree_errors = _ensure_non_symlink_tree(pkg_dir, "frozen oasis7-ci bundle")
    errors.extend(tree_errors)
    if tree_errors:
        raise BundleVerificationError(errors)

    manifest_path = pkg_dir / "RELEASE_MANIFEST.json"
    manifest_text, m_err = _read_pure_utf8_text(manifest_path, "RELEASE_MANIFEST.json")
    manifest: dict[str, Any] = {}
    if m_err or manifest_text is None:
        errors.append(m_err or "missing RELEASE_MANIFEST.json")
    else:
        try:
            parsed_m = _strict_json_loads(manifest_text)
        except ValueError as exc:
            errors.append(f"invalid RELEASE_MANIFEST.json: {exc}")
        else:
            if not isinstance(parsed_m, dict):
                errors.append("RELEASE_MANIFEST.json must be a JSON object")
            else:
                manifest = parsed_m

    cargo_toml_text, ct_err = _read_pure_utf8_text(pkg_dir / "Cargo.toml", "oasis7-ci Cargo.toml")
    if ct_err or cargo_toml_text is None:
        errors.append(ct_err or "missing Cargo.toml")
    else:
        try:
            parsed_ct = tomllib.loads(cargo_toml_text)
        except tomllib.TOMLDecodeError as exc:
            errors.append(f"invalid Cargo.toml: {exc}")
        else:
            if not isinstance(parsed_ct.get("package"), dict):
                errors.append("Cargo.toml must declare a [package] table")
            errors.extend(_validate_manifest_no_escaping_paths(parsed_ct, "frozen bundle"))

    cargo_lock_text, cl_err = _read_pure_utf8_text(pkg_dir / "Cargo.lock", "oasis7-ci Cargo.lock")
    if cl_err or cargo_lock_text is None:
        errors.append(cl_err or "missing Cargo.lock")
    else:
        try:
            parsed_cl = tomllib.loads(cargo_lock_text)
        except tomllib.TOMLDecodeError as exc:
            errors.append(f"invalid Cargo.lock: {exc}")
        else:
            for pkg_entry in parsed_cl.get("package", ()):
                if isinstance(pkg_entry, dict):
                    src_val = pkg_entry.get("source")
                    if isinstance(src_val, str) and src_val.startswith("git+"):
                        errors.append(
                            f"Cargo.lock contains non-vendored git source for {pkg_entry.get('name')!r}: {src_val}"
                        )

    src_dir = pkg_dir / "src"
    if not src_dir.is_dir() or src_dir.is_symlink():
        errors.append("frozen oasis7-ci bundle missing 'src/' directory")
    else:
        rs_files = [p for p in src_dir.rglob("*.rs") if p.is_file() and not p.is_symlink()]
        if not rs_files:
            errors.append("frozen oasis7-ci bundle 'src/' contains no Rust (.rs) source files")

    errors.extend(_verify_vendor_closure(pkg_dir, pkg_dir / ".cargo/config.toml"))

    binaries = scan_for_compiled_binaries(pkg_dir)
    for bin_rel in binaries:
        errors.append(f"compiled binary forbidden in frozen source snapshot: {bin_rel}")

    for dirpath, dirnames, filenames in os.walk(pkg_dir, followlinks=False):
        dirnames.sort()
        cur_dir = Path(dirpath)
        rel_dir = cur_dir.relative_to(pkg_dir)
        for fname in sorted(filenames):
            rel = (rel_dir / fname).as_posix() if rel_dir != Path(".") else fname
            _, txt_err = _read_pure_utf8_text(cur_dir / fname, f"bundle file {rel}")
            if txt_err:
                errors.append(txt_err)

    if manifest:
        ci_version = manifest.get("ci_version")
        if not isinstance(ci_version, str) or not _SAFE_VERSION_RE.fullmatch(ci_version):
            errors.append(f"RELEASE_MANIFEST.json has invalid ci_version: {ci_version!r}")
        if manifest.get("carrier_kind") != CARRIER_KIND_RUST_CLI_V1:
            errors.append(
                f"RELEASE_MANIFEST.json carrier_kind must be {CARRIER_KIND_RUST_CLI_V1!r} "
                f"(got {manifest.get('carrier_kind')!r})"
            )
        bin_sha = manifest.get("linux_x86_64_bin_sha256")
        if not isinstance(bin_sha, str) or not _HEX64_RE.fullmatch(bin_sha):
            errors.append("RELEASE_MANIFEST.json missing valid 64-hex linux_x86_64_bin_sha256")
        if "rustc_version" in manifest:
            rv = manifest.get("rustc_version")
            if not isinstance(rv, str) or not rv.strip():
                errors.append("RELEASE_MANIFEST.json rustc_version must be a non-empty string")
        if "cargo_profile" in manifest:
            cp = manifest.get("cargo_profile")
            if not isinstance(cp, str) or not _SAFE_TOKEN_RE.fullmatch(cp):
                errors.append("RELEASE_MANIFEST.json cargo_profile must be a valid safe token")
        declared_tree_sha = manifest.get("source_tree_sha256")
        if not isinstance(declared_tree_sha, str) or not _HEX64_RE.fullmatch(declared_tree_sha):
            errors.append("RELEASE_MANIFEST.json missing valid 64-hex source_tree_sha256")
        else:
            try:
                actual_tree_sha = compute_source_tree_sha256(pkg_dir)
            except ValueError as exc:
                errors.append(f"failed to compute source_tree_sha256: {exc}")
            else:
                if actual_tree_sha != declared_tree_sha:
                    errors.append(
                        f"source_tree_sha256 mismatch: expected {declared_tree_sha}, got {actual_tree_sha}"
                    )

    if errors:
        raise BundleVerificationError(errors)
    return manifest


def _compile_bundle_to_temp_binary(
    bundle_dir: Path,
    *,
    binary_name: str,
    cargo_bin: str | Path,
    cargo_home: Path | str | None,
    timeout_seconds: float,
    cargo_profile: str = "release",
) -> tuple[bytes, str, float]:
    if not isinstance(cargo_profile, str) or not _SAFE_TOKEN_RE.fullmatch(cargo_profile):
        raise ValueError(f"invalid cargo_profile: {cargo_profile!r}")
    tree_errs = _ensure_non_symlink_tree(bundle_dir, "frozen oasis7-ci bundle")
    if tree_errs:
        raise BundleVerificationError(tree_errs)

    exe_name = f"{binary_name}.exe" if os.name == "nt" and not binary_name.endswith(".exe") else binary_name
    t0 = time.monotonic()
    with tempfile.TemporaryDirectory(prefix="oasis7-ci-bootstrap-") as tmp_root_str:
        tmp_root = Path(tmp_root_str)
        staged_bundle_dir = tmp_root / "bundle_stage"
        target_dir = tmp_root / "target"
        shutil.copytree(bundle_dir, staged_bundle_dir, symlinks=False)

        effective_cargo_home: Path | str = (
            cargo_home if cargo_home is not None else (tmp_root / "empty_cargo_home")
        )
        env = _clean_toolchain_env(cargo_home=effective_cargo_home, offline=True)

        staged_resolved = staged_bundle_dir.resolve()
        ch_resolved = Path(env["CARGO_HOME"])
        remap_flags = [f"--remap-path-prefix={staged_resolved}=/oasis7-ci-src"]
        if str(staged_bundle_dir) != str(staged_resolved):
            remap_flags.append(f"--remap-path-prefix={staged_bundle_dir}=/oasis7-ci-src")
        remap_flags.append(f"--remap-path-prefix={ch_resolved}=/cargo-home")
        if str(effective_cargo_home) != str(ch_resolved):
            remap_flags.append(f"--remap-path-prefix={effective_cargo_home}=/cargo-home")
        env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(remap_flags)

        profile_args = ["--release"] if cargo_profile == "release" else ["--profile", cargo_profile]
        profile_out_dir = "debug" if cargo_profile == "dev" else cargo_profile
        cmd = [
            str(cargo_bin),
            "build",
            *profile_args,
            "--locked",
            "--offline",
            "--manifest-path",
            str(staged_bundle_dir / "Cargo.toml"),
            "--target-dir",
            str(target_dir),
        ]
        try:
            proc = subprocess.run(
                cmd,
                cwd=str(staged_bundle_dir),
                env=env,
                capture_output=True,
                text=True,
                check=False,
                timeout=timeout_seconds,
            )
        except subprocess.TimeoutExpired as exc:
            raise BootstrapBudgetExceededError(
                f"cold-offline cargo build timed out after {timeout_seconds:.1f}s"
            ) from exc
        except OSError as exc:
            raise ToolchainUnavailableError(
                f"failed to invoke cargo '{cargo_bin}' during cold-offline build: {exc}"
            ) from exc

        if proc.returncode != 0:
            detail = (proc.stderr or proc.stdout or "").strip()
            raise BootstrapBuildError(
                f"cold-offline 'cargo build {' '.join(profile_args)} --locked --offline' failed (exit {proc.returncode})"
                + (f": {detail}" if detail else "")
            )

        compiled_bin = target_dir / profile_out_dir / exe_name
        ferr = _ensure_regular_non_symlink_file(compiled_bin, f"compiled {exe_name}")
        if ferr:
            raise BootstrapBuildError(ferr)
        bin_bytes = compiled_bin.read_bytes()
        bin_sha = _sha256_bytes(bin_bytes)
        elapsed_s = time.monotonic() - t0
        return bin_bytes, bin_sha, elapsed_s


def _copy_pure_text_file(src: Path, dst: Path, label: str) -> None:
    text, err = _read_pure_utf8_text(src, label)
    if err or text is None:
        raise BundleVerificationError([err or f"invalid pure-text file: {src}"])
    dst.parent.mkdir(parents=True, exist_ok=True)
    dst.write_bytes(src.read_bytes())


def package_frozen_rust_bundle(
    source_dir: Path | str,
    output_bundle_dir: Path | str,
    *,
    ci_version: str,
    linux_x86_64_bin_sha256: str | None = None,
    measure_host_binary: bool = False,
    vendor_source_dir: Path | str | None = None,
    binary_name: str = DEFAULT_BINARY_NAME,
    rustc_bin: str | Path = "rustc",
    cargo_bin: str | Path = "cargo",
    cargo_home: Path | str | None = None,
    cargo_profile: str = "release",
    overwrite: bool = False,
) -> dict[str, Any]:
    """Package a pure-text Rust CLI workspace into a frozen offline bundle with RELEASE_MANIFEST.json."""
    src_root = Path(source_dir)
    out_dir = Path(output_bundle_dir)

    if not isinstance(ci_version, str) or not _SAFE_VERSION_RE.fullmatch(ci_version):
        raise BundleVerificationError([f"invalid ci_version: {ci_version!r}"])
    if not isinstance(cargo_profile, str) or not _SAFE_TOKEN_RE.fullmatch(cargo_profile):
        raise BundleVerificationError([f"invalid cargo_profile: {cargo_profile!r}"])
    if linux_x86_64_bin_sha256 is not None and (
        not isinstance(linux_x86_64_bin_sha256, str) or not _HEX64_RE.fullmatch(linux_x86_64_bin_sha256)
    ):
        raise BundleVerificationError(
            [f"linux_x86_64_bin_sha256 must be a 64-hex lowercase SHA-256 digest: {linux_x86_64_bin_sha256!r}"]
        )
    if linux_x86_64_bin_sha256 is None and not measure_host_binary:
        raise BundleVerificationError(
            ["either pre-verified linux_x86_64_bin_sha256 or measure_host_binary=True is required"]
        )

    src_tree_errors = _ensure_non_symlink_tree(src_root, "source_dir")
    if src_tree_errors:
        raise BundleVerificationError(src_tree_errors)

    smuggled_bins = scan_for_compiled_binaries(src_root)
    if smuggled_bins:
        raise BundleVerificationError(
            [f"compiled binary forbidden in source_dir: {rel}" for rel in smuggled_bins]
        )

    cargo_toml_text, ct_err = _read_pure_utf8_text(src_root / "Cargo.toml", "source Cargo.toml")
    cargo_lock_text, cl_err = _read_pure_utf8_text(src_root / "Cargo.lock", "source Cargo.lock")
    pre_errors = [e for e in (ct_err, cl_err) if e is not None]
    if not (src_root / "src").is_dir() or (src_root / "src").is_symlink():
        pre_errors.append(f"source_dir missing non-symlink 'src/' directory: {src_root}")
    if pre_errors or cargo_toml_text is None or cargo_lock_text is None:
        raise BundleVerificationError(pre_errors or ["invalid source_dir"])

    try:
        parsed_ct = tomllib.loads(cargo_toml_text)
        parsed_cl = tomllib.loads(cargo_lock_text)
    except tomllib.TOMLDecodeError as exc:
        raise BundleVerificationError([f"invalid TOML in source_dir: {exc}"]) from exc

    path_errors = _validate_manifest_no_escaping_paths(parsed_ct, "source_dir")
    if path_errors:
        raise BundleVerificationError(path_errors)

    has_external_crates = any(
        isinstance(pkg, dict) and isinstance(pkg.get("source"), str)
        for pkg in parsed_cl.get("package", ())
    )

    if out_dir.is_symlink():
        raise BundleVerificationError([f"output_bundle_dir must not be a symlink: {out_dir}"])
    if out_dir.exists():
        if not out_dir.is_dir():
            raise BundleVerificationError([f"output_bundle_dir is not a regular directory: {out_dir}"])
        existing_items = list(out_dir.iterdir())
        if existing_items:
            if not overwrite:
                raise BundleVerificationError(
                    [f"output_bundle_dir is non-empty and overwrite=False: {out_dir}"]
                )
            shutil.rmtree(out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    if out_dir.is_symlink() or not out_dir.is_dir():
        raise BundleVerificationError([f"output_bundle_dir is not a regular directory: {out_dir}"])

    _copy_pure_text_file(src_root / "Cargo.toml", out_dir / "Cargo.toml", "Cargo.toml")
    _copy_pure_text_file(src_root / "Cargo.lock", out_dir / "Cargo.lock", "Cargo.lock")

    if (src_root / "build.rs").exists():
        _copy_pure_text_file(src_root / "build.rs", out_dir / "build.rs", "build.rs")

    for root_child in sorted(src_root.iterdir(), key=lambda p: p.name):
        if root_child.is_file() and (
            root_child.name == "README.md" or root_child.name.startswith("LICENSE")
        ):
            _copy_pure_text_file(root_child, out_dir / root_child.name, root_child.name)

    src_subdir = src_root / "src"
    copied_rs = 0
    for dirpath, dirnames, filenames in os.walk(src_subdir, followlinks=False):
        dirnames.sort()
        cur_dir = Path(dirpath)
        rel_dir = cur_dir.relative_to(src_root)
        for fname in sorted(filenames):
            rel = (rel_dir / fname).as_posix()
            if not _is_safe_rel_path(rel):
                raise BundleVerificationError([f"unsafe source file path in source_dir: {rel!r}"])
            _copy_pure_text_file(cur_dir / fname, out_dir / rel, f"source {rel}")
            if fname.endswith(".rs"):
                copied_rs += 1
    if copied_rs == 0:
        raise BundleVerificationError(["source_dir/src contains no .rs source files"])

    (out_dir / ".cargo").mkdir(parents=True, exist_ok=True)
    (out_dir / ".cargo/config.toml").write_text(_OFFLINE_CARGO_CONFIG_TOML, encoding="utf-8")

    out_vendor = out_dir / "vendor"
    out_vendor.mkdir(parents=True, exist_ok=True)

    if vendor_source_dir is not None:
        v_src = Path(vendor_source_dir)
        v_errs = _ensure_non_symlink_tree(v_src, "vendor_source_dir")
        if v_errs:
            raise BundleVerificationError(v_errs)
        v_bins = scan_for_compiled_binaries(v_src)
        if v_bins:
            raise BundleVerificationError(
                [f"compiled binary forbidden in vendor_source_dir: {rel}" for rel in v_bins]
            )
        for child in sorted(v_src.iterdir(), key=lambda p: p.name):
            if child.is_dir() and not child.name.startswith("."):
                for dirpath, dirnames, filenames in os.walk(child, followlinks=False):
                    dirnames.sort()
                    c_dir = Path(dirpath)
                    rel_from_vendor = c_dir.relative_to(v_src)
                    for fname in sorted(filenames):
                        rel_file = (rel_from_vendor / fname).as_posix()
                        _copy_pure_text_file(c_dir / fname, out_vendor / rel_file, f"vendor/{rel_file}")
    elif has_external_crates:
        probe_rust_toolchain(rustc_bin=rustc_bin, cargo_bin=cargo_bin, require_cargo=True)
        env = _clean_toolchain_env(cargo_home=cargo_home)
        v_proc = subprocess.run(
            [
                str(cargo_bin),
                "vendor",
                "--manifest-path",
                str(out_dir / "Cargo.toml"),
                "--locked",
                "--versioned-dirs",
                str(out_vendor),
            ],
            cwd=str(out_dir),
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        if v_proc.returncode != 0:
            detail = (v_proc.stderr or v_proc.stdout or "").strip()
            raise LauncherError(
                f"cargo vendor failed while packaging frozen bundle (exit {v_proc.returncode})"
                + (f": {detail}" if detail else "")
            )

    crate_dirs = [
        p for p in sorted(out_vendor.iterdir(), key=lambda item: item.name)
        if p.is_dir() and not p.name.startswith(".")
    ]
    if not crate_dirs:
        _materialize_offline_anchor_crate(out_vendor)

    toolchain = probe_rust_toolchain(
        rustc_bin=rustc_bin,
        cargo_bin=cargo_bin,
        require_cargo=bool(measure_host_binary),
    )

    source_tree_sha = compute_source_tree_sha256(out_dir)

    resolved_bin_sha = linux_x86_64_bin_sha256
    if measure_host_binary:
        _, measured_sha, _ = _compile_bundle_to_temp_binary(
            out_dir,
            binary_name=binary_name,
            cargo_bin=cargo_bin,
            cargo_home=cargo_home,
            timeout_seconds=180.0,
            cargo_profile=cargo_profile,
        )
        if resolved_bin_sha is not None and resolved_bin_sha != measured_sha:
            raise BundleVerificationError(
                [
                    f"measured host binary SHA-256 ({measured_sha}) does not match "
                    f"supplied linux_x86_64_bin_sha256 ({resolved_bin_sha})"
                ]
            )
        resolved_bin_sha = measured_sha

    assert resolved_bin_sha is not None
    manifest: dict[str, Any] = {
        "carrier_kind": CARRIER_KIND_RUST_CLI_V1,
        "ci_version": ci_version,
        "linux_x86_64_bin_sha256": resolved_bin_sha,
        "rustc_version": toolchain.rustc_version,
        "source_tree_sha256": source_tree_sha,
    }
    if cargo_profile != "release":
        manifest["cargo_profile"] = cargo_profile
    (out_dir / "RELEASE_MANIFEST.json").write_text(_canonical_pretty_json(manifest), encoding="utf-8")

    return verify_frozen_rust_bundle(out_dir)


def _default_cache_root() -> Path:
    override = os.environ.get("OASIS7_CI_CACHE_ROOT")
    if override:
        return Path(override)
    xdg = os.environ.get("XDG_CACHE_HOME")
    base = Path(xdg) if xdg else (Path.home() / ".cache")
    return base / "oasis7-ci" / "bin-v1"


def _read_bundle_manifest_fast(bundle_dir: Path) -> dict[str, Any]:
    if bundle_dir.is_symlink() or not bundle_dir.is_dir():
        raise BundleVerificationError([f"bundle_dir must be a non-symlink directory: {bundle_dir}"])
    manifest_path = bundle_dir / "RELEASE_MANIFEST.json"
    text, err = _read_pure_utf8_text(manifest_path, "RELEASE_MANIFEST.json")
    if err or text is None:
        raise BundleVerificationError([err or f"missing RELEASE_MANIFEST.json in {bundle_dir}"])
    try:
        manifest = _strict_json_loads(text)
    except ValueError as exc:
        raise BundleVerificationError([f"invalid RELEASE_MANIFEST.json: {exc}"]) from exc
    if not isinstance(manifest, dict):
        raise BundleVerificationError(["RELEASE_MANIFEST.json must be a JSON object"])
    if manifest.get("carrier_kind") != CARRIER_KIND_RUST_CLI_V1:
        raise BundleVerificationError(
            [f"unsupported carrier_kind for Rust launcher: {manifest.get('carrier_kind')!r}"]
        )
    ci_version = manifest.get("ci_version")
    if not isinstance(ci_version, str) or not _SAFE_VERSION_RE.fullmatch(ci_version):
        raise BundleVerificationError([f"invalid ci_version in RELEASE_MANIFEST.json: {ci_version!r}"])
    tree_sha = manifest.get("source_tree_sha256")
    if not isinstance(tree_sha, str) or not _HEX64_RE.fullmatch(tree_sha):
        raise BundleVerificationError(["RELEASE_MANIFEST.json missing valid 64-hex source_tree_sha256"])
    bin_sha = manifest.get("linux_x86_64_bin_sha256")
    if not isinstance(bin_sha, str) or not _HEX64_RE.fullmatch(bin_sha):
        raise BundleVerificationError(["RELEASE_MANIFEST.json missing valid 64-hex linux_x86_64_bin_sha256"])
    if "cargo_profile" in manifest:
        cp = manifest.get("cargo_profile")
        if not isinstance(cp, str) or not _SAFE_TOKEN_RE.fullmatch(cp):
            raise BundleVerificationError(["RELEASE_MANIFEST.json cargo_profile must be a valid safe token"])
    return manifest


def _resolve_prebuilt_candidate_path(
    prebuilt_bin_dir: Path,
    ci_version: str,
    binary_name: str,
) -> Path | None:
    if prebuilt_bin_dir.is_symlink():
        raise CacheIntegrityError(f"prebuilt_bin_dir must not be a symlink: {prebuilt_bin_dir}")
    if not prebuilt_bin_dir.exists():
        return None
    if prebuilt_bin_dir.is_file():
        return prebuilt_bin_dir

    versioned_rel = f"{ci_version}/bin/{binary_name}"
    if _has_symlink_component(prebuilt_bin_dir, versioned_rel):
        raise CacheIntegrityError(f"prebuilt binary path contains symlink: {prebuilt_bin_dir / versioned_rel}")
    versioned_candidate = prebuilt_bin_dir / versioned_rel
    if versioned_candidate.exists() or versioned_candidate.is_symlink():
        return versioned_candidate

    direct_candidate = prebuilt_bin_dir / binary_name
    if direct_candidate.is_symlink():
        raise CacheIntegrityError(f"prebuilt binary must not be a symlink: {direct_candidate}")
    if direct_candidate.exists():
        return direct_candidate

    return None


def _is_linux_x86_64_host() -> bool:
    return sys.platform.startswith("linux") and platform.machine().lower() in {"x86_64", "amd64"}


def _lookup_non_linux_x86_64_manifest_bin_sha(manifest: dict[str, Any], host_triple: str) -> str | None:
    if not host_triple or host_triple == "x86_64-unknown-linux-gnu":
        return None
    field_key = f"{host_triple.replace('-', '_')}_bin_sha256"
    digest = manifest.get(field_key)
    if isinstance(digest, str) and _HEX64_RE.fullmatch(digest):
        return digest
    return None


def _write_exclusive_temp_file(path: Path, data: bytes, mode: int) -> None:
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_NOFOLLOW", 0)
    fd = os.open(path, flags, mode)
    try:
        view = memoryview(data)
        total = 0
        while total < len(view):
            written = os.write(fd, view[total:])
            if written <= 0:
                raise OSError(f"short write to temporary cache file: {path}")
            total += written
        os.fsync(fd)
        if hasattr(os, "fchmod"):
            os.fchmod(fd, mode)
    finally:
        os.close(fd)
    if not hasattr(os, "fchmod"):
        os.chmod(path, mode)


def _atomic_install_cached_binary(
    entry_dir: Path,
    *,
    binary_name: str,
    binary_bytes: bytes,
    meta: dict[str, Any],
) -> Path:
    if entry_dir.is_symlink():
        raise CacheIntegrityError(f"cache entry directory must not be a symlink: {entry_dir}")
    entry_dir.mkdir(parents=True, exist_ok=True)
    if entry_dir.is_symlink() or not entry_dir.is_dir():
        raise CacheIntegrityError(f"cache entry directory must be a non-symlink directory: {entry_dir}")

    nonce = f"{os.getpid()}-{os.urandom(8).hex()}"
    tmp_bin = entry_dir / f".tmp-{nonce}-{binary_name}"
    tmp_meta = entry_dir / f".tmp-{nonce}-{CACHE_META_FILENAME}"
    final_bin = entry_dir / binary_name
    final_meta = entry_dir / CACHE_META_FILENAME

    try:
        _write_exclusive_temp_file(tmp_bin, binary_bytes, 0o755)
        meta_bytes = _canonical_pretty_json(meta).encode("utf-8")
        _write_exclusive_temp_file(tmp_meta, meta_bytes, 0o644)

        if final_bin.is_symlink() or final_meta.is_symlink():
            raise CacheIntegrityError(f"refusing to overwrite symlink in cache entry: {entry_dir}")
        os.replace(tmp_bin, final_bin)
        os.replace(tmp_meta, final_meta)
    finally:
        for leftover in (tmp_bin, tmp_meta):
            try:
                if leftover.exists() or leftover.is_symlink():
                    leftover.unlink()
            except OSError:
                pass

    return final_bin


def resolve_or_bootstrap_binary(
    bundle_dir: Path | str,
    *,
    cache_root: Path | str | None = None,
    prebuilt_bin_dir: Path | str | None = None,
    binary_name: str = DEFAULT_BINARY_NAME,
    rustc_bin: str | Path = "rustc",
    cargo_bin: str | Path = "cargo",
    cargo_home: Path | str | None = None,
    cargo_profile: str | None = None,
    max_bootstrap_seconds: float | None = DEFAULT_MAX_BOOTSTRAP_SECONDS,
    verify_manifest_bin_sha: bool | None = None,
    on_corrupt_cache: str = "fail",
) -> BootstrapResolution:
    """Resolve prebuilt or content-addressed cached oasis7-ci binary, or cold-bootstrap offline."""
    t_start = time.monotonic()
    pkg_dir = Path(bundle_dir)
    if on_corrupt_cache not in {"fail", "rebootstrap"}:
        raise ValueError(f"unsupported on_corrupt_cache policy: {on_corrupt_cache!r}")
    if not _SAFE_TOKEN_RE.fullmatch(binary_name):
        raise ValueError(f"invalid binary_name: {binary_name!r}")
    if cargo_profile is not None and (not isinstance(cargo_profile, str) or not _SAFE_TOKEN_RE.fullmatch(cargo_profile)):
        raise ValueError(f"invalid cargo_profile: {cargo_profile!r}")
    if verify_manifest_bin_sha is False:
        raise CacheIntegrityError(
            "disabling manifest SHA-256 verification (verify_manifest_bin_sha=False) is forbidden"
        )

    manifest = _read_bundle_manifest_fast(pkg_dir)
    ci_version: str = manifest["ci_version"]
    declared_tree_sha: str = manifest["source_tree_sha256"]
    expected_linux_bin_sha: str = manifest["linux_x86_64_bin_sha256"]
    manifest_profile = str(manifest.get("cargo_profile") or "release")
    effective_profile = (
        cargo_profile
        if cargo_profile is not None
        else (manifest_profile if verify_manifest_bin_sha is True else "release")
    )
    is_linux_x86_64 = _is_linux_x86_64_host()

    # 1. Prebuilt container binary fast path (<10ms, zero cargo invocation, unconditionally manifest-pinned).
    if prebuilt_bin_dir is not None and (cargo_profile is None or cargo_profile == manifest_profile):
        pb_root = Path(prebuilt_bin_dir)
        pb_candidate = _resolve_prebuilt_candidate_path(pb_root, ci_version, binary_name)
        if pb_candidate is not None:
            ferr = _ensure_regular_non_symlink_file(pb_candidate, "prebuilt oasis7-ci binary")
            if ferr:
                raise CacheIntegrityError(ferr)
            if not os.access(pb_candidate, os.X_OK):
                raise CacheIntegrityError(f"prebuilt oasis7-ci binary is not executable: {pb_candidate}")

            if is_linux_x86_64:
                pb_host_triple = "x86_64-unknown-linux-gnu"
                pinned_pb_sha: str | None = expected_linux_bin_sha
            else:
                pb_host_triple = probe_rust_toolchain(rustc_bin=rustc_bin, require_cargo=False).host_triple
                pinned_pb_sha = _lookup_non_linux_x86_64_manifest_bin_sha(manifest, pb_host_triple)

            if pinned_pb_sha is None:
                if verify_manifest_bin_sha is True:
                    raise CacheIntegrityError(
                        f"no manifest-pinned prebuilt digest for host triple {pb_host_triple!r} "
                        "in RELEASE_MANIFEST.json"
                    )
                # Never trust or execute an unpinned prebuilt binary on non-linux_x86_64 hosts;
                # skip prebuilt_bin_dir and fall through to verified content-addressed cache / cold bootstrap.
            else:
                actual_pb_sha = _sha256_file(pb_candidate)
                if actual_pb_sha != pinned_pb_sha:
                    raise CacheIntegrityError(
                        f"prebuilt oasis7-ci binary SHA-256 mismatch ({pb_candidate}): "
                        f"expected {pinned_pb_sha}, got {actual_pb_sha}"
                    )
                rustc_ver = str(manifest.get("rustc_version") or "prebuilt")
                rustc_hash = _sha256_bytes(rustc_ver.encode("utf-8"))
                elapsed_ms = (time.monotonic() - t_start) * 1000.0
                return BootstrapResolution(
                    binary_path=pb_candidate,
                    binary_sha256=actual_pb_sha,
                    ci_version=ci_version,
                    source_tree_sha256=declared_tree_sha,
                    host_triple=pb_host_triple,
                    rustc_version=rustc_ver,
                    rustc_version_hash=rustc_hash,
                    cache_key=compute_cache_key(
                        ci_version, declared_tree_sha, pb_host_triple, rustc_hash, manifest_profile
                    ),
                    cache_hit=True,
                    resolution_source="prebuilt",
                    elapsed_ms=elapsed_ms,
                    bootstrap_elapsed_ms=0.0,
                    bootstrap_elapsed_seconds=0.0,
                )

    # 2. Local content-addressed cache fast path (<10ms, zero cargo invocation).
    toolchain = probe_rust_toolchain(rustc_bin=rustc_bin, require_cargo=False)
    pinned_host_sha = (
        expected_linux_bin_sha
        if is_linux_x86_64
        else _lookup_non_linux_x86_64_manifest_bin_sha(manifest, toolchain.host_triple)
    )
    if verify_manifest_bin_sha is True and pinned_host_sha is None:
        raise CacheIntegrityError(
            f"no manifest-pinned prebuilt digest for host triple {toolchain.host_triple!r} "
            "in RELEASE_MANIFEST.json"
        )

    exe_name = f"{binary_name}.exe" if os.name == "nt" and not binary_name.endswith(".exe") else binary_name
    cache_dir = Path(cache_root) if cache_root is not None else _default_cache_root()
    if cache_dir.is_symlink():
        raise CacheIntegrityError(f"cache_root must not be a symlink: {cache_dir}")

    key = compute_cache_key(
        ci_version,
        declared_tree_sha,
        toolchain.host_triple,
        toolchain.rustc_version_hash,
        effective_profile,
    )
    entry_dir = cache_dir / key
    if entry_dir.is_symlink():
        raise CacheIntegrityError(f"cache entry directory must not be a symlink: {entry_dir}")

    if entry_dir.exists():
        if not entry_dir.is_dir():
            raise CacheIntegrityError(f"cache entry path is not a directory: {entry_dir}")
        cached_bin = entry_dir / exe_name
        cached_meta = entry_dir / CACHE_META_FILENAME

        corrupt_reason: str | None = None
        bin_err = _ensure_regular_non_symlink_file(cached_bin, "cached oasis7-ci binary")
        meta_err = _ensure_regular_non_symlink_file(cached_meta, "cached .meta.json")
        if bin_err or meta_err:
            corrupt_reason = bin_err or meta_err
        elif not os.access(cached_bin, os.X_OK):
            corrupt_reason = f"cached oasis7-ci binary is not executable: {cached_bin}"
        else:
            try:
                meta_doc = _strict_json_loads(cached_meta.read_text(encoding="utf-8"))
            except (OSError, UnicodeDecodeError, ValueError) as exc:
                corrupt_reason = f"corrupt cached .meta.json ({cached_meta}): {exc}"
            else:
                recorded_bin_sha = meta_doc.get("binary_sha256") if isinstance(meta_doc, dict) else None
                if not isinstance(meta_doc, dict):
                    corrupt_reason = "cached .meta.json is not a JSON object"
                elif meta_doc.get("ci_version") != ci_version:
                    corrupt_reason = (
                        f"cached .meta.json ci_version mismatch: "
                        f"expected {ci_version!r}, got {meta_doc.get('ci_version')!r}"
                    )
                elif meta_doc.get("source_tree_sha256") != declared_tree_sha:
                    corrupt_reason = (
                        f"cached .meta.json source_tree_sha256 mismatch: "
                        f"expected {declared_tree_sha}, got {meta_doc.get('source_tree_sha256')}"
                    )
                elif meta_doc.get("host_triple") != toolchain.host_triple:
                    corrupt_reason = (
                        f"cached .meta.json host_triple mismatch: "
                        f"expected {toolchain.host_triple!r}, got {meta_doc.get('host_triple')!r}"
                    )
                elif meta_doc.get("rustc_version_hash") != toolchain.rustc_version_hash:
                    corrupt_reason = "cached .meta.json rustc_version_hash mismatch"
                elif (meta_doc.get("cargo_profile") or "release") != effective_profile:
                    corrupt_reason = (
                        f"cached .meta.json cargo_profile mismatch: "
                        f"expected {effective_profile!r}, got {meta_doc.get('cargo_profile') or 'release'!r}"
                    )
                elif not isinstance(recorded_bin_sha, str) or not _HEX64_RE.fullmatch(recorded_bin_sha):
                    corrupt_reason = "cached .meta.json missing valid 64-hex binary_sha256"
                else:
                    actual_bin_sha = _sha256_file(cached_bin)
                    if actual_bin_sha != recorded_bin_sha:
                        corrupt_reason = (
                            f"cached binary SHA-256 mismatch ({cached_bin}): "
                            f"expected {recorded_bin_sha}, got {actual_bin_sha}"
                        )
                    elif verify_manifest_bin_sha is True and actual_bin_sha != pinned_host_sha:
                        corrupt_reason = (
                            f"cached binary SHA-256 does not match manifest pinned digest: "
                            f"expected {pinned_host_sha}, got {actual_bin_sha}"
                        )
                    else:
                        elapsed_ms = (time.monotonic() - t_start) * 1000.0
                        return BootstrapResolution(
                            binary_path=cached_bin,
                            binary_sha256=actual_bin_sha,
                            ci_version=ci_version,
                            source_tree_sha256=declared_tree_sha,
                            host_triple=toolchain.host_triple,
                            rustc_version=toolchain.rustc_version,
                            rustc_version_hash=toolchain.rustc_version_hash,
                            cache_key=key,
                            cache_hit=True,
                            resolution_source="cache",
                            elapsed_ms=elapsed_ms,
                            bootstrap_elapsed_ms=0.0,
                            bootstrap_elapsed_seconds=0.0,
                        )

        assert corrupt_reason is not None
        if on_corrupt_cache == "fail":
            raise CacheIntegrityError(corrupt_reason)
        shutil.rmtree(entry_dir)

    # 3. Cold-offline bootstrap path (<=10s for release -O0, fail-closed bundle verification BEFORE spawning cargo).
    verified_manifest = verify_frozen_rust_bundle(pkg_dir)
    verified_tree_sha: str = verified_manifest["source_tree_sha256"]
    probe_rust_toolchain(rustc_bin=rustc_bin, cargo_bin=cargo_bin, require_cargo=True)

    effective_budget = (
        max(max_bootstrap_seconds, 180.0)
        if (
            effective_profile != "release"
            and max_bootstrap_seconds == DEFAULT_MAX_BOOTSTRAP_SECONDS
        )
        else max_bootstrap_seconds
    )
    hard_timeout = (
        max(effective_budget * 3.0, 30.0)
        if effective_budget is not None and effective_budget > 0
        else 120.0
    )
    t_boot_start = time.monotonic()
    bin_bytes, compiled_sha, _ = _compile_bundle_to_temp_binary(
        pkg_dir,
        binary_name=binary_name,
        cargo_bin=cargo_bin,
        cargo_home=cargo_home,
        timeout_seconds=hard_timeout,
        cargo_profile=effective_profile,
    )
    if verify_manifest_bin_sha is True and compiled_sha != pinned_host_sha:
        raise CacheIntegrityError(
            f"bootstrapped binary SHA-256 ({compiled_sha}) does not match "
            f"manifest pinned digest ({pinned_host_sha})"
        )

    meta_payload: dict[str, Any] = {
        "binary_name": exe_name,
        "binary_sha256": compiled_sha,
        "cache_key": key,
        "ci_version": ci_version,
        "host_triple": toolchain.host_triple,
        "rustc_version": toolchain.rustc_version,
        "rustc_version_hash": toolchain.rustc_version_hash,
        "schema_version": CACHE_META_SCHEMA_VERSION,
        "source_tree_sha256": verified_tree_sha,
    }
    if effective_profile != "release":
        meta_payload["cargo_profile"] = effective_profile
    installed_bin = _atomic_install_cached_binary(
        entry_dir,
        binary_name=exe_name,
        binary_bytes=bin_bytes,
        meta=meta_payload,
    )
    boot_elapsed_s = time.monotonic() - t_boot_start
    boot_elapsed_ms = boot_elapsed_s * 1000.0
    if effective_budget is not None and boot_elapsed_s > effective_budget:
        raise BootstrapBudgetExceededError(
            f"cold-offline bootstrap took {boot_elapsed_s:.3f}s, exceeding budget of {effective_budget:.3f}s"
        )

    total_elapsed_ms = (time.monotonic() - t_start) * 1000.0
    return BootstrapResolution(
        binary_path=installed_bin,
        binary_sha256=compiled_sha,
        ci_version=ci_version,
        source_tree_sha256=verified_tree_sha,
        host_triple=toolchain.host_triple,
        rustc_version=toolchain.rustc_version,
        rustc_version_hash=toolchain.rustc_version_hash,
        cache_key=key,
        cache_hit=False,
        resolution_source="cold_bootstrap",
        elapsed_ms=total_elapsed_ms,
        bootstrap_elapsed_ms=boot_elapsed_ms,
        bootstrap_elapsed_seconds=boot_elapsed_s,
    )


def run_oasis7_ci(
    cli_args: Sequence[str],
    *,
    bundle_dir: Path | str,
    cache_root: Path | str | None = None,
    prebuilt_bin_dir: Path | str | None = None,
    binary_name: str = DEFAULT_BINARY_NAME,
    rustc_bin: str | Path = "rustc",
    cargo_bin: str | Path = "cargo",
    cargo_home: Path | str | None = None,
    cargo_profile: str | None = None,
    max_bootstrap_seconds: float | None = DEFAULT_MAX_BOOTSTRAP_SECONDS,
    verify_manifest_bin_sha: bool | None = None,
    on_corrupt_cache: str = "fail",
    cwd: Path | str | None = None,
    env: dict[str, str] | None = None,
    capture_output: bool = True,
    check: bool = False,
) -> tuple[BootstrapResolution, subprocess.CompletedProcess[str]]:
    """Resolve or cold-bootstrap oasis7-ci and execute it with the given CLI arguments."""
    resolution = resolve_or_bootstrap_binary(
        bundle_dir,
        cache_root=cache_root,
        prebuilt_bin_dir=prebuilt_bin_dir,
        binary_name=binary_name,
        rustc_bin=rustc_bin,
        cargo_bin=cargo_bin,
        cargo_home=cargo_home,
        cargo_profile=cargo_profile,
        max_bootstrap_seconds=max_bootstrap_seconds,
        verify_manifest_bin_sha=verify_manifest_bin_sha,
        on_corrupt_cache=on_corrupt_cache,
    )
    proc = subprocess.run(
        [str(resolution.binary_path), *cli_args],
        cwd=str(cwd) if cwd is not None else None,
        env=env,
        capture_output=capture_output,
        text=True,
        check=check,
    )
    return resolution, proc


class Oasis7CiLauncher:
    """Reusable launcher binding a frozen oasis7-ci bundle to a content-addressed binary cache."""

    def __init__(
        self,
        bundle_dir: Path | str,
        *,
        cache_root: Path | str | None = None,
        prebuilt_bin_dir: Path | str | None = None,
        binary_name: str = DEFAULT_BINARY_NAME,
        rustc_bin: str | Path = "rustc",
        cargo_bin: str | Path = "cargo",
        cargo_home: Path | str | None = None,
        cargo_profile: str | None = None,
        max_bootstrap_seconds: float | None = DEFAULT_MAX_BOOTSTRAP_SECONDS,
        verify_manifest_bin_sha: bool | None = None,
        on_corrupt_cache: str = "fail",
    ) -> None:
        self.bundle_dir = Path(bundle_dir)
        self.cache_root = Path(cache_root) if cache_root is not None else None
        self.prebuilt_bin_dir = Path(prebuilt_bin_dir) if prebuilt_bin_dir is not None else None
        self.binary_name = binary_name
        self.rustc_bin = rustc_bin
        self.cargo_bin = cargo_bin
        self.cargo_home = Path(cargo_home) if cargo_home is not None else None
        self.cargo_profile = cargo_profile
        self.max_bootstrap_seconds = max_bootstrap_seconds
        self.verify_manifest_bin_sha = verify_manifest_bin_sha
        self.on_corrupt_cache = on_corrupt_cache

    def verify_bundle(self, *, repo_root: Path | str | None = None) -> dict[str, Any]:
        return verify_frozen_rust_bundle(self.bundle_dir, repo_root=repo_root)

    def resolve_or_bootstrap(self) -> BootstrapResolution:
        return resolve_or_bootstrap_binary(
            self.bundle_dir,
            cache_root=self.cache_root,
            prebuilt_bin_dir=self.prebuilt_bin_dir,
            binary_name=self.binary_name,
            rustc_bin=self.rustc_bin,
            cargo_bin=self.cargo_bin,
            cargo_home=self.cargo_home,
            cargo_profile=self.cargo_profile,
            max_bootstrap_seconds=self.max_bootstrap_seconds,
            verify_manifest_bin_sha=self.verify_manifest_bin_sha,
            on_corrupt_cache=self.on_corrupt_cache,
        )

    def run(
        self,
        cli_args: Sequence[str],
        *,
        cwd: Path | str | None = None,
        env: dict[str, str] | None = None,
        capture_output: bool = True,
        check: bool = False,
    ) -> tuple[BootstrapResolution, subprocess.CompletedProcess[str]]:
        return run_oasis7_ci(
            cli_args,
            bundle_dir=self.bundle_dir,
            cache_root=self.cache_root,
            prebuilt_bin_dir=self.prebuilt_bin_dir,
            binary_name=self.binary_name,
            rustc_bin=self.rustc_bin,
            cargo_bin=self.cargo_bin,
            cargo_home=self.cargo_home,
            cargo_profile=self.cargo_profile,
            max_bootstrap_seconds=self.max_bootstrap_seconds,
            verify_manifest_bin_sha=self.verify_manifest_bin_sha,
            on_corrupt_cache=self.on_corrupt_cache,
            cwd=cwd,
            env=env,
            capture_output=capture_output,
            check=check,
        )


def _build_arg_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)

    pkg_p = sub.add_parser("package", help="Package a Rust CLI source tree into a frozen pure-text bundle")
    pkg_p.add_argument("--source-dir", type=Path, required=True, help="Input Rust CLI workspace directory")
    pkg_p.add_argument("--output-bundle-dir", type=Path, required=True, help="Output frozen bundle directory")
    pkg_p.add_argument("--ci-version", required=True, help="Target oasis7-ci version tag")
    pkg_p.add_argument("--linux-x86-64-bin-sha256", default=None, help="Pre-verified 64-hex Linux x86_64 binary digest")
    pkg_p.add_argument("--measure-host-binary", action="store_true", help="Compile offline in isolated temp dir to measure binary SHA-256")
    pkg_p.add_argument("--vendor-source-dir", type=Path, default=None, help="Optional pre-vendored dependencies directory")
    pkg_p.add_argument("--cargo-home", type=Path, default=None, help="Optional CARGO_HOME override")
    pkg_p.add_argument("--cargo-profile", default="release", help="Cargo build profile for binary measurement (default: release)")
    pkg_p.add_argument("--overwrite", action="store_true", help="Replace non-empty output bundle directory")
    pkg_p.add_argument("--json", action="store_true", dest="as_json", help="Emit JSON result")

    ver_p = sub.add_parser("verify-bundle", help="Verify a frozen pure-text oasis7-ci bundle")
    ver_p.add_argument("--bundle-dir", type=Path, required=True, help="Path to frozen bundle directory")
    ver_p.add_argument("--repo-root", type=Path, default=None, help="Optional enclosing repository root")
    ver_p.add_argument("--json", action="store_true", dest="as_json", help="Emit JSON result")

    boot_p = sub.add_parser("bootstrap", help="Resolve cached/prebuilt oasis7-ci binary or cold-bootstrap offline")
    exec_p = sub.add_parser("exec", help="Resolve or cold-bootstrap oasis7-ci and execute a subcommand")
    for p in (boot_p, exec_p):
        p.add_argument("--bundle-dir", type=Path, required=True, help="Path to frozen oasis7-ci bundle")
        p.add_argument("--cache-root", type=Path, default=None, help="Content-addressed binary cache root")
        p.add_argument("--prebuilt-bin-dir", type=Path, default=None, help="Optional prebuilt container binary directory")
        p.add_argument("--cargo-home", type=Path, default=None, help="Optional CARGO_HOME override for cold bootstrap")
        p.add_argument("--cargo-profile", default=None, help="Optional Cargo build profile override for cold bootstrap")
        p.add_argument(
            "--max-bootstrap-seconds",
            type=float,
            default=DEFAULT_MAX_BOOTSTRAP_SECONDS,
            help="Maximum allowed wall-clock seconds for cold-offline bootstrap",
        )
        p.add_argument(
            "--verify-manifest-bin-sha",
            action="store_const",
            const=True,
            default=None,
            help="Require matching manifest-pinned binary SHA-256 for the current host triple",
        )
        p.add_argument("--json", action="store_true", dest="as_json", help="Emit JSON result")

    exec_p.add_argument("cli_args", nargs=argparse.REMAINDER, help="Arguments forwarded to oasis7-ci (after '--')")
    return parser


def main(argv: Sequence[str] | None = None) -> int:
    parser = _build_arg_parser()
    args = parser.parse_args(list(argv) if argv is not None else None)

    try:
        if args.command == "package":
            manifest = package_frozen_rust_bundle(
                args.source_dir,
                args.output_bundle_dir,
                ci_version=args.ci_version,
                linux_x86_64_bin_sha256=args.linux_x86_64_bin_sha256,
                measure_host_binary=args.measure_host_binary,
                vendor_source_dir=args.vendor_source_dir,
                cargo_home=args.cargo_home,
                cargo_profile=args.cargo_profile,
                overwrite=args.overwrite,
            )
            payload = {"bundle_dir": str(args.output_bundle_dir), "manifest": manifest, "ok": True}
            if args.as_json:
                sys.stdout.write(_canonical_pretty_json(payload))
            else:
                sys.stdout.write(
                    f"packaged oasis7-ci {manifest['ci_version']} "
                    f"(source_tree_sha256={manifest['source_tree_sha256']})\n"
                )
            return 0

        if args.command == "verify-bundle":
            manifest = verify_frozen_rust_bundle(args.bundle_dir, repo_root=args.repo_root)
            payload = {"bundle_dir": str(args.bundle_dir), "manifest": manifest, "ok": True}
            if args.as_json:
                sys.stdout.write(_canonical_pretty_json(payload))
            else:
                sys.stdout.write(
                    f"verified oasis7-ci {manifest['ci_version']} "
                    f"(source_tree_sha256={manifest['source_tree_sha256']})\n"
                )
            return 0

        if args.command == "bootstrap":
            res = resolve_or_bootstrap_binary(
                args.bundle_dir,
                cache_root=args.cache_root,
                prebuilt_bin_dir=args.prebuilt_bin_dir,
                cargo_home=args.cargo_home,
                cargo_profile=args.cargo_profile,
                max_bootstrap_seconds=args.max_bootstrap_seconds,
                verify_manifest_bin_sha=args.verify_manifest_bin_sha,
            )
            if args.as_json:
                sys.stdout.write(_canonical_pretty_json({"ok": True, **res.to_dict()}))
            else:
                sys.stdout.write(f"{res.binary_path}\n")
            return 0

        if args.command == "exec":
            forwarded = list(args.cli_args)
            if forwarded and forwarded[0] == "--":
                forwarded = forwarded[1:]
            res, proc = run_oasis7_ci(
                forwarded,
                bundle_dir=args.bundle_dir,
                cache_root=args.cache_root,
                prebuilt_bin_dir=args.prebuilt_bin_dir,
                cargo_home=args.cargo_home,
                cargo_profile=args.cargo_profile,
                max_bootstrap_seconds=args.max_bootstrap_seconds,
                verify_manifest_bin_sha=args.verify_manifest_bin_sha,
                capture_output=bool(args.as_json),
            )
            if args.as_json:
                sys.stdout.write(
                    _canonical_pretty_json(
                        {
                            "exit_code": proc.returncode,
                            "ok": proc.returncode == 0,
                            "resolution": res.to_dict(),
                            "stderr": proc.stderr,
                            "stdout": proc.stdout,
                        }
                    )
                )
            return proc.returncode

    except LauncherError as exc:
        if getattr(args, "as_json", False):
            err_payload: dict[str, Any] = {"error": str(exc), "error_type": type(exc).__name__, "ok": False}
            if isinstance(exc, BundleVerificationError):
                err_payload["errors"] = list(exc.errors)
            sys.stdout.write(_canonical_pretty_json(err_payload))
        else:
            print(f"oasis7_ci_launcher error ({type(exc).__name__}): {exc}", file=sys.stderr)
        return 1

    return 2


if __name__ == "__main__":
    raise SystemExit(main())
