#!/usr/bin/env python3
"""Read-only reachability, transition-debt, and orphan-script analyzer (#8193).

Capabilities (100% Python 3.11+ stdlib core; optional external tools degrade to `skipped`):
1. Production vs test root Cargo reachability (`analyze_cargo_reachability`):
   - Separates shipping runtime/client/launcher/signer/WASM/ops-tool roots from
     test-only roots (`oasis7_dev_test_worker`, `scenario_test_runner`,
     `dev-dependencies`, `tests/`, `benches/`).
   - Automatically inspects standalone in-repo WASM extension manifests
     (`crates/oasis7_builtin_wasm_modules/*/Cargo.toml`) so external WASM SDK /
     ABI contracts, `build.rs`, `proc-macro`, and `cdylib` targets are protected
     from false-positive dead-crate classification.
2. Transition `#[allow(...dead_code...)]` audit (`scan_allow_dead_code`):
   - Separates conditional feature/cfg guards from `#<issue>`-bound transition
     items and flags `CLOSED` issue retention when offline `--closed-issues` or
     online `--check-github-issues` is supplied.
3. Zero-host orphan script audit (`scan_orphan_scripts`):
   - Scans `scripts/*` and `crates/oasis7_viewer/scripts/*` against workflows,
     manifests, `build.rs`, sibling scripts (excluding `ci-required-scope.json`
     path-mapping tables while honoring executed test entries), and active docs.
4. Optional native `rustc` & external tool wrappers (`run_optional_tools`):
   - `--rustc-diff-package <pkg>`, `--with-cargo-machete`, `--with-viewer-knip`
     (`crates/oasis7_viewer` only; `site/` is static HTML and never scanned with
     Knip). Missing binaries return `status: "skipped"` without failing.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tomllib
from pathlib import Path
from typing import Any


TEST_ROOT_PACKAGES = frozenset({"oasis7_dev_test_worker", "scenario_test_runner"})
ALLOW_DEAD_CODE_RE = re.compile(
    r"""#!?\[(?P<cfg_attr>cfg_attr\([^,]+,\s*)?allow\([^)]*\bdead_code\b[^)]*\)\)?\]"""
)
ISSUE_REF_RE = re.compile(r"(?<![A-Za-z0-9_])#(\d{2,7})\b")
PUB_ITEM_RE = re.compile(r"\bpub(?:\s*\([^)]*\))?\s+(?:async\s+|const\s+|unsafe\s+)*(?:fn|struct|enum|trait|type|const|static|mod|use)\b")
CONDITIONAL_HINT_RE = re.compile(
    r"(#\s*\[\s*cfg\b|--no-default-features|\btest_tier_full\b|\bwasm32\b|\bfeature\s*=)",
    re.IGNORECASE,
)
SCRIPT_SUFFIXES = (".sh", ".py", ".mjs", ".js")


class ReachabilityAuditError(RuntimeError):
    """Raised when repository or metadata inputs cannot be read reliably."""


def is_historical_doc_path(rel_path: str) -> bool:
    norm = rel_path.strip("/")
    if norm.startswith(("doc/devlog/", "third_party/", "vendor/")):
        return True
    parts = norm.split("/")
    return "archive" in parts or "evidence" in parts


def _extract_toml_deps(manifest: dict[str, Any]) -> tuple[set[str], set[str], set[str]]:
    normal: set[str] = set()
    build: set[str] = set()
    dev: set[str] = set()

    def collect(tbl: Any, dest: set[str]) -> None:
        if not isinstance(tbl, dict):
            return
        for alias, spec in tbl.items():
            if isinstance(spec, dict) and isinstance(spec.get("package"), str):
                dest.add(spec["package"])
            else:
                dest.add(alias)

    collect(manifest.get("dependencies"), normal)
    collect(manifest.get("build-dependencies"), build)
    collect(manifest.get("dev-dependencies"), dev)
    targets = manifest.get("target")
    if isinstance(targets, dict):
        for _, target_cfg in targets.items():
            if isinstance(target_cfg, dict):
                collect(target_cfg.get("dependencies"), normal)
                collect(target_cfg.get("build-dependencies"), build)
                collect(target_cfg.get("dev-dependencies"), dev)
    return normal, build, dev


