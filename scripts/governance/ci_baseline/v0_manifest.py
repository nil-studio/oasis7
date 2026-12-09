#!/usr/bin/env python3
"""Frozen Python v0.x CI control-plane manifest builder and fail-closed verifier."""

from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import re
import sys
from typing import Any

SCHEMA_VERSION = 1
CARRIER_KIND = "python-v0"
ENGINE_VERSION = "0.1.0"
CI_ENGINE_REL_DIR = "scripts/ci_engine"

FROZEN_V0_CONTROL_PATHS: tuple[str, ...] = (
    "scripts/plan-rust-required-scope.py",
    "scripts/ci-required-scope.json",
    "scripts/cargo-dev-architecture.py",
    "scripts/cargo-dev-architecture.json",
    "scripts/ci-workspace-cache.py",
    "scripts/ci-test-artifacts.py",
    "scripts/ci-required-result.py",
    "scripts/ci-full-result.py",
    "scripts/ci-tests.sh",
    "scripts/ci-python-control-contracts.py",
    "scripts/check-ci-scope-paths.py",
    "scripts/check-local.py",
    "scripts/run-ci-authority-python.py",
)

_REQUIRED_ENTRYPOINTS = frozenset(FROZEN_V0_CONTROL_PATHS)
_MANIFEST_KEYS = frozenset(
    {
        "schema_version",
        "carrier_kind",
        "engine_version",
        "base_sha",
        "entries",
        "manifest_sha256",
    }
)
_ENTRY_KEYS = frozenset({"path", "sha256", "size_bytes"})
_SHA256_RE = re.compile(r"^[0-9a-f]{64}$")


def _reject_nonfinite(token: str) -> Any:
    raise ValueError(f"non-finite JSON constant is not allowed: {token}")


def _canonical_json_dumps(obj: Any) -> str:
    return json.dumps(
        obj,
        sort_keys=True,
        separators=(",", ":"),
        allow_nan=False,
        ensure_ascii=False,
    )


def _normalize_relative_posix_path(rel_path: str) -> str | None:
    if not isinstance(rel_path, str) or not rel_path:
        return None
    if rel_path.startswith(("/", "\\")) or "\\" in rel_path or "\x00" in rel_path:
        return None
    parts = PurePosixPath(rel_path).parts
    if not parts or any(part in ("", ".", "..") for part in parts):
        return None
    normalized = PurePosixPath(*parts).as_posix()
    if normalized != rel_path:
        return None
    return normalized


def _inspect_regular_file_no_symlinks(repo_root: Path, rel_path: str) -> tuple[Path | None, str | None]:
    normalized = _normalize_relative_posix_path(rel_path)
    if normalized is None:
        return None, f"invalid relative control path: {rel_path!r}"
    if repo_root.is_symlink():
        return None, f"repository root must not be a symlink: {repo_root}"
    if not repo_root.is_dir():
        return None, f"repository root is not a directory: {repo_root}"

    current = repo_root
    traversed: list[str] = []
    for part in PurePosixPath(normalized).parts:
        traversed.append(part)
        current = current / part
        rel_so_far = "/".join(traversed)
        if current.is_symlink():
            return None, f"symlink detected at path component: {rel_so_far}"
        if not current.exists():
            return None, f"missing control path on disk: {normalized}"

    if not current.is_file():
        return None, f"control path is not a regular file: {normalized}"

    try:
        resolved_root = repo_root.resolve(strict=True)
        resolved_target = current.resolve(strict=True)
        resolved_target.relative_to(resolved_root)
    except (OSError, ValueError) as exc:
        return None, f"control path escapes repository root ({normalized}): {exc}"

    return current, None


def _discover_ci_engine_paths(repo_root: Path) -> tuple[list[str], list[str]]:
    errors: list[str] = []
    if repo_root.is_symlink():
        return [], [f"repository root must not be a symlink: {repo_root}"]
    scripts_dir = repo_root / "scripts"
    if scripts_dir.is_symlink():
        return [], ["symlink detected at path component: scripts"]
    engine_dir = repo_root / CI_ENGINE_REL_DIR
    if engine_dir.is_symlink():
        return [], [f"symlink detected at path component: {CI_ENGINE_REL_DIR}"]
    if not engine_dir.exists():
        return [], []
    if not engine_dir.is_dir():
        return [], [f"{CI_ENGINE_REL_DIR} exists and is not a directory"]

    discovered: list[str] = []
    for child in sorted(engine_dir.iterdir(), key=lambda p: p.name):
        if child.name.endswith(".py"):
            discovered.append(f"{CI_ENGINE_REL_DIR}/{child.name}")
    return discovered, errors


def resolve_v0_control_paths(repo_root: Path) -> tuple[str, ...]:
    """Return sorted frozen Python v0.x control paths for repo_root."""
    engine_paths, errors = _discover_ci_engine_paths(repo_root)
    if errors:
        raise ValueError("; ".join(errors))
    return tuple(sorted(set(FROZEN_V0_CONTROL_PATHS) | set(engine_paths)))


