#!/usr/bin/env python3
"""Zero-trust carrier-dispatched release admission for Oasis7 CI foundation packages.

Runs strictly from trusted policy_sha using Python 3.12 stdlib only, without
compiling or executing untrusted candidate Rust build scripts or workflows.
"""
from __future__ import annotations

import argparse
import hashlib
import inspect
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
import tomllib
from typing import Any, Callable


SUPPORTED_CARRIER_KINDS = frozenset({"rust-cli-v1", "python-v0"})

_HEX40_RE = re.compile(r"^[0-9a-f]{40}$")
_HEX64_RE = re.compile(r"^[0-9a-f]{64}$")
_IMMUTABLE_IMAGE_RE = re.compile(r"^[^\s@]+@sha256:[0-9a-f]{64}$")
_SAFE_VERSION_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$")

_MACHO_MAGICS = frozenset({
    b"\xfe\xed\xfa\xce",
    b"\xce\xfa\xed\xfe",
    b"\xfe\xed\xfa\xcf",
    b"\xcf\xfa\xed\xfe",
    b"\xca\xfe\xba\xbe",
    b"\xbe\xba\xfe\xca",
})

_FORBIDDEN_WRITE_SCOPES = frozenset({
    "attestations",
    "checks",
    "contents",
    "deployments",
    "id-token",
    "issues",
    "models",
    "packages",
    "pages",
    "pull-requests",
    "repository-projects",
    "security-events",
    "statuses",
})

_LEGACY_PYTHON_V0_ROOT_CONTAINER_JOBS = frozenset({
    "full-regression-provider",
    "full-regression-builtins",
    "candidate-full-regression-provider",
    "candidate-full-regression-builtins",
})

_TRUSTED_MAINTENANCE_JOBS = frozenset({
    "cache-bootstrap-maintenance",
    "cache-maintenance",
})


def _is_safe_rel_path(rel_path: str) -> bool:
    if not isinstance(rel_path, str) or not rel_path:
        return False
    if rel_path.startswith("/") or "\\" in rel_path or "\x00" in rel_path:
        return False
    parts = rel_path.split("/")
    if any(part in ("", ".", "..") for part in parts):
        return False
    return True


def _has_symlink_component(base_dir: Path, rel_path: str) -> bool:
    current = base_dir
    if current.is_symlink():
        return True
    for part in rel_path.split("/"):
        current = current / part
        if current.is_symlink():
            return True
    return False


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


def _reject_nonfinite_json_constant(token: str) -> Any:
    raise ValueError(f"non-finite JSON constant is not allowed: {token}")


def _strict_json_loads(raw: str) -> Any:
    return json.loads(raw, parse_constant=_reject_nonfinite_json_constant)


def _check_no_symlink_under_repo(repo_root: Path, target_path: Path, label: str) -> str | None:
    if repo_root.is_symlink():
        return f"repo_root must not be a symlink: {repo_root}"
    abs_repo = Path(os.path.abspath(repo_root))
    abs_target = Path(os.path.abspath(target_path))
    if abs_target.is_relative_to(abs_repo):
        rel = abs_target.relative_to(abs_repo).as_posix()
        if rel != "." and _has_symlink_component(abs_repo, rel):
            return f"{label} path contains symlink component under repo_root: {rel}"
        try:
            if not abs_target.resolve().is_relative_to(abs_repo.resolve()):
                return f"{label} path escapes repo_root via symlink: {rel}"
        except OSError as exc:
            return f"cannot resolve {label} path ({target_path}): {exc}"
    return None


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


def compute_source_tree_sha256(
    tree_dir: Path,
    *,
    exclude_names: frozenset[str] = frozenset({"RELEASE_MANIFEST.json"}),
) -> str:
    """Compute canonical SHA-256 over sorted relative paths and file digests under tree_dir.

    Rejects symlinks and non-regular files anywhere under tree_dir (including excluded names).
    """
    tree_dir = Path(tree_dir)
    tree_errors = _ensure_non_symlink_tree(tree_dir, "source tree")
    if tree_errors:
        raise ValueError("; ".join(tree_errors))

    records: list[tuple[str, str]] = []
    for dirpath, dirnames, filenames in os.walk(tree_dir, followlinks=False):
        dirnames.sort()
        cur_dir = Path(dirpath)
        rel_dir = cur_dir.relative_to(tree_dir)
        for fname in sorted(filenames):
            rel = (rel_dir / fname).as_posix() if rel_dir != Path(".") else fname
            if rel in exclude_names:
                continue
            fpath = cur_dir / fname
            records.append((rel, _sha256_file(fpath)))

    if not records:
        raise ValueError(f"source tree contains no hashable files: {tree_dir}")

    records.sort(key=lambda item: item[0])
    hasher = hashlib.sha256()
    for rel, digest in records:
        hasher.update(rel.encode("utf-8"))
        hasher.update(b"\0")
        hasher.update(digest.encode("ascii"))
        hasher.update(b"\0")
    return hasher.hexdigest()


def _is_compiled_binary_file(path: Path) -> bool:
    try:
        with path.open("rb") as handle:
            head = handle.read(4096)
            if not head:
                return False
            if head.startswith(b"\x7fELF"):
                return True
            if len(head) >= 4 and head[:4] in _MACHO_MAGICS:
                return True
            if head.startswith(b"MZ\x90\x00") or head.startswith(b"PE\x00\x00"):
                return True
            if head.startswith(b"MZ"):
                if b"PE\x00\x00" in head:
                    return True
                if len(head) >= 64:
                    pe_offset = int.from_bytes(head[0x3C:0x40], "little")
                    if 0 <= pe_offset <= 1024 * 1024:
                        handle.seek(pe_offset)
                        if handle.read(4) == b"PE\x00\x00":
                            return True
    except OSError:
        return True
    return False


def scan_for_compiled_binaries(tree_dir: Path) -> list[str]:
    """Return sorted relative paths of ELF, Mach-O, or PE/COFF binaries under tree_dir."""
    tree_dir = Path(tree_dir)
    if tree_dir.is_symlink() or not tree_dir.is_dir():
        raise ValueError(f"invalid directory for binary scan: {tree_dir}")

    hits: list[str] = []
    for dirpath, dirnames, filenames in os.walk(tree_dir, followlinks=False):
        dirnames.sort()
        cur_dir = Path(dirpath)
        rel_dir = cur_dir.relative_to(tree_dir)
        for fname in sorted(filenames):
            fpath = cur_dir / fname
            if fpath.is_symlink():
                continue
            try:
                st = fpath.lstat()
            except OSError:
                continue
            if not stat.S_ISREG(st.st_mode):
                continue
            if _is_compiled_binary_file(fpath):
                rel = (rel_dir / fname).as_posix() if rel_dir != Path(".") else fname
                hits.append(rel)
    return sorted(hits)


def compute_manifest_sha256(manifest: dict[str, Any]) -> str:
    """Compute canonical UTF-8 SHA-256 over manifest fields excluding manifest_sha256."""
    core = {k: v for k, v in manifest.items() if k != "manifest_sha256"}
    payload = json.dumps(
        core,
        sort_keys=True,
        separators=(",", ":"),
        allow_nan=False,
        ensure_ascii=False,
    ).encode("utf-8")
    return hashlib.sha256(payload).hexdigest()


def _compute_manifest_sha256_ascii(manifest: dict[str, Any]) -> str:
    core = {k: v for k, v in manifest.items() if k != "manifest_sha256"}
    payload = json.dumps(
        core,
        sort_keys=True,
        separators=(",", ":"),
        allow_nan=False,
        ensure_ascii=True,
    ).encode("utf-8")
    return hashlib.sha256(payload).hexdigest()


def _verify_rust_cli_v1_package(
    repo_root: Path,
    pkg_dir: Path,
    manifest: dict[str, Any],
) -> list[str]:
    errors: list[str] = []
    try:
        pkg_resolved = pkg_dir.resolve()
        repo_resolved = repo_root.resolve()
        if not pkg_resolved.is_relative_to(repo_resolved):
            errors.append(f"rust-cli-v1 manifest directory escapes repo_root: {pkg_dir}")
    except OSError as exc:
        errors.append(f"cannot resolve package path ({pkg_dir}): {exc}")

    tree_errors = _ensure_non_symlink_tree(pkg_dir, "third_party/oasis7-ci")
    errors.extend(tree_errors)

    for required_rel in ("Cargo.toml", "Cargo.lock", ".cargo/config.toml"):
        err = _ensure_regular_non_symlink_file(pkg_dir / required_rel, f"oasis7-ci {required_rel}")
        if err:
            errors.append(err)

    cargo_cfg_path = pkg_dir / ".cargo/config.toml"
    vendor_dir: Path | None = None
    if cargo_cfg_path.is_file() and not cargo_cfg_path.is_symlink():
        try:
            cargo_cfg = tomllib.loads(cargo_cfg_path.read_text(encoding="utf-8"))
        except (OSError, UnicodeDecodeError, tomllib.TOMLDecodeError) as exc:
            errors.append(f"invalid .cargo/config.toml: {exc}")
            cargo_cfg = None
        if isinstance(cargo_cfg, dict):
            source_tbl = cargo_cfg.get("source")
            crates_io_tbl = source_tbl.get("crates-io") if isinstance(source_tbl, dict) else None
            replace_with = crates_io_tbl.get("replace-with") if isinstance(crates_io_tbl, dict) else None
            if not isinstance(replace_with, str) or not replace_with:
                errors.append(".cargo/config.toml must configure [source.crates-io].replace-with for offline vendor")
            else:
                vendor_tbl = source_tbl.get(replace_with)
                vendor_rel = vendor_tbl.get("directory") if isinstance(vendor_tbl, dict) else None
                if not _is_safe_rel_path(vendor_rel):
                    errors.append(
                        f".cargo/config.toml [source.{replace_with}].directory must be a safe relative path"
                    )
                elif _has_symlink_component(pkg_dir, vendor_rel):
                    errors.append(f"vendor directory contains symlink component: {vendor_rel}")
                else:
                    candidate_vendor = pkg_dir / vendor_rel
                    if not candidate_vendor.is_dir() or candidate_vendor.is_symlink():
                        errors.append(f"vendored dependency directory missing or invalid: {vendor_rel}")
                    else:
                        vendor_dir = candidate_vendor

    if vendor_dir is not None:
        crate_dirs: list[Path] = []
        for child in sorted(vendor_dir.iterdir()):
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
            chk_err = _ensure_regular_non_symlink_file(
                checksum_path, f"vendor/{crate_dir.name}/.cargo-checksum.json"
            )
            if chk_err:
                errors.append(chk_err)
                continue
            try:
                chk = _strict_json_loads(checksum_path.read_text(encoding="utf-8"))
            except (OSError, UnicodeDecodeError, ValueError) as exc:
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
                    errors.append(
                        f".cargo-checksum.json in {crate_dir.name} has invalid digest for {rel_file}"
                    )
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

    if not tree_errors:
        binaries = scan_for_compiled_binaries(pkg_dir)
        for bin_rel in binaries:
            errors.append(f"compiled binary forbidden in frozen source snapshot: {bin_rel}")

        declared_tree_sha = manifest.get("source_tree_sha256")
        if not isinstance(declared_tree_sha, str) or not _HEX64_RE.fullmatch(declared_tree_sha):
            errors.append("RELEASE_MANIFEST.json missing valid 64-hex source_tree_sha256")
        else:
            try:
                actual_tree_sha = compute_source_tree_sha256(pkg_dir)
            except ValueError as exc:
                errors.append(f"failed to hash frozen source tree: {exc}")
            else:
                if actual_tree_sha != declared_tree_sha:
                    errors.append(
                        f"source_tree_sha256 mismatch: expected {declared_tree_sha}, got {actual_tree_sha}"
                    )

    bin_sha = manifest.get("linux_x86_64_bin_sha256")
    if not isinstance(bin_sha, str) or not _HEX64_RE.fullmatch(bin_sha):
        errors.append("RELEASE_MANIFEST.json missing valid 64-hex linux_x86_64_bin_sha256")

    return errors


def _normalize_python_v0_entrypoints(
    entrypoints: Any,
    *,
    field_name: str = "entrypoints",
) -> tuple[list[str], list[tuple[str, str, int | None]]]:
    errors: list[str] = []
    entries: list[tuple[str, str, int | None]] = []
    if isinstance(entrypoints, dict):
        if not entrypoints:
            return [f"python-v0 manifest {field_name!r} must not be empty"], []
        for rel_path, digest in sorted(entrypoints.items()):
            entries.append((rel_path, digest, None))
    elif isinstance(entrypoints, list):
        if not entrypoints:
            return [f"python-v0 manifest {field_name!r} must not be empty"], []
        seen: set[str] = set()
        raw_paths: list[str] = []
        for item in entrypoints:
            if (
                not isinstance(item, dict)
                or not isinstance(item.get("path"), str)
                or not isinstance(item.get("sha256"), str)
            ):
                errors.append(f"python-v0 manifest {field_name!r} list item must have 'path' and 'sha256'")
                continue
            size_val: int | None = None
            if "size_bytes" in item:
                raw_sz = item["size_bytes"]
                if type(raw_sz) is not int or raw_sz < 0:
                    errors.append(
                        f"python-v0 manifest {field_name!r} item {item['path']!r} has invalid size_bytes: {raw_sz!r}"
                    )
                    continue
                size_val = raw_sz
            path_val = item["path"]
            if path_val in seen:
                errors.append(f"duplicate python-v0 entrypoint: {path_val}")
                continue
            seen.add(path_val)
            raw_paths.append(path_val)
            entries.append((path_val, item["sha256"], size_val))
        if raw_paths != sorted(raw_paths):
            errors.append(f"python-v0 manifest {field_name!r} list must be sorted by path")
    else:
        return [f"python-v0 manifest missing {field_name!r} mapping or list"], []
    return errors, entries