def _classify_package_targets(pkg_dir: Path, manifest: dict[str, Any]) -> dict[str, bool]:
    lib_tbl = manifest.get("lib") if isinstance(manifest.get("lib"), dict) else {}
    crate_types = lib_tbl.get("crate-type", []) if isinstance(lib_tbl.get("crate-type"), list) else []
    is_proc_macro = bool(lib_tbl.get("proc-macro")) or "proc-macro" in crate_types
    is_cdylib = "cdylib" in crate_types or "staticlib" in crate_types
    has_bin = (
        (pkg_dir / "src/main.rs").is_file()
        or (pkg_dir / "src/bin").is_dir()
        or bool(manifest.get("bin"))
    )
    has_build_rs = (pkg_dir / "build.rs").is_file() or isinstance(
        (manifest.get("package") or {}).get("build"), str
    )
    return {
        "has_bin": has_bin,
        "is_cdylib": is_cdylib,
        "is_proc_macro": is_proc_macro,
        "has_build_rs": has_build_rs,
    }


def _load_packages_from_cargo_metadata(metadata: dict[str, Any], repo_root: Path) -> dict[str, dict[str, Any]]:
    ws_members = set(metadata.get("workspace_members") or [])
    packages_raw = metadata.get("packages")
    if not isinstance(packages_raw, list):
        raise ReachabilityAuditError("Malformed cargo metadata JSON: missing `packages` list")
    packages: dict[str, dict[str, Any]] = {}
    for entry in packages_raw:
        if not isinstance(entry, dict):
            continue
        pkg_id = entry.get("id")
        if ws_members and pkg_id not in ws_members:
            continue
        name = entry.get("name")
        manifest_path_str = entry.get("manifest_path")
        if not isinstance(name, str) or not isinstance(manifest_path_str, str):
            continue
        manifest_path = Path(manifest_path_str).resolve()
        pkg_dir = manifest_path.parent
        try:
            rel_dir = pkg_dir.relative_to(repo_root.resolve()).as_posix()
        except ValueError:
            rel_dir = pkg_dir.as_posix()
        normal, build, dev = set(), set(), set()
        for dep in entry.get("dependencies") or []:
            if not isinstance(dep, dict) or not isinstance(dep.get("name"), str):
                continue
            kind = dep.get("kind")
            if kind == "dev":
                dev.add(dep["name"])
            elif kind == "build":
                build.add(dep["name"])
            else:
                normal.add(dep["name"])
        kinds = {
            k
            for t in (entry.get("targets") or [])
            if isinstance(t, dict)
            for k in (t.get("kind") or [])
            if isinstance(k, str)
        }
        packages[name] = {
            "name": name,
            "rel_dir": rel_dir,
            "normal_deps": normal,
            "build_deps": build,
            "dev_deps": dev,
            "has_bin": "bin" in kinds,
            "is_cdylib": bool(kinds & {"cdylib", "staticlib"}),
            "is_proc_macro": "proc-macro" in kinds,
            "has_build_rs": "custom-build" in kinds,
        }
    return packages


def _load_packages_from_manifests(repo_root: Path) -> dict[str, dict[str, Any]]:
    root_toml = repo_root / "Cargo.toml"
    if not root_toml.is_file():
        raise ReachabilityAuditError(f"Missing workspace Cargo.toml at {root_toml}")
    try:
        ws_data = tomllib.loads(root_toml.read_text(encoding="utf-8"))
    except (OSError, tomllib.TOMLDecodeError) as exc:
        raise ReachabilityAuditError(f"Failed to parse {root_toml}: {exc}") from exc

    members = (ws_data.get("workspace") or {}).get("members") or []
    excludes = set((ws_data.get("workspace") or {}).get("exclude") or [])
    packages: dict[str, dict[str, Any]] = {}
    for pattern in members:
        matched = sorted(repo_root.glob(pattern)) if any(c in pattern for c in "*?[") else [repo_root / pattern]
        for pkg_dir in matched:
            rel_dir = pkg_dir.relative_to(repo_root).as_posix()
            manifest_file = pkg_dir / "Cargo.toml"
            if rel_dir in excludes or not manifest_file.is_file():
                continue
            try:
                manifest = tomllib.loads(manifest_file.read_text(encoding="utf-8"))
            except (OSError, tomllib.TOMLDecodeError) as exc:
                raise ReachabilityAuditError(f"Failed to parse {manifest_file}: {exc}") from exc
            pkg_name = (manifest.get("package") or {}).get("name")
            if not isinstance(pkg_name, str) or not pkg_name:
                continue
            normal, build, dev = _extract_toml_deps(manifest)
            flags = _classify_package_targets(pkg_dir, manifest)
            packages[pkg_name] = {
                "name": pkg_name,
                "rel_dir": rel_dir,
                "normal_deps": normal,
                "build_deps": build,
                "dev_deps": dev,
                **flags,
            }
    return packages