def build_v0_manifest(repo_root: Path, base_sha: str | None = None) -> dict[str, Any]:
    """Build deterministic Python v0.x baseline manifest without following symlinks."""
    root = Path(repo_root)
    if base_sha is not None and (not isinstance(base_sha, str) or not base_sha.strip()):
        raise ValueError("base_sha must be None or a non-empty string")

    paths = resolve_v0_control_paths(root)
    entries: list[dict[str, Any]] = []
    for rel_path in paths:
        target, error = _inspect_regular_file_no_symlinks(root, rel_path)
        if error is not None or target is None:
            raise ValueError(error or f"failed to resolve {rel_path}")
        raw_bytes = target.read_bytes()
        entries.append(
            {
                "path": rel_path,
                "sha256": hashlib.sha256(raw_bytes).hexdigest(),
                "size_bytes": len(raw_bytes),
            }
        )

    payload: dict[str, Any] = {
        "schema_version": SCHEMA_VERSION,
        "carrier_kind": CARRIER_KIND,
        "engine_version": ENGINE_VERSION,
        "base_sha": base_sha,
        "entries": entries,
    }
    manifest_sha256 = hashlib.sha256(_canonical_json_dumps(payload).encode("utf-8")).hexdigest()
    return {
        **payload,
        "manifest_sha256": manifest_sha256,
    }


def verify_v0_manifest(repo_root: Path, manifest: dict[str, Any]) -> list[str]:
    """Verify a v0.x manifest against repo_root; returns empty list on exact match."""
    root = Path(repo_root)
    if not isinstance(manifest, dict):
        return ["manifest must be a JSON object"]

    violations: list[str] = []

    missing_keys = sorted((_MANIFEST_KEYS - {"base_sha"}) - set(manifest.keys()))
    if missing_keys:
        violations.append(f"missing required manifest keys: {', '.join(missing_keys)}")
    extra_keys = sorted(set(manifest.keys()) - _MANIFEST_KEYS)
    if extra_keys:
        violations.append(f"unexpected top-level manifest keys: {', '.join(extra_keys)}")

    schema_version = manifest.get("schema_version")
    if type(schema_version) is not int or schema_version != SCHEMA_VERSION:
        violations.append(f"unsupported or invalid schema_version: {schema_version!r} (expected {SCHEMA_VERSION})")

    carrier_kind = manifest.get("carrier_kind")
    if carrier_kind != CARRIER_KIND:
        violations.append(f"unsupported or invalid carrier_kind: {carrier_kind!r} (expected {CARRIER_KIND!r})")

    engine_version = manifest.get("engine_version")
    if not isinstance(engine_version, str) or not engine_version.strip() or not engine_version.startswith("0."):
        violations.append(f"invalid v0.x engine_version: {engine_version!r}")

    if "base_sha" in manifest:
        base_sha = manifest.get("base_sha")
        if base_sha is not None and (not isinstance(base_sha, str) or not base_sha.strip()):
            violations.append("base_sha must be null or a non-empty string")
    else:
        violations.append("missing required manifest key: base_sha")

    manifest_sha256 = manifest.get("manifest_sha256")
    if not isinstance(manifest_sha256, str) or not _SHA256_RE.fullmatch(manifest_sha256):
        violations.append(f"invalid manifest_sha256 format: {manifest_sha256!r}")
    else:
        unsigned_payload = {k: v for k, v in manifest.items() if k != "manifest_sha256"}
        try:
            computed_digest = hashlib.sha256(
                _canonical_json_dumps(unsigned_payload).encode("utf-8")
            ).hexdigest()
        except (TypeError, ValueError) as exc:
            violations.append(f"manifest payload is not canonical-JSON serializable: {exc}")
        else:
            if computed_digest != manifest_sha256:
                violations.append(
                    f"manifest_sha256 mismatch: expected {manifest_sha256}, computed {computed_digest}"
                )

    entries_raw = manifest.get("entries")
    entry_by_path: dict[str, dict[str, Any]] = {}
    seen_paths: set[str] = set()
    ordered_valid_paths: list[str] = []

    if not isinstance(entries_raw, list):
        violations.append("manifest entries must be a list")
    else:
        for idx, item in enumerate(entries_raw):
            if not isinstance(item, dict):
                violations.append(f"entries[{idx}] must be a JSON object")
                continue
            item_missing = sorted(_ENTRY_KEYS - set(item.keys()))
            item_extra = sorted(set(item.keys()) - _ENTRY_KEYS)
            if item_missing:
                violations.append(f"entries[{idx}] missing keys: {', '.join(item_missing)}")
            if item_extra:
                violations.append(f"entries[{idx}] unexpected keys: {', '.join(item_extra)}")

            raw_path = item.get("path")
            norm_path = _normalize_relative_posix_path(raw_path) if isinstance(raw_path, str) else None
            if norm_path is None:
                violations.append(f"entries[{idx}] invalid relative path: {raw_path!r}")
                continue

            if norm_path in seen_paths:
                violations.append(f"duplicate manifest entry path: {norm_path}")
                continue
            seen_paths.add(norm_path)
            ordered_valid_paths.append(norm_path)

            digest = item.get("sha256")
            if not isinstance(digest, str) or not _SHA256_RE.fullmatch(digest):
                violations.append(f"entries[{idx}] ({norm_path}) invalid sha256: {digest!r}")
            size_bytes = item.get("size_bytes")
            if type(size_bytes) is not int or size_bytes < 0:
                violations.append(f"entries[{idx}] ({norm_path}) invalid size_bytes: {size_bytes!r}")
            entry_by_path[norm_path] = item

        if ordered_valid_paths != sorted(ordered_valid_paths):
            violations.append("manifest entries must be sorted strictly by path")

    discovered_engine_paths, engine_errors = _discover_ci_engine_paths(root)
    violations.extend(engine_errors)

    expected_paths = set(_REQUIRED_ENTRYPOINTS) | set(discovered_engine_paths)
    for missing_required in sorted(expected_paths - seen_paths):
        violations.append(f"manifest missing required control path: {missing_required}")
    for unexpected_extra in sorted(seen_paths - expected_paths):
        violations.append(f"manifest contains unexpected extra path: {unexpected_extra}")

    for rel_path in sorted(expected_paths | seen_paths):
        target, fs_error = _inspect_regular_file_no_symlinks(root, rel_path)
        if fs_error is not None or target is None:
            violations.append(fs_error or f"failed to inspect {rel_path}")
            continue
        if rel_path not in entry_by_path:
            continue
        entry = entry_by_path[rel_path]
        raw_bytes = target.read_bytes()
        actual_size = len(raw_bytes)
        actual_sha256 = hashlib.sha256(raw_bytes).hexdigest()
        expected_size = entry.get("size_bytes")
        expected_sha = entry.get("sha256")
        if type(expected_size) is int and expected_size != actual_size:
            violations.append(
                f"size_bytes mismatch for {rel_path}: manifest={expected_size}, actual={actual_size}"
            )
        if isinstance(expected_sha, str) and _SHA256_RE.fullmatch(expected_sha) and expected_sha != actual_sha256:
            violations.append(
                f"sha256 mismatch for {rel_path}: manifest={expected_sha}, actual={actual_sha256}"
            )

    return violations


