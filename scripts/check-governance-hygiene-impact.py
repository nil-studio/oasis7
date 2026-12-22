#!/usr/bin/env python3
"""Read-only semantic impact candidate analyzer and deterministic doc-path checker (#8192).

Capabilities:
1. `check_explicit_doc_paths`: deterministic check on active Markdown files for
   backtick-wrapped explicit repository paths (`crates/*`, `scripts/*`, `tools/*`,
   `.github/workflows/*.yml`) and `cargo ... -p <pkg>` workspace package names.
   Skips archive/evidence/devlog docs and placeholder/glob examples.
2. `analyze_semantic_impact`: read-only report over `base..head` combining deleted
   paths, touched `O7-REQ-*` Trace IDs, reverse Markdown links, and modified Rust
   public crate surfaces to surface untouched active documentation/test consumers
   while explicitly reporting `unknown_coverage` boundaries.

Standard library only (Python 3.11+). Never mutates repository files.
"""

from __future__ import annotations

import argparse
import json
import os
import posixpath
import re
import subprocess
import sys
import tomllib
from pathlib import Path
from urllib.parse import unquote, urlsplit

SCHEMA_VERSION = 1

SKIP_DOC_DIR_PARTS = frozenset({"archive", "evidence", "node_modules", "target", "third_party", "vendor", ".git"})
ACTIVE_ROOT_DOCS = frozenset({"README.md", "README.en.md", "AGENTS.md", "human.md", "testing-manual.md"})
ACTIVE_DOC_PREFIXES = ("doc/", ".agents/", "skills/", "site/")
DOC_PATCH_PATHSPECS = (
    *sorted(ACTIVE_ROOT_DOCS),
    *(f":(glob){prefix}**/*.md" for prefix in ACTIVE_DOC_PREFIXES),
)

INLINE_CODE_RE = re.compile(
    r"(?<![\\`])(?:\\\\)*(?P<ticks>`+)(?!`)(?P<code>.*?)(?<!`)(?P=ticks)(?!`)"
)
HTML_COMMENT_RE = re.compile(r"<!--[\s\S]*?-->")
FENCED_BLOCK_RE = re.compile(r"(?m)^ {0,3}(`{3,}|~{3,}).*?^ {0,3}\1[ \t]*$", re.DOTALL)
MD_LINK_RE = re.compile(r"\[[^\]]*\]\(\s*<?([^)\s>]+)>?(?:\s+[^)]*)?\)")
REF_LINK_DEF_RE = re.compile(r"^\s*\[([^\]]+)\]:\s*<?(\S+?)>?(?:\s+[\"'(].*)?$")
REF_LINK_USE_RE = re.compile(r"\[([^\]]+)\]\[([^\]]*)\]")

EXPLICIT_PATH_TOKEN_RE = re.compile(
    r"^(?:\./)?(?P<path>"
    r"(?:crates|tools)/[A-Za-z0-9_.-]+(?:/[A-Za-z0-9_./-]+)?"
    r"|scripts/[A-Za-z0-9_./-]+"
    r"|\.github/workflows/[A-Za-z0-9_.-]+\.ya?ml"
    r")(?::\d+(?:-\d+)?)?(?:#[A-Za-z0-9_.-]+)?$"
)
HISTORICAL_PATH_PREFIX_RE = re.compile(
    r"(?:"
    r"(?:已退役|已删除|已下线|已拆解|历史|前身|(?<![\w])原|(?<![依仍照])旧)"
    r"(?:的)?(?:职责切片|脚本|路径|入口|文件|目录|工作流(?:包装器)?|包|测试|薄包装|兼容壳|受跟踪|egui)?"
    r"(?:调用)?[ \t:：（(]*"
    r"|已(?:按|随|由)[ \t]*[`#0-9]+[ \t]*(?:下线并删除|退役并删除|下线|退役|移除|删除)[ \t]*"
    r"|(?:禁止向|严禁向|不再向(?:源码根目录)?|物理将)[ \t]*"
    r"|(?:计划中的|规划中的|尚未落仓的)[ \t:：]*"
    r")$"
    r"|\b(?:legacy|retired|removed|superseded|deleted|older|future|planned|proposed|unimplemented)"
    r"(?:[ \t]+(?:script|path|entry(?: point)?|file|directory|workflow|package|fixture))?[ \t:：]*$",
    re.I,
)
HISTORICAL_PATH_SUFFIX_RE = re.compile(
    r"^(?:[ \t]*(?:（[^）]*）|\([^)]*\)))?[ \t]*(?:"
    r"(?:[（(，,][ \t]*)?(?:已(?:随|由|按)[ \t]*[`#0-9]+[ \t]*(?:退役|移除|删除|下线)"
    r"|已(?:于|在)[ \t]*[`#0-9]+(?:[（(][^）)]*[）)])?[ \t]*从"
    r"|已从(?:根[ \t]*)?"
    r"|已(?:退役|移除|删除|下线|拆解)"
    r"|均已(?:退役|移除|删除|下线)"
    r"|原有源码与测试已"
    r"|移出[ \t]*Git[ \t]*跟踪"
    r"|历史路径已迁出|的旧调用|对应单测已随[ \t]*[`#0-9]+[ \t]*移除"
    r"|历史聚合|历史兼容伞包|(?:兼容)?伞包退役"
    r"|[0-9]{4}-[0-9]{2}-[0-9]{2}[ \t]+基线已拆解"
    r"|(?:manual[ \t]+)?workflow[ \t]+(?:was|is|has been)[ \t]+(?:retired|removed|superseded|deleted)\b"
    r"|(?:(?:was|is|has been)[ \t]+)?(?:retired|removed|superseded|deleted)\b)"
    r"|\|[ \t]*(?:\*\*)?(?:Retired|Removed|Deleted|Superseded|已退役|已删除|已下线)\b)",
    re.I,
)
CHAINED_PREFIX_LIST_RE = re.compile(
    r"(?:`[^`\n]+`(?:[ \t]*(?:（[^）\n]*）|\([^)\n]*\)))?[ \t]*(?:、|与)[ \t]*)+$"
)
CHAINED_SUFFIX_LIST_RE = re.compile(
    r"^(?:[ \t]*(?:（[^）\n]*）|\([^)\n]*\))?[ \t]*(?:、|与)[ \t]*`[^`\n]+`)+"
)
CARGO_PKG_RE = re.compile(r"\bcargo\s+(?:test|check|build|run|clippy|bench)\b[^\n`]*?\s(?:-p|--package)\s+([A-Za-z0-9_-]+)")
PLACEHOLDER_CHARS = frozenset("*?[]{}<>$")
PLACEHOLDER_SUBSTRINGS = ("...", "YYYY", "yyyy", "<", ">", "example", "placeholder", "sample")

