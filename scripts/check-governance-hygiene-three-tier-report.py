#!/usr/bin/env python3
"""Read-only three-tier development system and requirement traceability summary.

Aggregates deterministic health and scale metrics across Oasis7's three-tier
development architecture (stdlib only):
1. Layer 1 (Product PRDs & Dual-Status Cards): declared product `O7-REQ-*` IDs,
   product PRD/design corpus size, and exact `系统设计状态` / `实现状态` card
   distributions (excluding fenced code blocks, HTML comments, and blockquotes).
2. Layer 2 (System Designs & Cross-Layer Traceability): `requirement-trace.py`
   formal declaration/reference records, deterministic errors, professional
   system-design corpus count, Layer-1 -> Layer-2 `O7-REQ-*` coverage, derived
   zero-invasion Layer-2 -> Layer-3 code endpoint coverage, and advisory
   `cargo test -p <crate> <filter>` symbol staleness checks.
3. Layer 3 (Execution, Architecture Rings & Rust Hygiene): workspace crate
   `L0..L3` ring mapping completeness against `scripts/check-pr-boundaries.sh`,
   `check-rust-hygiene.py` orphan/marker violations, governed `// dark:` and
   `#[allow(dead_code)]` counts, direct code `O7-REQ-*` references, and
   optional GitHub open Issues / open PRs governance checks (`--github` or
   paired offline `--github-issues-json` + `--github-prs-json`).
4. Verification & Sign-Off Observability (`--signoff-candidates`): deterministic
   3-tier classification (`Tier-E` / `Tier-P1` / `Tier-P2`) of `已实现待验证`
   status cards across `doc/` plus offline `git log <baseline_sha>..HEAD`
   staleness detection (`verified_stale_cards`) for `已验证` cards.
"""

from __future__ import annotations

import argparse
import collections
from datetime import datetime, timezone
import fnmatch
import importlib.util
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tomllib
from typing import Any, Mapping