def _discover_standalone_wasm_extension_deps(repo_root: Path, ws_names: set[str]) -> dict[str, list[str]]:
    """Map workspace package -> standalone builtin WASM extension manifests that depend on it."""
    consumers: dict[str, list[str]] = {}
    wasm_root = repo_root / "crates/oasis7_builtin_wasm_modules"
    if not wasm_root.is_dir():
        return consumers
    for manifest_file in sorted(wasm_root.glob("*/Cargo.toml")):
        try:
            manifest = tomllib.loads(manifest_file.read_text(encoding="utf-8"))
        except (OSError, tomllib.TOMLDecodeError):
            continue
        normal, build, _ = _extract_toml_deps(manifest)
        rel = manifest_file.parent.relative_to(repo_root).as_posix()
        for dep in sorted((normal | build) & ws_names):
            consumers.setdefault(dep, []).append(rel)
    return consumers


def analyze_cargo_reachability(
    repo_root: Path,
    *,
    cargo_metadata_json: Path | None = None,
) -> dict[str, Any]:
    repo_root = repo_root.resolve()
    if cargo_metadata_json is not None:
        try:
            raw = json.loads(cargo_metadata_json.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError) as exc:
            raise ReachabilityAuditError(f"Failed to load cargo metadata JSON {cargo_metadata_json}: {exc}") from exc
        packages = _load_packages_from_cargo_metadata(raw, repo_root)
        source = "cargo_metadata_json"
    else:
        packages = _load_packages_from_manifests(repo_root)
        source = "workspace_manifests_tomllib"

    ws_names = set(packages.keys())
    wasm_extension_consumers = _discover_standalone_wasm_extension_deps(repo_root, ws_names)

    production_roots: set[str] = set()
    ops_tool_roots: set[str] = set()
    test_roots: set[str] = set()
    protected_special_targets: dict[str, list[str]] = {}

    for name, info in packages.items():
        reasons: list[str] = []
        if info["is_proc_macro"]:
            reasons.append("proc-macro")
        if info["is_cdylib"]:
            reasons.append("cdylib/wasm-or-ffi-entry")
        if info["has_build_rs"]:
            reasons.append("build.rs")
        if name in wasm_extension_consumers:
            reasons.append(f"standalone_wasm_sdk_contract ({len(wasm_extension_consumers[name])} modules)")
        if reasons:
            protected_special_targets[name] = reasons

        is_entry = info["has_bin"] or info["is_cdylib"] or info["is_proc_macro"]
        if name in TEST_ROOT_PACKAGES:
            test_roots.add(name)
        elif info["rel_dir"].startswith("tools/") or name.endswith("_tools"):
            if is_entry:
                ops_tool_roots.add(name)
        elif is_entry:
            production_roots.add(name)

    def bfs_closure(seed_roots: set[str], include_dev: bool = False) -> set[str]:
        visited = set(seed_roots)
        stack = list(seed_roots)
        while stack:
            cur = stack.pop()
            info = packages.get(cur)
            if not info:
                continue
            edges = (info["normal_deps"] | info["build_deps"]) & ws_names
            if include_dev:
                edges = edges | (info["dev_deps"] & ws_names)
            for nxt in edges:
                if nxt not in visited:
                    visited.add(nxt)
                    stack.append(nxt)
        return visited

    prod_and_ops_closure = bfs_closure(production_roots | ops_tool_roots, include_dev=False)
    wasm_sdk_closure = bfs_closure(set(wasm_extension_consumers.keys()), include_dev=False)
    shipping_closure = prod_and_ops_closure | wasm_sdk_closure
    full_with_test_closure = bfs_closure(shipping_closure | test_roots, include_dev=True)

    protected_wasm_sdk_only = sorted(wasm_sdk_closure - prod_and_ops_closure)
    test_only_workspace_packages = sorted((full_with_test_closure - shipping_closure))
    unreached_workspace_packages = sorted(ws_names - full_with_test_closure)

    ext_prod: set[str] = set()
    ext_dev: set[str] = set()
    for name, info in packages.items():
        if name in shipping_closure:
            ext_prod |= (info["normal_deps"] | info["build_deps"]) - ws_names
        else:
            ext_dev |= (info["normal_deps"] | info["build_deps"]) - ws_names
        ext_dev |= info["dev_deps"] - ws_names

    return {
        "metadata_source": source,
        "workspace_package_count": len(packages),
        "production_roots": sorted(production_roots),
        "ops_tool_roots": sorted(ops_tool_roots),
        "test_only_roots": sorted(test_roots),
        "protected_wasm_sdk_packages": protected_wasm_sdk_only,
        "protected_special_targets": {k: protected_special_targets[k] for k in sorted(protected_special_targets)},
        "test_only_workspace_packages": test_only_workspace_packages,
        "unreached_workspace_packages": unreached_workspace_packages,
        "dev_only_external_dependencies": sorted(ext_dev - ext_prod),
    }