def _verify_python_v0_manifest(repo_root: Path, manifest: dict[str, Any]) -> list[str]:
    errors: list[str] = []
    manifest_sha = manifest.get("manifest_sha256")
    if not isinstance(manifest_sha, str) or not _HEX64_RE.fullmatch(manifest_sha):
        errors.append("python-v0 manifest missing valid 64-hex manifest_sha256")
    else:
        try:
            expected_utf8 = compute_manifest_sha256(manifest)
            expected_ascii = _compute_manifest_sha256_ascii(manifest)
        except (TypeError, ValueError) as exc:
            errors.append(f"python-v0 manifest is not canonical-JSON serializable: {exc}")
        else:
            if manifest_sha != expected_utf8 and manifest_sha != expected_ascii:
                errors.append(
                    f"python-v0 manifest_sha256 mismatch: expected {manifest_sha}, got {expected_utf8}"
                )

    has_entrypoints = "entrypoints" in manifest
    has_entries = "entries" in manifest
    if has_entrypoints and has_entries:
        errors.append("python-v0 manifest must not specify both 'entrypoints' and 'entries'")
        entries: list[tuple[str, str, int | None]] = []
    elif has_entries:
        ep_errors, entries = _normalize_python_v0_entrypoints(manifest.get("entries"), field_name="entries")
        errors.extend(ep_errors)
    else:
        ep_errors, entries = _normalize_python_v0_entrypoints(manifest.get("entrypoints"), field_name="entrypoints")
        errors.extend(ep_errors)

    repo_resolved = repo_root.resolve()
    for rel_path, expected_sha, expected_size in sorted(entries, key=lambda item: item[0]):
        if not _is_safe_rel_path(rel_path):
            errors.append(f"unsafe python-v0 entrypoint path: {rel_path!r}")
            continue
        if not isinstance(expected_sha, str) or not _HEX64_RE.fullmatch(expected_sha):
            errors.append(f"invalid 64-hex sha256 for python-v0 entrypoint {rel_path}")
            continue
        if _has_symlink_component(repo_root, rel_path):
            errors.append(f"python-v0 entrypoint path contains symlink: {rel_path}")
            continue
        target = repo_root / rel_path
        ferr = _ensure_regular_non_symlink_file(target, f"python-v0 entrypoint {rel_path}")
        if ferr:
            errors.append(ferr)
            continue
        try:
            if not target.resolve().is_relative_to(repo_resolved):
                errors.append(f"python-v0 entrypoint escapes repo_root: {rel_path}")
                continue
            actual_size = target.lstat().st_size
        except OSError as exc:
            errors.append(f"cannot resolve python-v0 entrypoint {rel_path}: {exc}")
            continue
        if expected_size is not None and actual_size != expected_size:
            errors.append(
                f"python-v0 entrypoint size_bytes mismatch for {rel_path}: "
                f"expected {expected_size}, got {actual_size}"
            )
        actual_sha = _sha256_file(target)
        if actual_sha != expected_sha:
            errors.append(
                f"python-v0 entrypoint digest mismatch for {rel_path}: "
                f"expected {expected_sha}, got {actual_sha}"
            )
    return errors


def verify_step_a(
    repo_root: Path,
    policy_toml_path: Path,
    manifest_path: Path,
) -> tuple[list[str], dict[str, Any]]:
    """Step A: Validate policy.toml, immutable image digests, and carrier-dispatched manifest."""
    repo_root = Path(repo_root)
    policy_toml_path = Path(policy_toml_path)
    manifest_path = Path(manifest_path)

    errors: list[str] = []
    details: dict[str, Any] = {
        "ci_version": None,
        "carrier_kind": None,
        "images": {},
        "manifest": {},
    }

    if repo_root.is_symlink() or not repo_root.is_dir():
        errors.append(f"repo_root must be a non-symlink directory: {repo_root}")

    p_sym_err = _check_no_symlink_under_repo(repo_root, policy_toml_path, "ci/policy.toml")
    perr = p_sym_err or _ensure_regular_non_symlink_file(policy_toml_path, "ci/policy.toml")
    if perr:
        errors.append(perr)

    m_sym_err = _check_no_symlink_under_repo(repo_root, manifest_path, "RELEASE_MANIFEST.json")
    merr = m_sym_err or _ensure_regular_non_symlink_file(manifest_path, "RELEASE_MANIFEST.json")
    if merr:
        errors.append(merr)

    policy: dict[str, Any] | None = None
    if not perr:
        try:
            parsed = tomllib.loads(policy_toml_path.read_text(encoding="utf-8"))
        except (OSError, UnicodeDecodeError, tomllib.TOMLDecodeError) as exc:
            errors.append(f"failed to parse ci/policy.toml: {exc}")
        else:
            if not isinstance(parsed, dict):
                errors.append("ci/policy.toml must be a TOML table")
            else:
                policy = parsed

    manifest: dict[str, Any] | None = None
    if not merr:
        try:
            parsed_m = _strict_json_loads(manifest_path.read_text(encoding="utf-8"))
        except (OSError, UnicodeDecodeError, ValueError) as exc:
            errors.append(f"failed to parse RELEASE_MANIFEST.json: {exc}")
        else:
            if not isinstance(parsed_m, dict):
                errors.append("RELEASE_MANIFEST.json must be a JSON object")
            else:
                manifest = parsed_m
                details["manifest"] = parsed_m

    if policy is None:
        return errors, details

    ci_version = policy.get("ci_version")
    if not isinstance(ci_version, str) or not _SAFE_VERSION_RE.fullmatch(ci_version):
        errors.append("ci/policy.toml missing valid 'ci_version'")
    else:
        details["ci_version"] = ci_version

    carrier_kind = policy.get("carrier_kind")
    if not isinstance(carrier_kind, str) or carrier_kind not in SUPPORTED_CARRIER_KINDS:
        errors.append(
            f"unsupported or missing 'carrier_kind' in ci/policy.toml: {carrier_kind!r} "
            f"(supported: {sorted(SUPPORTED_CARRIER_KINDS)})"
        )
    else:
        details["carrier_kind"] = carrier_kind

    images = policy.get("images")
    if not isinstance(images, dict) or not images:
        errors.append("ci/policy.toml must define non-empty [images] table")
    else:
        clean_images: dict[str, str] = {}
        for role, ref in sorted(images.items()):
            if not isinstance(role, str) or not role:
                errors.append(f"invalid image role key in ci/policy.toml: {role!r}")
                continue
            if not isinstance(ref, str) or not _IMMUTABLE_IMAGE_RE.fullmatch(ref):
                errors.append(
                    f"image '{role}' in ci/policy.toml must be pinned with immutable @sha256:<64hex>: {ref!r}"
                )
                continue
            clean_images[role] = ref
        details["images"] = clean_images

    if manifest is None or carrier_kind not in SUPPORTED_CARRIER_KINDS:
        return errors, details

    if carrier_kind == "python-v0":
        has_ci_ver = "ci_version" in manifest
        has_eng_ver = "engine_version" in manifest
        if has_ci_ver and has_eng_ver and manifest.get("ci_version") != manifest.get("engine_version"):
            errors.append(
                f"RELEASE_MANIFEST.json conflicting ci_version ({manifest.get('ci_version')!r}) "
                f"and engine_version ({manifest.get('engine_version')!r})"
            )
        manifest_ver = manifest.get("ci_version") if has_ci_ver else manifest.get("engine_version")
        if ci_version is not None and manifest_ver != ci_version:
            errors.append(
                f"RELEASE_MANIFEST.json ci_version/engine_version ({manifest_ver!r}) "
                f"does not match ci/policy.toml ({ci_version!r})"
            )
    else:
        if ci_version is not None and manifest.get("ci_version") != ci_version:
            errors.append(
                f"RELEASE_MANIFEST.json ci_version ({manifest.get('ci_version')!r}) "
                f"does not match ci/policy.toml ({ci_version!r})"
            )

    if manifest.get("carrier_kind") != carrier_kind:
        errors.append(
            f"RELEASE_MANIFEST.json carrier_kind ({manifest.get('carrier_kind')!r}) "
            f"does not match ci/policy.toml ({carrier_kind!r})"
        )

    if carrier_kind == "rust-cli-v1":
        errors.extend(_verify_rust_cli_v1_package(repo_root, manifest_path.parent, manifest))
    elif carrier_kind == "python-v0":
        errors.extend(_verify_python_v0_manifest(repo_root, manifest))
    else:
        errors.append(f"unsupported carrier_kind: {carrier_kind!r}")

    return errors, details


_ALLOWED_SCALAR_FLOW_SEQ_KEYS = frozenset({
    "branches",
    "branches-ignore",
    "needs",
    "on",
    "os",
    "partition",
    "paths",
    "paths-ignore",
    "tags",
    "tags-ignore",
    "types",
})

_TRUSTED_MAIN_EVENTS = ("push", "schedule", "workflow_dispatch")

_DOCKER_USER_FLAG_RE = re.compile(
    r"""(?:^|[\s'"])(?:--user(?:\s+|=)|-(?!-)[itdP]*u(?:\s+|=)?)['"]?([A-Za-z0-9_.+-]+)(?::([A-Za-z0-9_.+-]+))?['"]?(?=$|[\s'"])"""
)
_EXPLICIT_USER_1001_RE = re.compile(
    r"""(?:^|[\s'"])--user(?:\s+|=)['"]?1001:1001['"]?(?=$|[\s'"])"""
)
_PRIVILEGED_OPT_RE = re.compile(r"""(?:^|[\s'"])--privileged(?=$|[\s'"=])""")

_ALLOWED_SELECT_POLICY_SHA_RHS_RE = re.compile(
    r'^(?:'
    r'"\$\{?BASE_SHA\}?"|\'\$\{?BASE_SHA\}?\'|\$\{?BASE_SHA\}?'
    r'|"\$\(git rev-parse --verify "\$\{WORKFLOW_SHA\}\^\{commit\}"\)"'
    r'|"\$\(git rev-parse --verify \'refs/remotes/origin/main\^\{commit\}\'\)"'
    r'|"\$\(git rev-parse --verify "?(?:refs/remotes/)?origin/main\^\{commit\}"?\)"'
    r')$'
)


def _strip_yaml_comment(value: str) -> str:
    in_single = False
    in_double = False
    i = 0
    while i < len(value):
        ch = value[i]
        if ch == "'" and not in_double:
            if in_single and i + 1 < len(value) and value[i + 1] == "'":
                i += 2
                continue
            in_single = not in_single
        elif ch == '"' and not in_single:
            if i > 0 and value[i - 1] == "\\":
                bs = 0
                k = i - 1
                while k >= 0 and value[k] == "\\":
                    bs += 1
                    k -= 1
                if bs % 2 == 1:
                    i += 1
                    continue
            in_double = not in_double
        elif ch == "#" and not in_single and not in_double:
            if i == 0 or value[i - 1].isspace():
                return value[:i].rstrip()
        i += 1
    return value.strip()


def _unquote_yaml_scalar(value: str) -> str:
    v = value.strip()
    if len(v) >= 2 and v[0] == "'" and v[-1] == "'":
        return v[1:-1].replace("''", "'")
    if len(v) >= 2 and v[0] == '"' and v[-1] == '"':
        inner = v[1:-1]
        out: list[str] = []
        i = 0
        while i < len(inner):
            if inner[i] == "\\" and i + 1 < len(inner):
                esc = inner[i + 1]
                out.append({"n": "\n", "r": "\r", "t": "\t", '"': '"', "\\": "\\"}.get(esc, esc))
                i += 2
            else:
                out.append(inner[i])
                i += 1
        return "".join(out)
    return v


def _strip_yaml_anchor(text: str) -> tuple[str | None, str]:
    s = text.lstrip()
    m = re.match(r"^&([A-Za-z0-9_.-]+)(?=\s|$)(.*)$", s)
    if not m:
        return None, s
    return m.group(1), m.group(2).lstrip()


def _parse_yaml_kv(text: str) -> tuple[str, str] | None:
    """Parse a YAML mapping line 'key: value' supporting single-quoted, double-quoted, and plain keys."""
    s = text.strip()
    if not s:
        return None
    if s.startswith('"'):
        i = 1
        chars: list[str] = []
        closed = False
        while i < len(s):
            ch = s[i]
            if ch == "\\":
                if i + 1 >= len(s):
                    return None
                esc = s[i + 1]
                chars.append({"n": "\n", "r": "\r", "t": "\t", '"': '"', "\\": "\\"}.get(esc, esc))
                i += 2
                continue
            if ch == '"':
                closed = True
                i += 1
                break
            chars.append(ch)
            i += 1
        if not closed:
            return None
        rest = s[i:].lstrip()
        if not rest.startswith(":"):
            return None
        return "".join(chars), rest[1:].strip()

    if s.startswith("'"):
        i = 1
        chars = []
        closed = False
        while i < len(s):
            if s[i] == "'":
                if i + 1 < len(s) and s[i + 1] == "'":
                    chars.append("'")
                    i += 2
                    continue
                closed = True
                i += 1
                break
            chars.append(s[i])
            i += 1
        if not closed:
            return None
        rest = s[i:].lstrip()
        if not rest.startswith(":"):
            return None
        return "".join(chars), rest[1:].strip()

    m = re.match(r"^([A-Za-z0-9_./-]+|<<)\s*:(?:(?=\s|[{\[]|$)(.*))$", s)
    if not m:
        return None
    return m.group(1), m.group(2).strip()


