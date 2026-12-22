#!/usr/bin/env python3
"""Deterministic, zero-false-positive single-tree `git diff` hygiene checks (#8195).

Enforces baseline single-tree diff rules (paired with `check-rust-hygiene.py`
in `rust_baseline`):
1. Active `.md` newly added lines (`+` in `git diff merge_base..head`, or
   against the live worktree when `OASIS7_LOCAL_CHECK=1`) must not introduce
   broken backticked explicit repo paths (`crates/*`, `scripts/*`, `tools/*`,
   `.github/workflows/*.yml`) or missing `cargo ... -p <pkg>` workspace packages.
   Active Markdown also must not reference paths removed by the diff.
2. Newly added, copied, renamed, or modified files (`--diff-filter=ACMR
   --no-renames -z` from `merge_base..head`, plus local staged/untracked
   additions when `OASIS7_LOCAL_CHECK=1`) must not commit runtime scratch files:
   - `.pm/**` transient runtime receipts/tasks/scratch (preserving `.pm/README.md`
     and `.pm/.gitignore` maintenance edits),
   - `.codex/**` runtime session/cache/subagent files (preserving only
     `.codex/config.toml`),
   - `session.meta` (`**/session.meta`),
   - unmanaged `*.log` files (excluding `third_party/` and `vendor/`).
3. Newly added/modified lines in non-test `scripts/**/*.sh` must not invoke
   `cargo` or `oasis7_cargo_dev` against nonexistent `-p <pkg>` workspace
   packages (`SCRIPT_MISSING_CARGO_PACKAGE`) or dead static `cargo test` filter
   symbols (`SCRIPT_MISSING_CARGO_TEST_FILTER`).
4. When `Cargo.toml`, `crates/*/Cargo.toml`, or `.github/workflows/rust.yml`
   changes, `PY_WINDOWS_CLIENT_SELECT` in `.github/workflows/rust.yml` must
   cover the actual Windows (`x86_64-pc-windows-msvc`) workspace Cargo closure
   (`WINDOWS_CLIENT_CLOSURE_DRIFT`).

All findings follow `path:line | rule_id | single-step fix`. Invalid Git
revisions, unrelated histories, or unreadable repository inputs exit with code
`2` (never silent green).
"""

from __future__ import annotations

import argparse
import ast
import fnmatch
import importlib.util
import os
import posixpath
import re
import shlex
import subprocess
import sys
import textwrap
import time
import tomllib
from pathlib import Path
from typing import Any


ALLOWED_PM_MAINTENANCE_PATHS = frozenset({".pm/README.md", ".pm/.gitignore"})
ALLOWED_CODEX_CONFIG_RE = re.compile(r"^\.codex/config\.toml$")

SCRIPT_CARGO_PKG_RE = re.compile(
    r"\b(?:cargo|oasis7_cargo_dev)\s+(?:test|check|build|run|clippy|bench)\b[^\n#]*?\s(?:-p|--package)\s+([A-Za-z0-9_-]+)"
)
SCRIPT_CARGO_TEST_RE = re.compile(r"\b(?:cargo|oasis7_cargo_dev)\s+test\b(.*)$")
CARGO_FLAGS_WITH_VALUE = frozenset(
    {
        "-p",
        "--package",
        "--features",
        "--bin",
        "--test",
        "--bench",
        "--example",
        "--target",
        "--target-dir",
        "--manifest-path",
        "--profile",
        "-j",
        "--jobs",
        "--color",
        "--message-format",
        "-F",
        "-Z",
        "--config",
    }
)
RUST_MOD_DECL_RE = re.compile(r"\bmod\s+(?:r#)?([A-Za-z_][A-Za-z0-9_]*)\b")
RUST_FN_DECL_RE = re.compile(r"\bfn\s+(?:r#)?([A-Za-z_][A-Za-z0-9_]*)\b")
WINDOWS_CLIENT_ROOT_PACKAGES = ("oasis7_client_storage", "oasis7_game_client", "oasis7_client_cli")
WINDOWS_KV = {
    "target_os": frozenset({"windows"}),
    "target_family": frozenset({"windows"}),
    "target_arch": frozenset({"x86_64"}),
    "target_env": frozenset({"msvc"}),
    "target_vendor": frozenset({"pc"}),
    "target_endian": frozenset({"little"}),
    "target_pointer_width": frozenset({"64"}),
}
WINDOWS_FLAGS = {"windows": True, "unix": False}


class GovernanceHygieneError(RuntimeError):
    """Raised when git diff or sibling checker inputs fail to execute."""