def _query_github_issue_states(repo_root: Path, issue_numbers: set[str]) -> dict[str, str]:
    states: dict[str, str] = {}
    if not issue_numbers or shutil.which("gh") is None:
        return states
    for num in sorted(issue_numbers, key=int):
        res = subprocess.run(
            ["gh", "issue", "view", num, "--json", "state", "-q", ".state"],
            cwd=str(repo_root),
            capture_output=True,
            text=True,
            check=False,
        )
        if res.returncode == 0 and res.stdout.strip() in ("OPEN", "CLOSED"):
            states[num] = res.stdout.strip()
    return states


def _is_test_rust_path(rel_path: str) -> bool:
    parts = Path(rel_path).parts
    name = Path(rel_path).name
    if any(seg in parts for seg in ("tests", "benches", "examples")):
        return True
    return name.endswith(("_test.rs", "_tests.rs")) or name.startswith("tests_")


def scan_allow_dead_code(
    repo_root: Path,
    *,
    closed_issues: set[str] | None = None,
    open_issues: set[str] | None = None,
    check_github_issues: bool = False,
) -> dict[str, Any]:
    repo_root = repo_root.resolve()
    closed_set = {str(x).lstrip("#") for x in (closed_issues or set())}
    open_set = {str(x).lstrip("#") for x in (open_issues or set())}

    raw_hits: list[dict[str, Any]] = []
    referenced_issues: set[str] = set()

    search_roots = [repo_root / "crates", repo_root / "tools"]
    rs_files: list[Path] = []
    for sroot in search_roots:
        if sroot.is_dir():
            rs_files.extend(sorted(sroot.rglob("*.rs")))

    for rs_file in rs_files:
        rel = rs_file.relative_to(repo_root).as_posix()
        if _is_test_rust_path(rel):
            continue
        try:
            lines = rs_file.read_text(encoding="utf-8", errors="replace").splitlines()
        except OSError:
            continue
        for idx, line in enumerate(lines, start=1):
            m = ALLOW_DEAD_CODE_RE.search(line)
            if not m:
                continue
            prev_line = lines[idx - 2] if idx >= 2 else ""
            next_line = lines[idx] if idx < len(lines) else ""
            context = f"{prev_line}\n{line}"
            issues = sorted(set(ISSUE_REF_RE.findall(context)), key=int)
            referenced_issues.update(issues)
            is_conditional = bool(m.group("cfg_attr")) or bool(CONDITIONAL_HINT_RE.search(context))
            is_pub_item = bool(PUB_ITEM_RE.search(line) or PUB_ITEM_RE.search(next_line))
            raw_hits.append(
                {
                    "path": rel,
                    "line": idx,
                    "issues": [f"#{n}" for n in issues],
                    "raw_issue_nums": issues,
                    "is_conditional_cfg": is_conditional,
                    "item_visibility": "pub" if is_pub_item else "private_or_field",
                    "snippet": line.strip(),
                }
            )

    if check_github_issues:
        unknown_nums = referenced_issues - closed_set - open_set
        queried = _query_github_issue_states(repo_root, unknown_nums)
        for num, st in queried.items():
            if st == "CLOSED":
                closed_set.add(num)
            elif st == "OPEN":
                open_set.add(num)

    categorized: dict[str, list[dict[str, Any]]] = {
        "transition_issue_closed": [],
        "transition_issue_open": [],
        "transition_issue_unverified": [],
        "protected_conditional_cfg": [],
        "untracked_allow_dead_code": [],
    }
    for hit in raw_hits:
        nums = hit.pop("raw_issue_nums")
        if hit["is_conditional_cfg"]:
            hit["classification"] = "protected_conditional_cfg"
            categorized["protected_conditional_cfg"].append(hit)
        elif nums:
            if all(n in closed_set for n in nums):
                hit["classification"] = "transition_issue_closed"
                categorized["transition_issue_closed"].append(hit)
            elif any(n in open_set for n in nums):
                hit["classification"] = "transition_issue_open"
                categorized["transition_issue_open"].append(hit)
            else:
                hit["classification"] = "transition_issue_unverified"
                categorized["transition_issue_unverified"].append(hit)
        else:
            hit["classification"] = "untracked_allow_dead_code"
            categorized["untracked_allow_dead_code"].append(hit)

    return {
        "total_non_test_allow_dead_code": len(raw_hits),
        "counts": {k: len(v) for k, v in categorized.items()},
        **categorized,
    }