def _scan_flow_tokens(value: str) -> tuple[bool, bool, bool]:
    """Scan a comment-stripped YAML value for unquoted flow braces/brackets outside ${{ ... }}.

    Returns (has_flow_brace, has_flow_bracket, has_mapping_colon_in_bracket).
    """
    has_brace = False
    has_bracket = False
    has_map_colon = False
    bracket_depth = 0
    expr_depth = 0
    in_single = False
    in_double = False
    i = 0
    while i < len(value):
        ch = value[i]
        if in_single:
            if value[i : i + 2] == "''":
                i += 2
                continue
            if ch == "'":
                in_single = False
            i += 1
            continue
        if in_double:
            if ch == "\\":
                i += 2
                continue
            if ch == '"':
                in_double = False
            i += 1
            continue

        if value[i : i + 3] == "${{":
            expr_depth += 1
            i += 3
            continue
        if expr_depth > 0:
            if ch == "'":
                in_single = True
                i += 1
                continue
            if ch == '"':
                in_double = True
                i += 1
                continue
            if value[i : i + 2] == "}}":
                expr_depth -= 1
                i += 2
                continue
            i += 1
            continue

        if ch == "'":
            in_single = True
        elif ch == '"':
            in_double = True
        elif ch in ("{", "}"):
            has_brace = True
        elif ch == "[":
            has_bracket = True
            bracket_depth += 1
        elif ch == "]":
            has_bracket = True
            if bracket_depth > 0:
                bracket_depth -= 1
        elif ch == ":" and bracket_depth > 0:
            nxt = value[i + 1] if i + 1 < len(value) else ""
            if nxt == "" or nxt.isspace() or nxt in ("'", '"', "{", "["):
                has_map_colon = True
        i += 1
    return has_brace, has_bracket, has_map_colon


def _split_flow_sequence_scalars(seq_text: str) -> list[str] | None:
    s = seq_text.strip()
    if not (s.startswith("[") and s.endswith("]")):
        return None
    inner = s[1:-1].strip()
    if not inner:
        return []
    items: list[str] = []
    cur: list[str] = []
    in_single = False
    in_double = False
    expr_depth = 0
    i = 0
    while i < len(inner):
        ch = inner[i]
        if in_single:
            cur.append(ch)
            if inner[i : i + 2] == "''":
                cur.append("'")
                i += 2
                continue
            if ch == "'":
                in_single = False
            i += 1
            continue
        if in_double:
            cur.append(ch)
            if ch == "\\" and i + 1 < len(inner):
                cur.append(inner[i + 1])
                i += 2
                continue
            if ch == '"':
                in_double = False
            i += 1
            continue
        if inner[i : i + 3] == "${{":
            expr_depth += 1
            cur.append("${{")
            i += 3
            continue
        if expr_depth > 0:
            if inner[i : i + 2] == "}}":
                expr_depth -= 1
                cur.append("}}")
                i += 2
                continue
            if ch == "'":
                in_single = True
            elif ch == '"':
                in_double = True
            cur.append(ch)
            i += 1
            continue
        if ch == "'":
            in_single = True
            cur.append(ch)
        elif ch == '"':
            in_double = True
            cur.append(ch)
        elif ch == ",":
            token = _unquote_yaml_scalar("".join(cur).strip())
            if token:
                items.append(token)
            cur = []
        else:
            cur.append(ch)
        i += 1
    if in_single or in_double or expr_depth != 0:
        return None
    tail = _unquote_yaml_scalar("".join(cur).strip())
    if tail:
        items.append(tail)
    return items


def _leading_spaces(line: str) -> int:
    return len(line) - len(line.lstrip(" "))


def _collect_yaml_block_scalar(
    lines: list[str],
    start_idx: int,
    parent_indent: int,
    *,
    preserve_newlines: bool = False,
) -> tuple[str, int]:
    collected: list[str] = []
    idx = start_idx
    block_indent: int | None = None
    while idx < len(lines):
        raw = lines[idx]
        if not raw.strip():
            collected.append("")
            idx += 1
            continue
        indent = _leading_spaces(raw)
        if indent <= parent_indent:
            break
        if block_indent is None:
            block_indent = indent
        if preserve_newlines:
            cut = min(indent, block_indent)
            collected.append(raw[cut:])
        else:
            collected.append(raw.strip())
        idx += 1
    if preserve_newlines:
        return "\n".join(collected).strip("\n"), idx
    return " ".join(part for part in collected if part).strip(), idx


def _parse_permissions_value(
    lines: list[str],
    start_idx: int,
    perm_indent: int,
    inline_val: str,
) -> tuple[str | dict[str, str], int, list[str]]:
    struct_errors: list[str] = []
    cleaned = _strip_yaml_comment(inline_val)
    _, cleaned = _strip_yaml_anchor(cleaned)
    if cleaned:
        has_brace, has_bracket, _ = _scan_flow_tokens(cleaned)
        if has_brace or has_bracket:
            struct_errors.append(f"inline YAML flow collection forbidden in 'permissions:': {cleaned!r}")
            if cleaned.startswith("{") and cleaned.endswith("}"):
                parsed: dict[str, str] = {}
                inner = cleaned[1:-1].strip()
                if inner:
                    for entry in inner.split(","):
                        kv = _parse_yaml_kv(entry.strip())
                        if kv is not None:
                            parsed[kv[0]] = _unquote_yaml_scalar(kv[1])
                return parsed, start_idx, struct_errors
        if cleaned.startswith("!"):
            struct_errors.append(f"YAML tag forbidden in 'permissions:': {cleaned!r}")
        return _unquote_yaml_scalar(cleaned), start_idx, struct_errors

    mapping: dict[str, str] = {}
    idx = start_idx
    while idx < len(lines):
        raw = lines[idx]
        stripped = raw.strip()
        if not stripped or stripped.startswith("#"):
            idx += 1
            continue
        indent = _leading_spaces(raw)
        if indent <= perm_indent:
            break
        content = _strip_yaml_comment(stripped)
        _, content = _strip_yaml_anchor(content)
        if not content:
            idx += 1
            continue
        kv = _parse_yaml_kv(content)
        if kv is None:
            struct_errors.append(f"invalid entry inside 'permissions:' block: {stripped!r}")
        else:
            k, v = kv
            has_brace, has_bracket, _ = _scan_flow_tokens(v)
            if has_brace or has_bracket or k == "<<" or v.startswith("!"):
                struct_errors.append(f"forbidden YAML construct inside 'permissions:': {stripped!r}")
            mapping[k] = _unquote_yaml_scalar(v)
        idx += 1
    return mapping, idx, struct_errors


def _record_step_into_job_lists(
    step_obj: dict[str, Any],
    *,
    uses_refs: list[str],
    save_ifs: list[tuple[str, str]],
    rust_cache_steps: list[dict[str, str]],
    cache_save_steps: list[dict[str, str]],
    include_uses: bool = True,
) -> None:
    step_if = step_obj.get("if", "")
    for s_val in step_obj.get("save_ifs", []):
        save_ifs.append((s_val, step_if))
    uses = step_obj.get("uses", "")
    if uses and include_uses:
        uses_refs.append(uses)
    uses_repo = uses.split("@", 1)[0] if uses else ""
    if uses_repo == "Swatinem/rust-cache" or uses.startswith("Swatinem/rust-cache"):
        rust_cache_steps.append({
            "uses": uses,
            "if": step_if,
            "save_if": step_obj.get("save_ifs", [""])[0] if step_obj.get("save_ifs") else "",
        })
    if uses_repo == "actions/cache/save" or uses.startswith("actions/cache/save"):
        cache_save_steps.append({"uses": uses, "if": step_if})
    elif uses_repo == "actions/cache" and not step_obj.get("lookup_only", False):
        cache_save_steps.append({"uses": uses, "if": step_if})