def _load_impact_module(scripts_dir: Path):
    impact_path = scripts_dir / "check-governance-hygiene-impact.py"
    if not impact_path.is_file():
        raise GovernanceHygieneError(f"Required sibling module missing: {impact_path}")
    spec = importlib.util.spec_from_file_location("check_governance_hygiene_impact", impact_path)
    if spec is None or spec.loader is None:
        raise GovernanceHygieneError(f"Unable to load module spec from {impact_path}")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def _verify_commit_ref(repo_root: Path, rev: str) -> str:
    res = subprocess.run(
        ["git", "-C", str(repo_root), "rev-parse", "--verify", f"{rev}^{{commit}}"],
        capture_output=True,
        text=True,
        check=False,
    )
    if res.returncode != 0:
        raise GovernanceHygieneError(f"Invalid git revision `{rev}`: {res.stderr.strip()}")
    return res.stdout.strip()


def _resolve_merge_base(repo_root: Path, base: str, head: str) -> str:
    _verify_commit_ref(repo_root, base)
    _verify_commit_ref(repo_root, head)
    res = subprocess.run(
        ["git", "-C", str(repo_root), "merge-base", base, head],
        capture_output=True,
        text=True,
        check=False,
    )
    if res.returncode != 0 or not res.stdout.strip():
        raise GovernanceHygieneError(
            f"Unable to resolve merge-base between `{base}` and `{head}`: {res.stderr.strip()}"
        )
    return res.stdout.strip()


def classify_runtime_scratch_path(rel_path: str) -> str | None:
    """Return single-step fix message if `rel_path` is a forbidden runtime scratch file."""
    norm = rel_path.replace("\\", "/").removeprefix("./")
    if not norm or norm.startswith(("third_party/", "vendor/")):
        return None
    parts = norm.split("/")
    name = parts[-1]

    if norm.startswith(".pm/"):
        if norm in ALLOWED_PM_MAINTENANCE_PATHS:
            return None
        return "Remove `.pm/` runtime receipt/task scratch from commit (retired PM runtime state must not enter Git)."

    if norm.startswith(".codex/"):
        if ALLOWED_CODEX_CONFIG_RE.fullmatch(norm):
            return None
        return "Remove `.codex/` runtime cache/session/subagent file from commit (only `.codex/config.toml` belongs in Git)."

    if name == "session.meta":
        return "Remove `session.meta` runtime session metadata before committing."

    if name.endswith(".log"):
        return "Remove unmanaged `*.log` runtime log file before committing (store transient logs under gitignored `output/` or `/tmp`)."

    return None


def _run_nul_paths(repo_root: Path, args: list[str]) -> set[str]:
    res = subprocess.run(
        ["git", "-C", str(repo_root), *args],
        capture_output=True,
        check=False,
    )
    if res.returncode != 0:
        err_txt = res.stderr.decode("utf-8", errors="replace").strip()
        raise GovernanceHygieneError(f"git {' '.join(args[:3])} failed ({res.returncode}): {err_txt}")
    return {
        entry.decode("utf-8", errors="surrogateescape")
        for entry in res.stdout.split(b"\0")
        if entry
    }


def _collect_candidate_changed_paths(
    repo_root: Path,
    merge_base: str,
    head: str,
    *,
    include_local_worktree: bool,
    include_deletions: bool = False,
) -> set[str]:
    diff_filter = "ACMRD" if include_deletions else "ACMR"
    candidate_paths = _run_nul_paths(
        repo_root,
        [
            "diff",
            "--name-only",
            f"--diff-filter={diff_filter}",
            "--no-renames",
            "-z",
            merge_base,
            head,
            "--",
        ],
    )
    if include_local_worktree:
        for extra_args in (
            ["diff", "--cached", "--name-only", f"--diff-filter={diff_filter}", "--no-renames", "-z", "--"],
            ["diff", "--name-only", f"--diff-filter={diff_filter}", "--no-renames", "-z", "--"],
            ["ls-files", "--others", "--exclude-standard", "-z"],
        ):
            candidate_paths.update(_run_nul_paths(repo_root, extra_args))
        if not include_deletions:
            candidate_paths = {
                rel
                for rel in candidate_paths
                if (repo_root / rel).exists() or (repo_root / rel).is_symlink()
            }
    return candidate_paths