def _extract_executed_scripts_from_ci_scope(scope_file: Path) -> set[str]:
    """Extract scripts actually executed by CI contracts (excluding path_groups ownership keys)."""
    executed: set[str] = set()
    if not scope_file.is_file():
        return executed
    try:
        data = json.loads(scope_file.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError):
        return executed
    if not isinstance(data, dict):
        return executed
    for key, val in data.items():
        if key in ("path_groups", "glob_groups"):
            continue
        blob = json.dumps(val, ensure_ascii=False)
        for m in re.finditer(r"[A-Za-z0-9_./-]+\.(?:sh|py|mjs|js)\b", blob):
            executed.add(Path(m.group(0)).name)
    return executed


def scan_orphan_scripts(repo_root: Path) -> dict[str, Any]:
    repo_root = repo_root.resolve()
    candidates: list[Path] = []
    for script_dir in (repo_root / "scripts", repo_root / "crates/oasis7_viewer/scripts"):
        if script_dir.is_dir():
            for child in sorted(script_dir.iterdir()):
                if child.is_file() and child.suffix in SCRIPT_SUFFIXES:
                    candidates.append(child)

    res = subprocess.run(
        ["git", "-C", str(repo_root), "ls-files"],
        capture_output=True,
        text=True,
        check=False,
    )
    if res.returncode == 0:
        tracked_files = [line for line in res.stdout.splitlines() if line]
    else:
        tracked_files = [
            p.relative_to(repo_root).as_posix()
            for p in repo_root.rglob("*")
            if p.is_file() and ".git" not in p.parts
        ]

    code_haystacks: list[tuple[str, str]] = []
    doc_haystacks: list[tuple[str, str]] = []
    scope_executed_names = _extract_executed_scripts_from_ci_scope(
        repo_root / "scripts/ci-required-scope.json"
    )

    for rel in tracked_files:
        if rel == "scripts/ci-required-scope.json" or is_historical_doc_path(rel):
            continue
        p = repo_root / rel
        if not p.is_file():
            continue
        if (
            rel.startswith((".github/", "scripts/", "crates/oasis7_viewer/"))
            or rel == "Cargo.toml"
            or p.name in ("Cargo.toml", "package.json", "build.rs")
        ):
            if p.suffix in (".yml", ".yaml", ".sh", ".py", ".mjs", ".js", ".toml", ".json", ".rs", ".html"):
                try:
                    code_haystacks.append((rel, p.read_text(encoding="utf-8", errors="replace")))
                except OSError:
                    pass
        elif rel.startswith(("doc/", ".agents/")) or rel in ("AGENTS.md", "testing-manual.md", "README.md"):
            if p.suffix == ".md":
                try:
                    doc_haystacks.append((rel, p.read_text(encoding="utf-8", errors="replace")))
                except OSError:
                    pass

    zero_host_orphans: list[dict[str, Any]] = []
    doc_only_entrypoints: list[dict[str, Any]] = []
    for script_path in candidates:
        rel_script = script_path.relative_to(repo_root).as_posix()
        name = script_path.name
        stem_glob = script_path.stem + "*"
        code_refs = [
            rel
            for rel, content in code_haystacks
            if rel != rel_script and (name in content or stem_glob in content)
        ]
        if name in scope_executed_names:
            code_refs.append("scripts/ci-required-scope.json#executed_contracts")
        doc_refs = [rel for rel, content in doc_haystacks if name in content]
        if not code_refs and not doc_refs:
            zero_host_orphans.append(
                {
                    "path": rel_script,
                    "code_ref_count": 0,
                    "active_doc_ref_count": 0,
                }
            )
        elif not code_refs and doc_refs:
            doc_only_entrypoints.append(
                {
                    "path": rel_script,
                    "code_ref_count": 0,
                    "active_doc_ref_count": len(doc_refs),
                    "sample_docs": doc_refs[:5],
                }
            )

    return {
        "scanned_script_count": len(candidates),
        "zero_host_orphan_candidates": zero_host_orphans,
        "manual_doc_only_entrypoints": doc_only_entrypoints,
    }