SCRIPTS_DIR = Path(__file__).resolve().parent
SCHEMA_VERSION = 1
RESERVED_EXAMPLE_ID = "o7-req-00000000-0000-0000-0000-000000000000"
REPO_SLUG_RE = re.compile(r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$")
TRACE_ID_RE = re.compile(
    r"\bO7-REQ-[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}\b",
    re.IGNORECASE,
)
ANY_TRACE_TOKEN_RE = re.compile(
    r"\bO7-REQ-[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b",
    re.IGNORECASE,
)
HTML_COMMENT_RE = re.compile(r"<!--[\s\S]*?-->")
FENCE_OPEN_RE = re.compile(r"^ {0,3}(`{3,}|~{3,})(.*)$")
HEADING_LINE_RE = re.compile(r"^ {0,3}(#{1,6})\s+(.+?)\s*#*$")
STATUS_LINE_RE = re.compile(
    r"^\s*(?:[-+*]\s+)?(系统设计状态|实现状态)\s*[:：]\s*(.+?)\s*$"
)
CARD_FIELD_LINE_RE = re.compile(
    r"^\s*(?:[-+*]\s+)?(系统设计状态|系统设计依据|实现状态|实现与验证依据|核对日期与基线|剩余范围|验收)\s*[:：]\s*(.+?)\s*$"
)
HUMAN_OR_L4B_EVIDENCE_RE = re.compile(
    r"陌生访客|非项目成员|访客观察|访客理解|访客问答|不用作者自测代签|不以作者自测代签"
    r"|真人|独立试玩|正式试玩|双主体|\bL4B\b|理解观察"
    r"|(?:先看[^。\n]{0,30}|阅读[^。\n]{0,30})?，?(?:再)?问[“\"「]",
    re.IGNORECASE,
)
TRACE_DECL_LINE_RE = re.compile(r"^\s*(?:[-+*]\s+)?Trace\s+ID\s*[:：]", re.IGNORECASE)
AC_CODE_RE = re.compile(r"\b(AC-[A-Za-z0-9]+(?:-[A-Za-z0-9]+)+)\b", re.IGNORECASE)
REQ_TO_AC_HEAD_RE = re.compile(r"\bREQ-([A-Za-z0-9]+(?:-[A-Za-z0-9]+)+)\b", re.IGNORECASE)
CRATE_RING_FN_RE = re.compile(r"^crate_to_ring_static\(\)\s*\{([\s\S]*?)^\}", re.MULTILINE)
CRATE_RING_BODY_LINE_RE = re.compile(
    r'^(?:case\s+"\$1"\s+in|esac|;;|echo\s+(?:[0-3]|-1)'
    r'|(?:\*|[A-Za-z0-9_*.-]+(?:\s*\|\s*[A-Za-z0-9_*.-]+)*)\)(?:\s*echo\s+(?:[0-3]|-1)\s*;;)?)$'
)
BASELINE_PRIMARY_SHA_RE = re.compile(
    r"(?:oasis7@|commit\s+|基线[^0-9a-fA-F\n]{0,28})([0-9a-fA-F]{7,40})\b"
)
BASELINE_FALLBACK_SHA_RE = re.compile(
    r"(?:oasis7@|/commit/|/blob/|#(?:[A-Za-z0-9_-]*?-))([0-9a-fA-F]{7,40})(?:-baseline)?\b"
)
SLICE_BODY_RE = re.compile(
    r"^\s*(?:[-+*]\s+)?Slice-Type\s*[:：]\s*`?([A-Za-z][A-Za-z0-9_-]*)`?(?:\s|$)",
    re.IGNORECASE,
)
SLICE_TITLE_RE = re.compile(r"\[\s*Slice\s*:\s*([A-Za-z][A-Za-z0-9_-]*)\s*\]", re.IGNORECASE)
FEAT_PREFIX_AFTER_SLICE_RE = re.compile(
    r"^\s*(?:\[\s*Slice\s*:[^]]+\]\s*)*feat(?:\([^)]*\))?!?:\s*",
    re.IGNORECASE,
)
CI_TESTS_PKG_LINE_RE = re.compile(r"^    -p ([a-z0-9_]+) \\$")
RELATED_ISSUE_LINE_RE = re.compile(
    r"^\s*(?:[-+*]\s+)?Related[- ]Issue\s*[:：]\s*(.+)$",
    re.IGNORECASE | re.MULTILINE,
)
BODY_ISSUE_KEYWORD_RE = re.compile(
    r"\b(?:Closes|Fixes|Resolves|Refs|Part\s+of)\s+#(\d+)\b",
    re.IGNORECASE,
)
TITLE_ISSUE_REF_RE = re.compile(r"\(#(\d+)\)")
DARK_MARKER_RE = re.compile(r"//\s*dark:")
ALLOW_DEAD_CODE_RE = re.compile(r"#!?\[\s*(?:cfg_attr\([^]]*,\s*)?allow\([^]]*\bdead_code\b")

PRUNED_WALK_DIRS = frozenset(
    {"target", "node_modules", ".git", "__pycache__", ".venv", "venv", "dist", ".next"}
)
CODE_SCAN_SUFFIXES = frozenset(
    {".rs", ".py", ".sh", ".toml", ".json", ".js", ".jsx", ".ts", ".tsx"}
)
DESIGN_STATUS_ALLOWED = frozenset({"已覆盖", "部分覆盖", "未核实", "未设计", "不适用"})
IMPL_STATUS_ALLOWED = frozenset({"已验证", "已实现待验证", "部分实现", "未实现", "未核实"})
BUSINESS_SLICE_TYPES = frozenset({"dark", "adapter", "cutover"})
CANONICAL_SLICE_TYPES = frozenset(
    {"dark", "adapter", "cutover", "bugfix", "docs", "chore", "ci-release"}
)
DEPENDENCY_BOT_LOGINS = frozenset(
    {"dependabot[bot]", "app/dependabot", "dependabot", "renovate[bot]", "app/renovate"}
)
LOW_SIGNAL_REGISTRY_MANIFEST_PATHS = frozenset(
    {
        "scripts/ci-required-scope.json",
        "scripts/ci-formal-process-suites.json",
        "scripts/ci-ordinary-harness-costs.json",
        "scripts/cargo-dev-architecture.json",
    }
)
DESIGN_STANDARD_EXCLUSIONS = frozenset(
    {
        "doc/engineering/doc-governance/doc-structure-standard.design.md",
        "doc/engineering/doc-governance/product-documentation-full-corpus-governance.design.md",
        "doc/engineering/doc-governance/product-documentation-standard.design.md",
        "doc/engineering/doc-governance/project-management-record-standard.design.md",
        "doc/engineering/doc-governance/cross-layer-requirements-traceability.design.md",
        "doc/engineering/doc-governance/system-design-writing-standard.design.md",
    }
)
NON_SYSTEM_DESIGN_PREFIXES = ("doc/product/", "doc/devlog/", "doc/fiction/")


def _load_sibling_module(module_name: str, filename: str):
    path = SCRIPTS_DIR / filename
    spec = importlib.util.spec_from_file_location(module_name, path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"cannot load sibling script: {path}")
    mod = importlib.util.module_from_spec(spec)
    sys.modules[module_name] = mod
    spec.loader.exec_module(mod)
    return mod


def visible_markdown_lines(text: str) -> list[tuple[int, str]]:
    """Return 1-indexed non-comment, non-fenced-code Markdown lines."""
    scrubbed = HTML_COMMENT_RE.sub(lambda m: "\n" * m.group(0).count("\n"), text)
    out: list[tuple[int, str]] = []
    fence_char: str | None = None
    fence_len = 0
    for idx, line in enumerate(scrubbed.splitlines(), start=1):
        if fence_char is not None:
            if re.match(rf"^ {{0,3}}{re.escape(fence_char)}{{{fence_len},}}[ \t]*$", line):
                fence_char = None
                fence_len = 0
            continue
        m = FENCE_OPEN_RE.match(line)
        if m:
            marker, info = m.group(1), m.group(2)
            if marker[0] == "~" or "`" not in info:
                fence_char = marker[0]
                fence_len = len(marker)
                continue
        out.append((idx, line))
    return out


def visible_markdown_text(text: str) -> str:
    return "\n".join(line for _, line in visible_markdown_lines(text))


def detect_git_head(repo_root: Path) -> str | None:
    try:
        proc = subprocess.run(
            ["git", "-C", str(repo_root), "rev-parse", "--verify", "HEAD^{commit}"],
            capture_output=True,
            text=True,
            timeout=10,
            check=False,
        )
    except (OSError, subprocess.TimeoutExpired):
        return None
    if proc.returncode != 0:
        return None
    oid = proc.stdout.strip()
    return oid if re.fullmatch(r"[0-9a-f]{40}", oid) else None


def list_tracked_rel_paths(repo_root: Path) -> set[str] | None:
    """Return Git-tracked relative POSIX paths when inside a Git worktree, else None."""
    try:
        proc = subprocess.run(
            ["git", "-C", str(repo_root), "ls-files", "-z"],
            capture_output=True,
            timeout=15,
            check=False,
        )
    except (OSError, subprocess.TimeoutExpired):
        return None
    if proc.returncode != 0:
        return None
    paths: set[str] = set()
    for raw in proc.stdout.split(b"\0"):
        if raw:
            paths.add(raw.decode("utf-8", "surrogateescape"))
    return paths


def iter_pruned_files(base_dir: Path, *, suffixes: frozenset[str] | None = None) -> list[Path]:
    if not base_dir.is_dir() or base_dir.is_symlink():
        return []
    matched: list[Path] = []
    for cur_root, dirs, files in os.walk(base_dir, followlinks=False):
        cur_path = Path(cur_root)
        dirs[:] = sorted(
            d for d in dirs if d not in PRUNED_WALK_DIRS and not (cur_path / d).is_symlink()
        )
        for fname in sorted(files):
            fpath = cur_path / fname
            if fpath.is_symlink() or not fpath.is_file():
                continue
            if suffixes is not None and fpath.suffix.lower() not in suffixes:
                continue
            matched.append(fpath)
    return matched


def is_product_doc_rel(rel_posix: str) -> bool:
    if not rel_posix.startswith("doc/product/"):
        return False
    if rel_posix.endswith((".prd.md", ".design.md")):
        return True
    parts = Path(rel_posix).parts
    return len(parts) == 4 and parts[:2] == ("doc", "product") and parts[3] == "prd.md"


def is_professional_design_rel(rel_posix: str) -> bool:
    if not rel_posix.startswith("doc/") or rel_posix.startswith(NON_SYSTEM_DESIGN_PREFIXES):
        return False
    if rel_posix in DESIGN_STANDARD_EXCLUSIONS:
        return False
    if rel_posix.endswith(".design.md"):
        return True
    parts = Path(rel_posix).parts
    return len(parts) == 3 and parts[0] == "doc" and parts[2] == "design.md"


def is_layer2_design_or_standard_rel(rel_posix: str) -> bool:
    if is_professional_design_rel(rel_posix):
        return True
    return rel_posix in DESIGN_STANDARD_EXCLUSIONS and rel_posix.endswith(".design.md")


def scan_product_layer(repo_root: Path, tracked_paths: set[str] | None) -> dict[str, Any]:
    product_dir = repo_root / "doc/product"
    product_docs: list[str] = []
    design_counts: collections.Counter[str] = collections.Counter()
    impl_counts: collections.Counter[str] = collections.Counter()
    root_locked_design_unverified = 0
    other_design_unverified: list[str] = []
    impl_unverified_locations: list[str] = []
    invalid_status_values: list[str] = []

    for md in iter_pruned_files(product_dir, suffixes=frozenset({".md"})):
        rel = md.relative_to(repo_root).as_posix()
        if tracked_paths is not None and rel not in tracked_paths:
            continue
        if is_product_doc_rel(rel):
            product_docs.append(rel)
        is_module_root_prd = (
            len(Path(rel).parts) == 4
            and Path(rel).parts[:2] == ("doc", "product")
            and Path(rel).name == "prd.md"
        )
        text = md.read_text(encoding="utf-8", errors="replace")
        for line_no, line in visible_markdown_lines(text):
            stripped = line.lstrip()
            if stripped.startswith((">", "#", "|")):
                continue
            m = STATUS_LINE_RE.match(line)
            if not m:
                continue
            field, raw_val = m.group(1), m.group(2)
            token = raw_val.strip().strip("`").strip().rstrip("。；; ")
            if field == "系统设计状态":
                if token not in DESIGN_STATUS_ALLOWED:
                    invalid_status_values.append(f"{rel}:{line_no}: 系统设计状态={token!r}")
                    continue
                design_counts[token] += 1
                if token == "未核实":
                    if is_module_root_prd:
                        root_locked_design_unverified += 1
                    else:
                        other_design_unverified.append(f"{rel}:{line_no}")
            else:
                if token not in IMPL_STATUS_ALLOWED:
                    invalid_status_values.append(f"{rel}:{line_no}: 实现状态={token!r}")
                    continue
                impl_counts[token] += 1
                if token == "未核实":
                    impl_unverified_locations.append(f"{rel}:{line_no}")

    return {
        "product_docs_count": len(product_docs),
        "design_status_cards_total": sum(design_counts.values()),
        "design_status_counts": dict(sorted(design_counts.items())),
        "design_root_locked_unverified": root_locked_design_unverified,
        "design_other_unverified": other_design_unverified,
        "impl_status_cards_total": sum(impl_counts.values()),
        "impl_status_counts": dict(sorted(impl_counts.items())),
        "impl_unverified_locations": impl_unverified_locations,
        "invalid_status_values": invalid_status_values,
    }


def _extract_card_baseline_sha(baseline_field: str, evidence_field: str) -> str | None:
    for text in (baseline_field, evidence_field):
        if not text:
            continue
        m = BASELINE_PRIMARY_SHA_RE.search(text)
        if m:
            return m.group(1).lower()
    for text in (baseline_field, evidence_field):
        if not text:
            continue
        m = BASELINE_FALLBACK_SHA_RE.search(text)
        if m:
            return m.group(1).lower()
    return None


def _normalize_historical_code_candidate(
    raw: str, doc_rel: str, *, is_repo_relative: bool
) -> str | None:
    """Lexically normalize a code/test reference without requiring current working-tree existence."""
    import posixpath
    from urllib.parse import unquote, urlsplit

    try:
        parsed = urlsplit(raw)
    except (ValueError, TypeError):
        return None
    if parsed.scheme or parsed.netloc or not parsed.path:
        return None
    raw_path = unquote(parsed.path).rstrip("/")
    if not raw_path:
        return None
    if is_repo_relative:
        if raw_path.startswith("/"):
            return None
        norm = posixpath.normpath(raw_path)
    else:
        if raw_path.startswith("/"):
            return None
        norm = posixpath.normpath(posixpath.join(posixpath.dirname(doc_rel), raw_path))
    if norm in ("", ".", "..") or norm.startswith("../"):
        return None
    if norm.lower().endswith(".md"):
        return None
    if not (norm.startswith(("crates/", "tools/", "scripts/")) or norm in ("crates", "tools", "scripts")):
        return None
    return norm


def _list_tree_paths_at_commit(repo_root: Path, commit_oid: str) -> set[str]:
    try:
        proc = subprocess.run(
            ["git", "-C", str(repo_root), "ls-tree", "-r", "--name-only", "-z", commit_oid],
            capture_output=True,
            timeout=15,
            check=False,
        )
    except (OSError, subprocess.TimeoutExpired):
        return set()
    if proc.returncode != 0:
        return set()
    return {
        raw.decode("utf-8", "surrogateescape")
        for raw in proc.stdout.split(b"\0")
        if raw
    }


def _resolve_git_commit_oid(repo_root: Path, rev: str) -> str | None:
    try:
        proc = subprocess.run(
            ["git", "-C", str(repo_root), "rev-parse", "--verify", f"{rev}^{{commit}}"],
            capture_output=True,
            text=True,
            timeout=10,
            check=False,
        )
    except (OSError, subprocess.TimeoutExpired):
        return None
    if proc.returncode != 0:
        return None
    oid = proc.stdout.strip()
    return oid if re.fullmatch(r"[0-9a-f]{40}", oid) else None


def _count_commits_touching_paths_since(
    repo_root: Path, baseline_oid: str, mapped_paths: list[str]
) -> tuple[int, str | None]:
    if not mapped_paths:
        return 0, None
    try:
        proc = subprocess.run(
            [
                "git",
                "-C",
                str(repo_root),
                "log",
                "--oneline",
                f"{baseline_oid}..HEAD",
                "--",
                *mapped_paths,
            ],
            capture_output=True,
            text=True,
            timeout=15,
            check=False,
        )
    except (OSError, subprocess.TimeoutExpired):
        return 0, None
    if proc.returncode != 0:
        return 0, None
    commits = [ln.strip() for ln in proc.stdout.splitlines() if ln.strip()]
    return len(commits), (commits[0] if commits else None)


def _is_git_ancestor(repo_root: Path, ancestor_rev: str, descendant_rev: str) -> bool:
    try:
        proc = subprocess.run(
            [
                "git",
                "-C",
                str(repo_root),
                "merge-base",
                "--is-ancestor",
                ancestor_rev,
                descendant_rev,
            ],
            capture_output=True,
            timeout=10,
            check=False,
        )
    except (OSError, subprocess.TimeoutExpired):
        return False
    return proc.returncode == 0


def _read_git_blob_text(repo_root: Path, rev: str, rel_path: str) -> str | None:
    try:
        proc = subprocess.run(
            ["git", "-C", str(repo_root), "show", f"{rev}:{rel_path}"],
            capture_output=True,
            text=True,
            errors="replace",
            timeout=10,
            check=False,
        )
    except (OSError, subprocess.TimeoutExpired):
        return None
    return proc.stdout if proc.returncode == 0 else None


def _is_test_only_repo_path(rel_posix: str) -> bool:
    norm = rel_posix.replace("\\", "/").strip("/")
    if "/tests/" in f"/{norm}":
        return True
    return norm.endswith(
        (
            ".test.py",
            "_test.py",
            ".test.sh",
            ".test.js",
            ".test.cjs",
            ".test.mjs",
            ".test.ts",
            ".test.tsx",
        )
    )


def _is_valid_crate_ring_fn_body(fn_body: str) -> bool:
    joined = re.sub(r"\\\r?\n\s*", "", fn_body)
    for raw_line in joined.splitlines():
        stripped = raw_line.strip()
        if not stripped or stripped.startswith("#"):
            continue
        if not CRATE_RING_BODY_LINE_RE.match(stripped):
            return False
    return True


def _is_pure_crate_ring_table_change(
    repo_root: Path, baseline_oid: str, cache: dict[str, bool]
) -> bool:
    cached = cache.get(baseline_oid)
    if cached is not None:
        return cached
    base_blob = _read_git_blob_text(repo_root, baseline_oid, "scripts/check-pr-boundaries.sh")
    head_blob = _read_git_blob_text(repo_root, "HEAD", "scripts/check-pr-boundaries.sh")
    if base_blob is None or head_blob is None:
        cache[baseline_oid] = False
        return False
    if base_blob == head_blob:
        cache[baseline_oid] = True
        return True
    base_matches = list(CRATE_RING_FN_RE.finditer(base_blob))
    head_matches = list(CRATE_RING_FN_RE.finditer(head_blob))
    if len(base_matches) != 1 or len(head_matches) != 1:
        cache[baseline_oid] = False
        return False
    stripped_base = CRATE_RING_FN_RE.sub("__CRATE_TO_RING_STATIC__", base_blob)
    stripped_head = CRATE_RING_FN_RE.sub("__CRATE_TO_RING_STATIC__", head_blob)
    ok = (
        stripped_base == stripped_head
        and _is_valid_crate_ring_fn_body(base_matches[0].group(1))
        and _is_valid_crate_ring_fn_body(head_matches[0].group(1))
    )
    cache[baseline_oid] = ok
    return ok


def _list_changed_paths_since_baseline(
    repo_root: Path, baseline_oid: str, mapped_paths: list[str]
) -> list[str]:
    if not mapped_paths:
        return []
    try:
        proc = subprocess.run(
            [
                "git",
                "-C",
                str(repo_root),
                "diff",
                "--name-only",
                "--no-renames",
                "-z",
                f"{baseline_oid}..HEAD",
                "--",
                *mapped_paths,
            ],
            capture_output=True,
            timeout=15,
            check=False,
        )
    except (OSError, subprocess.TimeoutExpired):
        return []
    if proc.returncode != 0:
        return []
    return sorted(
        {
            raw.decode("utf-8", "surrogateescape")
            for raw in proc.stdout.split(b"\0")
            if raw
        }
    )


def _is_pure_ci_tests_pkg_list_change(
    repo_root: Path, baseline_oid: str, cache: dict[str, bool]
) -> bool:
    cache_key = f"ci_tests:{baseline_oid}"
    cached = cache.get(cache_key)
    if cached is not None:
        return cached
    base_blob = _read_git_blob_text(repo_root, baseline_oid, "scripts/ci-tests.sh")
    head_blob = _read_git_blob_text(repo_root, "HEAD", "scripts/ci-tests.sh")
    if base_blob is None or head_blob is None:
        cache[cache_key] = False
        return False
    if base_blob == head_blob:
        cache[cache_key] = True
        return True
    marker = "run_oasis7_workspace_support_crate_tests() {\n"
    if base_blob.count(marker) != 1 or head_blob.count(marker) != 1:
        cache[cache_key] = False
        return False
    b_pre, b_rest = base_blob.split(marker, 1)
    h_pre, h_rest = head_blob.split(marker, 1)
    if b_pre != h_pre or "\n}\n" not in b_rest or "\n}\n" not in h_rest:
        cache[cache_key] = False
        return False
    b_body, b_post = b_rest.split("\n}\n", 1)
    h_body, h_post = h_rest.split("\n}\n", 1)
    if b_post != h_post:
        cache[cache_key] = False
        return False
    b_non_pkg = [ln for ln in b_body.splitlines() if not CI_TESTS_PKG_LINE_RE.fullmatch(ln)]
    h_non_pkg = [ln for ln in h_body.splitlines() if not CI_TESTS_PKG_LINE_RE.fullmatch(ln)]
    ok = b_non_pkg == h_non_pkg
    cache[cache_key] = ok
    return ok


def _classify_verified_card_staleness(
    repo_root: Path,
    baseline_oid: str,
    mapped_paths: list[str],
    ring_diff_cache: dict[str, bool],
) -> tuple[str, list[str], list[str]]:
    changed_paths = _list_changed_paths_since_baseline(repo_root, baseline_oid, mapped_paths)
    if not changed_paths:
        return "low_signal_registry_or_test_only", [], []
    has_primary_non_low_target = any(
        p not in LOW_SIGNAL_REGISTRY_MANIFEST_PATHS and not _is_test_only_repo_path(p)
        for p in mapped_paths
    )
    high_paths: list[str] = []
    for p in changed_paths:
        if p == "scripts/check-pr-boundaries.sh" and _is_pure_crate_ring_table_change(
            repo_root, baseline_oid, ring_diff_cache
        ):
            continue
        if p == "scripts/ci-tests.sh" and _is_pure_ci_tests_pkg_list_change(
            repo_root, baseline_oid, ring_diff_cache
        ):
            continue
        if has_primary_non_low_target and (
            p in LOW_SIGNAL_REGISTRY_MANIFEST_PATHS or _is_test_only_repo_path(p)
        ):
            continue
        high_paths.append(p)
    signal = "high_signal" if high_paths else "low_signal_registry_or_test_only"
    return signal, changed_paths, high_paths


def _extract_product_ac_context(vis_lines: list[tuple[int, str]]) -> dict[str, str]:
    """Collect same-document `AC-*` section prose and `AC`-keyed refinement table rows."""
    ac_chunks: dict[str, list[str]] = collections.defaultdict(list)
    numeric_table_rows: dict[str, list[str]] = collections.defaultdict(list)
    active_ac_code: str | None = None
    active_ac_lvl = 0
    table_state: str | None = None

    for _, line in vis_lines:
        stripped = line.lstrip()
        if stripped.startswith("|"):
            cells = [c.strip() for c in stripped.strip().strip("|").split("|")]
            if not cells:
                continue
            is_sep = all(not c or re.fullmatch(r":?-{2,}:?", c) for c in cells)
            if table_state is None:
                table_state = (
                    "ac"
                    if (not is_sep and re.search(r"\bAC\b", cells[0], re.IGNORECASE))
                    else "other"
                )
                continue
            if is_sep or table_state != "ac":
                continue
            row_text = " ".join(c for c in cells if c)
            explicit_codes = {m.upper() for m in AC_CODE_RE.findall(cells[0])}
            if explicit_codes:
                for code in explicit_codes:
                    ac_chunks[code].append(row_text)
            elif re.fullmatch(r"\d{2,4}", cells[0]):
                numeric_table_rows[cells[0]].append(row_text)
            continue

        table_state = None
        if stripped.startswith(">"):
            continue
        m_head = HEADING_LINE_RE.match(line)
        if m_head:
            lvl = len(m_head.group(1))
            raw_title = re.sub(r"<[^>]+>", "", m_head.group(2)).strip()
            if active_ac_code is not None and lvl <= active_ac_lvl:
                active_ac_code = None
                active_ac_lvl = 0
            m_ac = AC_CODE_RE.search(raw_title)
            if m_ac:
                active_ac_code = m_ac.group(1).upper()
                active_ac_lvl = lvl
                ac_chunks[active_ac_code].append(raw_title)
            continue
        if active_ac_code is not None and stripped:
            ac_chunks[active_ac_code].append(stripped)

    known_ac_codes = set(ac_chunks.keys())
    for num_suffix, row_texts in numeric_table_rows.items():
        matched_codes = [c for c in known_ac_codes if c.endswith(f"-{num_suffix}")]
        if len(matched_codes) == 1:
            ac_chunks[matched_codes[0]].extend(row_texts)

    return {code: "\n".join(parts) for code, parts in ac_chunks.items()}


def scan_verification_and_signoff(
    repo_root: Path,
    tracked_paths: set[str] | None,
    rt_module: Any,
    declared_all: set[str],
    declared_by_id: Mapping[str, str],
    active_code_endpoints: list[dict[str, Any]],
    has_git_head: bool,
) -> tuple[dict[str, Any], dict[str, list[dict[str, Any]]]]:
    """Scan all active `doc/` status cards for sign-off candidates and offline git-log staleness."""
    doc_dir = repo_root / "doc"
    impl_counts_all: collections.Counter[str] = collections.Counter()
    candidates: list[dict[str, Any]] = []
    verified_cards: list[dict[str, Any]] = []
    stale_cards: list[dict[str, Any]] = []
    authoritative_cards_by_id: dict[str, list[dict[str, Any]]] = collections.defaultdict(list)
    ring_diff_cache: dict[str, bool] = {}

    high_conf_paths_by_id: dict[str, set[str]] = collections.defaultdict(set)
    for ep in active_code_endpoints:
        if ep.get("binding_scope") == "row_or_section":
            high_conf_paths_by_id[ep["trace_id"].lower()].add(ep["code_path"])

    for md in iter_pruned_files(doc_dir, suffixes=frozenset({".md"})):
        rel = md.relative_to(repo_root).as_posix()
        if rt_module.tracked_markdown_excluded(rel):
            continue
        if tracked_paths is not None and rel not in tracked_paths:
            continue
        text = md.read_text(encoding="utf-8", errors="replace")
        vis_lines = visible_markdown_lines(text)
        total_lines = len(text.splitlines())
        definitions = dict(
            re.findall(r"^\s*\[([^\]]+)\]:\s*(\S+)", "\n".join(ln for _, ln in vis_lines), re.M)
        )
        product_ac_ctx = _extract_product_ac_context(vis_lines) if rel.startswith("doc/product/") else {}

        # (level, clean_title, inherited_trace_id, inherited_from_decl, heading_line)
        headings: list[tuple[int, str, str | None, bool, int]] = []
        current_card: dict[str, Any] = {}

        def flush_card(end_line: int) -> None:
            nonlocal current_card
            if "impl_status" not in current_card:
                current_card = {}
                return
            status = current_card["impl_status"]
            if status not in IMPL_STATUS_ALLOWED:
                current_card = {}
                return
            impl_counts_all[status] += 1
            card_title = current_card.get("title") or Path(rel).stem
            trace_id = current_card.get("trace_id")
            design_status = current_card.get("design_status")
            evidence_raw = current_card.get("evidence_raw", "")
            baseline_raw = current_card.get("baseline_raw", "")
            remaining_raw = current_card.get("remaining_raw", "")
            ac_raw = current_card.get("ac_raw", "")
            prose_ctx = current_card.get("prose_context", "")
            impl_line = current_card["impl_line"]
            start_line = current_card.get("start_line", impl_line)
            baseline_sha = _extract_card_baseline_sha(baseline_raw, evidence_raw)

            if trace_id and declared_by_id.get(trace_id.lower()) == rel:
                authoritative_cards_by_id[trace_id.lower()].append(
                    {
                        "card_title": card_title,
                        "path": rel,
                        "line": impl_line,
                        "start_line": start_line,
                        "end_line": max(start_line, end_line),
                        "trace_id": trace_id,
                        "design_status": design_status,
                        "impl_status": status,
                        "baseline_sha": baseline_sha,
                        "card_text": "\n".join(
                            part
                            for part in (evidence_raw, baseline_raw, remaining_raw, ac_raw, prose_ctx)
                            if part
                        ),
                    }
                )

            if status == "已实现待验证":
                if not rel.startswith("doc/product/"):
                    tier = "Tier-E"
                    needs_human = False
                else:
                    linked_ac_codes = {
                        m.upper()
                        for m in AC_CODE_RE.findall(
                            f"{card_title}\n{remaining_raw}\n{ac_raw}\n{prose_ctx}"
                        )
                    }
                    for m_req in REQ_TO_AC_HEAD_RE.findall(card_title):
                        cand_ac = f"AC-{m_req}".upper()
                        if cand_ac in product_ac_ctx:
                            linked_ac_codes.add(cand_ac)
                    ac_extra = "\n".join(
                        product_ac_ctx[c] for c in sorted(linked_ac_codes) if c in product_ac_ctx
                    )
                    probe_text = f"{remaining_raw}\n{ac_raw}\n{prose_ctx}\n{ac_extra}"
                    if HUMAN_OR_L4B_EVIDENCE_RE.search(probe_text):
                        tier = "Tier-P2"
                        needs_human = True
                    else:
                        tier = "Tier-P1"
                        needs_human = False
                candidates.append(
                    {
                        "tier": tier,
                        "card_title": card_title,
                        "path": rel,
                        "line": impl_line,
                        "trace_id": trace_id,
                        "design_status": design_status,
                        "baseline_sha": baseline_sha,
                        "remaining_scope": remaining_raw or None,
                        "requires_human_or_l4b_evidence": needs_human,
                    }
                )
            elif status == "已验证":
                direct_code_paths: set[str] = set()
                historical_candidates: set[str] = set()
                for field_txt in (evidence_raw, baseline_raw):
                    if not field_txt:
                        continue
                    for lnk in rt_module._extract_line_links(field_txt, definitions):
                        resolved = rt_module._resolve_code_link_or_path(
                            lnk, rel, repo_root, is_repo_relative=False
                        )
                        if resolved is not None:
                            direct_code_paths.add(resolved[0])
                        hist_norm = _normalize_historical_code_candidate(
                            lnk, rel, is_repo_relative=False
                        )
                        if hist_norm is not None:
                            historical_candidates.add(hist_norm)
                    for m_bare in rt_module.BARE_REPO_CODE_RE.finditer(field_txt):
                        cand = m_bare.group(0).rstrip(".,;:`')]>")
                        resolved = rt_module._resolve_code_link_or_path(
                            cand, rel, repo_root, is_repo_relative=True
                        )
                        if resolved is not None:
                            direct_code_paths.add(resolved[0])
                        hist_norm = _normalize_historical_code_candidate(
                            cand, rel, is_repo_relative=True
                        )
                        if hist_norm is not None:
                            historical_candidates.add(hist_norm)
                mapped_paths_set = set(direct_code_paths)
                if trace_id:
                    mapped_paths_set.update(high_conf_paths_by_id.get(trace_id.lower(), set()))

                resolved_oid = (
                    _resolve_git_commit_oid(repo_root, baseline_sha)
                    if (has_git_head and baseline_sha)
                    else None
                )
                baseline_tree_paths = (
                    _list_tree_paths_at_commit(repo_root, resolved_oid)
                    if resolved_oid is not None
                    else set()
                )
                for hcand in historical_candidates:
                    if hcand in baseline_tree_paths or any(
                        bp.startswith(hcand + "/") for bp in baseline_tree_paths
                    ):
                        mapped_paths_set.add(hcand)

                if tracked_paths is not None:
                    allowed_universe = tracked_paths | baseline_tree_paths
                    mapped_paths = sorted(
                        p
                        for p in mapped_paths_set
                        if p in allowed_universe
                        or any(tp.startswith(p + "/") for tp in allowed_universe)
                    )
                else:
                    mapped_paths = sorted(mapped_paths_set)

                verified_entry = {
                    "card_title": card_title,
                    "path": rel,
                    "line": impl_line,
                    "trace_id": trace_id,
                    "baseline_sha": baseline_sha,
                    "mapped_code_paths": mapped_paths,
                }
                verified_cards.append(verified_entry)

                if has_git_head:
                    if not baseline_sha:
                        stale_cards.append(
                            {
                                **verified_entry,
                                "staleness_reason": "missing_baseline_sha",
                                "staleness_signal": "high_signal",
                                "commits_since_baseline": None,
                                "latest_commit": None,
                                "changed_paths_since_baseline": [],
                                "high_signal_changed_paths": [],
                            }
                        )
                    elif resolved_oid is None:
                        stale_cards.append(
                            {
                                **verified_entry,
                                "staleness_reason": "unresolvable_baseline_sha",
                                "staleness_signal": "high_signal",
                                "commits_since_baseline": None,
                                "latest_commit": None,
                                "changed_paths_since_baseline": [],
                                "high_signal_changed_paths": [],
                            }
                        )
                    elif mapped_paths:
                        n_commits, latest = _count_commits_touching_paths_since(
                            repo_root, resolved_oid, mapped_paths
                        )
                        if n_commits > 0:
                            signal, chg_paths, high_paths = _classify_verified_card_staleness(
                                repo_root, resolved_oid, mapped_paths, ring_diff_cache
                            )
                            stale_cards.append(
                                {
                                    **verified_entry,
                                    "staleness_reason": "mapped_code_changed_since_baseline",
                                    "staleness_signal": signal,
                                    "commits_since_baseline": n_commits,
                                    "latest_commit": latest,
                                    "changed_paths_since_baseline": chg_paths,
                                    "high_signal_changed_paths": high_paths,
                                }
                            )
            current_card = {}

        for line_no, line in vis_lines:
            stripped = line.lstrip()
            if stripped.startswith((">", "|")):
                continue
            m_head = HEADING_LINE_RE.match(line)
            if m_head:
                flush_card(max(1, line_no - 1))
                lvl = len(m_head.group(1))
                raw_title = re.sub(r"<[^>]+>", "", m_head.group(2)).strip()
                while headings and headings[-1][0] >= lvl:
                    headings.pop()
                inherited_tid = headings[-1][2] if headings else None
                inherited_decl = headings[-1][3] if headings else False
                headings.append((lvl, raw_title, inherited_tid, inherited_decl, line_no))
                continue

            # Detect Trace ID declaration inside current heading section (prefer explicit Trace ID: over Trace refs:).
            if "Trace" in line:
                m_tid = TRACE_ID_RE.search(line)
                if m_tid and m_tid.group(0).lower() in declared_all:
                    tid_low = "O7-REQ-" + m_tid.group(0)[7:].lower()
                    is_decl_line = bool(TRACE_DECL_LINE_RE.match(line))
                    if headings:
                        lvl, ttl, prev_tid, prev_decl, h_lno = headings[-1]
                        if is_decl_line or not prev_decl or prev_tid is None:
                            headings[-1] = (lvl, ttl, tid_low, is_decl_line or prev_decl, h_lno)
                    if "impl_status" not in current_card:
                        if is_decl_line or not current_card.get("trace_id_from_decl"):
                            current_card["trace_id"] = tid_low
                            if is_decl_line:
                                current_card["trace_id_from_decl"] = True

            m_field = CARD_FIELD_LINE_RE.match(line)
            if m_field:
                fname, fval = m_field.group(1), m_field.group(2).strip()
                clean_tok = fval.strip("`").strip().rstrip("。；; ")
                if fname == "系统设计状态":
                    if "impl_status" in current_card:
                        flush_card(max(1, line_no - 1))
                    current_card["design_status"] = clean_tok
                    current_card.setdefault("start_line", headings[-1][4] if headings else line_no)
                    current_card.setdefault("title", headings[-1][1] if headings else Path(rel).stem)
                    current_card.setdefault("trace_id", headings[-1][2] if headings else None)
                elif fname == "实现状态":
                    if "impl_status" in current_card:
                        flush_card(max(1, line_no - 1))
                    current_card["impl_status"] = clean_tok
                    current_card["impl_line"] = line_no
                    current_card.setdefault("start_line", headings[-1][4] if headings else line_no)
                    current_card.setdefault("title", headings[-1][1] if headings else Path(rel).stem)
                    current_card.setdefault("trace_id", headings[-1][2] if headings else None)
                elif fname == "实现与验证依据":
                    current_card["evidence_raw"] = fval
                elif fname == "核对日期与基线":
                    current_card["baseline_raw"] = fval
                elif fname == "剩余范围":
                    current_card["remaining_raw"] = fval
                elif fname == "验收":
                    current_card["ac_raw"] = fval
            else:
                if stripped and headings:
                    prev_ctx = current_card.get("prose_context", "")
                    if len(prev_ctx) < 1000:
                        current_card["prose_context"] = (prev_ctx + " " + stripped).strip()

        flush_card(max(1, total_lines))

    tier_counts = {
        "Tier-E": sum(1 for c in candidates if c["tier"] == "Tier-E"),
        "Tier-P1": sum(1 for c in candidates if c["tier"] == "Tier-P1"),
        "Tier-P2": sum(1 for c in candidates if c["tier"] == "Tier-P2"),
    }
    tier_order = {"Tier-E": 0, "Tier-P1": 1, "Tier-P2": 2}
    candidates.sort(key=lambda c: (tier_order.get(c["tier"], 9), c["path"], c["line"]))
    stale_cards.sort(key=lambda c: (c["path"], c["line"]))
    high_stale = [c for c in stale_cards if c.get("staleness_signal") == "high_signal"]
    low_stale = [c for c in stale_cards if c.get("staleness_signal") != "high_signal"]

    return (
        {
            "all_corpus_impl_status_counts": dict(sorted(impl_counts_all.items())),
            "ready_for_signoff_total": len(candidates),
            "signoff_candidates_by_tier": tier_counts,
            "signoff_candidates": candidates,
            "verified_cards_total": len(verified_cards),
            "verified_stale_cards_count": len(stale_cards),
            "verified_high_signal_stale_cards_count": len(high_stale),
            "verified_low_signal_drift_cards_count": len(low_stale),
            "verified_stale_cards": stale_cards,
            "verified_high_signal_stale_cards": high_stale,
            "verified_low_signal_drift_cards": low_stale,
        },
        authoritative_cards_by_id,
    )


def parse_static_ring_rules(boundary_script: Path) -> list[tuple[int, list[str]]]:
    """Parse `crate_to_ring_static()` case arms directly from check-pr-boundaries.sh."""
    if not boundary_script.is_file() or boundary_script.is_symlink():
        return []
    raw = boundary_script.read_text(encoding="utf-8", errors="replace")
    m = re.search(r"^crate_to_ring_static\(\)\s*\{([\s\S]*?)^\}", raw, re.MULTILINE)
    if not m:
        return []
    body = re.sub(r"\\\r?\n\s*", "", m.group(1))
    rules: list[tuple[int, list[str]]] = []
    arm_re = re.compile(r"(?:^|;;|\bin)\s*([^()\n;]+?)\)\s*echo\s+([0-3])\s*;;", re.MULTILINE)
    for arm in arm_re.finditer(body):
        raw_pats = arm.group(1).strip()
        if raw_pats == "*":
            continue
        ring = int(arm.group(2))
        pats = [p.strip() for p in raw_pats.split("|") if p.strip()]
        if pats:
            rules.append((ring, pats))
    return rules


def collect_workspace_ring_stats(repo_root: Path) -> dict[str, Any]:
    root_resolved = repo_root.resolve()
    manifest_path = root_resolved / "Cargo.toml"
    if not manifest_path.is_file() or manifest_path.is_symlink():
        return {
            "workspace_crates_total": 0,
            "ring_counts": {},
            "unmapped_crates": [],
            "manifest_errors": ["missing root Cargo.toml"],
            "member_dirs": [],
        }

    try:
        root_toml = tomllib.loads(manifest_path.read_text(encoding="utf-8"))
    except Exception as exc:
        return {
            "workspace_crates_total": 0,
            "ring_counts": {},
            "unmapped_crates": [],
            "manifest_errors": [f"failed to parse root Cargo.toml: {exc}"],
            "member_dirs": [],
        }

    raw_members = ((root_toml.get("workspace") or {}).get("members")) or []
    member_dirs: list[Path] = []
    manifest_errors: list[str] = []
    for pattern in raw_members:
        if not isinstance(pattern, str):
            continue
        if any(ch in pattern for ch in "*?["):
            matched = sorted(root_resolved.glob(pattern))
        else:
            matched = [root_resolved / pattern]
        for candidate in matched:
            if candidate.is_symlink():
                manifest_errors.append(f"symlink workspace member refused: {pattern}")
                continue
            try:
                resolved = candidate.resolve()
                resolved.relative_to(root_resolved)
            except ValueError:
                manifest_errors.append(f"workspace member escapes repo root: {pattern}")
                continue
            if (resolved / "Cargo.toml").is_file() and not (resolved / "Cargo.toml").is_symlink():
                member_dirs.append(resolved)
            else:
                manifest_errors.append(f"missing member Cargo.toml: {pattern}")

    boundary_script = root_resolved / "scripts/check-pr-boundaries.sh"
    if not boundary_script.is_file():
        boundary_script = SCRIPTS_DIR / "check-pr-boundaries.sh"
    static_rules = parse_static_ring_rules(boundary_script)

    manifests_by_name: dict[str, dict[str, Any]] = {}
    ordered_crates: list[tuple[str, Path]] = []
    for mdir in member_dirs:
        try:
            data = tomllib.loads((mdir / "Cargo.toml").read_text(encoding="utf-8"))
        except Exception as exc:
            manifest_errors.append(f"invalid TOML in {mdir.relative_to(root_resolved)}: {exc}")
            continue
        pkg = data.get("package") or {}
        name = pkg.get("name")
        if isinstance(name, str) and name:
            manifests_by_name[name] = data
            ordered_crates.append((name, mdir))

    def static_ring(crate_name: str) -> int:
        for ring, pats in static_rules:
            if any(fnmatch.fnmatchcase(crate_name, pat) for pat in pats):
                return ring
        return -1

    def resolve_ring(crate_name: str, visited: frozenset[str] = frozenset()) -> int:
        direct = static_ring(crate_name)
        if direct >= 0:
            return direct
        if crate_name in visited:
            return -1
        next_visited = visited | {crate_name}
        data = manifests_by_name.get(crate_name)
        if data is None:
            for prefix in ("crates", "tools"):
                cand = root_resolved / prefix / crate_name / "Cargo.toml"
                if cand.is_file() and not cand.is_symlink():
                    try:
                        data = tomllib.loads(cand.read_text(encoding="utf-8"))
                    except Exception:
                        data = None
                    break
        if not isinstance(data, dict):
            return -1
        ci_meta = (((data.get("package") or {}).get("metadata") or {}).get("ci"))
        if isinstance(ci_meta, dict):
            sr = ci_meta.get("slice_ring")
            sf = ci_meta.get("split_from")
            if isinstance(sr, str) and re.fullmatch(r"L[0-3]", sr.strip()):
                return int(sr.strip()[1])
            if isinstance(sf, str) and re.fullmatch(r"[a-z0-9_]+", sf.strip()):
                return resolve_ring(sf.strip(), next_visited)
        return -1

    ring_counts: collections.Counter[str] = collections.Counter()
    unmapped: list[str] = []
    for crate_name, _mdir in ordered_crates:
        r = resolve_ring(crate_name)
        if r >= 0:
            ring_counts[f"L{r}"] += 1
        else:
            unmapped.append(crate_name)

    return {
        "workspace_crates_total": len(ordered_crates),
        "ring_counts": {k: ring_counts[k] for k in sorted(ring_counts)},
        "unmapped_crates": sorted(unmapped),
        "manifest_errors": manifest_errors,
        "member_dirs": [m for _, m in ordered_crates],
    }


def count_code_markers_and_trace_refs(
    repo_root: Path,
    member_dirs: list[Path],
    declared_ids: set[str],
    tracked_paths: set[str] | None,
) -> dict[str, int]:
    dark_count = 0
    dead_code_count = 0
    for mdir in member_dirs:
        for rs in iter_pruned_files(mdir, suffixes=frozenset({".rs"})):
            rel = rs.relative_to(repo_root).as_posix()
            if tracked_paths is not None and rel not in tracked_paths:
                continue
            text = rs.read_text(encoding="utf-8", errors="replace")
            for line in text.splitlines():
                if DARK_MARKER_RE.search(line):
                    dark_count += 1
                if ALLOW_DEAD_CODE_RE.search(line):
                    dead_code_count += 1

    code_trace_ids: set[str] = set()
    for sub in ("crates", "tools", "scripts"):
        for fpath in iter_pruned_files(repo_root / sub, suffixes=CODE_SCAN_SUFFIXES):
            rel = fpath.relative_to(repo_root).as_posix()
            if tracked_paths is not None and rel not in tracked_paths:
                continue
            text = fpath.read_text(encoding="utf-8", errors="ignore")
            for m in ANY_TRACE_TOKEN_RE.findall(text):
                low = m.lower()
                if low in declared_ids:
                    code_trace_ids.add(low)

    return {
        "governed_dark_markers_count": dark_count,
        "governed_allow_dead_code_count": dead_code_count,
        "code_direct_trace_ids_count": len(code_trace_ids),
    }


def _gh_safe_error(proc: subprocess.CompletedProcess[str], endpoint: str) -> str:
    stderr = (proc.stderr or "").lower()
    if "401" in stderr or "auth" in stderr or "login" in stderr:
        return f"gh authentication unavailable for {endpoint}"
    if "404" in stderr:
        return f"gh repository/endpoint not found for {endpoint}"
    if "403" in stderr or "rate limit" in stderr:
        return f"gh rate-limited or forbidden for {endpoint}"
    return f"gh api failed with exit code {proc.returncode} for {endpoint}"


def fetch_live_github_items(
    repo_slug: str, environ: Mapping[str, str]
) -> tuple[list[dict[str, Any]], list[dict[str, Any]]]:
    if not REPO_SLUG_RE.fullmatch(repo_slug):
        raise ValueError(f"invalid --github OWNER/REPO slug: {repo_slug!r}")

    def fetch_paginated(endpoint: str) -> list[dict[str, Any]]:
        try:
            proc = subprocess.run(
                ["gh", "api", "--paginate", "--slurp", endpoint],
                capture_output=True,
                text=True,
                env=dict(environ),
                timeout=60,
                check=False,
            )
        except FileNotFoundError as exc:
            raise RuntimeError("gh CLI is not installed on PATH") from exc
        except subprocess.TimeoutExpired as exc:
            raise RuntimeError(f"gh api timed out for {endpoint}") from exc
        if proc.returncode != 0:
            raise RuntimeError(_gh_safe_error(proc, endpoint))
        raw = json.loads(proc.stdout or "[]")
        items: list[dict[str, Any]] = []
        if isinstance(raw, list):
            for page in raw:
                if isinstance(page, list):
                    items.extend(x for x in page if isinstance(x, dict))
                elif isinstance(page, dict):
                    items.append(page)
        return items

    issues_all = fetch_paginated(f"repos/{repo_slug}/issues?state=open&per_page=100")
    issues_only = [item for item in issues_all if "pull_request" not in item]
    prs_only = fetch_paginated(f"repos/{repo_slug}/pulls?state=open&per_page=100")
    return issues_only, prs_only


def fetch_recent_merged_github_prs(
    repo_slug: str, env: Mapping[str, str], *, per_page: int = 50
) -> list[dict[str, Any]]:
    if not REPO_SLUG_RE.match(repo_slug):
        raise ValueError(f"invalid GitHub OWNER/REPO slug: {repo_slug!r}")
    endpoint = f"repos/{repo_slug}/pulls?state=closed&base=main&sort=updated&direction=desc&per_page={per_page}"
    proc = subprocess.run(
        ["gh", "api", endpoint],
        capture_output=True,
        text=True,
        timeout=30,
        env=dict(env),
        check=False,
    )
    if proc.returncode != 0:
        raise RuntimeError(_gh_safe_error(proc, endpoint))
    payload = json.loads(proc.stdout)
    if not isinstance(payload, list):
        raise RuntimeError(f"unexpected non-list JSON from gh api {endpoint}")
    return [pr for pr in payload if isinstance(pr, dict) and pr.get("merged_at")]


def _extract_label_names(item: dict[str, Any]) -> set[str]:
    names: set[str] = set()
    for entry in item.get("labels") or []:
        if isinstance(entry, str):
            names.add(entry.strip())
        elif isinstance(entry, dict) and isinstance(entry.get("name"), str):
            names.add(entry["name"].strip())
    return names


def _extract_body_slice_type(visible_body: str) -> str | None:
    for line in visible_body.splitlines():
        m = SLICE_BODY_RE.match(line)
        if m:
            return m.group(1)
    return None


def _extract_title_slice_type(title: str) -> str | None:
    m_title = SLICE_TITLE_RE.search(title)
    if not m_title:
        return None
    tok = m_title.group(1)
    return tok if tok.lower() in CANONICAL_SLICE_TYPES else None


def _extract_slice_type(title: str, visible_body: str) -> str:
    body_slice = _extract_body_slice_type(visible_body)
    if body_slice:
        return body_slice
    m_title = SLICE_TITLE_RE.search(title)
    return m_title.group(1) if m_title else "Unknown"


def _is_dependency_bot_pr(
    pr: dict[str, Any], labels_lower: set[str], *, has_body_slice: bool
) -> bool:
    for field in ("user", "author"):
        actor = pr.get(field)
        if isinstance(actor, dict):
            login = str(actor.get("login") or "").strip().lower()
            if login in DEPENDENCY_BOT_LOGINS:
                return True
    head_obj = pr.get("head")
    head_ref = (
        (head_obj.get("ref") if isinstance(head_obj, dict) else None)
        or pr.get("headRefName")
        or ""
    )
    if str(head_ref).strip().lower().startswith(("dependabot/", "renovate/")):
        return True
    if "dependencies" in labels_lower and not has_body_slice:
        return True
    return False


def _card_lines_modified_since_merge(
    repo_root: Path,
    merge_oid: str,
    doc_rel: str,
    start_line: int,
    end_line: int,
    diff_cache: dict[tuple[str, str], list[tuple[int, int]]],
) -> bool:
    cache_key = (merge_oid, doc_rel)
    ranges = diff_cache.get(cache_key)
    if ranges is None:
        parent_oid = _resolve_git_commit_oid(repo_root, f"{merge_oid}^")
        cmd = (
            ["git", "-C", str(repo_root), "diff", "-U0", parent_oid, "--", doc_rel]
            if parent_oid is not None
            else ["git", "-C", str(repo_root), "show", "-U0", "--format=", merge_oid, "--", doc_rel]
        )
        try:
            proc = subprocess.run(
                cmd,
                capture_output=True,
                text=True,
                errors="replace",
                timeout=10,
                check=False,
            )
        except (OSError, subprocess.TimeoutExpired):
            proc = None
        parsed_ranges: list[tuple[int, int]] = []
        if proc is not None and proc.returncode == 0:
            for ln in proc.stdout.splitlines():
                if not ln.startswith("@@"):
                    continue
                m_hunk = re.search(r"\+(\d+)(?:,(\d+))?\s*@@", ln)
                if not m_hunk:
                    continue
                h_start = int(m_hunk.group(1))
                h_count = int(m_hunk.group(2)) if m_hunk.group(2) is not None else 1
                h_end = h_start + max(0, h_count - 1)
                parsed_ranges.append((h_start, max(h_start, h_end)))
        diff_cache[cache_key] = parsed_ranges
        ranges = parsed_ranges
    return any(not (r_end < start_line or r_start > end_line) for r_start, r_end in ranges)


def _extract_active_code_open_issue_numbers(
    open_issues: list[dict[str, Any]] | None,
) -> set[int]:
    active_nums: set[int] = set()
    for iss in open_issues or ():
        if not isinstance(iss, dict) or "pull_request" in iss:
            continue
        state = str(iss.get("state") or "OPEN").upper()
        if state == "CLOSED":
            continue
        num = int(iss.get("number", 0))
        if num <= 0:
            continue
        lbls = {lbl.lower() for lbl in _extract_label_names(iss)}
        if "type:test" in lbls:
            continue
        if "type:code" in lbls or "implementation:active" in lbls:
            active_nums.add(num)
    return active_nums


def _extract_pr_referenced_issue_numbers(pr_num: int, title: str, visible_body: str) -> list[int]:
    found: set[int] = set()
    for m_rel in RELATED_ISSUE_LINE_RE.finditer(visible_body):
        for n_str in re.findall(r"#(\d+)\b", m_rel.group(1)):
            found.add(int(n_str))
    for n_str in BODY_ISSUE_KEYWORD_RE.findall(visible_body):
        found.add(int(n_str))
    for n_str in TITLE_ISSUE_REF_RE.findall(title):
        found.add(int(n_str))
    found.discard(pr_num)
    found.discard(0)
    return sorted(found)


def audit_recent_business_pr_card_sync(
    repo_root: Path,
    merged_prs: list[dict[str, Any]],
    authoritative_cards_by_id: Mapping[str, list[dict[str, Any]]],
    declared_all: set[str],
    *,
    mode: str,
    has_git_head: bool,
    open_issues: list[dict[str, Any]] | None = None,
) -> dict[str, Any]:
    audited_prs = 0
    unlogged_by_card: dict[tuple[str, int], dict[str, Any]] = {}
    in_progress_by_card: dict[tuple[str, int], dict[str, Any]] = {}
    diff_cache: dict[tuple[str, str], list[tuple[int, int]]] = {}
    active_code_open_issues = _extract_active_code_open_issue_numbers(open_issues)

    for pr in merged_prs:
        if not isinstance(pr, dict):
            continue
        is_merged = bool(
            pr.get("merged_at")
            or pr.get("mergedAt")
            or str(pr.get("state") or "").upper() == "MERGED"
        )
        if not is_merged:
            continue
        base_obj = pr.get("base")
        base_ref = (
            (base_obj.get("ref") if isinstance(base_obj, dict) else None)
            or pr.get("baseRefName")
            or "main"
        )
        if str(base_ref) != "main":
            continue

        num = int(pr.get("number", 0))
        title = pr.get("title") or ""
        visible_body = visible_markdown_text(pr.get("body") or "")
        slice_type = _extract_slice_type(title, visible_body)
        if slice_type.lower() not in BUSINESS_SLICE_TYPES:
            continue

        raw_merge_sha = pr.get("merge_commit_sha") or (
            pr.get("mergeCommit", {}).get("oid")
            if isinstance(pr.get("mergeCommit"), dict)
            else None
        )
        merge_oid: str | None = None
        if has_git_head and raw_merge_sha:
            merge_oid = _resolve_git_commit_oid(repo_root, str(raw_merge_sha))
            if merge_oid is None or not _is_git_ancestor(repo_root, merge_oid, "HEAD"):
                continue

        valid_ids = sorted(
            {
                m.lower()
                for m in TRACE_ID_RE.findall(visible_body)
                if m.lower() != RESERVED_EXAMPLE_ID and m.lower() in declared_all
            }
        )
        if not valid_ids:
            continue
        audited_prs += 1

        for tid_low in valid_ids:
            for card in authoritative_cards_by_id.get(tid_low, ()):
                card_txt = card.get("card_text", "")
                cited_pr = bool(
                    num > 0
                    and re.search(rf"(?:(?<!\w)#{num}\b|/pull/{num}(?!\d))", card_txt)
                )
                cited_sha = bool(
                    merge_oid
                    and any(
                        merge_oid.startswith(m_hex.group(1).lower())
                        for m_hex in re.finditer(
                            r"(?<![0-9a-fA-F-])([0-9a-fA-F]{7,40})(?![0-9a-fA-F-])",
                            card_txt,
                        )
                    )
                )
                cited_directly = cited_pr or cited_sha
                if cited_directly:
                    continue

                card_base_sha = card.get("baseline_sha")
                if has_git_head and merge_oid and card_base_sha:
                    card_base_oid = _resolve_git_commit_oid(repo_root, card_base_sha)
                    if card_base_oid and _is_git_ancestor(repo_root, merge_oid, card_base_oid):
                        continue

                if has_git_head and merge_oid and _card_lines_modified_since_merge(
                    repo_root,
                    merge_oid,
                    card["path"],
                    card["start_line"],
                    card["end_line"],
                    diff_cache,
                ):
                    continue

                ref_issues = _extract_pr_referenced_issue_numbers(num, title, visible_body)
                active_epic_issues = [n for n in ref_issues if n in active_code_open_issues]
                target_map = in_progress_by_card if active_epic_issues else unlogged_by_card
                key = (card["path"], card["line"])
                entry = target_map.get(key)
                if entry is None:
                    entry = {
                        "card_title": card["card_title"],
                        "path": card["path"],
                        "line": card["line"],
                        "trace_id": card["trace_id"],
                        "impl_status": card["impl_status"],
                        "baseline_sha": card_base_sha,
                        "unlogged_prs": [],
                    }
                    target_map[key] = entry
                if not any(p["number"] == num for p in entry["unlogged_prs"]):
                    pr_record: dict[str, Any] = {
                        "number": num,
                        "slice_type": slice_type,
                        "merge_commit_sha": merge_oid or raw_merge_sha,
                        "title": title,
                    }
                    if active_epic_issues:
                        pr_record["active_epic_issues"] = active_epic_issues
                    entry["unlogged_prs"].append(pr_record)

    unlogged_list = sorted(unlogged_by_card.values(), key=lambda c: (c["path"], c["line"]))
    for item in unlogged_list:
        item["unlogged_prs"].sort(key=lambda p: p["number"], reverse=True)

    in_progress_list = sorted(in_progress_by_card.values(), key=lambda c: (c["path"], c["line"]))
    for item in in_progress_list:
        item["unlogged_prs"].sort(key=lambda p: p["number"], reverse=True)

    return {
        "recent_business_card_sync_mode": mode,
        "recent_merged_business_prs_audited": audited_prs,
        "recent_business_unlogged_cards_count": len(unlogged_list),
        "recent_business_unlogged_cards": unlogged_list,
        "recent_business_in_progress_epic_cards_count": len(in_progress_list),
        "recent_business_in_progress_epic_cards": in_progress_list,
    }


def audit_github_governance(
    issues: list[dict[str, Any]],
    prs: list[dict[str, Any]],
    declared_ids: set[str],
    mode: str,
) -> dict[str, Any]:
    pure_issues = [iss for iss in issues if isinstance(iss, dict) and "pull_request" not in iss]
    missing_type: list[int] = []
    mutex_conflicts: list[int] = []
    issues_with_trace = 0
    unique_issue_trace_ids: set[str] = set()
    undeclared_issue_refs: list[dict[str, Any]] = []

    for iss in pure_issues:
        num = int(iss.get("number", 0))
        labels = _extract_label_names(iss)
        if not any(lbl.startswith("type:") for lbl in labels):
            missing_type.append(num)
        if "status:active" in labels and "status:blocked" in labels:
            mutex_conflicts.append(num)
        visible = visible_markdown_text((iss.get("title") or "") + "\n" + (iss.get("body") or ""))
        found = sorted({m.lower() for m in ANY_TRACE_TOKEN_RE.findall(visible)})
        if found:
            issues_with_trace += 1
            for tid in found:
                if tid == RESERVED_EXAMPLE_ID or tid not in declared_ids:
                    undeclared_issue_refs.append({"number": num, "id": tid})
                else:
                    unique_issue_trace_ids.add(tid)

    biz_active_total = 0
    biz_active_compliant = 0
    biz_missing_trace: list[int] = []
    biz_draft_count = 0
    biz_override_count = 0
    non_biz_count = 0
    undeclared_pr_refs: list[dict[str, Any]] = []
    exempt_dep_bot_count = 0
    missing_title_slice: list[int] = []
    missing_body_slice: list[int] = []
    feat_on_bugfix_slice: list[int] = []
    title_body_slice_mismatch: list[dict[str, Any]] = []

    for pr in prs:
        if not isinstance(pr, dict):
            continue
        num = int(pr.get("number", 0))
        title = pr.get("title") or ""
        visible_body = visible_markdown_text(pr.get("body") or "")
        labels_lower = {lbl.lower() for lbl in _extract_label_names(pr)}
        is_draft = bool(pr.get("isDraft") or pr.get("draft"))
        has_override = "pr-boundary-override" in labels_lower
        body_slice = _extract_body_slice_type(visible_body)
        title_slice = _extract_title_slice_type(title)
        slice_type = _extract_slice_type(title, visible_body)

        if _is_dependency_bot_pr(pr, labels_lower, has_body_slice=(body_slice is not None)):
            exempt_dep_bot_count += 1
        else:
            if body_slice is None or body_slice.lower() not in CANONICAL_SLICE_TYPES:
                missing_body_slice.append(num)
            if slice_type.lower() == "bugfix" and FEAT_PREFIX_AFTER_SLICE_RE.match(title):
                feat_on_bugfix_slice.append(num)
            if title_slice is None:
                missing_title_slice.append(num)
            elif (
                body_slice is not None
                and body_slice.lower() in CANONICAL_SLICE_TYPES
                and title_slice.lower() != body_slice.lower()
            ):
                title_body_slice_mismatch.append(
                    {"number": num, "title_slice": title_slice, "body_slice": body_slice}
                )

        # Match check-pr-boundaries.sh validate_pr_body_trace_refs(): only PR body carries formal Trace-Refs.
        all_body_tokens = sorted({m.lower() for m in ANY_TRACE_TOKEN_RE.findall(visible_body)})
        has_invalid_body_token = False
        if not is_draft and not has_override:
            for tid in all_body_tokens:
                if tid == RESERVED_EXAMPLE_ID or not TRACE_ID_RE.fullmatch(tid) or tid not in declared_ids:
                    undeclared_pr_refs.append({"number": num, "id": tid})
                    has_invalid_body_token = True

        if slice_type.lower() in BUSINESS_SLICE_TYPES:
            if is_draft:
                biz_draft_count += 1
                continue
            if has_override:
                biz_override_count += 1
                continue
            biz_active_total += 1
            valid_found = {
                m.lower()
                for m in TRACE_ID_RE.findall(visible_body)
                if m.lower() != RESERVED_EXAMPLE_ID and m.lower() in declared_ids
            }
            if valid_found and not has_invalid_body_token:
                biz_active_compliant += 1
            else:
                biz_missing_trace.append(num)
        else:
            non_biz_count += 1

    return {
        "mode": mode,
        "open_issues_total": len(pure_issues),
        "open_issues_with_type_label": len(pure_issues) - len(missing_type),
        "open_issues_missing_type_label": sorted(missing_type),
        "open_issues_mutex_conflicts": sorted(mutex_conflicts),
        "open_issues_citing_trace_ids": issues_with_trace,
        "open_issues_unique_trace_ids": len(unique_issue_trace_ids),
        "open_issues_undeclared_trace_ids": sorted(
            undeclared_issue_refs, key=lambda x: (x["number"], x["id"])
        ),
        "open_prs_total": len(prs),
        "open_business_prs_active_total": biz_active_total,
        "open_business_prs_active_compliant": biz_active_compliant,
        "open_business_prs_missing_trace": sorted(biz_missing_trace),
        "open_business_prs_draft": biz_draft_count,
        "open_business_prs_override": biz_override_count,
        "open_non_business_prs_total": non_biz_count,
        "open_prs_undeclared_trace_ids": sorted(
            undeclared_pr_refs, key=lambda x: (x["number"], x["id"])
        ),
        "open_prs_exempt_dependency_bot": exempt_dep_bot_count,
        "open_prs_missing_title_slice_tag": sorted(missing_title_slice),
        "open_prs_missing_body_slice_type": sorted(missing_body_slice),
        "open_prs_feat_on_bugfix_slice": sorted(feat_on_bugfix_slice),
        "open_prs_title_body_slice_mismatch": sorted(
            title_body_slice_mismatch, key=lambda x: x["number"]
        ),
    }


def build_three_tier_report(
    repo_root: Path,
    *,
    github_repo: str | None = None,
    github_issues_json: Path | None = None,
    github_prs_json: Path | None = None,
    github_merged_prs_json: Path | None = None,
    check_github_hygiene_issues: bool = False,
    environ: Mapping[str, str] | None = None,
) -> dict[str, Any]:
    env = os.environ if environ is None else environ
    root = repo_root.resolve()
    rt = _load_sibling_module("oasis7_requirement_trace", "requirement-trace.py")
    rh = _load_sibling_module("oasis7_check_rust_hygiene", "check-rust-hygiene.py")
    dct = _load_sibling_module(
        "oasis7_check_doc_cargo_test_commands", "check-doc-cargo-test-commands.py"
    )

    head_oid = detect_git_head(root)
    tracked_paths = list_tracked_rel_paths(root) if head_oid is not None else None
    index = rt.build_index(str(root))
    if head_oid is not None:
        tracked_check = rt.check_tracked(root, head="HEAD", worktree=True)
        det_errors = list(tracked_check["errors"])
        tracked_files_count = tracked_check["files_scanned"]
    else:
        det_errors = [
            d for d in index["diagnostics"] if d.get("code") in rt.DETERMINISTIC_ERROR_CODES
        ]
        tracked_files_count = sum(
            1 for rel in index["documents"] if not rt.tracked_markdown_excluded(rel)
        )

    def _in_active_scope(rel_path: str) -> bool:
        if rt.tracked_markdown_excluded(rel_path):
            return False
        if tracked_paths is not None and rel_path not in tracked_paths:
            return False
        return True

    def _code_endpoint_tracked(code_rel: str) -> bool:
        if tracked_paths is None:
            return True
        return code_rel in tracked_paths or any(
            tp.startswith(code_rel + "/") for tp in tracked_paths
        )

    active_records = [
        r
        for r in index["records"]
        if _in_active_scope((r.get("source") or {}).get("path", ""))
    ]
    declarations = [r for r in active_records if r.get("role") == "declaration"]
    references = [r for r in active_records if r.get("role") != "declaration"]

    declared_by_id: dict[str, str] = {}
    for rec in declarations:
        declared_by_id[rec["id"].lower()] = (rec.get("source") or {}).get("path", "")

    declared_all = set(declared_by_id.keys())
    product_declared = {
        tid for tid, path in declared_by_id.items() if path.startswith("doc/product/")
    }
    professional_declared = declared_all - product_declared

    active_code_endpoints = [
        ep
        for ep in index.get("code_endpoints", [])
        if _in_active_scope(ep.get("design_path", ""))
        and ep.get("trace_id", "").lower() in declared_all
        and _code_endpoint_tracked(ep.get("code_path", ""))
    ]
    mapped_high_ids = {
        ep["trace_id"].lower()
        for ep in active_code_endpoints
        if ep.get("binding_scope") == "row_or_section"
    }
    mapped_any_ids = {ep["trace_id"].lower() for ep in active_code_endpoints}
    unique_mapped_code_paths = {ep["code_path"] for ep in active_code_endpoints}

    doc_dir = root / "doc"
    prof_design_docs: list[str] = []
    layer2_mentioned: set[str] = set()
    for md in iter_pruned_files(doc_dir, suffixes=frozenset({".md"})):
        rel = md.relative_to(root).as_posix()
        if tracked_paths is not None and rel not in tracked_paths:
            continue
        if is_professional_design_rel(rel):
            prof_design_docs.append(rel)
        if rel.startswith("doc/product/") or rt.tracked_markdown_excluded(rel):
            continue
        visible = visible_markdown_text(md.read_text(encoding="utf-8", errors="replace"))
        for match in ANY_TRACE_TOKEN_RE.findall(visible):
            layer2_mentioned.add(match.lower())

    cargo_test_advisories = dct.check_docs(root, [root / p for p in sorted(prof_design_docs)])

    formal_non_product_refs = {
        r["id"].lower()
        for r in references
        if not ((r.get("source") or {}).get("path") or "").startswith("doc/product/")
    }
    formal_layer2_design_refs_by_id: dict[str, set[str]] = {}
    for r in references:
        ref_path = (r.get("source") or {}).get("path") or ""
        if is_layer2_design_or_standard_rel(ref_path):
            formal_layer2_design_refs_by_id.setdefault(r["id"].lower(), set()).add(ref_path)

    covered_product = product_declared & layer2_mentioned
    orphan_product = sorted(product_declared - layer2_mentioned)
    formal_covered_product = product_declared & formal_non_product_refs
    covered_professional = {
        tid
        for tid in professional_declared
        if is_layer2_design_or_standard_rel(declared_by_id.get(tid, ""))
        or bool(formal_layer2_design_refs_by_id.get(tid, set()) - {declared_by_id.get(tid, "")})
    }
    orphan_professional = sorted(professional_declared - covered_professional)

    layer1 = scan_product_layer(root, tracked_paths)
    layer1["declared_product_trace_ids"] = len(product_declared)

    verification_and_signoff, authoritative_cards_by_id = scan_verification_and_signoff(
        root,
        tracked_paths,
        rt,
        declared_all,
        declared_by_id,
        active_code_endpoints,
        has_git_head=(head_oid is not None),
    )

    ring_stats = collect_workspace_ring_stats(root)
    member_dirs: list[Path] = ring_stats.pop("member_dirs", [])
    marker_stats = count_code_markers_and_trace_refs(
        root, member_dirs, declared_all, tracked_paths
    )

    token = env.get("GITHUB_TOKEN") or env.get("GH_TOKEN")
    hygiene_gh_repo = github_repo if (check_github_hygiene_issues and github_repo) else ""
    orphans = rh.check_orphan_rust_files(root)
    dark_violations = rh.check_workspace_dark_markers(
        root, github_repo=hygiene_gh_repo, github_token=token
    )
    dead_violations = rh.check_workspace_allow_dead_code(
        root, github_repo=hygiene_gh_repo, github_token=token
    )
    seen_v: set[str] = set()
    hygiene_violations: list[str] = []
    for v in [*dark_violations, *dead_violations]:
        key = "|".join(p.strip() for p in v.split("|", 2)[:2]) if "|" in v else v
        if key not in seen_v:
            seen_v.add(key)
            hygiene_violations.append(v)

    snap_issues: list[dict[str, Any]] | None = None
    if github_repo:
        live_issues, live_prs = fetch_live_github_items(github_repo, env)
        gh_gov = audit_github_governance(live_issues, live_prs, declared_all, mode="live_gh")
        live_merged_prs = fetch_recent_merged_github_prs(github_repo, env)
        verification_and_signoff.update(
            audit_recent_business_pr_card_sync(
                root,
                live_merged_prs,
                authoritative_cards_by_id,
                declared_all,
                mode="live_gh",
                has_git_head=(head_oid is not None),
                open_issues=live_issues,
            )
        )
    elif github_issues_json is not None and github_prs_json is not None:
        snap_issues = json.loads(github_issues_json.read_text(encoding="utf-8"))
        snap_prs = json.loads(github_prs_json.read_text(encoding="utf-8"))
        if not isinstance(snap_issues, list) or not isinstance(snap_prs, list):
            raise ValueError("GitHub issue/PR snapshot JSON files must contain a JSON list")
        gh_gov = audit_github_governance(snap_issues, snap_prs, declared_all, mode="snapshot")
    else:
        gh_gov = {"mode": "offline_skipped"}

    if not github_repo:
        if github_merged_prs_json is not None:
            snap_merged = json.loads(github_merged_prs_json.read_text(encoding="utf-8"))
            if not isinstance(snap_merged, list):
                raise ValueError("GitHub merged PR snapshot JSON file must contain a JSON list")
            verification_and_signoff.update(
                audit_recent_business_pr_card_sync(
                    root,
                    snap_merged,
                    authoritative_cards_by_id,
                    declared_all,
                    mode="snapshot",
                    has_git_head=(head_oid is not None),
                    open_issues=snap_issues,
                )
            )
        else:
            verification_and_signoff.update(
                {
                    "recent_business_card_sync_mode": "offline_skipped",
                    "recent_merged_business_prs_audited": 0,
                    "recent_business_unlogged_cards_count": 0,
                    "recent_business_unlogged_cards": [],
                    "recent_business_in_progress_epic_cards_count": 0,
                    "recent_business_in_progress_epic_cards": [],
                }
            )

    coverage_pct = (
        round(100.0 * len(covered_product) / len(product_declared), 2)
        if product_declared
        else 100.0
    )
    prof_coverage_pct = (
        round(100.0 * len(covered_professional) / len(professional_declared), 2)
        if professional_declared
        else 100.0
    )
    l2_l3_high_pct = (
        round(100.0 * len(mapped_high_ids) / len(declared_all), 2)
        if declared_all
        else 100.0
    )
    l2_l3_any_pct = (
        round(100.0 * len(mapped_any_ids) / len(declared_all), 2)
        if declared_all
        else 100.0
    )
    layer2 = {
        "tracked_markdown_files": tracked_files_count,
        "formal_trace_records": len(active_records),
        "declaration_records": len(declarations),
        "reference_records": len(references),
        "deterministic_trace_errors_count": len(det_errors),
        "deterministic_trace_errors": det_errors,
        "total_unique_declared_ids": len(declared_all),
        "professional_declared_ids": len(professional_declared),
        "professional_design_docs_count": len(prof_design_docs),
        "product_to_layer2_covered_count": len(covered_product),
        "product_to_layer2_coverage_pct": coverage_pct,
        "formal_field_covered_product_count": len(formal_covered_product),
        "orphan_product_trace_ids": orphan_product,
        "professional_to_layer2_covered_count": len(covered_professional),
        "professional_to_layer2_coverage_pct": prof_coverage_pct,
        "orphan_professional_trace_ids": orphan_professional,
        "l2_to_l3_mapped_trace_ids_count": len(mapped_high_ids),
        "l2_to_l3_mapped_coverage_pct": l2_l3_high_pct,
        "l2_to_l3_any_scope_trace_ids_count": len(mapped_any_ids),
        "l2_to_l3_any_scope_coverage_pct": l2_l3_any_pct,
        "l2_to_l3_unique_code_paths_count": len(unique_mapped_code_paths),
        "advisory_stale_doc_cargo_test_commands_count": len(cargo_test_advisories),
        "advisory_stale_doc_cargo_test_commands": cargo_test_advisories,
    }

    layer3 = {
        **ring_stats,
        "orphan_rust_files": orphans,
        "rust_hygiene_violations_count": len(orphans) + len(hygiene_violations),
        "rust_hygiene_violations": hygiene_violations,
        **marker_stats,
        "github_governance": gh_gov,
    }

    blocking_findings: list[str] = []
    if layer1["invalid_status_values"]:
        blocking_findings.append(
            f"invalid_product_status_values ({len(layer1['invalid_status_values'])})"
        )
    if layer1["design_other_unverified"]:
        blocking_findings.append(
            f"non_root_design_status_unverified ({len(layer1['design_other_unverified'])})"
        )
    if det_errors:
        blocking_findings.append(f"deterministic_trace_errors ({len(det_errors)})")
    if orphan_product:
        blocking_findings.append(f"orphan_product_trace_ids ({len(orphan_product)})")
    if orphan_professional:
        blocking_findings.append(
            f"orphan_professional_trace_ids ({len(orphan_professional)})"
        )
    if ring_stats["manifest_errors"]:
        blocking_findings.append(f"workspace_manifest_errors ({len(ring_stats['manifest_errors'])})")
    if ring_stats["unmapped_crates"]:
        blocking_findings.append(f"unmapped_ring_crates ({len(ring_stats['unmapped_crates'])})")
    if orphans:
        blocking_findings.append(f"orphan_rust_files ({len(orphans)})")
    if hygiene_violations:
        blocking_findings.append(f"rust_hygiene_violations ({len(hygiene_violations)})")
    if gh_gov["mode"] != "offline_skipped":
        if gh_gov["open_issues_missing_type_label"]:
            blocking_findings.append(
                f"open_issues_missing_type_label ({len(gh_gov['open_issues_missing_type_label'])})"
            )
        if gh_gov["open_issues_mutex_conflicts"]:
            blocking_findings.append(
                f"open_issues_mutex_conflicts ({len(gh_gov['open_issues_mutex_conflicts'])})"
            )
        if gh_gov["open_issues_undeclared_trace_ids"]:
            blocking_findings.append(
                f"open_issues_undeclared_trace_ids ({len(gh_gov['open_issues_undeclared_trace_ids'])})"
            )
        if gh_gov["open_business_prs_missing_trace"]:
            blocking_findings.append(
                f"open_business_prs_missing_trace ({len(gh_gov['open_business_prs_missing_trace'])})"
            )
        if gh_gov["open_prs_undeclared_trace_ids"]:
            blocking_findings.append(
                f"open_prs_undeclared_trace_ids ({len(gh_gov['open_prs_undeclared_trace_ids'])})"
            )

    return {
        "schema_version": SCHEMA_VERSION,
        "generated_at": datetime.now(timezone.utc).isoformat(timespec="seconds").replace("+00:00", "Z"),
        "head": head_oid,
        "ok": len(blocking_findings) == 0,
        "blocking_findings": blocking_findings,
        "layer1_product": layer1,
        "layer2_design_and_trace": layer2,
        "layer3_execution_and_code": layer3,
        "verification_and_signoff": verification_and_signoff,
    }


def render_text_report(
    report: dict[str, Any], *, show_signoff_candidates: bool = False
) -> str:
    l1 = report["layer1_product"]
    l2 = report["layer2_design_and_trace"]
    l3 = report["layer3_execution_and_code"]
    vs = report["verification_and_signoff"]
    gh = l3["github_governance"]
    verdict = "OK" if report["ok"] else f"FAIL ({', '.join(report['blocking_findings'])})"
    head_str = (report["head"] or "non-git")[:12]

    d_summary = ", ".join(f"{k}={v}" for k, v in l1["design_status_counts"].items()) or "none"
    i_summary = ", ".join(f"{k}={v}" for k, v in l1["impl_status_counts"].items()) or "none"
    r_summary = ", ".join(f"{k}={v}" for k, v in l3["ring_counts"].items()) or "none"
    tiers = vs["signoff_candidates_by_tier"]

    lines = [
        f"=== Oasis7 Three-Tier Development & Traceability Summary ({verdict}) ===",
        f"  HEAD                     : {head_str}",
        f"  Generated At             : {report['generated_at']}",
        "",
        "[Layer 1] Product Requirements & Dual-Status Cards",
        f"  Product Docs             : {l1['product_docs_count']}",
        f"  Declared Product IDs     : {l1['declared_product_trace_ids']}",
        f"  Design Status Cards      : {l1['design_status_cards_total']} ({d_summary}; non-root unverified={len(l1['design_other_unverified'])})",
        f"  Impl Status Cards        : {l1['impl_status_cards_total']} ({i_summary})",
        f"  Sign-Off Queue (All Doc) : {vs['ready_for_signoff_total']} ready (Tier-E={tiers['Tier-E']}, Tier-P1={tiers['Tier-P1']}, Tier-P2={tiers['Tier-P2']}); verified={vs['verified_cards_total']} (stale={vs['verified_stale_cards_count']}: high-signal={vs['verified_high_signal_stale_cards_count']}, low-signal={vs['verified_low_signal_drift_cards_count']})",
        "",
        "[Layer 2] Professional System Designs & Cross-Layer Traceability",
        f"  Tracked Markdown Files   : {l2['tracked_markdown_files']}",
        f"  Professional Design Docs : {l2['professional_design_docs_count']}",
        f"  Formal Trace Records     : {l2['formal_trace_records']} (declarations={l2['declaration_records']}, references={l2['reference_records']})",
        f"  Unique Declared IDs      : {l2['total_unique_declared_ids']} (product={l1['declared_product_trace_ids']}, professional={l2['professional_declared_ids']})",
        f"  Product -> Layer2 Cover  : {l2['product_to_layer2_covered_count']}/{l1['declared_product_trace_ids']} ({l2['product_to_layer2_coverage_pct']}%, orphans={len(l2['orphan_product_trace_ids'])}, formal-field={l2['formal_field_covered_product_count']})",
        f"  Prof -> Layer2 Cover     : {l2['professional_to_layer2_covered_count']}/{l2['professional_declared_ids']} ({l2['professional_to_layer2_coverage_pct']}%, orphans={len(l2['orphan_professional_trace_ids'])})",
        f"  Layer2 -> Layer3 Mapped  : {l2['l2_to_l3_mapped_trace_ids_count']}/{l2['total_unique_declared_ids']} ({l2['l2_to_l3_mapped_coverage_pct']}%, incl-doc-scoped={l2['l2_to_l3_any_scope_trace_ids_count']}, code-paths={l2['l2_to_l3_unique_code_paths_count']})",
        f"  Doc Cargo-Test Advisory  : {l2['advisory_stale_doc_cargo_test_commands_count']} unmatched filter(s)",
        f"  Deterministic Errors     : {l2['deterministic_trace_errors_count']}",
        "",
        "[Layer 3] Architecture Rings, Rust Hygiene & Task Governance",
        f"  Workspace Crates         : {l3['workspace_crates_total']} ({r_summary}; unmapped={len(l3['unmapped_crates'])})",
        f"  Rust Hygiene Violations  : {l3['rust_hygiene_violations_count']} (orphans={len(l3['orphan_rust_files'])})",
        f"  Governed Code Markers    : dark={l3['governed_dark_markers_count']}, allow(dead_code)={l3['governed_allow_dead_code_count']}, code-trace-ids={l3['code_direct_trace_ids_count']}",
    ]
    if gh["mode"] == "offline_skipped":
        lines.append("  GitHub Issues / PRs      : skipped (offline mode; pass --github OWNER/REPO to query)")
    else:
        lines.append(
            f"  Open Issues ({gh['mode']})  : {gh['open_issues_total']} "
            f"(type:*={gh['open_issues_with_type_label']}/{gh['open_issues_total']}, "
            f"mutex-conflicts={len(gh['open_issues_mutex_conflicts'])}, "
            f"citing-trace={gh['open_issues_citing_trace_ids']} -> {gh['open_issues_unique_trace_ids']} IDs, "
            f"undeclared={len(gh['open_issues_undeclared_trace_ids'])})"
        )
        lines.append(
            f"  Open PRs ({gh['mode']})     : {gh['open_prs_total']} "
            f"(active-business-compliant={gh['open_business_prs_active_compliant']}/{gh['open_business_prs_active_total']}, "
            f"draft-business={gh['open_business_prs_draft']}, "
            f"override-business={gh['open_business_prs_override']}, "
            f"non-business={gh['open_non_business_prs_total']}, "
            f"missing-title-slice={len(gh['open_prs_missing_title_slice_tag'])}, "
            f"missing-body-slice={len(gh['open_prs_missing_body_slice_type'])}, "
            f"feat-on-bugfix={len(gh['open_prs_feat_on_bugfix_slice'])}, "
            f"exempt-dep-bot={gh['open_prs_exempt_dependency_bot']}, "
            f"undeclared-pr-trace={len(gh['open_prs_undeclared_trace_ids'])})"
        )
        if vs.get("recent_business_card_sync_mode") != "offline_skipped":
            lines.append(
                f"  Recent Biz PR Card Sync  : audited={vs['recent_merged_business_prs_audited']}, "
                f"unlogged-cards={vs['recent_business_unlogged_cards_count']}, "
                f"in-progress-epic-cards={vs.get('recent_business_in_progress_epic_cards_count', 0)}"
            )

    if show_signoff_candidates:
        lines.append("")
        lines.append("[Sign-Off Candidates & Offline Verified Staleness Audit]")
        if not vs["signoff_candidates"]:
            lines.append("  Sign-Off Candidates      : none")
        else:
            for item in vs["signoff_candidates"]:
                flag = " [human/L4B evidence required]" if item["requires_human_or_l4b_evidence"] else ""
                tid_str = item["trace_id"] or "no-trace-id"
                sha_str = f", baseline={item['baseline_sha'][:12]}" if item["baseline_sha"] else ""
                lines.append(
                    f"  - [{item['tier']}]{flag} {item['path']}:{item['line']} :: {item['card_title']} ({tid_str}{sha_str})"
                )
        if vs["verified_stale_cards"]:
            lines.append("  Verified Stale Cards     :")
            for st in vs["verified_stale_cards"]:
                sig = st.get("staleness_signal", "high_signal")
                lines.append(
                    f"  - [STALE:{st['staleness_reason']}][{sig}] {st['path']}:{st['line']} :: {st['card_title']} "
                    f"(baseline={st['baseline_sha']}, commits={st['commits_since_baseline']})"
                )
        if vs.get("recent_business_unlogged_cards"):
            lines.append("  Unlogged Business PR Cards:")
            for uc in vs["recent_business_unlogged_cards"]:
                pr_tags = ", ".join(f"#{p['number']}[{p['slice_type']}]" for p in uc["unlogged_prs"])
                lines.append(
                    f"  - [UNLOGGED:{uc['impl_status']}] {uc['path']}:{uc['line']} :: {uc['card_title']} "
                    f"(prs={pr_tags})"
                )
        if vs.get("recent_business_in_progress_epic_cards"):
            lines.append("  In-Progress Epic Business PR Cards (deferred until code closeout):")
            for ic in vs["recent_business_in_progress_epic_cards"]:
                pr_tags = ", ".join(
                    f"#{p['number']}[{p['slice_type']}->issues:{','.join('#' + str(i) for i in p.get('active_epic_issues', ())) }]"
                    for p in ic["unlogged_prs"]
                )
                lines.append(
                    f"  - [IN_PROGRESS_EPIC:{ic['impl_status']}] {ic['path']}:{ic['line']} :: {ic['card_title']} "
                    f"(prs={pr_tags})"
                )
    return "\n".join(lines)


def main(argv: list[str] | None = None, *, environ: Mapping[str, str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Generate Oasis7 three-tier development system & traceability summary."
    )
    parser.add_argument(
        "--repo-root",
        type=Path,
        default=SCRIPTS_DIR.parent,
        help="Repository root directory (defaults to parent of scripts/)",
    )
    parser.add_argument(
        "--format",
        choices=("text", "json"),
        default="text",
        help="Output format: human-readable terminal summary ('text') or structured JSON ('json')",
    )
    parser.add_argument(
        "--github",
        metavar="OWNER/REPO",
        default=None,
        help="Optional live GitHub repository slug for open Issues and open PRs audit via gh CLI",
    )
    parser.add_argument(
        "--github-issues-json",
        type=Path,
        default=None,
        help="Optional offline JSON file containing open GitHub issues list (requires --github-prs-json)",
    )
    parser.add_argument(
        "--github-prs-json",
        type=Path,
        default=None,
        help="Optional offline JSON file containing open GitHub pull requests list (requires --github-issues-json)",
    )
    parser.add_argument(
        "--github-merged-prs-json",
        type=Path,
        default=None,
        help="Optional offline JSON file containing recent merged GitHub pull requests for status-card sync audit",
    )
    parser.add_argument(
        "--check-github-hygiene-issues",
        action="store_true",
        help="Also live-verify Rust `// dark:` and `#[allow(dead_code)]` `#<issue>` states via --github",
    )
    parser.add_argument(
        "--signoff-candidates",
        action="store_true",
        help="Print deterministic Tier-E / Tier-P1 / Tier-P2 sign-off candidates and verified-card offline staleness list",
    )
    parser.add_argument(
        "--strict",
        action="store_true",
        help="Exit with code 1 when any blocking three-tier governance finding is detected",
    )
    args = parser.parse_args(argv)

    if args.github and (
        args.github_issues_json or args.github_prs_json or args.github_merged_prs_json
    ):
        print(
            "three-tier-report: ERROR: --github cannot be combined with --github-issues-json/--github-prs-json",
            file=sys.stderr,
        )
        return 2
    if bool(args.github_issues_json) != bool(args.github_prs_json):
        print(
            "three-tier-report: ERROR: --github-issues-json and --github-prs-json must be supplied together",
            file=sys.stderr,
        )
        return 2
    if args.check_github_hygiene_issues and not args.github:
        print(
            "three-tier-report: ERROR: --check-github-hygiene-issues requires --github OWNER/REPO",
            file=sys.stderr,
        )
        return 2
    if not args.repo_root.is_dir():
        print(
            f"three-tier-report: ERROR: repository root does not exist: {args.repo_root}",
            file=sys.stderr,
        )
        return 2

    try:
        report = build_three_tier_report(
            args.repo_root,
            github_repo=args.github,
            github_issues_json=args.github_issues_json,
            github_prs_json=args.github_prs_json,
            github_merged_prs_json=args.github_merged_prs_json,
            check_github_hygiene_issues=args.check_github_hygiene_issues,
            environ=environ,
        )
    except (OSError, RuntimeError, ValueError, json.JSONDecodeError) as exc:
        print(f"three-tier-report: ERROR: {exc}", file=sys.stderr)
        return 2

    if args.format == "json":
        print(json.dumps(report, ensure_ascii=False, indent=2))
    else:
        print(render_text_report(report, show_signoff_candidates=args.signoff_candidates))

    if args.strict and not report["ok"]:
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