def check_diff_runtime_scratch_files(
    repo_root: Path,
    base: str,
    head: str,
    *,
    include_local_worktree: bool = False,
) -> list[dict[str, Any]]:
    merge_base = _resolve_merge_base(repo_root, base, head)
    candidate_paths = _collect_candidate_changed_paths(
        repo_root,
        merge_base,
        head,
        include_local_worktree=include_local_worktree,
        include_deletions=False,
    )

    findings: list[dict[str, Any]] = []
    for rel in sorted(candidate_paths):
        fix = classify_runtime_scratch_path(rel)
        if fix is not None:
            findings.append(
                {
                    "path": rel,
                    "line": 1,
                    "rule_id": "REPO_RUNTIME_SCRATCH_FILE",
                    "fix": fix,
                }
            )
    return findings


def _make_tree_accessor(repo_root: Path, head_oid: str, *, include_local_worktree: bool):
    if include_local_worktree:
        tracked = _run_nul_paths(repo_root, ["ls-files", "-z"])
        others = _run_nul_paths(repo_root, ["ls-files", "--others", "--exclude-standard", "-z"])
        tree_paths = {
            rel
            for rel in (tracked | others)
            if (repo_root / rel).is_file() and not (repo_root / rel).is_symlink()
        }

        def _read_live(rel_path: str) -> str | None:
            p = repo_root / rel_path
            if p.is_symlink() or not p.is_file():
                return None
            return p.read_text(encoding="utf-8", errors="replace")

        return tree_paths, _read_live

    tree_paths = _run_nul_paths(repo_root, ["ls-tree", "-r", "--name-only", "-z", head_oid])

    def _read_commit_blob(rel_path: str) -> str | None:
        if rel_path not in tree_paths:
            return None
        res = subprocess.run(
            ["git", "-C", str(repo_root), "show", f"{head_oid}:{rel_path}"],
            capture_output=True,
            text=True,
            errors="replace",
            check=False,
        )
        return res.stdout if res.returncode == 0 else None

    return tree_paths, _read_commit_blob


def _load_tree_workspace_manifests(
    tree_paths: set[str],
    read_text,
) -> tuple[dict[str, tuple[str, dict[str, Any]]], dict[str, Any]]:
    """Return ({pkg_name: (rel_crate_dir, parsed_toml)}, ws_dependencies) from target tree."""
    root_raw = read_text("Cargo.toml")
    if not root_raw:
        return {}, {}
    try:
        root_toml = tomllib.loads(root_raw)
    except tomllib.TOMLDecodeError:
        return {}, {}

    ws = root_toml.get("workspace", {})
    ws_members = ws.get("members", [])
    ws_exclude = set(ws.get("exclude", []))
    ws_deps = ws.get("dependencies", {})

    manifest_candidates = sorted(
        p[:-11]
        for p in tree_paths
        if p.endswith("/Cargo.toml") and p != "Cargo.toml"
    )
    packages: dict[str, tuple[str, dict[str, Any]]] = {}
    for pattern in ws_members:
        if any(c in pattern for c in "*?["):
            matched_dirs = [d for d in manifest_candidates if fnmatch.fnmatchcase(d, pattern)]
        else:
            matched_dirs = [pattern] if f"{pattern}/Cargo.toml" in tree_paths else []
        for rel_dir in matched_dirs:
            if rel_dir in ws_exclude:
                continue
            raw_manifest = read_text(f"{rel_dir}/Cargo.toml")
            if not raw_manifest:
                continue
            try:
                pkg_toml = tomllib.loads(raw_manifest)
            except tomllib.TOMLDecodeError:
                continue
            pkg_name = pkg_toml.get("package", {}).get("name")
            if isinstance(pkg_name, str) and pkg_name:
                packages[pkg_name] = (rel_dir, pkg_toml)
    return packages, ws_deps if isinstance(ws_deps, dict) else {}


def _is_production_shell_script(rel_path: str) -> bool:
    norm = rel_path.replace("\\", "/").removeprefix("./")
    if not (norm.startswith("scripts/") and norm.endswith(".sh")):
        return False
    if norm.startswith("scripts/tests/") or "/tests/" in norm or norm.endswith(".test.sh"):
        return False
    return True