TRACE_ID_RE = re.compile(
    r"(?<![\w-])O7-REQ-[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}(?![\w-])"
)
RUST_PUB_DIFF_RE = re.compile(
    r"^[+-]\s*pub(?:\s*\(\s*crate\s*\))?\s+(?:async\s+)?(?:unsafe\s+)?(?:fn|struct|enum|trait|type|const|mod)\s+([A-Za-z_][A-Za-z0-9_]*)"
)


def _git(repo_root: Path, *args: str, errors: str = "strict") -> str:
    proc = subprocess.run(
        ["git", "-C", str(repo_root), *args],
        capture_output=True,
        text=True,
        errors=errors,
        check=False,
    )
    if proc.returncode != 0:
        stderr = proc.stderr.strip() or f"git {' '.join(args[:2])} exited {proc.returncode}"
        raise ValueError(stderr)
    return proc.stdout


def resolve_commit(repo_root: Path, ref: str) -> str:
    if not ref or not ref.strip():
        raise ValueError("git ref must be non-empty")
    return _git(repo_root, "rev-parse", "--verify", f"{ref.strip()}^{{commit}}").strip()


def is_active_doc_path(rel_path: str) -> bool:
    norm = rel_path.replace("\\", "/").removeprefix("./")
    if not norm.endswith(".md"):
        return False
    if norm.startswith("doc/devlog/") or "/doc/devlog/" in norm:
        return False
    parts = Path(norm).parts
    if any(part in SKIP_DOC_DIR_PARTS for part in parts):
        return False
    if any(part.lower() in ("templates", "fixtures") for part in parts[:-1]):
        return False
    if norm in ACTIVE_ROOT_DOCS:
        return True
    return norm.startswith(ACTIVE_DOC_PREFIXES)


def strip_html_comments_preserving_lines(text: str) -> str:
    return HTML_COMMENT_RE.sub(lambda m: "\n" * m.group(0).count("\n"), text)


def load_workspace_packages(repo_root: Path) -> dict[str, str]:
    """Return {package_name: repo_relative_dir} from root Cargo.toml and member manifests."""
    packages: dict[str, str] = {}
    root_manifest = repo_root / "Cargo.toml"
    if not root_manifest.is_file():
        raise ValueError(f"missing workspace Cargo.toml under {repo_root}")
    data = tomllib.loads(root_manifest.read_text(encoding="utf-8"))
    members = data.get("workspace", {}).get("members", [])
    excludes = set(data.get("workspace", {}).get("exclude", []))
    for member in members:
        matched = sorted(repo_root.glob(member)) if any(c in member for c in "*?[") else [repo_root / member]
        for crate_dir in matched:
            rel = crate_dir.relative_to(repo_root).as_posix()
            manifest = crate_dir / "Cargo.toml"
            if rel in excludes or not manifest.is_file():
                continue
            pkg_data = tomllib.loads(manifest.read_text(encoding="utf-8"))
            pkg_name = pkg_data.get("package", {}).get("name")
            if isinstance(pkg_name, str) and pkg_name:
                packages[pkg_name] = rel
            packages.setdefault(crate_dir.name, rel)
    return packages


def collect_tracked_paths(repo_root: Path) -> set[str]:
    if (repo_root / ".git").exists():
        out = _git(repo_root, "ls-files", "-z")
        tracked = {entry for entry in out.split("\0") if entry}
        if tracked:
            return tracked
    paths: set[str] = set()
    for root, dirs, files in os.walk(repo_root):
        dirs[:] = [d for d in dirs if d not in {".git", "target", "node_modules", "__pycache__"}]
        for name in files:
            paths.add((Path(root) / name).relative_to(repo_root).as_posix())
    return paths


BUILD_OUTPUT_SEGMENTS = frozenset({"dist", ".viewer-test-dist", "target", "pkg", "node_modules", "out", "output"})


def _is_placeholder_token(raw: str) -> bool:
    if any(ch in raw for ch in PLACEHOLDER_CHARS):
        return True
    lower = raw.lower()
    return any(sub in lower for sub in PLACEHOLDER_SUBSTRINGS)


def _is_build_output_subpath(rel_candidate: str, tracked_dirs: set[str], repo_root: Path) -> bool:
    norm = posixpath.normpath(rel_candidate).removeprefix("./")
    parts = Path(norm).parts
    if len(parts) >= 3 and parts[0] in ("crates", "tools") and any(seg in BUILD_OUTPUT_SEGMENTS for seg in parts[2:]):
        owner = f"{parts[0]}/{parts[1]}"
        return owner in tracked_dirs or (repo_root / owner).is_dir()
    return False


def _path_exists_in_repo(
    rel_candidate: str,
    repo_root: Path,
    tracked_paths: set[str],
    tracked_dirs: set[str],
    *,
    allow_filesystem_fallback: bool = True,
) -> bool:
    norm = posixpath.normpath(rel_candidate).removeprefix("./")
    if norm in tracked_paths or norm in tracked_dirs:
        return True
    if _is_build_output_subpath(norm, tracked_dirs, repo_root):
        return True
    if not allow_filesystem_fallback:
        return False
    target = repo_root / norm
    return target.exists()