def _collect_rustc_dead_code_spans(repo_root: Path, package: str, extra_args: list[str]) -> tuple[int, set[str], str]:
    env = dict(os.environ, CARGO_TERM_COLOR="never")
    env.pop("RUSTC_WRAPPER", None)
    cmd = ["cargo", "check", "-p", package, *extra_args, "--message-format=json"]
    res = subprocess.run(cmd, cwd=str(repo_root), env=env, capture_output=True, text=True, check=False)
    if res.returncode != 0 and "toolchain" in res.stderr and "RUSTUP_TOOLCHAIN" not in env:
        env["RUSTUP_TOOLCHAIN"] = "stable"
        res = subprocess.run(cmd, cwd=str(repo_root), env=env, capture_output=True, text=True, check=False)
    spans: set[str] = set()
    for line in res.stdout.splitlines():
        if not line.startswith("{"):
            continue
        try:
            msg = json.loads(line)
        except json.JSONDecodeError:
            continue
        if msg.get("reason") != "compiler-message":
            continue
        diag = msg.get("message") or {}
        code = (diag.get("code") or {}).get("code")
        if code != "dead_code":
            continue
        for sp in diag.get("spans") or []:
            if sp.get("is_primary"):
                spans.add(f"{sp.get('file_name')}:{sp.get('line_start')}: {diag.get('message')}")
    return res.returncode, spans, res.stderr.strip()


OPTIONAL_TOOL_PREFLIGHT_COMMANDS: dict[str, str] = {
    "rustc_target_diff": "cargo --version",
    "cargo_machete": "cargo machete --version",
    "viewer_knip": "npx --no-install --prefix crates/oasis7_viewer knip --version",
}


def summarize_optional_tools(optional_tools: dict[str, Any]) -> dict[str, Any]:
    executed = sorted(k for k, v in optional_tools.items() if v.get("status") == "completed")
    skipped = sorted(k for k, v in optional_tools.items() if v.get("status") == "skipped")
    not_requested = sorted(k for k, v in optional_tools.items() if v.get("status") == "not_requested")
    preflight_commands = {
        k: str(optional_tools[k].get("preflight_check_command") or OPTIONAL_TOOL_PREFLIGHT_COMMANDS[k])
        for k in skipped
        if optional_tools[k].get("preflight_check_command") or k in OPTIONAL_TOOL_PREFLIGHT_COMMANDS
    }
    return {
        "executed": executed,
        "skipped": skipped,
        "not_requested": not_requested,
        "executed_count": len(executed),
        "skipped_count": len(skipped),
        "not_requested_count": len(not_requested),
        "requested_count": len(executed) + len(skipped),
        "preflight_commands": preflight_commands,
    }


