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
    """Compute canonical SHA-256 over manifest fields excluding manifest_sha256."""
    core = {k: v for k, v in manifest.items() if k != "manifest_sha256"}
    payload = json.dumps(core, sort_keys=True, separators=(",", ":")).encode("utf-8")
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
        crate_dirs = sorted(
            child for child in vendor_dir.iterdir()
            if not child.name.startswith(".") and child.is_dir() and not child.is_symlink()
        )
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
                chk = json.loads(checksum_path.read_text(encoding="utf-8"))
            except (OSError, UnicodeDecodeError, ValueError) as exc:
                errors.append(f"invalid .cargo-checksum.json in {crate_dir.name}: {exc}")
                continue
            if not isinstance(chk, dict) or not isinstance(chk.get("files"), dict):
                errors.append(f".cargo-checksum.json in {crate_dir.name} missing 'files' object")
                continue
            pkg_hash = chk.get("package")
            if pkg_hash is not None and (not isinstance(pkg_hash, str) or not _HEX64_RE.fullmatch(pkg_hash)):
                errors.append(f".cargo-checksum.json in {crate_dir.name} has invalid 'package' digest")
            for rel_file, expected_sha in sorted(chk["files"].items()):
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
) -> tuple[list[str], list[tuple[str, str]]]:
    errors: list[str] = []
    entries: list[tuple[str, str]] = []
    if isinstance(entrypoints, dict):
        if not entrypoints:
            return ["python-v0 manifest 'entrypoints' must not be empty"], []
        for rel_path, digest in sorted(entrypoints.items()):
            entries.append((rel_path, digest))
    elif isinstance(entrypoints, list):
        if not entrypoints:
            return ["python-v0 manifest 'entrypoints' must not be empty"], []
        seen: set[str] = set()
        raw_paths: list[str] = []
        for item in entrypoints:
            if not isinstance(item, dict) or not isinstance(item.get("path"), str) or not isinstance(item.get("sha256"), str):
                errors.append("python-v0 manifest entrypoint list item must have 'path' and 'sha256'")
                continue
            path_val = item["path"]
            if path_val in seen:
                errors.append(f"duplicate python-v0 entrypoint: {path_val}")
                continue
            seen.add(path_val)
            raw_paths.append(path_val)
            entries.append((path_val, item["sha256"]))
        if raw_paths != sorted(raw_paths):
            errors.append("python-v0 manifest 'entrypoints' list must be sorted by path")
    else:
        return ["python-v0 manifest missing 'entrypoints' mapping or list"], []
    return errors, entries


def _verify_python_v0_manifest(repo_root: Path, manifest: dict[str, Any]) -> list[str]:
    errors: list[str] = []
    manifest_sha = manifest.get("manifest_sha256")
    if not isinstance(manifest_sha, str) or not _HEX64_RE.fullmatch(manifest_sha):
        errors.append("python-v0 manifest missing valid 64-hex manifest_sha256")
    else:
        expected_manifest_sha = compute_manifest_sha256(manifest)
        if manifest_sha != expected_manifest_sha:
            errors.append(
                f"python-v0 manifest_sha256 mismatch: expected {manifest_sha}, got {expected_manifest_sha}"
            )

    ep_errors, entries = _normalize_python_v0_entrypoints(manifest.get("entrypoints"))
    errors.extend(ep_errors)

    repo_resolved = repo_root.resolve()
    for rel_path, expected_sha in sorted(entries, key=lambda item: item[0]):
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
        except OSError as exc:
            errors.append(f"cannot resolve python-v0 entrypoint {rel_path}: {exc}")
            continue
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

    perr = _ensure_regular_non_symlink_file(policy_toml_path, "ci/policy.toml")
    if perr:
        errors.append(perr)
    merr = _ensure_regular_non_symlink_file(manifest_path, "RELEASE_MANIFEST.json")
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
            parsed_m = json.loads(manifest_path.read_text(encoding="utf-8"))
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


def _strip_yaml_comment(value: str) -> str:
    in_single = False
    in_double = False
    i = 0
    while i < len(value):
        ch = value[i]
        if ch == "'" and not in_double:
            in_single = not in_single
        elif ch == '"' and not in_single:
            if not (i > 0 and value[i - 1] == "\\"):
                in_double = not in_double
        elif ch == "#" and not in_single and not in_double:
            if i == 0 or value[i - 1].isspace():
                return value[:i].rstrip()
        i += 1
    return value.strip()