def _resolve_local_owner_root(rel_doc: str) -> str | None:
    norm = rel_doc.replace("\\", "/").removeprefix("./")
    parts = norm.split("/")
    if len(parts) >= 4 and parts[0] == ".agents" and parts[1] == "skills":
        return f".agents/skills/{parts[2]}"
    if len(parts) >= 3 and parts[0] in ("skills", "crates", "tools"):
        return f"{parts[0]}/{parts[1]}"
    return None


def _is_historical_or_planned_context(line: str, start: int, end: int) -> bool:
    before = line[:start]
    if HISTORICAL_PATH_PREFIX_RE.search(before):
        return True
    m_chain_pre = CHAINED_PREFIX_LIST_RE.search(before)
    if m_chain_pre and HISTORICAL_PATH_PREFIX_RE.search(before[: m_chain_pre.start()]):
        return True

    after = line[end:]
    if HISTORICAL_PATH_SUFFIX_RE.match(after):
        return True
    m_chain_suf = CHAINED_SUFFIX_LIST_RE.match(after)
    if m_chain_suf and HISTORICAL_PATH_SUFFIX_RE.match(after[m_chain_suf.end() :]):
        return True

    return False


def _build_tracked_dirs(tracked_paths: set[str]) -> set[str]:
    tracked_dirs: set[str] = set()
    for item in tracked_paths:
        parent = posixpath.dirname(item)
        while parent and parent != ".":
            tracked_dirs.add(parent)
            parent = posixpath.dirname(parent)
    return tracked_dirs


def _scan_line_for_doc_findings(
    rel_doc: str,
    lineno: int,
    line: str,
    in_fence: bool,
    repo_root: Path,
    tracked_paths: set[str],
    tracked_dirs: set[str],
    workspace_packages: dict[str, str],
    seen: set[tuple[str, int, str, str]],
    findings: list[dict[str, object]],
    deleted_paths: set[str] | None,
    allow_filesystem_fallback: bool = True,
    ref_link_defs: dict[str, str] | None = None,
) -> None:
    owner_root = _resolve_local_owner_root(rel_doc)
    inline_code_ranges = (
        []
        if in_fence
        else [(match.start(), match.end()) for match in INLINE_CODE_RE.finditer(line)]
    )
    spans = [(line, 0, len(line))] if in_fence else [
        (match.group("code").strip(), match.start(), match.end())
        for match in INLINE_CODE_RE.finditer(line)
    ]
    for span, start, end in spans:
        if not span or (deleted_paths is None and _is_placeholder_token(span)):
            continue
        token = span.strip()
        if deleted_paths is None:
            token = token.rstrip(".,;:)")
        m_path = EXPLICIT_PATH_TOKEN_RE.match(token)
        if m_path and not _is_historical_or_planned_context(line, start, end):
            candidate = m_path.group("path").rstrip("/")
            local_candidate = (
                f"{owner_root}/{candidate}"
                if owner_root and candidate.startswith("scripts/")
                else None
            )
            if deleted_paths is None:
                exists_root = _path_exists_in_repo(
                    candidate,
                    repo_root,
                    tracked_paths,
                    tracked_dirs,
                    allow_filesystem_fallback=allow_filesystem_fallback,
                )
                exists_local = bool(
                    local_candidate
                    and _path_exists_in_repo(
                        local_candidate,
                        repo_root,
                        tracked_paths,
                        tracked_dirs,
                        allow_filesystem_fallback=allow_filesystem_fallback,
                    )
                )
                missing = not _is_placeholder_token(candidate) and not (exists_root or exists_local)
                rule_id = "DOC_MISSING_REPO_PATH"
            else:
                local_still_exists = bool(
                    local_candidate
                    and _path_exists_in_repo(
                        local_candidate,
                        repo_root,
                        tracked_paths,
                        tracked_dirs,
                        allow_filesystem_fallback=allow_filesystem_fallback,
                    )
                )
                missing = (candidate in deleted_paths and not local_still_exists) or (
                    bool(local_candidate)
                    and local_candidate in deleted_paths
                    and not _path_exists_in_repo(
                        candidate,
                        repo_root,
                        tracked_paths,
                        tracked_dirs,
                        allow_filesystem_fallback=allow_filesystem_fallback,
                    )
                )
                rule_id = "DOC_DELETED_REPO_PATH_REFERENCED"
            if missing:
                key = (rel_doc, lineno, rule_id, candidate)
                if key not in seen:
                    seen.add(key)
                    findings.append(
                        {
                            "path": rel_doc,
                            "line": lineno,
                            "rule_id": rule_id,
                            "target": candidate,
                            "fix": f"Replace or remove stale repository path `{candidate}` in active doc.",
                        }
                    )
        if deleted_paths is not None:
            continue
        for m_pkg in CARGO_PKG_RE.finditer(span):
            pkg = m_pkg.group(1)
            if not _is_placeholder_token(pkg) and pkg not in workspace_packages:
                key = (rel_doc, lineno, "DOC_MISSING_WORKSPACE_PACKAGE", pkg)
                if key not in seen:
                    seen.add(key)
                    findings.append(
                        {
                            "path": rel_doc,
                            "line": lineno,
                            "rule_id": "DOC_MISSING_WORKSPACE_PACKAGE",
                            "target": pkg,
                            "fix": f"Update `cargo ... -p {pkg}` to an active workspace package in root Cargo.toml.",
                        }
                    )

    if deleted_paths is not None and not in_fence:
        link_candidates: list[tuple[str, int, int]] = []
        for m_lnk in MD_LINK_RE.finditer(line):
            link_candidates.append((m_lnk.group(1), m_lnk.start(), m_lnk.end()))
        if ref_link_defs:
            for m_ref in REF_LINK_USE_RE.finditer(line):
                lbl = (m_ref.group(2) or m_ref.group(1)).strip().casefold()
                if lbl in ref_link_defs:
                    link_candidates.append((ref_link_defs[lbl], m_ref.start(), m_ref.end()))
        for raw_target, l_start, l_end in link_candidates:
            if any(c_start <= l_start and l_end <= c_end for c_start, c_end in inline_code_ranges):
                continue
            if _is_historical_or_planned_context(line, l_start, l_end):
                continue
            resolved = _resolve_doc_link(rel_doc, raw_target)
            if not resolved:
                continue
            resolved_clean = resolved.rstrip("/")
            if resolved_clean in deleted_paths:
                key = (rel_doc, lineno, "DOC_DELETED_REPO_PATH_REFERENCED", resolved_clean)
                if key not in seen:
                    seen.add(key)
                    findings.append(
                        {
                            "path": rel_doc,
                            "line": lineno,
                            "rule_id": "DOC_DELETED_REPO_PATH_REFERENCED",
                            "target": resolved_clean,
                            "fix": f"Replace or remove stale repository link to deleted path `{resolved_clean}` in active doc.",
                        }
                    )