def run_optional_tools(
    repo_root: Path,
    *,
    rustc_diff_package: str | None = None,
    with_cargo_machete: bool = False,
    with_viewer_knip: bool = False,
    which_fn: Any = shutil.which,
) -> dict[str, Any]:
    repo_root = repo_root.resolve()
    results: dict[str, Any] = {}

    if rustc_diff_package:
        if which_fn("cargo") is None:
            results["rustc_target_diff"] = {
                "status": "skipped",
                "reason": "`cargo` binary not found in PATH",
                "preflight_check_command": OPTIONAL_TOOL_PREFLIGHT_COMMANDS["rustc_target_diff"],
            }
        else:
            rc_prod, prod_warns, err_prod = _collect_rustc_dead_code_spans(
                repo_root, rustc_diff_package, ["--lib", "--bins"]
            )
            rc_test, test_warns, err_test = _collect_rustc_dead_code_spans(
                repo_root, rustc_diff_package, ["--tests"]
            )
            if rc_prod != 0 or rc_test != 0:
                results["rustc_target_diff"] = {
                    "status": "skipped",
                    "package": rustc_diff_package,
                    "reason": f"cargo check exited non-zero (prod={rc_prod}, tests={rc_test}): {err_prod or err_test}",
                    "preflight_check_command": OPTIONAL_TOOL_PREFLIGHT_COMMANDS["rustc_target_diff"],
                }
            else:
                results["rustc_target_diff"] = {
                    "status": "completed",
                    "package": rustc_diff_package,
                    "prod_only_dead_code_warnings": sorted(prod_warns - test_warns),
                    "both_targets_dead_code_warnings": sorted(prod_warns & test_warns),
                }
    else:
        results["rustc_target_diff"] = {"status": "not_requested"}

    if with_cargo_machete:
        machete_bin = which_fn("cargo-machete")
        if machete_bin is None:
            results["cargo_machete"] = {
                "status": "skipped",
                "reason": "optional external tool `cargo-machete` is not installed locally",
                "preflight_check_command": OPTIONAL_TOOL_PREFLIGHT_COMMANDS["cargo_machete"],
            }
        else:
            res = subprocess.run(
                [machete_bin, str(repo_root)],
                cwd=str(repo_root),
                capture_output=True,
                text=True,
                check=False,
            )
            results["cargo_machete"] = {
                "status": "completed",
                "exit_code": res.returncode,
                "output_lines": [ln for ln in res.stdout.splitlines() if ln.strip()][:80],
            }
    else:
        results["cargo_machete"] = {"status": "not_requested"}

    if with_viewer_knip:
        viewer_dir = repo_root / "crates/oasis7_viewer"
        knip_bin = viewer_dir / "node_modules/.bin/knip"
        local_knip = str(knip_bin) if knip_bin.is_file() else which_fn("knip")
        if not (viewer_dir / "package.json").is_file():
            results["viewer_knip"] = {
                "status": "skipped",
                "scope": "crates/oasis7_viewer",
                "excluded_static_dirs": ["site/"],
                "reason": "`crates/oasis7_viewer/package.json` not found",
                "preflight_check_command": OPTIONAL_TOOL_PREFLIGHT_COMMANDS["viewer_knip"],
            }
        elif local_knip is None:
            results["viewer_knip"] = {
                "status": "skipped",
                "scope": "crates/oasis7_viewer",
                "excluded_static_dirs": ["site/"],
                "entrypoints": [
                    "viewer.html",
                    "vite.software-safe.config.mjs",
                    "vitest.config.mjs",
                ],
                "reason": "optional external tool `knip` is not installed locally (never auto-downloading in offline/CI mode)",
                "preflight_check_command": OPTIONAL_TOOL_PREFLIGHT_COMMANDS["viewer_knip"],
            }
        else:
            res = subprocess.run(
                [local_knip, "--no-exit-code"],
                cwd=str(viewer_dir),
                capture_output=True,
                text=True,
                check=False,
            )
            results["viewer_knip"] = {
                "status": "completed",
                "scope": "crates/oasis7_viewer",
                "excluded_static_dirs": ["site/"],
                "exit_code": res.returncode,
                "output_lines": [ln for ln in res.stdout.splitlines() if ln.strip()][:80],
            }
    else:
        results["viewer_knip"] = {
            "status": "not_requested",
            "scope": "crates/oasis7_viewer",
            "excluded_static_dirs": ["site/"],
        }

    return results


def build_reachability_report(
    repo_root: Path,
    *,
    cargo_metadata_json: Path | None = None,
    closed_issues: set[str] | None = None,
    open_issues: set[str] | None = None,
    check_github_issues: bool = False,
    rustc_diff_package: str | None = None,
    with_cargo_machete: bool = False,
    with_viewer_knip: bool = False,
) -> dict[str, Any]:
    if not repo_root.is_dir():
        raise ReachabilityAuditError(f"Repository root does not exist: {repo_root}")
    cargo_reachability = analyze_cargo_reachability(
        repo_root, cargo_metadata_json=cargo_metadata_json
    )
    allow_dead_code = scan_allow_dead_code(
        repo_root,
        closed_issues=closed_issues,
        open_issues=open_issues,
        check_github_issues=check_github_issues,
    )
    orphan_scripts = scan_orphan_scripts(repo_root)
    optional_tools = run_optional_tools(
        repo_root,
        rustc_diff_package=rustc_diff_package,
        with_cargo_machete=with_cargo_machete,
        with_viewer_knip=with_viewer_knip,
    )
    return {
        "cargo_reachability": cargo_reachability,
        "allow_dead_code_audit": allow_dead_code,
        "orphan_scripts_audit": orphan_scripts,
        "optional_tools": optional_tools,
        "optional_tools_summary": summarize_optional_tools(optional_tools),
    }