def _unquote_yaml_scalar(value: str) -> str:
    v = value.strip()
    if len(v) >= 2 and ((v[0] == "'" and v[-1] == "'") or (v[0] == '"' and v[-1] == '"')):
        return v[1:-1]
    return v


def _leading_spaces(line: str) -> int:
    return len(line) - len(line.lstrip(" "))


def _collect_yaml_block_scalar(lines: list[str], start_idx: int, parent_indent: int) -> tuple[str, int]:
    collected: list[str] = []
    idx = start_idx
    while idx < len(lines):
        raw = lines[idx]
        if not raw.strip():
            collected.append("")
            idx += 1
            continue
        indent = _leading_spaces(raw)
        if indent <= parent_indent:
            break
        collected.append(raw.strip())
        idx += 1
    return " ".join(part for part in collected if part).strip(), idx


def _parse_permissions_value(
    lines: list[str],
    start_idx: int,
    perm_indent: int,
    inline_val: str,
) -> tuple[str | dict[str, str], int]:
    cleaned = _strip_yaml_comment(inline_val)
    if cleaned:
        if cleaned.startswith("{") and cleaned.endswith("}"):
            parsed: dict[str, str] = {}
            inner = cleaned[1:-1].strip()
            if inner:
                for entry in inner.split(","):
                    if ":" in entry:
                        k, v = entry.split(":", 1)
                        parsed[_unquote_yaml_scalar(k)] = _unquote_yaml_scalar(v)
            return parsed, start_idx
        return _unquote_yaml_scalar(cleaned), start_idx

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
        if ":" in content:
            k, v = content.split(":", 1)
            mapping[_unquote_yaml_scalar(k)] = _unquote_yaml_scalar(v)
        idx += 1
    return mapping, idx