def check_explicit_doc_paths(
    repo_root: Path,
    doc_rel_paths: list[str],
    *,
    tracked_paths: set[str] | None = None,
    workspace_packages: dict[str, str] | None = None,
    allowed_lines_by_doc: dict[str, set[int]] | None = None,
    doc_text_reader: object | None = None,
    deleted_paths: set[str] | None = None,
) -> list[dict[str, object]]:
    """Deterministically verify unambiguous backtick repo paths and `-p <pkg>` references."""
    repo_root = repo_root.resolve()
    allow_fs_fallback = doc_text_reader is None
    if tracked_paths is None:
        tracked_paths = collect_tracked_paths(repo_root)
    if workspace_packages is None:
        workspace_packages = load_workspace_packages(repo_root)
    tracked_dirs = _build_tracked_dirs(tracked_paths)

    findings: list[dict[str, object]] = []
    seen: set[tuple[str, int, str, str]] = set()

    for rel_doc in sorted(set(doc_rel_paths)):
        if not is_active_doc_path(rel_doc):
            continue
        allowed_lines = None if allowed_lines_by_doc is None else allowed_lines_by_doc.get(rel_doc)
        if allowed_lines is not None and len(allowed_lines) == 0:
            continue

        if callable(doc_text_reader):
            raw_text = doc_text_reader(rel_doc)
            if raw_text is None:
                continue
        else:
            doc_file = repo_root / rel_doc
            if doc_file.is_symlink() or not doc_file.is_file():
                continue
            raw_text = doc_file.read_text(encoding="utf-8")

        cleaned = strip_html_comments_preserving_lines(raw_text)
        ref_link_defs: dict[str, str] = {}
        if deleted_paths is not None:
            fence_probe: str | None = None
            for probe_line in cleaned.splitlines():
                fm = re.match(r"^ {0,3}(`{3,}|~{3,})", probe_line)
                if fm:
                    mk = fm.group(1)
                    if fence_probe is None:
                        fence_probe = mk
                    elif mk[0] == fence_probe[0] and len(mk) >= len(fence_probe) and not probe_line[fm.end():].strip():
                        fence_probe = None
                    continue
                if fence_probe is None:
                    m_def = REF_LINK_DEF_RE.match(probe_line)
                    if m_def:
                        ref_link_defs[m_def.group(1).strip().casefold()] = m_def.group(2).strip()
        in_fence: str | None = None

        for lineno, line in enumerate(cleaned.splitlines(), 1):
            fence_match = re.match(r"^ {0,3}(`{3,}|~{3,})", line)
            if fence_match:
                marker = fence_match.group(1)
                if in_fence is None:
                    in_fence = marker
                elif marker[0] == in_fence[0] and len(marker) >= len(in_fence) and not line[fence_match.end():].strip():
                    in_fence = None
                continue
            if deleted_paths is not None and in_fence is not None:
                continue
            if allowed_lines is not None and lineno not in allowed_lines:
                continue
            _scan_line_for_doc_findings(
                rel_doc,
                lineno,
                line,
                in_fence is not None,
                repo_root,
                tracked_paths,
                tracked_dirs,
                workspace_packages,
                seen,
                findings,
                deleted_paths,
                allow_filesystem_fallback=allow_fs_fallback,
                ref_link_defs=ref_link_defs,
            )
    return findings


def _collect_tree_paths_at_commit(repo_root: Path, commit_oid: str) -> set[str]:
    out = _git(repo_root, "ls-tree", "-r", "--name-only", "-z", commit_oid)
    return {entry for entry in out.split("\0") if entry}


def _collect_live_worktree_paths(repo_root: Path) -> set[str]:
    tracked = set(_git(repo_root, "ls-files", "-z").split("\0")) - {""}
    others = set(_git(repo_root, "ls-files", "--others", "--exclude-standard", "-z").split("\0")) - {""}
    live: set[str] = set()
    for rel in tracked | others:
        p = repo_root / rel
        if p.exists() or p.is_symlink():
            live.add(rel)
    return live