def _scan_yaml_section(lines: list[str], base_indent: int) -> dict[str, Any]:
    """Structurally scan a workflow header or single job body without entering run: scripts."""
    permissions_entries: list[str | dict[str, str]] = []
    cache_modes: list[str] = []
    uses_refs: list[str] = []
    save_ifs: list[tuple[str, str]] = []
    container_options: list[str] = []
    container_volumes: list[str] = []
    container_anchor_refs: list[str] = []
    has_container = False
    privileged_flags: list[str] = []
    run_scripts: list[str] = []
    env_entries: list[tuple[str, str]] = []
    rust_cache_steps: list[dict[str, str]] = []
    cache_save_steps: list[dict[str, str]] = []
    structural_errors: list[str] = []
    defined_step_anchors: dict[str, dict[str, Any]] = {}
    step_alias_refs: list[str] = []
    defined_steps_list_anchors: dict[str, list[dict[str, Any]]] = {}
    defined_steps_list_aliases: dict[str, list[str]] = {}
    steps_list_alias_refs: list[str] = []
    defined_container_anchors: dict[str, dict[str, list[str]]] = {}
    top_if = ""
    on_raw = ""

    in_steps = False
    steps_indent = -1
    step_dash_indent = -1
    current_step: dict[str, Any] | None = None
    current_step_with_indent = -1
    current_steps_list_anchor: str | None = None

    in_container = False
    container_indent = -1
    current_container_anchor: str | None = None
    in_container_volumes = False
    container_volumes_indent = -1

    in_env = False
    env_indent = -1

    def record_container_opt(opt_val: str) -> None:
        container_options.append(opt_val)
        if _PRIVILEGED_OPT_RE.search(opt_val) or "--privileged" in opt_val:
            privileged_flags.append(opt_val)
        if current_container_anchor is not None:
            defined_container_anchors.setdefault(
                current_container_anchor, {"options": [], "volumes": []}
            )["options"].append(opt_val)

    def record_container_vol(vol_val: str) -> None:
        container_volumes.append(vol_val)
        if current_container_anchor is not None:
            defined_container_anchors.setdefault(
                current_container_anchor, {"options": [], "volumes": []}
            )["volumes"].append(vol_val)

    def flush_step() -> None:
        nonlocal current_step, current_step_with_indent
        if current_step is None:
            return
        snapshot = {
            "if": current_step.get("if", ""),
            "uses": current_step.get("uses", ""),
            "save_ifs": list(current_step.get("save_ifs", [])),
            "lookup_only": bool(current_step.get("lookup_only", False)),
        }
        _record_step_into_job_lists(
            snapshot,
            uses_refs=uses_refs,
            save_ifs=save_ifs,
            rust_cache_steps=rust_cache_steps,
            cache_save_steps=cache_save_steps,
            include_uses=False,  # uses already appended when encountered
        )
        anc = current_step.get("anchor")
        if isinstance(anc, str) and anc:
            defined_step_anchors[anc] = snapshot
        if current_steps_list_anchor is not None:
            defined_steps_list_anchors.setdefault(current_steps_list_anchor, []).append(snapshot)
        current_step = None
        current_step_with_indent = -1

    idx = 0
    while idx < len(lines):
        raw = lines[idx]
        if "\t" in raw[: len(raw) - len(raw.lstrip())]:
            structural_errors.append("leading tab indentation is invalid YAML in workflow")
        stripped = raw.strip()
        if not stripped or stripped.startswith("#"):
            idx += 1
            continue

        indent = _leading_spaces(raw)
        if in_env and indent <= env_indent:
            in_env = False
            env_indent = -1
        if in_steps and (indent < steps_indent or (indent == steps_indent and not stripped.startswith("-"))):
            flush_step()
            in_steps = False
            step_dash_indent = -1
            current_steps_list_anchor = None
        if in_container and indent <= container_indent:
            in_container = False
            current_container_anchor = None
            in_container_volumes = False
            container_volumes_indent = -1
        if in_container_volumes and (
            indent < container_volumes_indent
            or (indent == container_volumes_indent and not stripped.startswith("-"))
        ):
            in_container_volumes = False
            container_volumes_indent = -1

        if stripped.startswith("?"):
            structural_errors.append(f"complex YAML '?' mapping key forbidden: {stripped!r}")
            idx += 1
            continue

        if in_container and in_container_volumes and stripped.startswith("-"):
            vol_raw = _strip_yaml_comment(stripped[1:].strip())
            _, vol_raw = _strip_yaml_anchor(vol_raw)
            has_brace, has_bracket, _ = _scan_flow_tokens(vol_raw)
            if has_brace or has_bracket:
                structural_errors.append(f"flow collection forbidden in container.volumes item: {stripped!r}")
            vol_val = _unquote_yaml_scalar(vol_raw)
            if vol_val:
                record_container_vol(vol_val)
            idx += 1
            continue

        if in_steps and stripped.startswith("-"):
            if step_dash_indent == -1 and indent >= steps_indent:
                step_dash_indent = indent
            if indent == step_dash_indent:
                flush_step()
                after_dash = _strip_yaml_comment(stripped[1:].lstrip())
                if not after_dash:
                    current_step = {"anchor": None, "if": "", "uses": "", "save_ifs": [], "lookup_only": False}
                    idx += 1
                    continue
                if after_dash.startswith("*"):
                    alias_target = after_dash[1:].strip()
                    if not re.fullmatch(r"[A-Za-z0-9_.-]+", alias_target):
                        structural_errors.append(f"invalid step alias syntax: {stripped!r}")
                    else:
                        step_alias_refs.append(alias_target)
                        if current_steps_list_anchor is not None:
                            defined_steps_list_aliases.setdefault(current_steps_list_anchor, []).append(alias_target)
                    idx += 1
                    continue
                step_anc, rem_after_anc = _strip_yaml_anchor(after_dash)
                current_step = {"anchor": step_anc, "if": "", "uses": "", "save_ifs": [], "lookup_only": False}
                if not rem_after_anc:
                    idx += 1
                    continue
                if rem_after_anc.startswith("?") or rem_after_anc.startswith("{") or rem_after_anc.startswith("["):
                    structural_errors.append(f"inline flow or complex step item forbidden: {stripped!r}")
                    idx += 1
                    continue
                line_for_kv = stripped[1:].lstrip()
                _, line_for_kv = _strip_yaml_anchor(line_for_kv)
                effective_indent = indent + (len(stripped) - len(stripped[1:].lstrip()))
            else:
                line_for_kv = stripped
                effective_indent = indent
        else:
            line_for_kv = stripped
            effective_indent = indent

        if current_step is not None and current_step_with_indent != -1 and effective_indent <= current_step_with_indent:
            current_step_with_indent = -1

        _, line_for_kv = _strip_yaml_anchor(line_for_kv)
        if not line_for_kv:
            idx += 1
            continue

        if line_for_kv.startswith("{") or line_for_kv.startswith("[") or line_for_kv.startswith("!"):
            structural_errors.append(f"forbidden YAML flow/tag construct in workflow: {stripped!r}")
            idx += 1
            continue

        kv = _parse_yaml_kv(line_for_kv)
        if kv is None:
            if not stripped.startswith("-"):
                has_brace, has_bracket, _ = _scan_flow_tokens(_strip_yaml_comment(line_for_kv))
                if has_brace or has_bracket:
                    structural_errors.append(f"unparsed YAML flow construct in workflow: {stripped!r}")
            idx += 1
            continue

        key, val_raw = kv
        if key == "<<":
            structural_errors.append("YAML merge key '<<' is forbidden in workflow structure")
            idx += 1
            continue

        val_clean = _strip_yaml_comment(val_raw)
        val_anchor, val_clean = _strip_yaml_anchor(val_clean)

        # Handle block scalars (|, |-, |+, >, >-, >+)
        is_block = bool(re.match(r"^[|>][+-]?\d*$", val_clean))
        if is_block:
            is_literal_run = key == "run"
            block_text, next_idx = _collect_yaml_block_scalar(
                lines,
                idx + 1,
                effective_indent,
                preserve_newlines=is_literal_run,
            )
            if in_env and effective_indent > env_indent:
                env_entries.append((key, block_text))
            elif key == "run":
                run_scripts.append(block_text)
            elif key == "if":
                if current_step is not None and in_steps:
                    current_step["if"] = block_text
                elif indent == base_indent:
                    top_if = block_text
            elif key == "save-if":
                if current_step is not None and in_steps:
                    current_step["save_ifs"].append(block_text)
                else:
                    save_ifs.append((block_text, ""))
            elif key == "options" and in_container:
                record_container_opt(block_text)
            elif key == "on" and indent == base_indent:
                on_raw += " " + block_text
            idx = next_idx
            continue

        if in_env and effective_indent > env_indent:
            has_brace, has_bracket, _ = _scan_flow_tokens(val_clean)
            if has_brace or has_bracket:
                structural_errors.append(f"flow collection forbidden in env entry {key!r}: {val_clean!r}")
            env_entries.append((key, _unquote_yaml_scalar(val_clean)))
            idx += 1
            continue

        if key == "run":
            run_scripts.append(_unquote_yaml_scalar(val_clean))
            idx += 1
            continue

        # Enforce strict ban on YAML tags & inline flow mappings outside run/if/save-if expressions
        if key not in ("if", "save-if"):
            if val_clean.startswith("!"):
                structural_errors.append(f"YAML tag forbidden on '{key}:': {val_clean!r}")
            has_brace, has_bracket, has_map_colon = _scan_flow_tokens(val_clean)
            if has_brace:
                structural_errors.append(f"inline YAML flow mapping '{{...}}' forbidden on '{key}:'")
            if has_bracket:
                is_container_volumes = key == "volumes" and in_container
                is_non_container_options = key == "options" and not in_container
                is_allowed_seq = (
                    is_container_volumes
                    or is_non_container_options
                    or key in _ALLOWED_SCALAR_FLOW_SEQ_KEYS
                )
                if not is_allowed_seq:
                    structural_errors.append(f"YAML flow sequence '[...]' forbidden on '{key}:'")
                elif (
                    not (val_clean.startswith("[") and val_clean.endswith("]"))
                    or has_map_colon
                    or _split_flow_sequence_scalars(val_clean) is None
                ):
                    structural_errors.append(
                        f"multi-line or mapping flow sequence forbidden on '{key}:': {val_clean!r}"
                    )

        if key == "env":
            if val_clean and not val_clean.startswith("*"):
                structural_errors.append(f"inline 'env:' value forbidden: {val_clean!r}")
            elif not val_clean:
                in_env = True
                env_indent = effective_indent
            idx += 1
            continue

        if key == "with" and current_step is not None and in_steps:
            if val_clean and not val_clean.startswith("*"):
                structural_errors.append(f"inline 'with:' value forbidden: {val_clean!r}")
            elif not val_clean:
                current_step_with_indent = effective_indent
            idx += 1
            continue

        if key == "on" and indent == base_indent:
            if val_clean:
                on_raw = val_clean
                idx += 1
            else:
                block_lines: list[str] = []
                j = idx + 1
                while j < len(lines):
                    r2 = lines[j]
                    s2 = r2.strip()
                    if not s2 or s2.startswith("#"):
                        j += 1
                        continue
                    if _leading_spaces(r2) <= indent:
                        break
                    c2 = _strip_yaml_comment(s2)
                    hb2, hbr2, hmc2 = _scan_flow_tokens(c2)
                    if hb2 or hmc2:
                        structural_errors.append(f"flow mapping forbidden inside 'on:': {s2!r}")
                    kv2 = _parse_yaml_kv(c2)
                    if kv2 is not None:
                        block_lines.append(f"{kv2[0]}: {kv2[1]}")
                    else:
                        block_lines.append(c2)
                    j += 1
                on_raw = "\n".join(block_lines)
                idx = j
            continue

        if key == "permissions" and indent == base_indent:
            perm_val, next_idx, perm_struct_errs = _parse_permissions_value(lines, idx + 1, indent, val_raw)
            permissions_entries.append(perm_val)
            structural_errors.extend(perm_struct_errs)
            idx = next_idx
            continue

        if key == "cache-mode" and indent == base_indent:
            cache_modes.append(_unquote_yaml_scalar(val_clean).lower())
            idx += 1
            continue

        if key == "if":
            if current_step is not None and in_steps and (
                current_step_with_indent == -1 or effective_indent <= current_step_with_indent
            ):
                current_step["if"] = _unquote_yaml_scalar(val_clean)
            elif indent == base_indent:
                top_if = _unquote_yaml_scalar(val_clean)
            idx += 1
            continue

        if key == "steps" and indent == base_indent:
            if val_clean.startswith("*"):
                alias_name = val_clean[1:].strip()
                if not re.fullmatch(r"[A-Za-z0-9_.-]+", alias_name):
                    structural_errors.append(f"invalid steps alias reference: {val_clean!r}")
                else:
                    steps_list_alias_refs.append(alias_name)
            elif val_clean:
                structural_errors.append(f"inline 'steps:' value forbidden: {val_clean!r}")
            else:
                in_steps = True
                steps_indent = indent
                step_dash_indent = -1
                current_steps_list_anchor = val_anchor
                if val_anchor is not None:
                    defined_steps_list_anchors.setdefault(val_anchor, [])
            idx += 1
            continue

        if key == "container" and indent == base_indent:
            has_container = True
            current_container_anchor = val_anchor
            if val_anchor is not None:
                defined_container_anchors.setdefault(val_anchor, {"options": [], "volumes": []})
            if val_clean.startswith("*"):
                c_alias = val_clean[1:].strip()
                if not re.fullmatch(r"[A-Za-z0-9_.-]+", c_alias):
                    structural_errors.append(f"invalid container alias reference: {val_clean!r}")
                else:
                    container_anchor_refs.append(c_alias)
                current_container_anchor = None
            elif val_clean:
                if val_clean.startswith("{") or val_clean.startswith("["):
                    record_container_opt(val_clean)
                # Shorthand 'container: image@sha256:...' leaves container_options empty
                current_container_anchor = None
            else:
                in_container = True
                container_indent = indent
                in_container_volumes = False
                container_volumes_indent = -1
            idx += 1
            continue

        if key == "options" and in_container:
            record_container_opt(_unquote_yaml_scalar(val_clean))
            idx += 1
            continue

        if key == "volumes" and in_container:
            if not val_clean:
                in_container_volumes = True
                container_volumes_indent = effective_indent
            elif val_clean.startswith("[") and val_clean.endswith("]"):
                parsed_vols = _split_flow_sequence_scalars(val_clean)
                if parsed_vols is None:
                    structural_errors.append(f"invalid flow sequence in container.volumes: {val_clean!r}")
                else:
                    for v_item in parsed_vols:
                        record_container_vol(v_item)
            else:
                structural_errors.append(f"invalid container.volumes declaration: {val_clean!r}")
            idx += 1
            continue

        if key == "uses":
            target = _unquote_yaml_scalar(val_clean)
            uses_refs.append(target)
            if current_step is not None and in_steps and (
                current_step_with_indent == -1 or effective_indent <= current_step_with_indent
            ):
                current_step["uses"] = target
            idx += 1
            continue

        if key == "save-if":
            s_val = _unquote_yaml_scalar(val_clean)
            if current_step is not None and in_steps:
                current_step["save_ifs"].append(s_val)
            else:
                save_ifs.append((s_val, ""))
            idx += 1
            continue

        if key == "lookup-only" and current_step is not None and in_steps and current_step_with_indent != -1:
            if _unquote_yaml_scalar(val_clean).strip().lower() == "true":
                current_step["lookup_only"] = True
            idx += 1
            continue

        idx += 1

    flush_step()
    return {
        "on_raw": on_raw,
        "if": top_if,
        "permissions": permissions_entries,
        "cache_modes": cache_modes,
        "uses": uses_refs,
        "save_ifs": save_ifs,
        "container_options": container_options,
        "container_volumes": container_volumes,
        "container_anchor_refs": container_anchor_refs,
        "has_container": has_container,
        "privileged_flags": privileged_flags,
        "run_scripts": run_scripts,
        "env_entries": env_entries,
        "rust_cache_steps": rust_cache_steps,
        "cache_save_steps": cache_save_steps,
        "structural_errors": structural_errors,
        "defined_step_anchors": defined_step_anchors,
        "step_alias_refs": step_alias_refs,
        "defined_steps_list_anchors": defined_steps_list_anchors,
        "defined_steps_list_aliases": defined_steps_list_aliases,
        "steps_list_alias_refs": steps_list_alias_refs,
        "defined_container_anchors": defined_container_anchors,
    }