def _scan_yaml_section(lines: list[str], base_indent: int) -> dict[str, Any]:
    """Structurally scan a workflow header or single job body without entering run: scripts."""
    permissions_entries: list[str | dict[str, str]] = []
    cache_modes: list[str] = []
    uses_refs: list[str] = []
    save_ifs: list[tuple[str, str]] = []
    container_options: list[str] = []
    container_has_anchor_ref = False
    has_container = False
    privileged_flags: list[str] = []
    run_scripts: list[str] = []
    rust_cache_steps: list[dict[str, str]] = []
    cache_save_steps: list[dict[str, str]] = []
    top_if = ""
    on_raw = ""

    in_steps = False
    steps_indent = -1
    step_dash_indent = -1
    current_step: dict[str, Any] | None = None
    in_container = False
    container_indent = -1

    def flush_step() -> None:
        nonlocal current_step
        if current_step is None:
            return
        step_if = current_step.get("if", "")
        for s_val in current_step.get("save_ifs", []):
            save_ifs.append((s_val, step_if))
        uses = current_step.get("uses", "")
        if uses.startswith("Swatinem/rust-cache"):
            rust_cache_steps.append({
                "uses": uses,
                "if": step_if,
                "save_if": current_step.get("save_ifs", [""])[0] if current_step.get("save_ifs") else "",
            })
        if uses.startswith("actions/cache/save"):
            cache_save_steps.append({"uses": uses, "if": step_if})
        current_step = None

    idx = 0
    while idx < len(lines):
        raw = lines[idx]
        stripped = raw.strip()
        if not stripped or stripped.startswith("#"):
            idx += 1
            continue

        indent = _leading_spaces(raw)
        if in_steps and (indent < steps_indent or (indent == steps_indent and not stripped.startswith("-"))):
            flush_step()
            in_steps = False
            step_dash_indent = -1
        if in_container and indent <= container_indent:
            in_container = False

        if in_steps and stripped.startswith("-"):
            if step_dash_indent == -1 and indent >= steps_indent:
                step_dash_indent = indent
            if indent == step_dash_indent:
                flush_step()
                current_step = {"if": "", "uses": "", "save_ifs": []}
                after_dash = stripped[1:].lstrip()
                if after_dash.startswith("&") or after_dash.startswith("*") or not after_dash:
                    idx += 1
                    continue
                line_for_kv = after_dash
                effective_indent = indent + (len(stripped) - len(after_dash))
            else:
                line_for_kv = stripped
                effective_indent = indent
        else:
            line_for_kv = stripped
            effective_indent = indent

        kv = re.match(r"^([A-Za-z0-9_.-]+):(.*)$", line_for_kv)
        if not kv:
            idx += 1
            continue
        key = kv.group(1)
        val_raw = kv.group(2).strip()
        val_clean = _strip_yaml_comment(val_raw)

        # Handle block scalars (|, |-, |+, >, >-, >+)
        is_block = bool(re.match(r"^[|>][+-]?\d*$", val_clean))
        if is_block:
            block_text, next_idx = _collect_yaml_block_scalar(lines, idx + 1, effective_indent)
            if key == "run":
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
                container_options.append(block_text)
                if "--privileged" in block_text:
                    privileged_flags.append(block_text)
            elif key == "on" and indent == base_indent:
                on_raw += " " + block_text
            idx = next_idx
            continue

        if key == "run":
            run_scripts.append(val_clean)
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
                    if not r2.strip() or r2.strip().startswith("#"):
                        j += 1
                        continue
                    if _leading_spaces(r2) <= indent:
                        break
                    block_lines.append(_strip_yaml_comment(r2.strip()))
                    j += 1
                on_raw = "\n".join(block_lines)
                idx = j
            continue

        if key == "permissions" and indent == base_indent:
            perm_val, next_idx = _parse_permissions_value(lines, idx + 1, indent, val_raw)
            permissions_entries.append(perm_val)
            idx = next_idx
            continue

        if key == "cache-mode" and indent == base_indent:
            cache_modes.append(_unquote_yaml_scalar(val_clean).lower())
            idx += 1
            continue

        if key == "if":
            if current_step is not None and in_steps and effective_indent <= (step_dash_indent + 2):
                current_step["if"] = _unquote_yaml_scalar(val_clean)
            elif indent == base_indent:
                top_if = _unquote_yaml_scalar(val_clean)
            idx += 1
            continue

        if key == "steps" and indent == base_indent:
            in_steps = True
            steps_indent = indent
            step_dash_indent = -1
            idx += 1
            continue

        if key == "container" and indent == base_indent:
            has_container = True
            if val_clean.startswith("*"):
                container_has_anchor_ref = True
            elif val_clean.startswith("{") and val_clean.endswith("}"):
                container_options.append(val_clean)
                if "--privileged" in val_clean:
                    privileged_flags.append(val_clean)
            else:
                in_container = True
                container_indent = indent
            idx += 1
            continue

        if key == "options" and (in_container or indent > base_indent):
            container_options.append(val_clean)
            if "--privileged" in val_clean:
                privileged_flags.append(val_clean)
            idx += 1
            continue

        if key == "uses":
            target = _unquote_yaml_scalar(val_clean)
            uses_refs.append(target)
            if current_step is not None and in_steps:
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
        "has_container": has_container,
        "container_has_anchor_ref": container_has_anchor_ref,
        "privileged_flags": privileged_flags,
        "run_scripts": run_scripts,
        "rust_cache_steps": rust_cache_steps,
        "cache_save_steps": cache_save_steps,
    }