def _parse_cargo_test_invocation(tail: str) -> tuple[str | None, list[str], bool]:
    clause = re.split(r"(?:\|\||&&|[|;>])", tail)[0]
    try:
        tokens = shlex.split(clause)
    except ValueError:
        return None, [], False
    pkg: str | None = None
    filters: list[str] = []
    exact = False
    idx = 0
    after_double_dash = False
    while idx < len(tokens):
        tok = tokens[idx]
        if tok == "--":
            after_double_dash = True
            idx += 1
            continue
        if not after_double_dash:
            if tok in ("-p", "--package") and idx + 1 < len(tokens):
                pkg = tokens[idx + 1]
                idx += 2
                continue
            if tok in CARGO_FLAGS_WITH_VALUE:
                idx += 2
                continue
            if any(tok.startswith(flag + "=") for flag in CARGO_FLAGS_WITH_VALUE):
                idx += 1
                continue
            if tok.startswith("-"):
                idx += 1
                continue
            filters.append(tok)
        else:
            if tok == "--exact":
                exact = True
                idx += 1
                continue
            if tok in ("--skip", "--format", "-Z") and idx + 1 < len(tokens):
                idx += 2
                continue
            if tok.startswith("--test-threads"):
                idx += 2 if "=" not in tok else 1
                continue
            if tok.startswith("-"):
                idx += 1
                continue
            filters.append(tok)
        idx += 1
    return pkg, filters, exact