def _build_arg_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    subparsers = parser.add_subparsers(dest="command", required=True)

    gen = subparsers.add_parser("generate", help="Generate frozen Python v0.x baseline manifest")
    gen.add_argument("--repo-root", type=Path, default=Path.cwd(), help="Repository root path")
    gen.add_argument("--base-sha", default=None, help="Optional Git base SHA to record in manifest")
    gen.add_argument("--output", type=Path, default=None, help="Output JSON file path (default: stdout)")

    ver = subparsers.add_parser("verify", help="Verify frozen Python v0.x baseline manifest")
    ver.add_argument("--repo-root", type=Path, default=Path.cwd(), help="Repository root path")
    ver.add_argument("--manifest", type=Path, required=True, help="Manifest JSON file path")

    return parser


def main(argv: list[str] | None = None) -> int:
    parser = _build_arg_parser()
    args = parser.parse_args(argv)

    if args.command == "generate":
        try:
            manifest = build_v0_manifest(args.repo_root, base_sha=args.base_sha)
        except (OSError, ValueError) as exc:
            print(f"v0_manifest generate failed: {exc}", file=sys.stderr)
            return 1
        rendered = json.dumps(manifest, sort_keys=True, indent=2, allow_nan=False, ensure_ascii=False) + "\n"
        if args.output is not None:
            args.output.parent.mkdir(parents=True, exist_ok=True)
            args.output.write_text(rendered, encoding="utf-8")
        else:
            sys.stdout.write(rendered)
        return 0

    if args.command == "verify":
        try:
            raw_text = args.manifest.read_text(encoding="utf-8")
            manifest = json.loads(raw_text, parse_constant=_reject_nonfinite)
        except (OSError, UnicodeDecodeError, ValueError) as exc:
            print(f"v0_manifest verify failed to read manifest: {exc}", file=sys.stderr)
            return 1
        violations = verify_v0_manifest(args.repo_root, manifest)
        report = {"ok": len(violations) == 0, "violations": violations}
        sys.stdout.write(json.dumps(report, sort_keys=True, indent=2, allow_nan=False, ensure_ascii=False) + "\n")
        return 0 if not violations else 1

    return 2


if __name__ == "__main__":
    raise SystemExit(main())