def _parse_workflow_structure(text: str) -> tuple[dict[str, Any], dict[str, dict[str, Any]], dict[str, str]]:
    normalized = text.replace("\r\n", "\n").replace("\r", "\n")
    lines = normalized.split("\n")

    jobs_line_idx: int | None = None
    jobs_inline_error: str | None = None
    idx = 0
    while idx < len(lines):
        line = lines[idx]
        s = line.strip()
        if not s or s.startswith("#"):
            idx += 1
            continue
        if _leading_spaces(line) == 0:
            _, s_no_anc = _strip_yaml_anchor(s)
            kv = _parse_yaml_kv(s_no_anc)
            if kv is not None:
                top_key, top_val_raw = kv
                top_val_clean = _strip_yaml_comment(top_val_raw)
                _, top_val_clean = _strip_yaml_anchor(top_val_clean)
                if re.match(r"^[|>][+-]?\d*$", top_val_clean):
                    _, idx = _collect_yaml_block_scalar(lines, idx + 1, 0)
                    continue
                if top_key == "jobs":
                    jobs_line_idx = idx
                    if top_val_clean:
                        jobs_inline_error = f"inline/flow 'jobs:' value forbidden: {top_val_clean!r}"
                    break
        idx += 1

    if jobs_line_idx is None:
        header = _scan_yaml_section(lines, 0)
        return header, {}, {}

    header = _scan_yaml_section(lines[:jobs_line_idx], 0)
    if jobs_inline_error is not None:
        header["structural_errors"].append(jobs_inline_error)
    job_lines = lines[jobs_line_idx + 1 :]

    job_indent: int | None = None
    for line in job_lines:
        s = line.strip()
        if not s or s.startswith("#"):
            continue
        job_indent = _leading_spaces(line)
        break

    if job_indent is None or job_indent == 0:
        if job_indent == 0:
            # Verify whether trailing top-level sections exist after empty jobs:
            trailing = _scan_yaml_section(job_lines, 0)
            header["structural_errors"].extend(trailing["structural_errors"])
            header["permissions"].extend(trailing["permissions"])
            header["uses"].extend(trailing["uses"])
        return header, {}, {}

    raw_jobs: dict[str, list[str]] = {}
    current_job: str | None = None
    trailing_top_lines: list[str] = []
    in_trailing_top = False
    for line in job_lines:
        s = line.strip()
        if not s or s.startswith("#"):
            if not in_trailing_top and current_job is not None:
                raw_jobs[current_job].append(line)
            elif in_trailing_top:
                trailing_top_lines.append(line)
            continue
        indent = _leading_spaces(line)
        if indent < job_indent:
            if indent == 0:
                in_trailing_top = True
                trailing_top_lines.append(line)
                continue
            header["structural_errors"].append(f"inconsistent indentation under 'jobs:': {s!r}")
            continue
        if in_trailing_top:
            trailing_top_lines.append(line)
            continue
        if indent == job_indent:
            _, s_no_anc = _strip_yaml_anchor(s)
            kv = _parse_yaml_kv(s_no_anc)
            if kv is None or not re.fullmatch(r"[A-Za-z0-9_-]+", kv[0]):
                header["structural_errors"].append(f"invalid or flow-style job declaration under 'jobs:': {s!r}")
                current_job = None
                continue
            jname, jval_raw = kv
            jval_clean = _strip_yaml_comment(jval_raw)
            _, jval_clean = _strip_yaml_anchor(jval_clean)
            if jname in raw_jobs:
                header["structural_errors"].append(f"duplicate job key {jname!r} under 'jobs:'")
            if jval_clean:
                header["structural_errors"].append(
                    f"job '{jname}' must use block mapping (inline/flow/alias value forbidden: {jval_clean!r})"
                )
            current_job = jname
            raw_jobs[current_job] = []
            continue
        if current_job is not None:
            raw_jobs[current_job].append(line)

    if trailing_top_lines:
        trailing = _scan_yaml_section(trailing_top_lines, 0)
        header["structural_errors"].extend(trailing["structural_errors"])
        header["permissions"].extend(trailing["permissions"])
        header["cache_modes"].extend(trailing["cache_modes"])
        header["uses"].extend(trailing["uses"])
        header["privileged_flags"].extend(trailing["privileged_flags"])
        header["defined_step_anchors"].update(trailing["defined_step_anchors"])
        header["defined_container_anchors"].update(trailing["defined_container_anchors"])
        header["defined_steps_list_anchors"].update(trailing["defined_steps_list_anchors"])
        header["defined_steps_list_aliases"].update(trailing["defined_steps_list_aliases"])

    jobs: dict[str, dict[str, Any]] = {}
    job_raw_texts: dict[str, str] = {}

    all_step_anchors: dict[str, dict[str, Any]] = dict(header["defined_step_anchors"])
    all_container_anchors: dict[str, dict[str, list[str]]] = dict(header["defined_container_anchors"])
    all_steps_list_anchors: dict[str, list[dict[str, Any]]] = dict(header["defined_steps_list_anchors"])
    all_steps_list_aliases: dict[str, list[str]] = dict(header["defined_steps_list_aliases"])

    for jname, jlines in raw_jobs.items():
        # Detect actual child base indent of this job (must be > job_indent)
        child_indent: int | None = None
        for jl in jlines:
            js = jl.strip()
            if not js or js.startswith("#"):
                continue
            child_indent = _leading_spaces(jl)
            break
        scanned = _scan_yaml_section(jlines, child_indent if child_indent is not None else (job_indent + 2))
        jobs[jname] = scanned
        job_raw_texts[jname] = "\n".join(jlines)
        all_step_anchors.update(scanned["defined_step_anchors"])
        all_container_anchors.update(scanned["defined_container_anchors"])
        all_steps_list_anchors.update(scanned["defined_steps_list_anchors"])
        all_steps_list_aliases.update(scanned["defined_steps_list_aliases"])

    # Resolve container, step, and steps-list YAML aliases across jobs
    for jname, jinfo in jobs.items():
        for c_alias in jinfo["container_anchor_refs"]:
            target_c = all_container_anchors.get(c_alias)
            if target_c is None:
                jinfo["structural_errors"].append(f"job '{jname}' references undefined container anchor '*{c_alias}'")
            else:
                for opt in target_c["options"]:
                    jinfo["container_options"].append(opt)
                    if _PRIVILEGED_OPT_RE.search(opt) or "--privileged" in opt:
                        jinfo["privileged_flags"].append(opt)
                jinfo["container_volumes"].extend(target_c["volumes"])

        expanded_step_aliases = list(jinfo["step_alias_refs"])
        for sl_alias in jinfo["steps_list_alias_refs"]:
            if sl_alias not in all_steps_list_anchors and sl_alias not in all_steps_list_aliases:
                jinfo["structural_errors"].append(f"job '{jname}' references undefined steps anchor '*{sl_alias}'")
            else:
                for step_obj in all_steps_list_anchors.get(sl_alias, []):
                    _record_step_into_job_lists(
                        step_obj,
                        uses_refs=jinfo["uses"],
                        save_ifs=jinfo["save_ifs"],
                        rust_cache_steps=jinfo["rust_cache_steps"],
                        cache_save_steps=jinfo["cache_save_steps"],
                        include_uses=True,
                    )
                expanded_step_aliases.extend(all_steps_list_aliases.get(sl_alias, []))

        for s_alias in expanded_step_aliases:
            step_obj = all_step_anchors.get(s_alias)
            if step_obj is None:
                jinfo["structural_errors"].append(f"job '{jname}' references undefined step anchor '*{s_alias}'")
            else:
                _record_step_into_job_lists(
                    step_obj,
                    uses_refs=jinfo["uses"],
                    save_ifs=jinfo["save_ifs"],
                    rust_cache_steps=jinfo["rust_cache_steps"],
                    cache_save_steps=jinfo["cache_save_steps"],
                    include_uses=True,
                )

    return header, jobs, job_raw_texts


class _UnknownVal:
    __slots__ = ()

    def __repr__(self) -> str:
        return "<UNKNOWN>"


_UNKNOWN = _UnknownVal()


class _ExprParseError(ValueError):
    pass


def _tokenize_gha_expr(expr: str) -> list[tuple[str, Any]]:
    tokens: list[tuple[str, Any]] = []
    i = 0
    n = len(expr)
    while i < n:
        if expr[i].isspace():
            i += 1
            continue
        two = expr[i : i + 2]
        if two in ("&&", "||", "==", "!=", "<=", ">="):
            tokens.append(("OP", two))
            i += 2
            continue
        ch = expr[i]
        if ch in ("!", "<", ">", "(", ")", "[", "]", ".", ",", "*"):
            tokens.append(("PUNCT", ch))
            i += 1
            continue
        if ch == "'":
            j = i + 1
            chars: list[str] = []
            closed = False
            while j < n:
                if expr[j] == "'":
                    if j + 1 < n and expr[j + 1] == "'":
                        chars.append("'")
                        j += 2
                        continue
                    closed = True
                    j += 1
                    break
                chars.append(expr[j])
                j += 1
            if not closed:
                raise _ExprParseError("unterminated single-quoted string in expression")
            tokens.append(("STR", "".join(chars)))
            i = j
            continue
        if ch == '"':
            j = i + 1
            chars = []
            closed = False
            while j < n:
                if expr[j] == "\\":
                    if j + 1 >= n:
                        raise _ExprParseError("unterminated escape in double-quoted string")
                    esc = expr[j + 1]
                    chars.append({"n": "\n", "r": "\r", "t": "\t", '"': '"', "\\": "\\"}.get(esc, esc))
                    j += 2
                    continue
                if expr[j] == '"':
                    closed = True
                    j += 1
                    break
                chars.append(expr[j])
                j += 1
            if not closed:
                raise _ExprParseError("unterminated double-quoted string in expression")
            tokens.append(("STR", "".join(chars)))
            i = j
            continue

        prev_is_dot = bool(tokens and tokens[-1] == ("PUNCT", "."))
        if not prev_is_dot:
            m_num = re.match(r"^-?(?:0x[0-9a-fA-F]+|[0-9]+(?:\.[0-9]+)?)(?![A-Za-z0-9_-])", expr[i:])
            if m_num:
                raw_num = m_num.group(0)
                if "." in raw_num:
                    num_val: int | float = float(raw_num)
                elif raw_num.lower().startswith(("-0x", "0x")):
                    num_val = int(raw_num, 16)
                else:
                    num_val = int(raw_num, 10)
                tokens.append(("NUM", num_val))
                i += len(raw_num)
                continue

        ident_pat = r"^[A-Za-z0-9_-]+" if prev_is_dot else r"^[A-Za-z_][A-Za-z0-9_-]*"
        m_id = re.match(ident_pat, expr[i:])
        if m_id:
            tokens.append(("IDENT", m_id.group(0)))
            i += len(m_id.group(0))
            continue

        raise _ExprParseError(f"unexpected character {ch!r} at offset {i}")

    if len(tokens) > 2048:
        raise _ExprParseError("expression exceeds maximum token limit")
    return tokens


class _GhaAstParser:
    def __init__(self, tokens: list[tuple[str, Any]]) -> None:
        self.tokens = tokens
        self.pos = 0
        self.depth = 0

    def peek(self) -> tuple[str, Any] | None:
        return self.tokens[self.pos] if self.pos < len(self.tokens) else None

    def consume(self) -> tuple[str, Any]:
        if self.pos >= len(self.tokens):
            raise _ExprParseError("unexpected end of expression")
        tok = self.tokens[self.pos]
        self.pos += 1
        return tok

    def parse(self) -> tuple[Any, ...]:
        node = self._parse_or()
        if self.pos != len(self.tokens):
            raise _ExprParseError(f"unexpected trailing token: {self.tokens[self.pos]!r}")
        return node

    def _enter(self) -> None:
        self.depth += 1
        if self.depth > 64:
            raise _ExprParseError("expression nesting too deep")

    def _leave(self) -> None:
        self.depth -= 1

    def _parse_or(self) -> tuple[Any, ...]:
        self._enter()
        try:
            node = self._parse_and()
            while self.peek() == ("OP", "||"):
                self.consume()
                rhs = self._parse_and()
                node = ("or", node, rhs)
            return node
        finally:
            self._leave()

    def _parse_and(self) -> tuple[Any, ...]:
        node = self._parse_eq()
        while self.peek() == ("OP", "&&"):
            self.consume()
            rhs = self._parse_eq()
            node = ("and", node, rhs)
        return node

    def _parse_eq(self) -> tuple[Any, ...]:
        node = self._parse_rel()
        while True:
            tok = self.peek()
            if tok is not None and tok[0] == "OP" and tok[1] in ("==", "!="):
                self.consume()
                rhs = self._parse_rel()
                node = ("cmp", tok[1], node, rhs)
            else:
                break
        return node

    def _parse_rel(self) -> tuple[Any, ...]:
        node = self._parse_unary()
        while True:
            tok = self.peek()
            if tok is not None and (
                (tok[0] == "OP" and tok[1] in ("<=", ">="))
                or (tok[0] == "PUNCT" and tok[1] in ("<", ">"))
            ):
                self.consume()
                rhs = self._parse_unary()
                node = ("cmp", tok[1], node, rhs)
            else:
                break
        return node

    def _parse_unary(self) -> tuple[Any, ...]:
        if self.peek() == ("PUNCT", "!"):
            self.consume()
            self._enter()
            try:
                return ("not", self._parse_unary())
            finally:
                self._leave()
        return self._parse_primary()

    def _parse_primary(self) -> tuple[Any, ...]:
        tok = self.peek()
        if tok is None:
            raise _ExprParseError("expected primary expression")

        if tok == ("PUNCT", "("):
            self.consume()
            node = self._parse_or()
            if self.peek() != ("PUNCT", ")"):
                raise _ExprParseError("missing closing ')'")
            self.consume()
        elif tok[0] in ("STR", "NUM"):
            self.consume()
            node = ("lit", tok[1])
        elif tok[0] == "IDENT":
            self.consume()
            ident = tok[1]
            low = ident.lower()
            nxt = self.peek()
            if nxt == ("PUNCT", "("):
                self.consume()
                args: list[tuple[Any, ...]] = []
                if self.peek() != ("PUNCT", ")"):
                    args.append(self._parse_or())
                    while self.peek() == ("PUNCT", ","):
                        self.consume()
                        args.append(self._parse_or())
                if self.peek() != ("PUNCT", ")"):
                    raise _ExprParseError("missing closing ')' in function call")
                self.consume()
                node = ("call", low, tuple(args))
            elif low == "true" and nxt not in (("PUNCT", "."), ("PUNCT", "[")):
                node = ("lit", True)
            elif low == "false" and nxt not in (("PUNCT", "."), ("PUNCT", "[")):
                node = ("lit", False)
            elif low == "null" and nxt not in (("PUNCT", "."), ("PUNCT", "[")):
                node = ("lit", None)
            else:
                node = ("var", ident)
        else:
            raise _ExprParseError(f"unexpected token in primary expression: {tok!r}")

        while True:
            nxt = self.peek()
            if nxt == ("PUNCT", "."):
                self.consume()
                prop_tok = self.peek()
                if prop_tok is not None and prop_tok[0] == "IDENT":
                    self.consume()
                    node = ("attr", node, prop_tok[1])
                elif prop_tok == ("PUNCT", "*"):
                    self.consume()
                    node = ("attr", node, "*")
                else:
                    raise _ExprParseError(f"expected property name after '.', got {prop_tok!r}")
            elif nxt == ("PUNCT", "["):
                self.consume()
                idx_node = self._parse_or()
                if self.peek() != ("PUNCT", "]"):
                    raise _ExprParseError("missing closing ']'")
                self.consume()
                node = ("index", node, idx_node)
            else:
                break
        return node


def _parse_gha_expr(raw_expr: str) -> tuple[Any, ...]:
    if not isinstance(raw_expr, str):
        raise _ExprParseError("expression must be a string")
    s = raw_expr.strip()
    if not s:
        raise _ExprParseError("expression is empty")
    if s.startswith("${{") and s.endswith("}}"):
        s = s[3:-2].strip()
    if not s or "${{" in s or "}}" in s:
        raise _ExprParseError("invalid or compound '${{ ... }}' interpolation in expression")
    tokens = _tokenize_gha_expr(s)
    if not tokens:
        raise _ExprParseError("expression contains no tokens")
    return _GhaAstParser(tokens).parse()


def _collect_ast_string_literals(node: tuple[Any, ...], out_lower: set[str]) -> None:
    kind = node[0]
    if kind == "lit":
        if isinstance(node[1], str):
            out_lower.add(node[1].lower())
    elif kind == "not":
        _collect_ast_string_literals(node[1], out_lower)
    elif kind in ("and", "or"):
        _collect_ast_string_literals(node[1], out_lower)
        _collect_ast_string_literals(node[2], out_lower)
    elif kind == "cmp":
        _collect_ast_string_literals(node[2], out_lower)
        _collect_ast_string_literals(node[3], out_lower)
    elif kind == "attr":
        _collect_ast_string_literals(node[1], out_lower)
    elif kind == "index":
        _collect_ast_string_literals(node[1], out_lower)
        _collect_ast_string_literals(node[2], out_lower)
    elif kind == "call":
        for arg in node[2]:
            _collect_ast_string_literals(arg, out_lower)