def check_diff_shell_script_cargo_targets(
    repo_root: Path,
    base: str,
    head: str,
    *,
    include_local_worktree: bool = False,
) -> list[dict[str, Any]]:
    merge_base = _resolve_merge_base(repo_root, base, head)
    diff_cmd = [
        "git",
        "-C",
        str(repo_root),
        "-c",
        "core.quotePath=false",
        "diff",
        "--unified=0",
        "--no-color",
        "--diff-filter=AMR",
        merge_base,
    ]
    if not include_local_worktree:
        diff_cmd.append(head)
    diff_cmd.extend(["--", ":(glob)scripts/**/*.sh"])
    res = subprocess.run(diff_cmd, capture_output=True, text=True, errors="surrogateescape", check=False)
    if res.returncode != 0:
        raise GovernanceHygieneError(f"git diff scripts/**/*.sh failed: {res.stderr.strip()}")

    added_lines: dict[str, set[int]] = {}
    current_script: str | None = None
    lineno = 0
    hunk_re = re.compile(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,\d+)? @@")
    for raw in res.stdout.splitlines():
        if raw.startswith("diff --git ") or raw == "+++ /dev/null":
            current_script = None
            continue
        if raw.startswith("+++ b/"):
            candidate = raw[6:]
            current_script = candidate if _is_production_shell_script(candidate) else None
            continue
        if raw.startswith("@@"):
            m = hunk_re.match(raw)
            lineno = int(m.group(1)) if m else 0
            continue
        if current_script is None:
            continue
        if raw.startswith("+") and not raw.startswith("+++"):
            added_lines.setdefault(current_script, set()).add(lineno)
            lineno += 1

    if include_local_worktree:
        for rel in _run_nul_paths(repo_root, ["ls-files", "--others", "--exclude-standard", "-z"]):
            if _is_production_shell_script(rel):
                p = repo_root / rel
                if p.is_file() and not p.is_symlink():
                    count = len(p.read_text(encoding="utf-8", errors="replace").splitlines())
                    if count > 0:
                        added_lines.setdefault(rel, set()).update(range(1, count + 1))

    if not added_lines:
        return []

    tree_paths, read_text = _make_tree_accessor(repo_root, head, include_local_worktree=include_local_worktree)
    packages, _ = _load_tree_workspace_manifests(tree_paths, read_text)
    if not packages:
        return []

    crate_symbols_cache: dict[str, tuple[set[str], set[str]]] = {}

    def _get_crate_symbols(pkg_name: str) -> tuple[set[str], set[str]]:
        if pkg_name not in crate_symbols_cache:
            rel_dir, _ = packages[pkg_name]
            prefix = f"{rel_dir}/"
            mods: set[str] = set()
            fns: set[str] = set()
            for p in tree_paths:
                if p.startswith(prefix) and p.endswith(".rs"):
                    txt = read_text(p) or ""
                    mods.update(RUST_MOD_DECL_RE.findall(txt))
                    fns.update(RUST_FN_DECL_RE.findall(txt))
            crate_symbols_cache[pkg_name] = (mods, fns)
        return crate_symbols_cache[pkg_name]

    findings: list[dict[str, Any]] = []
    seen: set[tuple[str, int, str, str]] = set()

    for rel_script in sorted(added_lines):
        script_text = read_text(rel_script)
        if not script_text:
            continue
        touched = added_lines[rel_script]
        lines = script_text.splitlines()

        logical_cmds: list[tuple[int, set[int], str]] = []
        buf = ""
        start_ln = 1
        span_lines: set[int] = set()
        for idx, line in enumerate(lines, 1):
            stripped = line.lstrip()
            if not buf and stripped.startswith("#"):
                continue
            if not buf:
                start_ln = idx
                span_lines = set()
            span_lines.add(idx)
            if line.rstrip().endswith("\\") and not stripped.startswith("#"):
                buf += line.rstrip()[:-1] + " "
            else:
                buf += line
                logical_cmds.append((start_ln, set(span_lines), buf))
                buf = ""
        if buf:
            logical_cmds.append((start_ln, set(span_lines), buf))

        for start_ln, cmd_lines, cmd in logical_cmds:
            if not (cmd_lines & touched):
                continue
            report_ln = min(cmd_lines & touched)
            for m_pkg in SCRIPT_CARGO_PKG_RE.finditer(cmd):
                pkg = m_pkg.group(1)
                if "$" in pkg or pkg in packages:
                    continue
                key = (rel_script, report_ln, "SCRIPT_MISSING_CARGO_PACKAGE", pkg)
                if key not in seen:
                    seen.add(key)
                    findings.append(
                        {
                            "path": rel_script,
                            "line": report_ln,
                            "rule_id": "SCRIPT_MISSING_CARGO_PACKAGE",
                            "target": pkg,
                            "fix": f"Update `-p {pkg}` in `{rel_script}` to an active workspace package in root Cargo.toml.",
                        }
                    )

            m_test = SCRIPT_CARGO_TEST_RE.search(cmd)
            if not m_test:
                continue
            pkg, filters, exact = _parse_cargo_test_invocation(m_test.group(1))
            if not pkg or "$" in pkg or pkg not in packages or not filters:
                continue
            mods, fns = _get_crate_symbols(pkg)
            all_syms = mods | fns
            for flt in filters:
                if any(ch in flt for ch in "$*?[{(,"):
                    continue
                segs = flt.split("::")
                if not all(re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", s) for s in segs):
                    continue
                if len(segs) > 1:
                    first_ok = (
                        (segs[0] in mods or segs[0] == pkg)
                        if exact
                        else (segs[0] == pkg or any(m.endswith(segs[0]) for m in mods))
                    )
                    mid_ok = all(s in mods for s in segs[1:-1])
                    leaf = segs[-1]
                    leaf_ok = (
                        (leaf in all_syms)
                        if exact
                        else any(sym.startswith(leaf) or leaf in sym for sym in all_syms)
                    )
                    ok = first_ok and mid_ok and leaf_ok
                else:
                    leaf = segs[0]
                    ok = (leaf in all_syms) if exact else any(leaf in sym for sym in all_syms)
                if not ok:
                    key = (rel_script, report_ln, "SCRIPT_MISSING_CARGO_TEST_FILTER", f"{pkg}::{flt}")
                    if key not in seen:
                        seen.add(key)
                        findings.append(
                            {
                                "path": rel_script,
                                "line": report_ln,
                                "rule_id": "SCRIPT_MISSING_CARGO_TEST_FILTER",
                                "target": flt,
                                "fix": f"Update dead `cargo test -p {pkg} {flt}` filter in `{rel_script}` to match an existing module/test symbol in `{packages[pkg][0]}`.",
                            }
                        )
    return findings


def _split_cfg_args(body: str) -> list[str]:
    parts: list[str] = []
    depth = 0
    in_str = False
    esc = False
    start = 0
    for idx, ch in enumerate(body):
        if in_str:
            if esc:
                esc = False
            elif ch == "\\":
                esc = True
            elif ch == '"':
                in_str = False
            continue
        if ch == '"':
            in_str = True
        elif ch == "(":
            depth += 1
        elif ch == ")":
            depth -= 1
        elif ch == "," and depth == 0:
            parts.append(body[start:idx].strip())
            start = idx + 1
    tail = body[start:].strip()
    if tail:
        parts.append(tail)
    return parts


def _eval_windows_cfg_inner(expr: str) -> bool:
    expr = expr.strip()
    for op in ("all", "any", "not"):
        if expr.startswith(op + "(") and expr.endswith(")"):
            args = _split_cfg_args(expr[len(op) + 1 : -1])
            if op == "not" and len(args) == 1:
                return not _eval_windows_cfg_inner(args[0])
            if op == "all":
                return all(_eval_windows_cfg_inner(a) for a in args)
            if op == "any":
                return any(_eval_windows_cfg_inner(a) for a in args)
    if "=" in expr:
        key, raw_val = (part.strip() for part in expr.split("=", 1))
        try:
            val = ast.literal_eval(raw_val)
        except (ValueError, SyntaxError):
            return True
        return isinstance(val, str) and val in WINDOWS_KV.get(key, frozenset())
    return WINDOWS_FLAGS.get(expr, False)


def _matches_windows_target(target_expr: str | None) -> bool:
    if target_expr is None or target_expr == "x86_64-pc-windows-msvc":
        return True
    if target_expr.startswith("cfg(") and target_expr.endswith(")"):
        return _eval_windows_cfg_inner(target_expr[4:-1])
    return False


def check_diff_windows_client_closure(
    repo_root: Path,
    base: str,
    head: str,
    *,
    include_local_worktree: bool = False,
) -> list[dict[str, Any]]:
    merge_base = _resolve_merge_base(repo_root, base, head)
    changed_paths = _collect_candidate_changed_paths(
        repo_root,
        merge_base,
        head,
        include_local_worktree=include_local_worktree,
        include_deletions=True,
    )
    relevant_manifests = sorted(
        p
        for p in changed_paths
        if p in ("Cargo.toml", ".github/workflows/rust.yml")
        or (p.startswith("crates/") and p.endswith("/Cargo.toml"))
    )
    if not relevant_manifests:
        return []

    tree_paths, read_text = _make_tree_accessor(repo_root, head, include_local_worktree=include_local_worktree)
    rust_yml = read_text(".github/workflows/rust.yml")
    if not rust_yml or "PY_WINDOWS_CLIENT_SELECT" not in rust_yml:
        return []

    marker = "python3 - <<'PY_WINDOWS_CLIENT_SELECT'\n"
    end_marker = "          PY_WINDOWS_CLIENT_SELECT"
    if marker not in rust_yml or end_marker not in rust_yml:
        return []

    code = textwrap.dedent(rust_yml.split(marker, 1)[1].split(end_marker, 1)[0])
    try:
        parsed = ast.parse(code)
    except SyntaxError:
        return []

    sets: dict[str, set[str]] = {}
    for node in parsed.body:
        if (
            isinstance(node, ast.Assign)
            and len(node.targets) == 1
            and isinstance(node.targets[0], ast.Name)
            and node.targets[0].id in ("direct_client_packages", "closure_extra_packages")
        ):
            sets[node.targets[0].id] = set(ast.literal_eval(node.value))
    if "direct_client_packages" not in sets or "closure_extra_packages" not in sets:
        return []

    packages, ws_deps = _load_tree_workspace_manifests(tree_paths, read_text)
    if not all(pkg in packages for pkg in (*WINDOWS_CLIENT_ROOT_PACKAGES, "oasis7_world_service")):
        return []

    by_rel_dir = {rel_dir: pkg_name for pkg_name, (rel_dir, _) in packages.items()}
    norm_members: dict[str, dict[str, Any]] = {}

    for pkg_name, (rel_dir, data) in packages.items():
        raw_features = {k: list(v) for k, v in data.get("features", {}).items() if isinstance(v, list)}
        deps: list[dict[str, Any]] = []

        def _add_dep_table(tbl: Any, kind: str | None, target_expr: str | None, crate_rel_dir: str = rel_dir) -> None:
            if not isinstance(tbl, dict):
                return
            for key, spec in tbl.items():
                if not isinstance(spec, dict):
                    continue
                ws_inh = spec.get("workspace") is True
                base_pkg = spec.get("package") or key
                inh: dict[str, Any] = {}
                if ws_inh:
                    w = ws_deps.get(key) if isinstance(ws_deps.get(key), dict) else ws_deps.get(base_pkg)
                    if isinstance(w, dict):
                        inh = w
                dep_rel = spec.get("path") or inh.get("path")
                if not isinstance(dep_rel, str):
                    continue
                anchor = crate_rel_dir if "path" in spec else "."
                norm_target_dir = posixpath.normpath(posixpath.join(anchor, dep_rel)).removeprefix("./")
                actual_name = spec.get("package") or inh.get("package") or key
                rename = key if key != actual_name else None
                opt = bool(spec.get("optional", False))
                ws_df = inh.get("default-features", inh.get("default_features", True))
                mem_df = spec.get("default-features", spec.get("default_features", True))
                uses_df = bool(ws_df and mem_df)
                feats = list(inh.get("features", [])) + list(spec.get("features", []))
                deps.append(
                    {
                        "name": actual_name,
                        "rename": rename,
                        "rel_dir": norm_target_dir,
                        "kind": kind,
                        "target": target_expr,
                        "optional": opt,
                        "uses_default_features": uses_df,
                        "features": feats,
                    }
                )
                if opt and kind != "dev":
                    alias = rename or actual_name
                    has_explicit_dep = any(
                        tok == f"dep:{alias}"
                        for toks in raw_features.values()
                        for tok in toks
                    )
                    if not has_explicit_dep and alias not in raw_features:
                        raw_features[alias] = [f"dep:{alias}"]

        _add_dep_table(data.get("dependencies", {}), None, None)
        _add_dep_table(data.get("build-dependencies", {}), "build", None)
        _add_dep_table(data.get("dev-dependencies", {}), "dev", None)
        targets = data.get("target", {})
        if isinstance(targets, dict):
            for t_expr, t_tbl in targets.items():
                if isinstance(t_tbl, dict):
                    _add_dep_table(t_tbl.get("dependencies", {}), None, t_expr)
                    _add_dep_table(t_tbl.get("build-dependencies", {}), "build", t_expr)
                    _add_dep_table(t_tbl.get("dev-dependencies", {}), "dev", t_expr)

        norm_members[pkg_name] = {"features": raw_features, "dependencies": deps}

    def _resolve_windows_closure(seed_specs: list[tuple[str, bool, bool]]) -> set[str]:
        reqs: dict[str, list[Any]] = {pkg: [use_def, set()] for pkg, use_def, _ in seed_specs}
        dev_roots = {pkg for pkg, _, inc_dev in seed_specs if inc_dev}
        while True:
            prev = {p: (d, frozenset(f)) for p, (d, f) in reqs.items()}
            for pkg in list(reqs):
                use_def, feats = reqs[pkg]
                meta_pkg = norm_members[pkg]
                fmap = meta_pkg["features"]
                rf = set(feats) | ({"default"} if use_def and "default" in fmap else set())
                fq = list(rf)
                dep_act: set[str] = set()
                sub_f: dict[str, list[tuple[bool, str]]] = {}
                while fq:
                    f = fq.pop()
                    for token in fmap.get(f, ()):
                        if token.startswith("dep:"):
                            dep_act.add(token[4:])
                        elif "/" in token:
                            alias, sub = token.split("/", 1)
                            weak = alias.endswith("?")
                            alias = alias.rstrip("?")
                            if not weak:
                                dep_act.add(alias)
                            sub_f.setdefault(alias, []).append((weak, sub))
                        else:
                            if token not in rf:
                                rf.add(token)
                                fq.append(token)
                            dep_act.add(token)
                    dep_act.add(f)
                for dep in meta_pkg["dependencies"]:
                    tpkg = by_rel_dir.get(dep["rel_dir"])
                    if tpkg is None:
                        continue
                    if dep["kind"] == "dev" and pkg not in dev_roots:
                        continue
                    if not _matches_windows_target(dep["target"]):
                        continue
                    alias = dep["rename"] or dep["name"]
                    opt = dep["optional"] is True
                    if opt and alias not in dep_act:
                        continue
                    d_def = dep["uses_default_features"] is True
                    d_feats = set(dep["features"])
                    for weak, sf in sub_f.get(alias, ()):
                        if not weak or (not opt or alias in dep_act):
                            d_feats.add(sf)
                    entry = reqs.setdefault(tpkg, [False, set()])
                    entry[0] = entry[0] or d_def
                    entry[1] |= d_feats
            if {p: (d, frozenset(f)) for p, (d, f) in reqs.items()} == prev:
                break
        return set(reqs)

    direct_closure = _resolve_windows_closure([(pkg, True, False) for pkg in WINDOWS_CLIENT_ROOT_PACKAGES])
    full_closure = _resolve_windows_closure(
        [
            ("oasis7_world_service", False, False),
            *((pkg, True, True) for pkg in WINDOWS_CLIENT_ROOT_PACKAGES),
        ]
    )
    registered = sets["direct_client_packages"] | sets["closure_extra_packages"]
    missing_direct = sorted(direct_closure - sets["direct_client_packages"])
    missing_full = sorted(full_closure - registered)
    overlap = sorted(sets["direct_client_packages"] & sets["closure_extra_packages"])
    forbidden = sorted((full_closure | registered) & {"oasis7_chain_runtime", "oasis7_executable_image"})

    report_path = (
        relevant_manifests[0]
        if relevant_manifests[0] != ".github/workflows/rust.yml"
        else ".github/workflows/rust.yml"
    )
    findings: list[dict[str, Any]] = []
    if missing_direct:
        findings.append(
            {
                "path": report_path,
                "line": 1,
                "rule_id": "WINDOWS_CLIENT_CLOSURE_DRIFT",
                "fix": (
                    f"Add missing Windows direct client dependency package(s) {missing_direct} to "
                    "`direct_client_packages` in `.github/workflows/rust.yml` (`PY_WINDOWS_CLIENT_SELECT`) "
                    "or gate the dependency out of Windows builds."
                ),
            }
        )
    elif missing_full:
        findings.append(
            {
                "path": report_path,
                "line": 1,
                "rule_id": "WINDOWS_CLIENT_CLOSURE_DRIFT",
                "fix": (
                    f"Add missing Windows client/world-service closure package(s) {missing_full} to "
                    "`closure_extra_packages` in `.github/workflows/rust.yml` (`PY_WINDOWS_CLIENT_SELECT`) "
                    "or gate the dependency out of Windows builds."
                ),
            }
        )
    if overlap:
        findings.append(
            {
                "path": ".github/workflows/rust.yml",
                "line": 1,
                "rule_id": "WINDOWS_CLIENT_CLOSURE_DRIFT",
                "fix": f"Keep `direct_client_packages` and `closure_extra_packages` disjoint in `.github/workflows/rust.yml` (overlap: {overlap}).",
            }
        )
    if forbidden:
        findings.append(
            {
                "path": report_path,
                "line": 1,
                "rule_id": "WINDOWS_CLIENT_CLOSURE_DRIFT",
                "fix": f"Remove forbidden server-only package(s) {forbidden} from Windows client closure / `PY_WINDOWS_CLIENT_SELECT`.",
            }
        )
    return findings


def run_incremental_hygiene_checks(
    repo_root: Path,
    base: str,
    head: str,
    *,
    include_local_worktree: bool = False,
) -> dict[str, Any]:
    repo_root = repo_root.resolve()
    if not repo_root.is_dir():
        raise GovernanceHygieneError(f"Repository root does not exist: {repo_root}")

    t0 = time.monotonic()
    _resolve_merge_base(repo_root, base, head)

    scripts_dir = Path(__file__).resolve().parent
    impact_mod = _load_impact_module(scripts_dir)
    try:
        doc_findings = impact_mod.check_diff_added_doc_paths(
            repo_root,
            base,
            head,
            include_local_worktree=include_local_worktree,
            check_deleted_references=True,
        )
    except Exception as exc:  # noqa: BLE001
        raise GovernanceHygieneError(str(exc)) from exc

    scratch_findings = check_diff_runtime_scratch_files(
        repo_root,
        base,
        head,
        include_local_worktree=include_local_worktree,
    )
    script_cargo_findings = check_diff_shell_script_cargo_targets(
        repo_root,
        base,
        head,
        include_local_worktree=include_local_worktree,
    )
    windows_closure_findings = check_diff_windows_client_closure(
        repo_root,
        base,
        head,
        include_local_worktree=include_local_worktree,
    )
    elapsed = round(time.monotonic() - t0, 4)
    return {
        "elapsed_seconds": elapsed,
        "doc_path_findings": doc_findings,
        "scratch_file_findings": scratch_findings,
        "script_cargo_findings": script_cargo_findings,
        "windows_closure_findings": windows_closure_findings,
        "all_findings": [
            *doc_findings,
            *scratch_findings,
            *script_cargo_findings,
            *windows_closure_findings,
        ],
    }


def format_finding_line(finding: dict[str, Any]) -> str:
    return f"{finding['path']}:{finding['line']} | {finding['rule_id']} | {finding['fix']}"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Deterministic single-tree `git diff` governance hygiene fast gate."
    )
    parser.add_argument("--repo-root", default=".", help="Repository root directory")
    parser.add_argument("--base", required=True, help="Git base commit/ref")
    parser.add_argument("--head", required=True, help="Git head commit/ref")
    parser.add_argument(
        "--advisory",
        action="store_true",
        help="Report findings without returning non-zero exit code 1 (input errors still exit 2)",
    )
    args = parser.parse_args(argv)

    local_mode = os.environ.get("OASIS7_LOCAL_CHECK") == "1"
    try:
        result = run_incremental_hygiene_checks(
            Path(args.repo_root),
            args.base,
            args.head,
            include_local_worktree=local_mode,
        )
    except GovernanceHygieneError as exc:
        print(f"check-governance-hygiene: ERROR: {exc}", file=sys.stderr)
        return 2

    findings = result["all_findings"]
    if findings:
        for item in findings:
            print(format_finding_line(item), file=sys.stderr)
        if not args.advisory:
            return 1
    if local_mode and not findings:
        try:
            impact_mod = _load_impact_module(Path(__file__).resolve().parent)
            hint = impact_mod.summarize_local_contract_touch_hint(
                Path(args.repo_root),
                args.base,
                args.head,
                include_local_worktree=True,
            )
            if hint:
                print(hint)
        except Exception:  # noqa: BLE001
            pass
    print(
        f"check-governance-hygiene: OK (0 findings in {result['elapsed_seconds']:.3f}s)"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