def _parse_workflow_structure(text: str) -> tuple[dict[str, Any], dict[str, dict[str, Any]], dict[str, str]]:
    normalized = text.replace("\r\n", "\n").replace("\r", "\n")
    lines = normalized.split("\n")

    jobs_line_idx: int | None = None
    for idx, line in enumerate(lines):
        if re.match(r"^jobs:\s*(?:#.*)?$", line):
            jobs_line_idx = idx
            break

    if jobs_line_idx is None:
        return _scan_yaml_section(lines, 0), {}, {}

    header = _scan_yaml_section(lines[:jobs_line_idx], 0)
    job_lines = lines[jobs_line_idx + 1 :]

    job_indent: int | None = None
    for line in job_lines:
        s = line.strip()
        if not s or s.startswith("#"):
            continue
        job_indent = _leading_spaces(line)
        break

    if job_indent is None or job_indent == 0:
        return header, {}, {}

    raw_jobs: dict[str, list[str]] = {}
    current_job: str | None = None
    for line in job_lines:
        s = line.strip()
        if not s or s.startswith("#"):
            if current_job is not None:
                raw_jobs[current_job].append(line)
            continue
        indent = _leading_spaces(line)
        if indent < job_indent:
            break
        if indent == job_indent:
            m = re.match(r"^([A-Za-z0-9_-]+):\s*(?:#.*)?$", s)
            if m:
                current_job = m.group(1)
                raw_jobs[current_job] = []
                continue
        if current_job is not None:
            raw_jobs[current_job].append(line)

    jobs: dict[str, dict[str, Any]] = {}
    job_raw_texts: dict[str, str] = {}
    for jname, jlines in raw_jobs.items():
        jobs[jname] = _scan_yaml_section(jlines, job_indent + 2)
        job_raw_texts[jname] = "\n".join(jlines)

    # Also capture container anchors defined anywhere in workflow (e.g. &formal-candidate-container)
    anchor_options: dict[str, list[str]] = {}
    for idx, line in enumerate(job_lines):
        am = re.match(r"^\s+container:\s*&([A-Za-z0-9_-]+)\s*$", line)
        if am:
            anchor_name = am.group(1)
            base = _leading_spaces(line)
            opts: list[str] = []
            j = idx + 1
            while j < len(job_lines):
                r2 = job_lines[j]
                if not r2.strip() or r2.strip().startswith("#"):
                    j += 1
                    continue
                if _leading_spaces(r2) <= base:
                    break
                om = re.match(r"^\s+options:(.*)$", r2)
                if om:
                    ov = _strip_yaml_comment(om.group(1).strip())
                    if re.match(r"^[|>][+-]?\d*$", ov):
                        ov, _ = _collect_yaml_block_scalar(job_lines, j + 1, _leading_spaces(r2))
                    opts.append(ov)
                j += 1
            anchor_options[anchor_name] = opts

    for jname, jinfo in jobs.items():
        if jinfo["container_has_anchor_ref"]:
            for m in re.finditer(r"container:\s*\*([A-Za-z0-9_-]+)", job_raw_texts[jname]):
                jinfo["container_options"].extend(anchor_options.get(m.group(1), []))

    return header, jobs, job_raw_texts


def _is_trusted_main_only_if(if_expr: str) -> bool:
    if not if_expr:
        return False
    has_main_ref = "github.ref == 'refs/heads/main'" in if_expr or 'github.ref == "refs/heads/main"' in if_expr
    has_trusted_src = (
        "trusted_source == 'true'" in if_expr
        or 'trusted_source == "true"' in if_expr
    )
    excludes_pr = (
        "github.event_name != 'pull_request'" in if_expr
        or "github.event_name == 'push'" in if_expr
        or "github.event_name == 'schedule'" in if_expr
        or "github.event_name == 'workflow_dispatch'" in if_expr
    )
    return has_main_ref and has_trusted_src and excludes_pr


def _is_trusted_maintenance_job(job_name: str, job_info: dict[str, Any]) -> bool:
    if job_name not in _TRUSTED_MAINTENANCE_JOBS:
        return False
    if_expr = job_info.get("if", "")
    has_wf_sha = "github.workflow_sha == github.sha" in if_expr
    return _is_trusted_main_only_if(if_expr) and has_wf_sha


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


def _has_weak_policy_sha_assignment(text: str) -> bool:
    weak_patterns = (
        r'\bpolicy_sha\s*=\s*["\']?\$\{?(?:SOURCE_SHA|HEAD_SHA|TESTED_SHA|source_sha|tested_sha)\}?',
        r'\bpolicy_sha\s*=\s*["\']?\$\{\{\s*github\.event\.pull_request\.head\.sha',
        r'\bBASE_SHA:\s*\$\{\{\s*github\.event\.pull_request\.head\.sha',
    )
    return any(re.search(pat, text) for pat in weak_patterns)