def check_diff_added_doc_paths(
    repo_root: Path,
    base_oid: str,
    head_oid: str,
    *,
    tracked_paths: set[str] | None = None,
    workspace_packages: dict[str, str] | None = None,
    include_local_worktree: bool = False,
    check_deleted_references: bool = False,
) -> list[dict[str, object]]:
    """Check added doc lines and optionally reverse-check paths removed by the diff."""
    repo_root = repo_root.resolve()
    _git(repo_root, "rev-parse", "--verify", f"{base_oid}^{{commit}}")
    _git(repo_root, "rev-parse", "--verify", f"{head_oid}^{{commit}}")
    merge_base = _git(repo_root, "merge-base", base_oid, head_oid).strip()

    if include_local_worktree:
        diff_out = _git(
            repo_root,
            "-c",
            "core.quotePath=false",
            "diff",
            "--unified=0",
            "--no-color",
            "--diff-filter=AMR",
            merge_base,
            "--",
            *DOC_PATCH_PATHSPECS,
            errors="surrogateescape",
        )
        effective_paths = tracked_paths if tracked_paths is not None else _collect_live_worktree_paths(repo_root)
        reader = None
    else:
        diff_out = _git(
            repo_root,
            "-c",
            "core.quotePath=false",
            "diff",
            "--unified=0",
            "--no-color",
            "--diff-filter=AMR",
            merge_base,
            head_oid,
            "--",
            *DOC_PATCH_PATHSPECS,
            errors="surrogateescape",
        )
        effective_paths = tracked_paths if tracked_paths is not None else _collect_tree_paths_at_commit(repo_root, head_oid)

        def _read_head_blob(rel_doc: str) -> str | None:
            res = subprocess.run(
                ["git", "-C", str(repo_root), "show", f"{head_oid}:{rel_doc}"],
                capture_output=True,
                text=True,
                check=False,
            )
            return res.stdout if res.returncode == 0 else None

        reader = _read_head_blob

    added_lines: dict[str, set[int]] = {}
    current_doc: str | None = None
    lineno = 0
    hunk_re = re.compile(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,\d+)? @@")

    for raw in diff_out.splitlines():
        if raw.startswith("diff --git ") or raw == "+++ /dev/null":
            current_doc = None
            continue
        if raw.startswith("+++ b/"):
            candidate = raw[6:]
            current_doc = candidate if is_active_doc_path(candidate) else None
            continue
        if raw.startswith("@@"):
            m = hunk_re.match(raw)
            lineno = int(m.group(1)) if m else 0
            continue
        if current_doc is None:
            continue
        if raw.startswith("+") and not raw.startswith("+++"):
            added_lines.setdefault(current_doc, set()).add(lineno)
            lineno += 1

    if include_local_worktree:
        untracked_out = _git(repo_root, "ls-files", "--others", "--exclude-standard", "-z")
        for rel in untracked_out.split("\0"):
            if rel and is_active_doc_path(rel):
                doc_p = repo_root / rel
                if doc_p.is_file() and not doc_p.is_symlink():
                    total = len(doc_p.read_text(encoding="utf-8", errors="replace").splitlines())
                    if total > 0:
                        added_lines.setdefault(rel, set()).update(range(1, total + 1))

    deleted_findings: list[dict[str, object]] = []
    if check_deleted_references:
        deleted_findings = check_deleted_doc_references(
            repo_root,
            base_oid,
            head_oid,
            include_local_worktree=include_local_worktree,
            tracked_paths=effective_paths,
        )

    if not added_lines:
        return deleted_findings
    deleted_locations = {(f["path"], f["line"], f["target"]) for f in deleted_findings}
    added_findings = check_explicit_doc_paths(
        repo_root,
        sorted(added_lines),
        tracked_paths=effective_paths,
        workspace_packages=workspace_packages,
        allowed_lines_by_doc=added_lines,
        doc_text_reader=reader,
    )
    return deleted_findings + [
        f for f in added_findings if (f["path"], f["line"], f["target"]) not in deleted_locations
    ]




def check_deleted_doc_references(
    repo_root: Path,
    base_oid: str,
    head_oid: str,
    *,
    include_local_worktree: bool = False,
    tracked_paths: set[str] | None = None,
) -> list[dict[str, object]]:
    """Fast reverse check: fail if base..head deletes a repo file still referenced in active docs."""
    repo_root = repo_root.resolve()
    _git(repo_root, "rev-parse", "--verify", f"{base_oid}^{{commit}}")
    _git(repo_root, "rev-parse", "--verify", f"{head_oid}^{{commit}}")
    merge_base = _git(repo_root, "merge-base", base_oid, head_oid).strip()
    end_refs = [] if include_local_worktree else [head_oid]
    removed = _git(
        repo_root, "diff", "--no-renames", "--diff-filter=D", "--name-only", "-z",
        merge_base, *end_refs, "--",
    )
    deleted_paths = {
        path for path in removed.split("\0")
        if path and (EXPLICIT_PATH_TOKEN_RE.fullmatch(path) or "/scripts/" in path)
    }
    if not deleted_paths:
        return []
    if include_local_worktree:
        effective_paths = tracked_paths if tracked_paths is not None else _collect_live_worktree_paths(repo_root)
        reader = None
    else:
        effective_paths = tracked_paths if tracked_paths is not None else _collect_tree_paths_at_commit(repo_root, head_oid)

        def _read_head_blob(rel_doc: str) -> str | None:
            res = subprocess.run(
                ["git", "-C", str(repo_root), "show", f"{head_oid}:{rel_doc}"],
                capture_output=True,
                text=True,
                check=False,
            )
            return res.stdout if res.returncode == 0 else None

        reader = _read_head_blob

    deleted_paths.update(_build_tracked_dirs(deleted_paths))
    deleted_paths.difference_update(effective_paths)
    deleted_paths.difference_update(_build_tracked_dirs(effective_paths))
    if not deleted_paths:
        return []
    if include_local_worktree:
        active_docs = _list_active_docs(repo_root, effective_paths)
    else:
        entries = _git(repo_root, "ls-tree", "-r", "-z", head_oid)
        active_docs = [
            path for entry in entries.split("\0") if entry
            for metadata, path in [entry.split("\t", 1)]
            if metadata.startswith(("100644 blob ", "100755 blob "))
            and is_active_doc_path(path)
        ]
    return check_explicit_doc_paths(
        repo_root,
        active_docs,
        tracked_paths=effective_paths,
        workspace_packages={},
        doc_text_reader=reader,
        deleted_paths=deleted_paths,
    )


