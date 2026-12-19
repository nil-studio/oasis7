#!/usr/bin/env python3
"""Trusted Git-revision baseline graph extractor and live `oasis7-ci check-graph / reconcile` bridge.

Extracts `baseline_graph.toml` directly from a trusted Git revision (`--policy-ref` / `BASE_SHA`)
via `git ls-tree` + `git cat-file` without checking out `BASE_SHA` or trusting unmerged candidate
files, resolves the frozen `third_party/oasis7-ci` binary (via `/opt/oasis7-ci` prebuilt fast-path
or content-addressed binary cache), and runs `check-graph` + `reconcile` against the candidate
workspace `Cargo.toml`.

Defaults to `shadow` (read-only advisory) mode unless `ci/policy.toml` sets
`[feature_flags].active_reconcile = true` or `--mode enforce` is passed explicitly.
Contains zero hardcoded workspace business crate literals.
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

_THIS_FILE = Path(__file__).resolve()
_GOV_DIR = _THIS_FILE.parents[1]
_SCRIPTS_DIR = _THIS_FILE.parents[2]
for _sys_entry in (str(_GOV_DIR), str(_SCRIPTS_DIR)):
    if _sys_entry not in sys.path:
        sys.path.insert(0, _sys_entry)

from ci_launcher.oasis7_ci_launcher import resolve_or_bootstrap_binary  # noqa: E402
from ci_shadow.shadow_parity import (  # noqa: E402
    ShadowParityError,
    _compute_monotonic_rings,
    _ensure_non_symlink_dir,
    _ensure_regular_non_symlink_file,
    _ensure_repo_rel_file,
    _extract_validated_split_from,
    _is_safe_rel_path,
    _resolve_cargo_dep_names,
    _toml_quote,
    _toml_str_list,
    bootstrap_real_oasis7_ci,
    build_live_shadow_workspace_capabilities,
)

_RING_LABELS: tuple[str, str, str, str] = ("L0", "L1", "L2", "L3")
_DEFAULT_REQUIRED_LANES: tuple[str, str] = ("clippy-strict", "unit-tests")
_MAX_BLOB_BYTES = 1_048_576


def _run_git(repo_root: Path, *args: str) -> subprocess.CompletedProcess[bytes]:
    return subprocess.run(
        ["git", "-C", str(repo_root), *args],
        capture_output=True,
        check=False,
        timeout=30.0,
    )


def _read_git_regular_blob_text(repo_root: Path, git_rev: str, rel_path: str) -> str:
    if not _is_safe_rel_path(rel_path):
        raise ShadowParityError(f"unsafe relative path in git revision lookup: {rel_path!r}")
    ls_proc = _run_git(repo_root, "ls-tree", "-z", git_rev, "--", rel_path)
    if ls_proc.returncode != 0:
        err = ls_proc.stderr.decode("utf-8", errors="replace").strip()
        raise ShadowParityError(f"git ls-tree failed for {git_rev}:{rel_path}: {err}")
    entries = [entry for entry in ls_proc.stdout.split(b"\x00") if entry]
    if len(entries) != 1:
        raise ShadowParityError(f"missing or ambiguous regular blob {git_rev}:{rel_path}")
    header, sep, path_bytes = entries[0].partition(b"\t")
    if not sep or path_bytes != rel_path.encode("utf-8"):
        raise ShadowParityError(f"unexpected ls-tree path for {git_rev}:{rel_path}")
    parts = header.decode("ascii", errors="replace").split(" ")
    if len(parts) != 3 or parts[0] != "100644" or parts[1] != "blob":
        raise ShadowParityError(
            f"{git_rev}:{rel_path} must be a 100644 regular file blob (got {header.decode('ascii', 'replace')})"
        )
    blob_proc = _run_git(repo_root, "cat-file", "blob", parts[2])
    if blob_proc.returncode != 0:
        raise ShadowParityError(f"git cat-file failed for {git_rev}:{rel_path}")
    if b"\x00" in blob_proc.stdout or len(blob_proc.stdout) > _MAX_BLOB_BYTES:
        raise ShadowParityError(f"invalid or oversized manifest blob at {git_rev}:{rel_path}")
    try:
        return blob_proc.stdout.decode("utf-8", errors="strict")
    except UnicodeDecodeError as exc:
        raise ShadowParityError(f"non-UTF-8 manifest blob at {git_rev}:{rel_path}") from exc


def extract_trusted_baseline_graph_from_git_ref(
    repo_root: Path | str,
    policy_ref: str,
    *,
    default_required_lanes: Sequence[str] = _DEFAULT_REQUIRED_LANES,
) -> dict[str, Any]:
    """Build `baseline_graph.toml` directly from trusted `policy_ref` git objects without checkout."""
    root = _ensure_non_symlink_dir(repo_root, "repo_root")
    if not isinstance(policy_ref, str) or not policy_ref.strip():
        raise ShadowParityError("policy_ref must be a non-empty git revision")
    rev_proc = _run_git(root, "rev-parse", "--verify", f"{policy_ref.strip()}^{{commit}}")
    if rev_proc.returncode != 0:
        raise ShadowParityError(f"unresolvable trusted policy_ref commit: {policy_ref!r}")
    resolved_sha = rev_proc.stdout.decode("ascii", errors="replace").strip()

    root_toml_text = _read_git_regular_blob_text(root, resolved_sha, "Cargo.toml")
    root_toml = tomllib.loads(root_toml_text)
    ws_tbl = root_toml.get("workspace")
    if not isinstance(ws_tbl, Mapping):
        raise ShadowParityError(f"missing [workspace] table in {resolved_sha}:Cargo.toml")
    members = list(ws_tbl.get("members") or ())
    if not members:
        raise ShadowParityError(f"[workspace].members is empty in {resolved_sha}:Cargo.toml")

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
            raise ShadowParityError(f"unsafe [workspace].members path in {resolved_sha}: {rel_member!r}")
        m_text = _read_git_regular_blob_text(root, resolved_sha, f"{rel_member}/Cargo.toml")
        m_toml = tomllib.loads(m_text)
        pkg_tbl = m_toml.get("package")
        if not isinstance(pkg_tbl, Mapping) or not isinstance(pkg_tbl.get("name"), str):
            raise ShadowParityError(f"member {rel_member}/Cargo.toml missing [package].name at {resolved_sha}")
        pkg_name = pkg_tbl["name"]
        parsed_members[pkg_name] = m_toml

        meta_ci = (
            ((pkg_tbl.get("metadata") or {}).get("ci"))
            if isinstance(pkg_tbl.get("metadata"), Mapping)
            else None
        )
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

    rings_by_pkg, _ = _compute_monotonic_rings(
        sorted(ws_pkg_names),
        deps_by_pkg,
        pinned_rings=pinned_rings,
    )
    lanes = sorted({lane.strip() for lane in default_required_lanes if lane.strip()})
    if not lanes:
        raise ShadowParityError("default_required_lanes must not be empty")

    baseline_lines = [
        "schema_version = 1",
        f"policy_sha = {_toml_quote(resolved_sha)}",
        "retired_packages = []",
    ]
    for pkg_name in sorted(ws_pkg_names):
        ring_label = _RING_LABELS[rings_by_pkg[pkg_name]]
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
        else:
            pkg_caps = []
            pkg_forbidden = []
            pkg_lanes = lanes
            pkg_split_from = None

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
        "member_count": len(ws_pkg_names),
        "migrated_member_count": len(migrated_specs),
        "policy_sha": resolved_sha,
    }


def resolve_effective_reconcile_mode(
    repo_root: Path | str,
    requested_mode: str = "policy",
) -> str:
    """Resolve effective reconcile mode ('shadow' vs 'enforce') from CLI flag or ci/policy.toml."""
    if requested_mode in ("shadow", "enforce"):
        return requested_mode
    if requested_mode != "policy":
        raise ShadowParityError(f"unsupported reconcile mode: {requested_mode!r}")
    root = _ensure_non_symlink_dir(repo_root, "repo_root")
    policy_file = root / "ci" / "policy.toml"
    if not policy_file.exists():
        return "shadow"
    checked = _ensure_repo_rel_file(root, "ci/policy.toml", "ci/policy.toml")
    doc = tomllib.loads(checked.read_text(encoding="utf-8"))
    flags = doc.get("feature_flags")
    if isinstance(flags, Mapping) and flags.get("active_reconcile") is True:
        return "enforce"
    return "shadow"


def _resolve_oasis7_ci_binary(
    repo_root: Path,
    *,
    binary_path: Path | None = None,
    cache_root: Path | None = None,
    prebuilt_bin_dir: Path | None = Path("/opt/oasis7-ci"),
) -> Path:
    if binary_path is not None:
        return _ensure_regular_non_symlink_file(binary_path, "oasis7-ci binary")
    frozen_bundle = repo_root / "third_party" / "oasis7-ci"
    if (frozen_bundle / "RELEASE_MANIFEST.json").is_file():
        eff_cache = cache_root or (Path(tempfile.gettempdir()) / "oasis7-ci-reconcile-cache")
        try:
            res = resolve_or_bootstrap_binary(
                frozen_bundle,
                cache_root=eff_cache,
                prebuilt_bin_dir=prebuilt_bin_dir if (prebuilt_bin_dir and prebuilt_bin_dir.is_dir()) else None,
                max_bootstrap_seconds=30.0,
                verify_manifest_bin_sha=None,
            )
            return _ensure_regular_non_symlink_file(res.binary_path, "oasis7-ci binary")
        except Exception:
            pass
    _, boot_bin, _, _ = bootstrap_real_oasis7_ci(repo_root)
    return _ensure_regular_non_symlink_file(boot_bin, "oasis7-ci binary")


def run_git_ref_reconcile(
    repo_root: Path | str,
    *,
    policy_ref: str = "HEAD",
    candidate_root: Path | str | None = None,
    mode: str = "policy",
    binary_path: Path | None = None,
    cache_root: Path | None = None,
) -> dict[str, Any]:
    """Run trusted `policy_ref` -> candidate workspace `check-graph` & `reconcile`."""
    root = _ensure_non_symlink_dir(repo_root, "repo_root")
    cand_dir = _ensure_non_symlink_dir(candidate_root or root, "candidate_root")
    _ensure_repo_rel_file(cand_dir, "Cargo.toml", "candidate Cargo.toml")

    effective_mode = resolve_effective_reconcile_mode(root, mode)
    bin_file = _resolve_oasis7_ci_binary(root, binary_path=binary_path, cache_root=cache_root)
    trusted_base = extract_trusted_baseline_graph_from_git_ref(root, policy_ref)
    cand_caps = build_live_shadow_workspace_capabilities(cand_dir)

    with tempfile.TemporaryDirectory(prefix="oasis7-ci-gitref-rec-") as tmp_str:
        tmp_dir = Path(tmp_str)
        base_graph_path = tmp_dir / "trusted_baseline_graph.toml"
        cand_legacy_path = tmp_dir / "candidate_legacy_caps.toml"
        base_graph_path.write_text(trusted_base["baseline_graph_toml"], encoding="utf-8")
        cand_legacy_path.write_text(cand_caps["legacy_capabilities_toml"], encoding="utf-8")

        cg_proc = subprocess.run(
            [
                str(bin_file),
                "check-graph",
                "--workspace-manifest",
                str(cand_dir / "Cargo.toml"),
                "--legacy-capabilities",
                str(cand_legacy_path),
                "--json",
            ],
            capture_output=True,
            text=True,
            check=False,
            timeout=60.0,
        )
        if not cg_proc.stdout.strip():
            raise ShadowParityError(f"oasis7-ci check-graph failed without JSON output: {cg_proc.stderr}")
        cg_report = json.loads(cg_proc.stdout)

        rec_proc = subprocess.run(
            [
                str(bin_file),
                "reconcile",
                "--baseline-graph",
                str(base_graph_path),
                "--candidate-workspace",
                str(cand_dir / "Cargo.toml"),
                "--candidate-legacy-capabilities",
                str(cand_legacy_path),
                "--json",
            ],
            capture_output=True,
            text=True,
            check=False,
            timeout=60.0,
        )
        if not rec_proc.stdout.strip():
            raise ShadowParityError(f"oasis7-ci reconcile failed without JSON output: {rec_proc.stderr}")
        rec_report = json.loads(rec_proc.stdout)

    reconcile_passed = bool(cg_report.get("passed") is True and rec_report.get("passed") is True)
    blocking = effective_mode == "enforce" and not reconcile_passed

    return {
        "blocking": blocking,
        "candidate_member_count": cand_caps["member_count"],
        "candidate_migrated_member_count": cand_caps["migrated_member_count"],
        "check_graph": cg_report,
        "effective_mode": effective_mode,
        "passed": reconcile_passed,
        "policy_sha": trusted_base["policy_sha"],
        "reconcile": rec_report,
        "schema_version": 1,
    }


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo-root", type=Path, default=Path.cwd())
    parser.add_argument("--candidate-root", type=Path, default=None)
    parser.add_argument("--policy-ref", default="HEAD")
    parser.add_argument("--mode", choices=("policy", "shadow", "enforce"), default="policy")
    parser.add_argument("--binary-path", type=Path, default=None)
    parser.add_argument("--output", type=Path, default=None)
    args = parser.parse_args(list(argv) if argv is not None else None)

    report = run_git_ref_reconcile(
        args.repo_root,
        policy_ref=args.policy_ref,
        candidate_root=args.candidate_root,
        mode=args.mode,
        binary_path=args.binary_path,
    )
    encoded = json.dumps(report, sort_keys=True, indent=2) + "\n"
    if args.output is not None:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(encoded, encoding="utf-8")
    else:
        sys.stdout.write(encoded)
    return 1 if report["blocking"] else 0


if __name__ == "__main__":
    raise SystemExit(main())
