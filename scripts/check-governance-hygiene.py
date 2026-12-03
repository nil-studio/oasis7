#!/usr/bin/env python3
"""Deterministic, zero-false-positive single-tree `git diff` hygiene checks (#8195).

Enforces strictly the two baseline single-tree diff rules (paired with
`check-rust-hygiene.py` in `rust_baseline` for the 3-rule V2 gate):
1. Active `.md` newly added lines (`+` in `git diff base..head`) must not
   introduce broken backticked explicit repo paths (`crates/*`, `scripts/*`,
   `tools/*`, `.github/workflows/*.yml`) or missing `cargo ... -p <pkg>`
   workspace packages (delegated to `check-governance-hygiene-impact.py`).
2. Newly added or modified files (`--diff-filter=AM` in `base..head`, plus
   local staged/untracked additions when `OASIS7_LOCAL_CHECK=1`) must not
   commit runtime scratch artifacts:
   - `.pm/**` transient runtime receipts/tasks/scratch (preserving `.pm/README.md`
     and `.pm/.gitignore` maintenance edits; historical tracked files remain
     untouched when unmodified),
   - `.codex/**` runtime session/cache files (preserving `.codex/config.toml`
     and `.codex/agents/*.toml` static role configs),
   - `session.meta` (`**/session.meta`),
   - unmanaged `*.log` files (excluding `third_party/` and `vendor/`).

All findings follow `path:line | rule_id | single-step fix`. Invalid Git
revisions or unreadable repository inputs exit with code `2` (never silent green).
"""

from __future__ import annotations

import argparse
import importlib.util
import os
import re
import subprocess
import sys
import time
from pathlib import Path
from typing import Any


ALLOWED_PM_MAINTENANCE_PATHS = frozenset({".pm/README.md", ".pm/.gitignore"})
ALLOWED_CODEX_CONFIG_RE = re.compile(r"^\.codex/(?:config\.toml|agents/[A-Za-z0-9_-]+\.toml)$")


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


def _verify_commit_ref(repo_root: Path, rev: str) -> None:
    res = subprocess.run(
        ["git", "-C", str(repo_root), "rev-parse", "--verify", f"{rev}^{{commit}}"],
        capture_output=True,
        text=True,
        check=False,
    )
    if res.returncode != 0:
        raise GovernanceHygieneError(f"Invalid git revision `{rev}`: {res.stderr.strip()}")


def classify_runtime_scratch_path(rel_path: str) -> str | None:
    """Return single-step fix message if `rel_path` is a forbidden runtime scratch file."""
    norm = rel_path.strip().replace("\\", "/").removeprefix("./")
    if not norm or norm.startswith(("third_party/", "vendor/")):
        return None
    parts = norm.split("/")
    name = parts[-1]

    if norm.startswith(".pm/"):
        if norm in ALLOWED_PM_MAINTENANCE_PATHS or "archive" in parts or "evidence" in parts:
            return None
        return "Remove `.pm/` runtime receipt/task scratch from commit (retired PM runtime state must not enter Git)."

    if norm.startswith(".codex/"):
        if ALLOWED_CODEX_CONFIG_RE.fullmatch(norm):
            return None
        return "Remove `.codex/` runtime cache/session file from commit (only `.codex/config.toml` and `.codex/agents/*.toml` belong in Git)."

    if name == "session.meta":
        return "Remove `session.meta` runtime session metadata before committing."

    if name.endswith(".log"):
        return "Remove unmanaged `*.log` runtime log file before committing (store transient logs under gitignored `output/` or `/tmp`)."

    return None


def check_diff_runtime_scratch_files(
    repo_root: Path,
    base: str,
    head: str,
    *,
    include_local_worktree: bool = False,
) -> list[dict[str, Any]]:
    _verify_commit_ref(repo_root, base)
    _verify_commit_ref(repo_root, head)

    res = subprocess.run(
        [
            "git",
            "-C",
            str(repo_root),
            "diff",
            "--name-only",
            "--diff-filter=AM",
            "--no-color",
            base,
            head,
        ],
        capture_output=True,
        text=True,
        check=False,
    )
    if res.returncode != 0:
        raise GovernanceHygieneError(f"git diff failed ({res.returncode}): {res.stderr.strip()}")

    candidate_paths = {ln.strip() for ln in res.stdout.splitlines() if ln.strip()}

    if include_local_worktree:
        for extra_cmd in (
            ["git", "-C", str(repo_root), "diff", "--cached", "--name-only", "--diff-filter=AM"],
            ["git", "-C", str(repo_root), "diff", "--name-only", "--diff-filter=AM"],
            ["git", "-C", str(repo_root), "ls-files", "--others", "--exclude-standard"],
        ):
            extra = subprocess.run(extra_cmd, capture_output=True, text=True, check=False)
            if extra.returncode != 0:
                raise GovernanceHygieneError(
                    f"git worktree inspection failed ({extra.returncode}): {extra.stderr.strip()}"
                )
            candidate_paths.update(ln.strip() for ln in extra.stdout.splitlines() if ln.strip())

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
    _verify_commit_ref(repo_root, base)
    _verify_commit_ref(repo_root, head)

    scripts_dir = Path(__file__).resolve().parent
    impact_mod = _load_impact_module(scripts_dir)
    try:
        doc_findings = impact_mod.check_diff_added_doc_paths(repo_root, base, head)
    except Exception as exc:  # noqa: BLE001
        raise GovernanceHygieneError(str(exc)) from exc

    scratch_findings = check_diff_runtime_scratch_files(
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
        "all_findings": [*doc_findings, *scratch_findings],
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
    print(
        f"check-governance-hygiene: OK (0 findings in {result['elapsed_seconds']:.3f}s)"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