def _extract_var_path(node: tuple[Any, ...]) -> str | None:
    kind = node[0]
    if kind == "var":
        return str(node[1]).lower()
    if kind == "attr":
        if node[2] == "*":
            return None
        parent = _extract_var_path(node[1])
        return f"{parent}.{str(node[2]).lower()}" if parent is not None else None
    if kind == "index":
        parent = _extract_var_path(node[1])
        idx_node = node[2]
        if parent is not None and idx_node[0] == "lit" and isinstance(idx_node[1], str):
            return f"{parent}.{idx_node[1].lower()}"
        return None
    return None


def _gha_to_bool(val: Any) -> bool | _UnknownVal:
    if val is _UNKNOWN:
        return _UNKNOWN
    if type(val) is bool:
        return val
    if val is None:
        return False
    if type(val) in (int, float):
        return val != 0
    if isinstance(val, str):
        return val != ""
    return _UNKNOWN


def _eval_gha_ast(node: tuple[Any, ...], ctx: dict[str, Any]) -> Any:
    kind = node[0]
    if kind == "lit":
        return node[1]
    if kind in ("var", "attr", "index"):
        path = _extract_var_path(node)
        if path is not None and path in ctx:
            return ctx[path]
        return _UNKNOWN
    if kind == "call":
        return _UNKNOWN
    if kind == "not":
        b = _gha_to_bool(_eval_gha_ast(node[1], ctx))
        return _UNKNOWN if b is _UNKNOWN else (not b)
    if kind == "cmp":
        op, left_n, right_n = node[1], node[2], node[3]
        lv = _eval_gha_ast(left_n, ctx)
        rv = _eval_gha_ast(right_n, ctx)
        if lv is _UNKNOWN or rv is _UNKNOWN:
            return _UNKNOWN
        if op in ("==", "!="):
            if isinstance(lv, str) and isinstance(rv, str):
                eq = lv.lower() == rv.lower()
                return eq if op == "==" else (not eq)
            if type(lv) is type(rv) and type(lv) in (bool, int, float, type(None)):
                eq = lv == rv
                return eq if op == "==" else (not eq)
            return _UNKNOWN
        if type(lv) in (int, float) and type(rv) in (int, float):
            if op == "<":
                return lv < rv
            if op == "<=":
                return lv <= rv
            if op == ">":
                return lv > rv
            if op == ">=":
                return lv >= rv
        return _UNKNOWN
    if kind == "and":
        lb = _gha_to_bool(_eval_gha_ast(node[1], ctx))
        if lb is False:
            return False
        rb = _gha_to_bool(_eval_gha_ast(node[2], ctx))
        if rb is False:
            return False
        if lb is True and rb is True:
            return True
        return _UNKNOWN
    if kind == "or":
        lb = _gha_to_bool(_eval_gha_ast(node[1], ctx))
        if lb is True:
            return True
        rb = _gha_to_bool(_eval_gha_ast(node[2], ctx))
        if rb is True:
            return True
        if lb is False and rb is False:
            return False
        return _UNKNOWN
    return _UNKNOWN


def _fresh_sentinel(prefix: str, lower_lits: set[str]) -> str:
    idx = 0
    while True:
        cand = f"{prefix}_{idx}"
        if cand.lower() not in lower_lits:
            return cand
        idx += 1


def _is_trusted_main_only_if(if_expr: str, *, require_workflow_sha_eq_sha: bool = False) -> bool:
    """Prove via Kleene 3-valued AST evaluation that if_expr is False on EVERY untrusted PR/branch/source."""
    if not isinstance(if_expr, str) or not if_expr.strip():
        return False
    try:
        ast = _parse_gha_expr(if_expr)
    except (_ExprParseError, RecursionError):
        return False

    lower_lits: set[str] = set()
    _collect_ast_string_literals(ast, lower_lits)

    fresh_event = _fresh_sentinel("__untrusted_event__", lower_lits)
    fresh_ref = _fresh_sentinel("refs/pull/__untrusted__/merge", lower_lits)
    fresh_ts = _fresh_sentinel("__untrusted_source__", lower_lits)
    same_sha = _fresh_sentinel("__trusted_main_sha__", lower_lits)
    diff_wf_sha = _fresh_sentinel("__workflow_sha__", lower_lits)
    diff_git_sha = _fresh_sentinel("__candidate_git_sha__", lower_lits | {diff_wf_sha.lower()})

    untrusted_contexts: list[dict[str, Any]] = []

    for bad_ev in ("pull_request", "pull_request_target", fresh_event):
        for ref_val, ts_val, wf_s, git_s in (
            ("refs/heads/main", "true", same_sha, same_sha),
            ("refs/pull/1/merge", "false", diff_wf_sha, diff_git_sha),
        ):
            untrusted_contexts.append({
                "github.event_name": bad_ev,
                "github.ref": ref_val,
                "needs.select.outputs.trusted_source": ts_val,
                "github.workflow_sha": wf_s,
                "github.sha": git_s,
            })

    for ev in _TRUSTED_MAIN_EVENTS:
        for bad_ref in ("refs/pull/1/merge", "refs/heads/feature", fresh_ref):
            untrusted_contexts.append({
                "github.event_name": ev,
                "github.ref": bad_ref,
                "needs.select.outputs.trusted_source": "true",
                "github.workflow_sha": same_sha,
                "github.sha": same_sha,
            })

    for ev in _TRUSTED_MAIN_EVENTS:
        for bad_ts in ("false", "", fresh_ts):
            untrusted_contexts.append({
                "github.event_name": ev,
                "github.ref": "refs/heads/main",
                "needs.select.outputs.trusted_source": bad_ts,
                "github.workflow_sha": same_sha,
                "github.sha": same_sha,
            })

    if require_workflow_sha_eq_sha:
        for ev in _TRUSTED_MAIN_EVENTS:
            untrusted_contexts.append({
                "github.event_name": ev,
                "github.ref": "refs/heads/main",
                "needs.select.outputs.trusted_source": "true",
                "github.workflow_sha": diff_wf_sha,
                "github.sha": diff_git_sha,
            })

    for ctx in untrusted_contexts:
        if _gha_to_bool(_eval_gha_ast(ast, ctx)) is not False:
            return False

    for ev in _TRUSTED_MAIN_EVENTS:
        trusted_ctx = {
            "github.event_name": ev,
            "github.ref": "refs/heads/main",
            "needs.select.outputs.trusted_source": "true",
            "github.workflow_sha": same_sha,
            "github.sha": same_sha,
        }
        if _gha_to_bool(_eval_gha_ast(ast, trusted_ctx)) is not False:
            return True

    return False


def _is_cache_save_step_guarded(
    step_if: str,
    *,
    trusted_job_names: set[str],
    all_job_names: set[str],
) -> bool:
    """Verify a cache-saving step inside an untrusted job is unreachable in every untrusted job."""
    if not isinstance(step_if, str) or not step_if.strip():
        return False
    if _is_trusted_main_only_if(step_if):
        return True
    try:
        ast = _parse_gha_expr(step_if)
    except (_ExprParseError, RecursionError):
        return False

    lower_lits: set[str] = set()
    _collect_ast_string_literals(ast, lower_lits)
    fresh_job = _fresh_sentinel("__untrusted_job__", lower_lits | {j.lower() for j in all_job_names})
    same_sha = _fresh_sentinel("__sha__", lower_lits)

    untrusted_jobs = (all_job_names - trusted_job_names) | {fresh_job}
    for u_job in untrusted_jobs:
        for ev, ref_val, ts_val in (
            ("pull_request", "refs/pull/1/merge", "false"),
            ("pull_request", "refs/heads/main", "true"),
            ("push", "refs/heads/main", "true"),
            ("workflow_dispatch", "refs/heads/main", "false"),
        ):
            ctx = {
                "github.job": u_job,
                "github.event_name": ev,
                "github.ref": ref_val,
                "needs.select.outputs.trusted_source": ts_val,
                "github.workflow_sha": same_sha,
                "github.sha": same_sha,
            }
            if _gha_to_bool(_eval_gha_ast(ast, ctx)) is not False:
                return False

    for t_job in trusted_job_names:
        ctx = {
            "github.job": t_job,
            "github.event_name": "schedule",
            "github.ref": "refs/heads/main",
            "needs.select.outputs.trusted_source": "true",
            "github.workflow_sha": same_sha,
            "github.sha": same_sha,
        }
        if _gha_to_bool(_eval_gha_ast(ast, ctx)) is not False:
            return True
    return False


def _is_trusted_maintenance_job(job_name: str, job_info: dict[str, Any]) -> bool:
    if job_name not in _TRUSTED_MAINTENANCE_JOBS:
        return False
    if_expr = job_info.get("if", "")
    return _is_trusted_main_only_if(if_expr, require_workflow_sha_eq_sha=True)


def _is_root_principal(token: str | None) -> bool:
    if token is None:
        return False
    low = token.strip().lower()
    if low == "root":
        return True
    if re.fullmatch(r"[+-]?0+", low):
        return True
    return False


def _has_root_container_user_flag(opt: str) -> bool:
    for m in _DOCKER_USER_FLAG_RE.finditer(opt):
        uid_tok, gid_tok = m.group(1), m.group(2)
        if _is_root_principal(uid_tok) or _is_root_principal(gid_tok):
            return True
    return False


def _has_explicit_user_1001(opt: str) -> bool:
    if not _EXPLICIT_USER_1001_RE.search(opt):
        return False
    matches = list(_DOCKER_USER_FLAG_RE.finditer(opt))
    if not matches:
        return False
    return all(m.group(1) == "1001" and m.group(2) == "1001" for m in matches)


def _strip_shell_comments(script: str) -> str:
    cleaned_lines: list[str] = []
    for line in script.splitlines():
        in_single = False
        in_double = False
        cut_idx = len(line)
        i = 0
        while i < len(line):
            ch = line[i]
            if in_single:
                if ch == "'":
                    in_single = False
                i += 1
                continue
            if in_double:
                if ch == "\\" and i + 1 < len(line):
                    i += 2
                    continue
                if ch == '"':
                    in_double = False
                i += 1
                continue
            if ch == "'":
                in_single = True
            elif ch == '"':
                in_double = True
            elif ch == "#":
                if i == 0 or line[i - 1] in (" ", "\t", ";", "|", "&", "(", ")"):
                    cut_idx = i
                    break
            i += 1
        trimmed = line[:cut_idx].strip()
        if trimmed:
            cleaned_lines.append(trimmed)
    return "\n".join(cleaned_lines)


def _check_permissions_entries(
    wf_label: str,
    scope_label: str,
    perm_entries: list[str | dict[str, str]],
    *,
    allow_trusted_actions_write: bool,
) -> list[str]:
    errors: list[str] = []
    for entry in perm_entries:
        if isinstance(entry, str):
            low = entry.lower()
            if low == "write-all" or "write" in low:
                errors.append(f"{wf_label} {scope_label} declares over-privileged permissions: {entry!r}")
        elif isinstance(entry, dict):
            for perm_key, perm_val in sorted(entry.items()):
                k_low = perm_key.lower()
                v_low = perm_val.lower()
                if v_low == "write":
                    if k_low == "actions" and allow_trusted_actions_write:
                        continue
                    if k_low in _FORBIDDEN_WRITE_SCOPES or k_low == "actions":
                        errors.append(
                            f"{wf_label} {scope_label} grants forbidden write permission '{perm_key}: write'"
                        )
                    else:
                        errors.append(
                            f"{wf_label} {scope_label} exceeds least-privilege permissions ceiling ('{perm_key}: write')"
                        )
                elif v_low != "read" and v_low != "none":
                    errors.append(
                        f"{wf_label} {scope_label} has unrecognized permission value '{perm_key}: {perm_val}'"
                    )
    return errors


def _validate_uses_pinning(wf_label: str, uses_list: list[str]) -> list[str]:
    errors: list[str] = []
    for ref in uses_list:
        if ref.startswith("./"):
            continue
        if "@" not in ref:
            errors.append(f"{wf_label} external uses ref must be pinned to 40-hex commit SHA: {ref!r}")
            continue
        repo_part, sha_part = ref.rsplit("@", 1)
        if not repo_part or "/" not in repo_part or not _HEX40_RE.fullmatch(sha_part):
            errors.append(f"{wf_label} external uses ref is not pinned to a 40-hex commit SHA: {ref!r}")
    return errors


def _has_weak_policy_sha_assignment(active_run_text: str, active_env_entries: list[tuple[str, str]]) -> bool:
    for ekey, eval_str in active_env_entries:
        if ekey in ("BASE_SHA", "POLICY_SHA", "policy_sha"):
            if re.search(
                r"pull_request\.head\.sha|\bgithub\.sha\b|\bgithub\.head_ref\b|\binputs\.source_ref\b",
                eval_str,
            ):
                return True
    weak_run_patterns = (
        r'\b(?:policy_sha|BASE_SHA)\s*=\s*["\']?[^;\n]*\$\{?(?:SOURCE_SHA|HEAD_SHA|TESTED_SHA|SOURCE_REF|GITHUB_HEAD_REF|GITHUB_SHA|source_sha|head_sha|tested_sha)\b',
        r'\b(?:policy_sha|BASE_SHA)\s*=\s*["\']?[^;\n]*\$\{\{\s*github\.(?:sha|head_ref|event\.pull_request\.head\.sha)\b',
    )
    return any(re.search(pat, active_run_text) for pat in weak_run_patterns)


def _collect_active_workflow_code(
    header: dict[str, Any],
    jobs: dict[str, dict[str, Any]],
) -> tuple[str, list[tuple[str, str]]]:
    scripts: list[str] = [_strip_shell_comments(s) for s in header["run_scripts"]]
    envs: list[tuple[str, str]] = list(header["env_entries"])
    for jinfo in jobs.values():
        scripts.extend(_strip_shell_comments(s) for s in jinfo["run_scripts"])
        envs.extend(jinfo["env_entries"])
    return "\n".join(s for s in scripts if s), envs