def verify_step_b(rust_yml_text: str, rust_full_yml_text: str) -> list[str]:
    """Step B: AST/structural security and branch protection invariant audit for workflows."""
    errors: list[str] = []
    if not isinstance(rust_yml_text, str) or not rust_yml_text.strip():
        return ["rust.yml content is empty"]
    if not isinstance(rust_full_yml_text, str) or not rust_full_yml_text.strip():
        return ["rust-full.yml content is empty"]

    rust_header, rust_jobs, rust_job_raw = _parse_workflow_structure(rust_yml_text)
    full_header, full_jobs, full_job_raw = _parse_workflow_structure(rust_full_yml_text)

    # 1. Required external gate jobs
    if "required-gate" not in rust_jobs:
        errors.append("rust.yml missing required external gate job 'required-gate:'")
    if "explicit-full-gate" not in full_jobs:
        errors.append("rust-full.yml missing required external gate job 'explicit-full-gate:'")

    # 2. pull_request policy_sha / BASE_SHA anchoring
    if not re.search(r"\bpull_request\b", rust_header.get("on_raw", "")):
        errors.append("rust.yml must preserve 'pull_request' trigger")

    rust_select_raw = rust_job_raw.get("select", "")
    if not rust_select_raw:
        errors.append("rust.yml missing 'select' job for policy_sha anchoring")
    else:
        has_base_sha_env = bool(
            re.search(r"BASE_SHA:\s*\$\{\{[^\n]*github\.event\.pull_request\.base\.sha", rust_select_raw)
        )
        has_policy_from_base = bool(
            re.search(r'\bpolicy_sha\s*=\s*["\']?\$\{?BASE_SHA\}?["\']?', rust_select_raw)
        )
        if not has_base_sha_env or not has_policy_from_base:
            errors.append("rust.yml 'select' job must anchor policy_sha to pull_request BASE_SHA")
        if _has_weak_policy_sha_assignment(rust_select_raw):
            errors.append("rust.yml 'select' job assigns policy_sha/BASE_SHA from untrusted candidate head SHA")
    if _has_weak_policy_sha_assignment(rust_yml_text):
        errors.append("rust.yml contains weak policy_sha/BASE_SHA anchoring from untrusted head/source SHA")

    full_select_raw = full_job_raw.get("select", "")
    if not full_select_raw:
        errors.append("rust-full.yml missing 'select' job for policy_sha anchoring")
    else:
        has_full_policy_anchor = bool(
            re.search(
                r'\bpolicy_sha\s*=\s*(?:"\$\(git rev-parse[^\n]*(?:WORKFLOW_SHA|origin/main)|["\']?\$\{?BASE_SHA\}?["\']?)',
                full_select_raw,
            )
        )
        if not has_full_policy_anchor:
            errors.append("rust-full.yml 'select' job must anchor policy_sha to trusted main/WORKFLOW_SHA/BASE_SHA")
    if _has_weak_policy_sha_assignment(rust_full_yml_text):
        errors.append("rust-full.yml contains weak policy_sha/BASE_SHA anchoring from untrusted head/source SHA")

    # 3, 4, 5 across both workflows
    for wf_label, header, jobs, raw_text in (
        ("rust.yml", rust_header, rust_jobs, rust_yml_text),
        ("rust-full.yml", full_header, full_jobs, rust_full_yml_text),
    ):
        # Top-level permissions & cache-mode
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

        all_save_if_false = False
        has_user_1001 = False

        for jname, jinfo in jobs.items():
            trusted_main = _is_trusted_main_only_if(jinfo["if"])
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

            for s_val, step_if in jinfo["save_ifs"]:
                low = s_val.strip().lower()
                if low == "false":
                    all_save_if_false = True
                elif low in {"true", "${{ true }}"}:
                    errors.append(f"{wf_label} job '{jname}' contains forbidden 'save-if: true'")
                else:
                    # Non-false save-if expressions are allowed only in trusted-main-only jobs
                    # AND when the expression itself requires refs/heads/main and trusted_source.
                    if not (
                        trusted_main
                        and "refs/heads/main" in s_val
                        and "trusted_source == 'true'" in s_val
                    ):
                        errors.append(
                            f"{wf_label} job '{jname}' has non-false 'save-if' without trusted main guard: {s_val!r}"
                        )

            for rc_step in jinfo["rust_cache_steps"]:
                s_val = rc_step["save_if"].strip().lower()
                step_if = rc_step["if"]
                step_trusted_guarded = (
                    trusted_main
                    and "refs/heads/main" in step_if
                    and "trusted_source == 'true'" in step_if
                )
                if s_val != "false" and not step_trusted_guarded:
                    errors.append(
                        f"{wf_label} job '{jname}' Swatinem/rust-cache step must preserve 'save-if: false'"
                    )

            for cs_step in jinfo["cache_save_steps"]:
                step_if = cs_step["if"]
                guarded_trusted_job = False
                m_job = re.search(r"github\.job\s*==\s*'([A-Za-z0-9_-]+)'", step_if)
                if m_job:
                    target_job = m_job.group(1)
                    if target_job in jobs and _is_trusted_main_only_if(jobs[target_job]["if"]):
                        guarded_trusted_job = True
                if not trusted_main and not guarded_trusted_job:
                    errors.append(
                        f"{wf_label} job '{jname}' uses actions/cache/save without trusted-main guard"
                    )

            if jinfo["privileged_flags"]:
                errors.append(f"{wf_label} job '{jname}' uses forbidden '--privileged' container option")

            for opt in jinfo["container_options"]:
                if "--user 1001:1001" in opt:
                    has_user_1001 = True
                if re.search(r"--user\s+0(?::0)?\b", opt):
                    is_legacy_full_provider = (
                        wf_label == "rust-full.yml"
                        and jname in _LEGACY_PYTHON_V0_ROOT_CONTAINER_JOBS
                        and "none" in jinfo["cache_modes"]
                    )
                    if not is_legacy_full_provider:
                        errors.append(
                            f"{wf_label} job '{jname}' uses forbidden root container '--user 0:0'"
                        )

            if jname in {"select", "required-gate", "explicit-full-gate"} and jinfo["has_container"]:
                if not any("--user 1001:1001" in opt for opt in jinfo["container_options"]):
                    errors.append(
                        f"{wf_label} critical job '{jname}' container must enforce '--user 1001:1001'"
                    )

        if not all_save_if_false:
            errors.append(f"{wf_label} must preserve candidate read-only 'save-if: false'")
        if not has_user_1001:
            errors.append(f"{wf_label} must preserve non-root container enforcement ('--user 1001:1001')")

        # Guard against unparsed top-level/inline 'write-all' tokens outside run scripts
        if any("--privileged" in opt for opt in header["privileged_flags"]):
            errors.append(f"{wf_label} header uses forbidden '--privileged'")
        if re.search(r"^\s*permissions:\s*write-all\b", raw_text, re.MULTILINE):
            msg = f"{wf_label} declares forbidden 'permissions: write-all'"
            if msg not in errors:
                errors.append(msg)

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