def summarize_local_contract_touch_hint(
    repo_root: Path,
    base_oid: str,
    head_oid: str,
    *,
    include_local_worktree: bool = True,
) -> str | None:
    """Return at most 1 collapsed non-blocking line when changed code/test files map to Layer-2 contracts."""
    import importlib.util

    repo_root = repo_root.resolve()
    rt_script = Path(__file__).resolve().parent / "requirement-trace.py"
    if not rt_script.is_file():
        return None
    merge_base = _git(repo_root, "merge-base", base_oid, head_oid).strip()
    end_refs = [] if include_local_worktree else [head_oid]
    changed_raw = _git(
        repo_root, "diff", "--no-renames", "--diff-filter=ACMRD", "--name-only", "-z",
        merge_base, *end_refs, "--",
    )
    candidates = set(changed_raw.split("\0"))
    if include_local_worktree:
        untracked = _git(repo_root, "ls-files", "--others", "--exclude-standard", "-z")
        candidates.update(untracked.split("\0"))
    changed_code = sorted(
        p for p in candidates
        if p and p.startswith(("crates/", "tools/", "scripts/")) and not p.lower().endswith(".md")
    )
    if not changed_code:
        return None
    spec = importlib.util.spec_from_file_location("oasis7_rt_hint", rt_script)
    if spec is None or spec.loader is None:
        return None
    rt = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(rt)
    idx = rt.build_index(str(repo_root))
    changed_set = set(changed_code)
    matched_files: set[str] = set()
    matched_ids: set[str] = set()
    for ep in idx.get("code_endpoints", ()):
        if ep.get("binding_scope") != "row_or_section":
            continue
        cpath = ep.get("code_path", "")
        for ch in changed_set:
            if ch == cpath or ch.startswith(cpath + "/"):
                matched_files.add(ch)
                matched_ids.add(ep["trace_id"])
    if not matched_files or not matched_ids:
        return None
    sample = sorted(matched_files)[0]
    return (
        f"check-governance-hygiene: note: {len(matched_files)} touched code/test file(s) map to "
        f"{len(matched_ids)} Layer-2 O7-REQ-* contract(s); run "
        f"`python3 scripts/requirement-trace.py reverse --code {sample}` to inspect"
    )


def format_finding_line(finding: dict[str, object]) -> str:
    return f"{finding['path']}:{finding['line']} | {finding['rule_id']} | {finding['fix']}"


def _list_active_docs(repo_root: Path, tracked_paths: set[str]) -> list[str]:
    return sorted(path for path in tracked_paths if is_active_doc_path(path) and (repo_root / path).is_file())


def _resolve_doc_link(source_doc: str, raw_target: str) -> str | None:
    parsed = urlsplit(raw_target)
    if parsed.scheme or parsed.netloc or not parsed.path:
        return None
    target_path = unquote(parsed.path)
    if target_path.startswith("/"):
        return None
    norm = posixpath.normpath(posixpath.join(posixpath.dirname(source_doc), target_path))
    if norm.startswith("../") or norm == "..":
        return None
    return norm


def _is_rust_test_file(rel_path: str) -> bool:
    parts = Path(rel_path).parts
    name = Path(rel_path).name
    if any(p in ("tests", "benches", "examples") for p in parts):
        return True
    return name.endswith(("_tests.rs", "_test.rs")) or name.startswith("tests_") or name == "tests.rs"


def collect_changed_active_docs(repo_root: Path, base_oid: str, head_oid: str) -> list[str]:
    merge_base = _git(repo_root, "merge-base", base_oid, head_oid).strip()
    out = _git(repo_root, "diff", "--name-only", "--diff-filter=AM", merge_base, head_oid, "--")
    return sorted(line.strip() for line in out.splitlines() if line.strip() and is_active_doc_path(line.strip()))