def _verify_select_policy_sha_anchoring(
    wf_label: str,
    select_info: dict[str, Any] | None,
    *,
    require_pr_base_sha: bool,
) -> list[str]:
    if select_info is None:
        return [f"{wf_label} missing 'select' job for policy_sha anchoring"]

    errors: list[str] = []
    base_sha_vals = [val for key, val in select_info["env_entries"] if key == "BASE_SHA"]
    active_select_run = "\n".join(
        _strip_shell_comments(s) for s in select_info["run_scripts"] if s
    )

    if require_pr_base_sha:
        has_valid_base_env = bool(base_sha_vals) and all(
            re.search(r"^\$\{\{\s*github\.event\.pull_request\.base\.sha\b", v.strip())
            and "pull_request.head.sha" not in v
            for v in base_sha_vals
        )
        has_policy_from_base = bool(
            re.search(r'(?:^|[;\s])policy_sha=(?:"\$\{?BASE_SHA\}?"|\'\$\{?BASE_SHA\}?\'|\$\{?BASE_SHA\}?)(?:$|[;\s])', active_select_run, re.MULTILINE)
        )
        if not has_valid_base_env or not has_policy_from_base:
            errors.append(f"{wf_label} 'select' job must anchor policy_sha to pull_request BASE_SHA")
    else:
        has_full_anchor = bool(
            re.search(
                r'(?:^|[;\s])policy_sha=(?:"\$\(git rev-parse[^\n]*(?:WORKFLOW_SHA|origin/main)[^\n;]*|["\']?\$\{?BASE_SHA\}?["\']?)(?:$|[;\s])',
                active_select_run,
                re.MULTILINE,
            )
        )
        if not has_full_anchor:
            errors.append(f"{wf_label} 'select' job must anchor policy_sha to trusted main/WORKFLOW_SHA/BASE_SHA")

    # Every shell assignment to policy_sha or BASE_SHA in select must match the strict allowlist.
    if re.search(r"(?:^|[;\s])(?:export\s+)?BASE_SHA\s*=", active_select_run, re.MULTILINE):
        errors.append(f"{wf_label} 'select' job must not reassign BASE_SHA inside run script")

    policy_assignments = re.findall(
        r"(?:^|[;\s])(?:export\s+)?policy_sha\s*=\s*([^\n;]+)",
        active_select_run,
        re.MULTILINE,
    )
    if not policy_assignments:
        errors.append(f"{wf_label} 'select' job contains no active policy_sha assignment")
    for rhs in policy_assignments:
        rhs_clean = rhs.strip()
        if not _ALLOWED_SELECT_POLICY_SHA_RHS_RE.fullmatch(rhs_clean):
            errors.append(
                f"{wf_label} 'select' job assigns policy_sha from unapproved source: {rhs_clean!r}"
            )

    if _has_weak_policy_sha_assignment(active_select_run, select_info["env_entries"]):
        errors.append(f"{wf_label} 'select' job assigns policy_sha/BASE_SHA from untrusted candidate head SHA")

    return errors


def verify_step_b(rust_yml_text: str, rust_full_yml_text: str) -> list[str]:
    """Step B: AST/structural security and branch protection invariant audit for workflows."""
    errors: list[str] = []
    if not isinstance(rust_yml_text, str) or not rust_yml_text.strip():
        return ["rust.yml content is empty"]
    if not isinstance(rust_full_yml_text, str) or not rust_full_yml_text.strip():
        return ["rust-full.yml content is empty"]

    rust_header, rust_jobs, _ = _parse_workflow_structure(rust_yml_text)
    full_header, full_jobs, _ = _parse_workflow_structure(rust_full_yml_text)

    for wf_label, header, jobs in (
        ("rust.yml", rust_header, rust_jobs),
        ("rust-full.yml", full_header, full_jobs),
    ):
        for s_err in header["structural_errors"]:
            errors.append(f"{wf_label} structural YAML violation: {s_err}")
        for jname, jinfo in jobs.items():
            for s_err in jinfo["structural_errors"]:
                errors.append(f"{wf_label} job '{jname}' structural YAML violation: {s_err}")

    # 1. Required external gate jobs
    if "required-gate" not in rust_jobs:
        errors.append("rust.yml missing required external gate job 'required-gate:'")
    if "explicit-full-gate" not in full_jobs:
        errors.append("rust-full.yml missing required external gate job 'explicit-full-gate:'")

    # 2. pull_request policy_sha / BASE_SHA anchoring (comment-stripped)
    if not re.search(r"\bpull_request\b", rust_header.get("on_raw", "")):
        errors.append("rust.yml must preserve 'pull_request' trigger")

    errors.extend(
        _verify_select_policy_sha_anchoring("rust.yml", rust_jobs.get("select"), require_pr_base_sha=True)
    )
    rust_active_runs, rust_active_envs = _collect_active_workflow_code(rust_header, rust_jobs)
    if _has_weak_policy_sha_assignment(rust_active_runs, rust_active_envs):
        errors.append("rust.yml contains weak policy_sha/BASE_SHA anchoring from untrusted head/source SHA")

    errors.extend(
        _verify_select_policy_sha_anchoring("rust-full.yml", full_jobs.get("select"), require_pr_base_sha=False)
    )
    full_active_runs, full_active_envs = _collect_active_workflow_code(full_header, full_jobs)
    if _has_weak_policy_sha_assignment(full_active_runs, full_active_envs):
        errors.append("rust-full.yml contains weak policy_sha/BASE_SHA anchoring from untrusted head/source SHA")

    # 3, 4, 5 across both workflows
    for wf_label, header, jobs in (
        ("rust.yml", rust_header, rust_jobs),
        ("rust-full.yml", full_header, full_jobs),
    ):
        if not header["permissions"]:
            errors.append(f"{wf_label} must declare least-privilege top-level 'permissions:'")
        else:
            errors.extend(
                _check_permissions_entries(
                    wf_label, "top-level", header["permissions"], allow_trusted_actions_write=False
                )
            )

        if "write" in header["cache_modes"]:
            errors.append(f"{wf_label} top-level cache-mode must not be 'write'")

        errors.extend(_validate_uses_pinning(wf_label, header["uses"]))

        if header["privileged_flags"]:
            errors.append(f"{wf_label} header uses forbidden '--privileged'")
        if any("docker.sock" in opt.lower() for opt in header["container_options"]) or any(
            "docker.sock" in vol.lower() for vol in header["container_volumes"]
        ):
            errors.append(f"{wf_label} header mounts forbidden 'docker.sock'")

        all_job_names = set(jobs.keys())
        trusted_job_names = {
            jn for jn, ji in jobs.items() if _is_trusted_main_only_if(ji["if"])
        }

        all_save_if_false = False
        has_user_1001 = False

        for jname, jinfo in jobs.items():
            trusted_main = jname in trusted_job_names
            allow_actions_write = _is_trusted_maintenance_job(jname, jinfo)

            errors.extend(
                _check_permissions_entries(
                    wf_label,
                    f"job '{jname}'",
                    jinfo["permissions"],
                    allow_trusted_actions_write=allow_actions_write,
                )
            )
            errors.extend(_validate_uses_pinning(f"{wf_label} job '{jname}'", jinfo["uses"]))

            if "write" in jinfo["cache_modes"] and not trusted_main:
                errors.append(
                    f"{wf_label} candidate-reachable job '{jname}' declares forbidden 'cache-mode: write'"
                )

            for s_val, _step_if in jinfo["save_ifs"]:
                low = s_val.strip().lower()
                if low == "false":
                    all_save_if_false = True
                elif low in {"true", "${{ true }}"}:
                    errors.append(f"{wf_label} job '{jname}' contains forbidden 'save-if: true'")
                else:
                    if not (trusted_main and _is_trusted_main_only_if(s_val)):
                        errors.append(
                            f"{wf_label} job '{jname}' has non-false 'save-if' without trusted main guard: {s_val!r}"
                        )

            for rc_step in jinfo["rust_cache_steps"]:
                s_val = rc_step["save_if"].strip().lower()
                step_if = rc_step["if"]
                step_trusted_guarded = trusted_main and (
                    _is_trusted_main_only_if(step_if) or _is_trusted_main_only_if(rc_step["save_if"])
                )
                if s_val != "false" and not step_trusted_guarded:
                    errors.append(
                        f"{wf_label} job '{jname}' Swatinem/rust-cache step must preserve 'save-if: false'"
                    )

            for cs_step in jinfo["cache_save_steps"]:
                step_if = cs_step["if"]
                if not trusted_main and not _is_cache_save_step_guarded(
                    step_if,
                    trusted_job_names=trusted_job_names,
                    all_job_names=all_job_names,
                ):
                    errors.append(
                        f"{wf_label} job '{jname}' uses cache-saving action ({cs_step['uses']!r}) without trusted-main guard"
                    )

            if jinfo["privileged_flags"]:
                errors.append(f"{wf_label} job '{jname}' uses forbidden '--privileged' container option")

            for opt in jinfo["container_options"]:
                if _has_explicit_user_1001(opt):
                    has_user_1001 = True
                if _has_root_container_user_flag(opt):
                    is_legacy_full_provider = (
                        wf_label == "rust-full.yml"
                        and jname in _LEGACY_PYTHON_V0_ROOT_CONTAINER_JOBS
                        and "none" in jinfo["cache_modes"]
                    )
                    if not is_legacy_full_provider:
                        errors.append(
                            f"{wf_label} job '{jname}' uses forbidden root container user/group option: {opt!r}"
                        )
                if "docker.sock" in opt.lower():
                    errors.append(
                        f"{wf_label} job '{jname}' mounts forbidden 'docker.sock' in container options"
                    )

            for vol in jinfo["container_volumes"]:
                if "docker.sock" in vol.lower():
                    errors.append(
                        f"{wf_label} job '{jname}' mounts forbidden 'docker.sock' in container volumes"
                    )

            if jname in {"select", "required-gate", "explicit-full-gate"} and jinfo["has_container"]:
                if not any(_has_explicit_user_1001(opt) for opt in jinfo["container_options"]):
                    errors.append(
                        f"{wf_label} critical job '{jname}' container must enforce '--user 1001:1001'"
                    )

        if not all_save_if_false:
            errors.append(f"{wf_label} must preserve candidate read-only 'save-if: false'")
        if not has_user_1001:
            errors.append(f"{wf_label} must preserve non-root container enforcement ('--user 1001:1001')")

    return errors


def _normalize_workflow_map(
    workflows: dict[str, Any],
    label: str,
) -> tuple[list[str], dict[str, str]]:
    errors: list[str] = []
    digests: dict[str, str] = {}
    alias_map = {
        "rust.yml": "rust.yml",
        ".github/workflows/rust.yml": "rust.yml",
        "rust-full.yml": "rust-full.yml",
        ".github/workflows/rust-full.yml": "rust-full.yml",
    }
    for raw_key, val in workflows.items():
        canon = alias_map.get(raw_key)
        if canon is None:
            errors.append(f"unexpected workflow key in {label}: {raw_key!r}")
            continue
        if isinstance(val, Path):
            ferr = _ensure_regular_non_symlink_file(val, f"{label} workflow {canon}")
            if ferr:
                errors.append(ferr)
                continue
            digests[canon] = _sha256_file(val)
        elif isinstance(val, bytes):
            digests[canon] = _sha256_bytes(val)
        elif isinstance(val, str):
            if _HEX64_RE.fullmatch(val):
                digests[canon] = val
            else:
                digests[canon] = _sha256_bytes(val.encode("utf-8"))
        else:
            errors.append(f"unsupported value type in {label} for {canon}: {type(val).__name__}")
    for required_key in ("rust.yml", "rust-full.yml"):
        if required_key not in digests:
            errors.append(f"{label} missing required workflow '{required_key}'")
    return errors, digests