def verify_step_d(receipt: dict[str, Any]) -> list[str]:
    """Step D: Validate dual-corpus replay audit, candidate-full evidence, and independent review."""
    errors: list[str] = []
    if not isinstance(receipt, dict):
        return ["admission receipt must be a JSON object"]

    replay = receipt.get("replay_audit")
    if not isinstance(replay, dict):
        errors.append("admission receipt missing 'replay_audit' object")
    else:
        if "status" in replay and replay["status"] != "passed":
            errors.append(f"replay_audit status must be 'passed' (got {replay['status']!r})")
        if "passed" in replay and replay["passed"] is not True:
            errors.append(f"replay_audit.passed must be true (got {replay['passed']!r})")
        inc = replay.get("incomplete_coverage_samples")
        if type(inc) is not int or inc != 0:
            errors.append(
                f"replay_audit incomplete_coverage_samples must be integer 0 (got {inc!r})"
            )
        failed = replay.get("failed_samples")
        if type(failed) is not int or failed != 0:
            errors.append(f"replay_audit failed_samples must be integer 0 (got {failed!r})")
        regressions = replay.get("coverage_regressions")
        if not isinstance(regressions, list) or len(regressions) != 0:
            errors.append(
                f"replay_audit coverage_regressions must be empty list [] (got {regressions!r})"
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
        werr = _ensure_regular_non_symlink_file(wf_path, label)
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
            rerr = _ensure_regular_non_symlink_file(r_path, "admission receipt")
            if rerr:
                step_d_errors = [rerr]
            else:
                try:
                    loaded_receipt = json.loads(r_path.read_text(encoding="utf-8"))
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
        loaded = json.loads(p.read_text(encoding="utf-8"))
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

        rendered = json.dumps(decision, sort_keys=True, indent=2) + "\n"
        if args.output:
            Path(args.output).write_text(rendered, encoding="utf-8")
        sys.stdout.write(rendered)
        return 0 if decision["admitted"] else 1

    return 2


if __name__ == "__main__":
    raise SystemExit(main())