def analyze_semantic_impact(repo_root: Path, base_ref: str, head_ref: str) -> dict[str, object]:
    """Build a reconstructible read-only semantic impact report over base..head."""
    repo_root = repo_root.resolve()
    base_oid = resolve_commit(repo_root, base_ref)
    head_oid = resolve_commit(repo_root, head_ref)
    merge_base = _git(repo_root, "merge-base", base_oid, head_oid).strip()

    tracked_paths = collect_tracked_paths(repo_root)
    workspace_packages = load_workspace_packages(repo_root)
    active_docs = _list_active_docs(repo_root, tracked_paths)

    raw_status = _git(repo_root, "diff", "--name-status", "--no-renames", "-z", merge_base, head_oid, "--")
    tokens = raw_status.split("\0")
    if tokens and tokens[-1] == "":
        tokens.pop()
    if len(tokens) % 2 != 0:
        raise ValueError("malformed git diff --name-status output")

    changed_paths: set[str] = set()
    deleted_paths: set[str] = set()
    changed_docs: set[str] = set()
    touched_crates: dict[str, dict[str, object]] = {}

    for idx in range(0, len(tokens), 2):
        status, path = tokens[idx], tokens[idx + 1]
        changed_paths.add(path)
        if status == "D":
            deleted_paths.add(path)
        if is_active_doc_path(path) and status != "D":
            changed_docs.add(path)
        if path.startswith("crates/"):
            parts = Path(path).parts
            if len(parts) >= 2:
                crate_dir_rel = f"crates/{parts[1]}"
                crate_name = parts[1]
                entry = touched_crates.setdefault(
                    crate_name,
                    {"crate_dir": crate_dir_rel, "prod_changed": False, "manifest_changed": False, "pub_symbols": set()},
                )
                if path == f"{crate_dir_rel}/Cargo.toml":
                    entry["manifest_changed"] = True
                elif path.endswith(".rs") and not _is_rust_test_file(path):
                    entry["prod_changed"] = True

    # Trace IDs and Rust diff symbols are ASCII, including in an otherwise
    # non-UTF-8 patch. Active document contents are still read as strict UTF-8.
    diff_text = _git(
        repo_root, "diff", "--unified=0", "--no-color", merge_base, head_oid, "--",
        errors="surrogateescape",
    )
    touched_trace_ids: set[str] = set(TRACE_ID_RE.findall(diff_text))

    current_diff_file: str | None = None
    for line in diff_text.splitlines():
        if line.startswith("+++ b/"):
            current_diff_file = line[6:]
            continue
        if line.startswith("--- a/") and current_diff_file is None:
            current_diff_file = line[6:]
            continue
        if current_diff_file and current_diff_file.startswith("crates/") and current_diff_file.endswith(".rs"):
            if not _is_rust_test_file(current_diff_file):
                parts = Path(current_diff_file).parts
                if len(parts) >= 2 and parts[1] in touched_crates:
                    m_pub = RUST_PUB_DIFF_RE.match(line)
                    if m_pub:
                        touched_crates[parts[1]]["pub_symbols"].add(m_pub.group(1))

    # Also capture Trace IDs declared/referenced inside changed active docs so upstream doc edits propagate.
    for doc_path in changed_docs:
        doc_file = repo_root / doc_path
        if doc_file.is_file():
            touched_trace_ids.update(TRACE_ID_RE.findall(doc_file.read_text(encoding="utf-8")))

    contract_crates = {
        crate_name: {
            "crate_dir": info["crate_dir"],
            "manifest_changed": info["manifest_changed"],
            "pub_symbols": sorted(info["pub_symbols"]),
        }
        for crate_name, info in touched_crates.items()
        if info["manifest_changed"] or info["pub_symbols"] or info["prod_changed"]
    }

    deterministic_broken_refs = check_diff_added_doc_paths(
        repo_root,
        base_oid,
        head_oid,
        tracked_paths=tracked_paths,
        workspace_packages=workspace_packages,
    )

    deleted_path_consumers: list[dict[str, object]] = []
    trace_linked_candidates: list[dict[str, object]] = []
    reverse_link_candidates: list[dict[str, object]] = []
    crate_doc_candidates: list[dict[str, object]] = []

    changed_doc_targets = changed_docs | {p for p in deleted_paths if p.endswith(".md")}

    for doc_path in active_docs:
        doc_file = repo_root / doc_path
        if doc_file.is_symlink() or not doc_file.is_file():
            continue
        text = strip_html_comments_preserving_lines(doc_file.read_text(encoding="utf-8"))

        # 1) Active docs still referencing paths deleted in base..head (explicit paths or relative/reference Markdown links)
        if deleted_paths:
            det_doc_del = check_explicit_doc_paths(
                repo_root,
                [doc_path],
                tracked_paths=tracked_paths,
                workspace_packages={},
                deleted_paths=deleted_paths,
            )
            no_fences_for_del = FENCED_BLOCK_RE.sub("", text)
            linked_del: set[str] = {str(f["target"]) for f in det_doc_del}
            for dp in deleted_paths:
                if dp.endswith(".md") and dp in no_fences_for_del:
                    linked_del.add(dp)
            matched_deleted = sorted(linked_del)
            if matched_deleted:
                deleted_path_consumers.append(
                    {"document": doc_path, "deleted_paths": matched_deleted, "certainty": "deterministic"}
                )

        # Skip docs already updated in this range for "untouched stale candidate" discovery.
        if doc_path in changed_docs:
            continue

        # 2) Untouched active docs sharing touched O7-REQ-* Trace IDs
        if touched_trace_ids:
            doc_ids = sorted(touched_trace_ids.intersection(TRACE_ID_RE.findall(text)))
            if doc_ids:
                trace_linked_candidates.append(
                    {
                        "document": doc_path,
                        "shared_trace_ids": doc_ids,
                        "reason": "shares_touched_trace_id_but_untouched_in_diff",
                        "certainty": "candidate",
                    }
                )

        # 3) Untouched active docs whose Markdown links point to changed/deleted docs (link resolves, prose may drift)
        if changed_doc_targets:
            no_fences = FENCED_BLOCK_RE.sub("", text)
            linked_changed: set[str] = set()
            for m_link in MD_LINK_RE.finditer(no_fences):
                resolved = _resolve_doc_link(doc_path, m_link.group(1))
                if resolved and resolved in changed_doc_targets:
                    linked_changed.add(resolved)
            if linked_changed:
                reverse_link_candidates.append(
                    {
                        "document": doc_path,
                        "links_to_changed_docs": sorted(linked_changed),
                        "reason": "reverse_markdown_link_to_modified_authority",
                        "certainty": "candidate",
                    }
                )

        # 4) Untouched active docs referencing modified contract crates / public symbols
        if contract_crates:
            matched_crates: list[str] = []
            matched_symbols: list[str] = []
            for crate_name, cinfo in sorted(contract_crates.items()):
                if f"crates/{crate_name}" in text or f"`{crate_name}`" in text:
                    matched_crates.append(crate_name)
                    for sym in cinfo["pub_symbols"]:
                        if len(sym) >= 4 and f"`{sym}`" in text:
                            matched_symbols.append(f"{crate_name}::{sym}")
            if matched_crates:
                crate_doc_candidates.append(
                    {
                        "document": doc_path,
                        "referenced_crates": matched_crates,
                        "matched_public_symbols": sorted(set(matched_symbols)),
                        "reason": "references_modified_crate_surface_while_doc_untouched",
                        "certainty": "candidate",
                    }
                )

    test_consumers: list[dict[str, object]] = []
    for crate_name in sorted(contract_crates):
        test_files = sorted(
            p
            for p in tracked_paths
            if p.startswith(f"crates/{crate_name}/tests/") and p.endswith(".rs")
        )
        if test_files:
            test_consumers.append({"crate": crate_name, "integration_tests": test_files})

    return {
        "schema_version": SCHEMA_VERSION,
        "read_only": True,
        "range": {"base": base_oid, "head": head_oid, "merge_base": merge_base},
        "changed_summary": {
            "changed_files_count": len(changed_paths),
            "deleted_files": sorted(deleted_paths),
            "changed_active_docs": sorted(changed_docs),
            "touched_trace_ids": sorted(touched_trace_ids),
            "touched_crates": contract_crates,
        },
        "deterministic_findings": {
            "changed_doc_missing_paths": deterministic_broken_refs,
            "active_docs_referencing_deleted_paths": deleted_path_consumers,
        },
        "semantic_drift_candidates": {
            "trace_id_consumers": trace_linked_candidates,
            "reverse_link_doc_consumers": reverse_link_candidates,
            "crate_surface_doc_consumers": crate_doc_candidates,
            "crate_test_consumers": test_consumers,
        },
        "unknown_coverage": [
            "Prose-only conceptual coupling without shared O7-REQ Trace ID, Markdown link, or explicit crate/path token is not indexed.",
            "CLI passthrough flags (`\"$@\"`), dynamic dispatch, and macro-generated symbols require manual/compiler verification.",
            "GitHub Issue/PR body text outside the local Git tree is excluded unless queried separately via requirement-trace.py --github.",
            "Candidates indicate review scope only: verify whether code violated valid design (fix code) or active docs lagged an authorized change (update docs).",
        ],
    }