def verify_step_c(
    carrier_kind: str,
    manifest: dict[str, Any],
    *,
    binary_path: Path | None = None,
    verifier_runner: Callable[..., Any] | None = None,
    baseline_workflows: dict[str, Any] | None = None,
    candidate_workflows: dict[str, Any] | None = None,
) -> list[str]:
    """Step C: Verify sandboxed binary/workflow contract according to carrier_kind."""
    errors: list[str] = []
    if carrier_kind == "rust-cli-v1":
        v_target = manifest.get("ci_version")
        if not isinstance(v_target, str) or not _SAFE_VERSION_RE.fullmatch(v_target):
            return [f"invalid ci_version for rust-cli-v1 Step C: {v_target!r}"]
        expected_bin_sha = manifest.get("linux_x86_64_bin_sha256")
        if not isinstance(expected_bin_sha, str) or not _HEX64_RE.fullmatch(expected_bin_sha):
            return ["manifest missing valid 64-hex linux_x86_64_bin_sha256"]

        bin_path = Path(binary_path) if binary_path is not None else Path(f"/opt/oasis7-ci/{v_target}/bin/oasis7-ci")
        if bin_path.parent.is_symlink():
            return [f"sandbox binary parent directory must not be a symlink: {bin_path.parent}"]
        ferr = _ensure_regular_non_symlink_file(bin_path, "sandbox oasis7-ci binary")
        if ferr:
            return [ferr]

        actual_bin_sha = _sha256_file(bin_path)
        if actual_bin_sha != expected_bin_sha:
            return [
                f"sandbox binary SHA-256 mismatch ({bin_path}): "
                f"expected {expected_bin_sha}, got {actual_bin_sha}"
            ]

        cmd = [str(bin_path), "verify-workflows", "--check"]
        if verifier_runner is not None:
            sig = inspect.signature(verifier_runner)
            positional = [
                p for p in sig.parameters.values()
                if p.kind in (inspect.Parameter.POSITIONAL_ONLY, inspect.Parameter.POSITIONAL_OR_KEYWORD)
            ]
            has_varargs = any(p.kind == inspect.Parameter.VAR_POSITIONAL for p in sig.parameters.values())
            res = verifier_runner(cmd) if (positional or has_varargs) else verifier_runner()
            if isinstance(res, int) and not isinstance(res, bool):
                rc = res
                detail = ""
            elif hasattr(res, "returncode"):
                rc = res.returncode
                detail = (getattr(res, "stderr", "") or getattr(res, "stdout", "") or "").strip()
            else:
                return [f"unexpected verifier_runner result type: {type(res).__name__}"]
        else:
            try:
                proc = subprocess.run(cmd, capture_output=True, text=True, check=False)
            except OSError as exc:
                return [f"failed to invoke sandbox verifier ({bin_path}): {exc}"]
            rc = proc.returncode
            detail = (proc.stderr or proc.stdout or "").strip()

        if rc != 0:
            suffix = f": {detail}" if detail else ""
            errors.append(f"sandbox 'oasis7-ci verify-workflows --check' failed with exit code {rc}{suffix}")
        return errors

    if carrier_kind == "python-v0":
        if not isinstance(baseline_workflows, dict):
            return ["python-v0 Step C requires frozen baseline_workflows digest mapping"]
        if not isinstance(candidate_workflows, dict):
            return ["python-v0 Step C requires candidate_workflows mapping"]
        b_errs, b_digests = _normalize_workflow_map(baseline_workflows, "baseline_workflows")
        c_errs, c_digests = _normalize_workflow_map(candidate_workflows, "candidate_workflows")
        errors.extend(b_errs)
        errors.extend(c_errs)
        if errors:
            return errors
        for wf_name in ("rust.yml", "rust-full.yml"):
            if c_digests[wf_name] != b_digests[wf_name]:
                errors.append(
                    f"python-v0 rollback workflow mismatch for {wf_name}: "
                    f"expected baseline {b_digests[wf_name]}, got {c_digests[wf_name]}"
                )
        return errors

    return [f"unsupported carrier_kind for Step C: {carrier_kind!r}"]


_OPTIONAL_REPLAY_ZERO_COUNTERS = (
    "lane_placement_regressions",
    "scope_escalation_regressions",
    "unproven_dedup_regressions",
    "negative_case_failures",
    "false_rejections",
)


def verify_step_d(receipt: dict[str, Any]) -> list[str]:
    """Step D: Validate dual-corpus replay audit, candidate-full evidence, and independent review."""
    errors: list[str] = []
    if not isinstance(receipt, dict):
        return ["admission receipt must be a JSON object"]

    replay = receipt.get("replay_audit")
    if not isinstance(replay, dict):
        errors.append("admission receipt missing 'replay_audit' object")
    else:
        if "gate_passed" in replay and replay["gate_passed"] is not True:
            errors.append(f"replay_audit.gate_passed must be boolean true (got {replay['gate_passed']!r})")
        if "passed" in replay and replay["passed"] is not True:
            errors.append(f"replay_audit.passed must be boolean true (got {replay['passed']!r})")
        if "status" in replay and replay["status"] != "passed":
            errors.append(f"replay_audit status must be 'passed' (got {replay['status']!r})")

        has_positive_pass = (
            replay.get("gate_passed") is True
            or replay.get("passed") is True
            or replay.get("status") == "passed"
        )
        if not has_positive_pass:
            errors.append(
                "replay_audit must declare an explicit pass indicator "
                "(gate_passed=true, passed=true, or status='passed')"
            )

        total = replay.get("total_samples")
        if type(total) is not int or total < 1:
            errors.append(f"replay_audit total_samples must be integer >= 1 (got {total!r})")
        passed_samples = replay.get("passed_samples")
        if type(passed_samples) is not int or (type(total) is int and passed_samples != total):
            errors.append(
                f"replay_audit passed_samples must equal total_samples ({total!r}), got {passed_samples!r}"
            )

        inc = replay.get("incomplete_coverage_samples")
        if type(inc) is not int or inc != 0:
            errors.append(
                f"replay_audit incomplete_coverage_samples must be integer 0 (got {inc!r})"
            )
        failed = replay.get("failed_samples")
        if type(failed) is not int or failed != 0:
            errors.append(f"replay_audit failed_samples must be integer 0 (got {failed!r})")

        regressions = replay.get("coverage_regressions")
        valid_regressions = (isinstance(regressions, list) and len(regressions) == 0) or (
            type(regressions) is int and regressions == 0
        )
        if not valid_regressions:
            errors.append(
                f"replay_audit coverage_regressions must be empty list [] or integer 0 (got {regressions!r})"
            )

        for counter_key in _OPTIONAL_REPLAY_ZERO_COUNTERS:
            if counter_key in replay:
                c_val = replay[counter_key]
                if type(c_val) is not int or c_val != 0:
                    errors.append(
                        f"replay_audit {counter_key} must be integer 0 (got {c_val!r})"
                    )

    cand_full = receipt.get("candidate_full_status")
    if cand_full != "passed":
        errors.append(f"candidate_full_status must be 'passed' (got {cand_full!r})")

    review_ok = receipt.get("independent_review_approved")
    if review_ok is not True:
        errors.append(
            f"independent_review_approved must be boolean true (got {review_ok!r})"
        )

    return errors


def admit_release(
    *,
    repo_root: Path,
    policy_toml_path: Path,
    manifest_path: Path,
    rust_yml_path: Path | None = None,
    rust_full_yml_path: Path | None = None,
    receipt_path: Path | None = None,
    receipt: dict[str, Any] | None = None,
    binary_path: Path | None = None,
    verifier_runner: Callable[..., Any] | None = None,
    baseline_workflows: dict[str, Any] | None = None,
) -> dict[str, Any]:
    """Execute Steps A-D zero-trust admission and return deterministic decision object."""
    repo_root = Path(repo_root)
    policy_toml_path = Path(policy_toml_path)
    manifest_path = Path(manifest_path)
    rust_yml_path = Path(rust_yml_path) if rust_yml_path is not None else (repo_root / ".github/workflows/rust.yml")
    rust_full_yml_path = (
        Path(rust_full_yml_path)
        if rust_full_yml_path is not None
        else (repo_root / ".github/workflows/rust-full.yml")
    )

    step_a_errors, meta = verify_step_a(repo_root, policy_toml_path, manifest_path)

    step_b_errors: list[str] = []
    rust_yml_text: str | None = None
    rust_full_yml_text: str | None = None
    for label, wf_path in (("rust.yml", rust_yml_path), ("rust-full.yml", rust_full_yml_path)):
        wsym_err = _check_no_symlink_under_repo(repo_root, wf_path, label)
        werr = wsym_err or _ensure_regular_non_symlink_file(wf_path, label)
        if werr:
            step_b_errors.append(werr)
    if not step_b_errors:
        try:
            rust_yml_text = rust_yml_path.read_text(encoding="utf-8")
            rust_full_yml_text = rust_full_yml_path.read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError) as exc:
            step_b_errors.append(f"failed to read workflow file(s): {exc}")
        else:
            step_b_errors = verify_step_b(rust_yml_text, rust_full_yml_text)

    carrier_kind = meta.get("carrier_kind")
    manifest = meta.get("manifest", {})
    if carrier_kind in SUPPORTED_CARRIER_KINDS and rust_yml_text is not None and rust_full_yml_text is not None:
        step_c_errors = verify_step_c(
            carrier_kind,
            manifest,
            binary_path=binary_path,
            verifier_runner=verifier_runner,
            baseline_workflows=baseline_workflows,
            candidate_workflows={
                "rust.yml": rust_yml_text,
                "rust-full.yml": rust_full_yml_text,
            },
        )
    else:
        step_c_errors = [
            "Step C failed: valid carrier_kind and readable candidate workflows required"
        ]

    step_d_errors: list[str] = []
    loaded_receipt = receipt
    if loaded_receipt is None:
        if receipt_path is None:
            step_d_errors = ["Step D failed: missing admission receipt"]
        else:
            r_path = Path(receipt_path)
            rsym_err = _check_no_symlink_under_repo(repo_root, r_path, "admission receipt")
            rerr = rsym_err or _ensure_regular_non_symlink_file(r_path, "admission receipt")
            if rerr:
                step_d_errors = [rerr]
            else:
                try:
                    loaded_receipt = _strict_json_loads(r_path.read_text(encoding="utf-8"))
                except (OSError, UnicodeDecodeError, ValueError) as exc:
                    step_d_errors = [f"failed to parse admission receipt JSON: {exc}"]
    if not step_d_errors:
        step_d_errors = verify_step_d(loaded_receipt)  # type: ignore[arg-type]

    all_errors = [*step_a_errors, *step_b_errors, *step_c_errors, *step_d_errors]
    admitted = len(all_errors) == 0

    return {
        "schema_version": 1,
        "admitted": admitted,
        "ci_version": meta.get("ci_version"),
        "carrier_kind": carrier_kind,
        "steps": {
            "step_a": {"passed": not step_a_errors, "errors": step_a_errors},
            "step_b": {"passed": not step_b_errors, "errors": step_b_errors},
            "step_c": {"passed": not step_c_errors, "errors": step_c_errors},
            "step_d": {"passed": not step_d_errors, "errors": step_d_errors},
        },
        "errors": all_errors,
    }


def _load_baseline_workflows_cli(args: argparse.Namespace) -> dict[str, Any] | None:
    if args.baseline_workflows_json:
        p = Path(args.baseline_workflows_json)
        if p.is_symlink() or not p.is_file():
            raise ValueError(f"invalid --baseline-workflows-json path: {p}")
        loaded = _strict_json_loads(p.read_text(encoding="utf-8"))
        if not isinstance(loaded, dict):
            raise ValueError("--baseline-workflows-json must contain a JSON object")
        return loaded

    result: dict[str, Any] = {}
    for key, raw in (("rust.yml", args.baseline_rust_yml), ("rust-full.yml", args.baseline_rust_full_yml)):
        if raw is None:
            continue
        if _HEX64_RE.fullmatch(raw):
            result[key] = raw
        else:
            result[key] = Path(raw)
    return result or None


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Zero-trust CI-Release admission checker for Oasis7."
    )
    sub = parser.add_subparsers(dest="command", required=True)

    admit_p = sub.add_parser("admit", help="Execute Steps A-D release admission and emit JSON decision")
    admit_p.add_argument("--repo-root", default=".", help="Candidate repository root")
    admit_p.add_argument("--policy-toml", default=None, help="Path to ci/policy.toml")
    admit_p.add_argument("--manifest", default=None, help="Path to RELEASE_MANIFEST.json")
    admit_p.add_argument("--rust-yml", default=None, help="Path to candidate .github/workflows/rust.yml")
    admit_p.add_argument("--rust-full-yml", default=None, help="Path to candidate .github/workflows/rust-full.yml")
    admit_p.add_argument("--receipt", required=True, help="Path to Step D admission receipt JSON")
    admit_p.add_argument("--binary-path", default=None, help="Optional override path to oasis7-ci binary")
    admit_p.add_argument(
        "--baseline-workflows-json",
        default=None,
        help="Optional JSON mapping rust.yml and rust-full.yml to baseline SHA-256 digests",
    )
    admit_p.add_argument(
        "--baseline-rust-yml",
        default=None,
        help="Baseline rust.yml path or 64-hex SHA-256 digest for python-v0 carrier",
    )
    admit_p.add_argument(
        "--baseline-rust-full-yml",
        default=None,
        help="Baseline rust-full.yml path or 64-hex SHA-256 digest for python-v0 carrier",
    )
    admit_p.add_argument("--output", default=None, help="Optional output file path for JSON decision")

    args = parser.parse_args(argv)
    if args.command == "admit":
        repo_root = Path(args.repo_root)
        policy_toml_path = Path(args.policy_toml) if args.policy_toml else (repo_root / "ci/policy.toml")
        manifest_path = (
            Path(args.manifest)
            if args.manifest
            else (repo_root / "third_party/oasis7-ci/RELEASE_MANIFEST.json")
        )
        rust_yml_path = (
            Path(args.rust_yml)
            if args.rust_yml
            else (repo_root / ".github/workflows/rust.yml")
        )
        rust_full_yml_path = (
            Path(args.rust_full_yml)
            if args.rust_full_yml
            else (repo_root / ".github/workflows/rust-full.yml")
        )
        binary_path = Path(args.binary_path) if args.binary_path else None
        try:
            baseline_workflows = _load_baseline_workflows_cli(args)
        except (OSError, ValueError) as exc:
            decision = {
                "schema_version": 1,
                "admitted": False,
                "ci_version": None,
                "carrier_kind": None,
                "steps": {
                    "step_a": {"passed": False, "errors": []},
                    "step_b": {"passed": False, "errors": []},
                    "step_c": {"passed": False, "errors": [str(exc)]},
                    "step_d": {"passed": False, "errors": []},
                },
                "errors": [str(exc)],
            }
        else:
            decision = admit_release(
                repo_root=repo_root,
                policy_toml_path=policy_toml_path,
                manifest_path=manifest_path,
                rust_yml_path=rust_yml_path,
                rust_full_yml_path=rust_full_yml_path,
                receipt_path=Path(args.receipt),
                binary_path=binary_path,
                baseline_workflows=baseline_workflows,
            )

        rendered = json.dumps(decision, sort_keys=True, indent=2, allow_nan=False) + "\n"
        if args.output:
            Path(args.output).write_text(rendered, encoding="utf-8")
        sys.stdout.write(rendered)
        return 0 if decision["admitted"] else 1

    return 2


if __name__ == "__main__":
    raise SystemExit(main())