def _render_text_report(report: dict[str, Any]) -> str:
    cr = report["cargo_reachability"]
    ad = report["allow_dead_code_audit"]
    os_rep = report["orphan_scripts_audit"]
    opt = report["optional_tools"]
    opt_summary = report.get("optional_tools_summary") or summarize_optional_tools(opt)
    lines = [
        "=== Governance Reachability & Transition Debt Report (Read-Only) ===",
        (
            f"Optional tools status  : executed={opt_summary['executed_count']}, "
            f"skipped={opt_summary['skipped_count']}, not_requested={opt_summary['not_requested_count']} "
            f"(executed={','.join(opt_summary['executed']) or '(none)'}; "
            f"skipped={','.join(opt_summary['skipped']) or '(none)'})"
        ),
    ]
    if opt_summary["preflight_commands"]:
        hints = "; ".join(
            f"{name}: `{cmd}`" for name, cmd in opt_summary["preflight_commands"].items()
        )
        lines.append(f"Tool preflight checks  : {hints}")
    lines.extend(
        [
            f"Workspace packages     : {cr['workspace_package_count']} (source: {cr['metadata_source']})",
            f"Production roots       : {', '.join(cr['production_roots']) or '(none)'}",
            f"Ops/tool roots         : {', '.join(cr['ops_tool_roots']) or '(none)'}",
            f"Test-only roots        : {', '.join(cr['test_only_roots']) or '(none)'}",
            f"Protected WASM SDKs    : {', '.join(cr['protected_wasm_sdk_packages']) or '(none)'}",
            f"Test-only ws crates    : {', '.join(cr['test_only_workspace_packages']) or '(none)'}",
            f"Unreached ws crates    : {', '.join(cr['unreached_workspace_packages']) or '(none)'}",
            f"Dev-only external deps : {', '.join(cr['dev_only_external_dependencies']) or '(none)'}",
            f"allow(dead_code) counts: {json.dumps(ad['counts'], ensure_ascii=False)}",
        ]
    )
    if ad["transition_issue_closed"]:
        lines.append("Closed-issue transition allow(dead_code) candidates:")
        for item in ad["transition_issue_closed"]:
            lines.append(
                f"  - {item['path']}:{item['line']} ({','.join(item['issues'])}, {item['item_visibility']}): {item['snippet']}"
            )
    if os_rep["zero_host_orphan_candidates"]:
        lines.append("Zero-host orphan script candidates:")
        for item in os_rep["zero_host_orphan_candidates"]:
            lines.append(f"  - {item['path']}")
    lines.append(
        "Optional tools         : "
        + ", ".join(f"{k}={v.get('status')}" for k, v in opt.items())
    )
    return "\n".join(lines)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Read-only production/test reachability, closed-issue allow(dead_code), and orphan-script analyzer."
    )
    parser.add_argument("--repo-root", default=".", help="Repository root directory")
    parser.add_argument(
        "--cargo-metadata-json",
        default=None,
        help="Optional pre-captured `cargo metadata --format-version 1` JSON file",
    )
    parser.add_argument(
        "--closed-issues",
        default="",
        help="Optional comma-separated issue numbers known to be CLOSED (for offline mode)",
    )
    parser.add_argument(
        "--open-issues",
        default="",
        help="Optional comma-separated issue numbers known to be OPEN (for offline mode)",
    )
    parser.add_argument(
        "--check-github-issues",
        action="store_true",
        help="Query `gh issue view` for `#[allow(dead_code)]` referenced issue numbers",
    )
    parser.add_argument(
        "--rustc-diff-package",
        default=None,
        help="Optional workspace package to compare `cargo check --lib --bins` vs `--tests` dead_code diagnostics",
    )
    parser.add_argument(
        "--with-cargo-machete",
        action="store_true",
        help="Optionally invoke `cargo-machete` if installed locally (degrades to `skipped` if missing)",
    )
    parser.add_argument(
        "--with-viewer-knip",
        action="store_true",
        help="Optionally invoke local `knip` under `crates/oasis7_viewer` (`site/` static HTML is excluded; degrades to `skipped` if missing)",
    )
    parser.add_argument(
        "--format",
        choices=("text", "json"),
        default="text",
        help="Output format (default: text)",
    )
    args = parser.parse_args(argv)

    closed = {tok.strip() for tok in args.closed_issues.split(",") if tok.strip()}
    opened = {tok.strip() for tok in args.open_issues.split(",") if tok.strip()}
    meta_json = Path(args.cargo_metadata_json) if args.cargo_metadata_json else None

    try:
        report = build_reachability_report(
            Path(args.repo_root),
            cargo_metadata_json=meta_json,
            closed_issues=closed,
            open_issues=opened,
            check_github_issues=args.check_github_issues,
            rustc_diff_package=args.rustc_diff_package,
            with_cargo_machete=args.with_cargo_machete,
            with_viewer_knip=args.with_viewer_knip,
        )
    except ReachabilityAuditError as exc:
        print(f"check-governance-hygiene-reachability: ERROR: {exc}", file=sys.stderr)
        return 2

    if args.format == "json":
        print(json.dumps(report, ensure_ascii=False, indent=2))
    else:
        print(_render_text_report(report))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