def _render_text(report: dict[str, object]) -> str:
    rng = report["range"]
    summary = report["changed_summary"]
    det = report["deterministic_findings"]
    cand = report["semantic_drift_candidates"]
    lines = [
        f"Semantic Impact Report (read-only): {rng['merge_base'][:12]}..{rng['head'][:12]}",
        f"Changed files: {summary['changed_files_count']} | Active docs touched: {len(summary['changed_active_docs'])} | Trace IDs touched: {len(summary['touched_trace_ids'])} | Crates touched: {len(summary['touched_crates'])}",
    ]
    for item in det["changed_doc_missing_paths"]:
        lines.append("DETERMINISTIC: " + format_finding_line(item))
    for item in det["active_docs_referencing_deleted_paths"]:
        lines.append(f"DETERMINISTIC_DELETED_REF: {item['document']} -> {', '.join(item['deleted_paths'])}")
    lines.append(
        "CANDIDATES: "
        f"trace_id={len(cand['trace_id_consumers'])}, "
        f"reverse_links={len(cand['reverse_link_doc_consumers'])}, "
        f"crate_surface_docs={len(cand['crate_surface_doc_consumers'])}, "
        f"crate_test_suites={len(cand['crate_test_consumers'])}"
    )
    for item in cand["trace_id_consumers"][:20]:
        lines.append(f"  [trace] {item['document']} ({', '.join(item['shared_trace_ids'])})")
    for item in cand["reverse_link_doc_consumers"][:20]:
        lines.append(f"  [reverse-link] {item['document']} -> {', '.join(item['links_to_changed_docs'])}")
    for item in cand["crate_surface_doc_consumers"][:20]:
        syms = f" symbols={','.join(item['matched_public_symbols'])}" if item["matched_public_symbols"] else ""
        lines.append(f"  [crate-surface] {item['document']} ({', '.join(item['referenced_crates'])}{syms})")
    lines.append("UNKNOWN BOUNDARIES:")
    for note in report["unknown_coverage"]:
        lines.append(f"  - {note}")
    return "\n".join(lines)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Read-only semantic impact & explicit doc-path analyzer.")
    parser.add_argument("--repo-root", default=".", help="Repository root directory")
    parser.add_argument("--base", required=True, help="Base git revision")
    parser.add_argument("--head", default="HEAD", help="Head git revision")
    parser.add_argument("--format", choices=("text", "json"), default="text", help="Output format")
    parser.add_argument(
        "--check-doc-paths-only",
        action="store_true",
        help="Only check changed active Markdown files in base..head for missing explicit repo paths/packages",
    )
    parser.add_argument(
        "--strict",
        action="store_true",
        help="Exit 1 when deterministic broken explicit paths/packages are found",
    )
    args = parser.parse_args(argv)

    try:
        repo_root = Path(args.repo_root).resolve()
        if args.check_doc_paths_only:
            base_oid = resolve_commit(repo_root, args.base)
            head_oid = resolve_commit(repo_root, args.head)
            changed_docs = collect_changed_active_docs(repo_root, base_oid, head_oid)
            findings = check_diff_added_doc_paths(repo_root, base_oid, head_oid)
            if args.format == "json":
                print(json.dumps({"findings": findings}, ensure_ascii=False, indent=2, sort_keys=True))
            else:
                for item in findings:
                    print(format_finding_line(item), file=sys.stderr if args.strict else sys.stdout)
                if not findings:
                    print(f"check-governance-hygiene-impact: OK ({len(changed_docs)} changed active doc(s) checked)")
            return 1 if (args.strict and findings) else 0

        report = analyze_semantic_impact(repo_root, args.base, args.head)
        if args.format == "json":
            print(json.dumps(report, ensure_ascii=False, indent=2, sort_keys=True))
        else:
            print(_render_text(report))
        has_det = bool(
            report["deterministic_findings"]["changed_doc_missing_paths"]
            or report["deterministic_findings"]["active_docs_referencing_deleted_paths"]
        )
        return 1 if (args.strict and has_det) else 0
    except (OSError, ValueError, tomllib.TOMLDecodeError) as exc:
        print(f"check-governance-hygiene-impact: ERROR: {exc}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
