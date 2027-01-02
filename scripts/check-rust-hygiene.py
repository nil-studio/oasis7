#!/usr/bin/env python3
"""Static Rust workspace hygiene checks for rust-baseline.

Checks:
1. Every `.rs` file under workspace crate `src/` trees must be reachable from
   some crate root/target via `mod`, `#[path = "..."]`, or `include!("...")`
   (including cross-crate `#[path]` mounts).
2. Every non-test `src/` `#[allow(...dead_code...)]` attribute across active
   workspace crates must carry either an `#<open_issue>` reference (e.g.
   `// dark: #<issue>`) or an explicit `// keep(dead_code): <structural reason>`
   justification on the same or immediately preceding line (or inside `reason = "..."`),
   with zero closed/invalid `#<issue>` references under `--check-github-issues`.
"""

from __future__ import annotations

import argparse
import http.client
import json
import os
import re
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path
from typing import Callable, Mapping

try:
    import tomllib
except ImportError:  # pragma: no cover
    tomllib = None  # type: ignore[assignment]

ISSUE_NUM_RE = re.compile(r"(?<![A-Za-z0-9_])#(\d+)\b")


INCLUDE_RE = re.compile(r"""\binclude!\s*\(\s*"([^"]+)"\s*\)""")
ALLOW_DEAD_CODE_RE = re.compile(r"""#!?\[allow\([^)]*\bdead_code\b[^)]*\)\]""")
DARK_COMMENT_RE = re.compile(r"^//(?![/!])\s*dark\s*:", re.IGNORECASE)
KEEP_DEAD_CODE_RE = re.compile(r"^//(?![/!])\s*keep\(\s*dead_code\s*\)\s*:\s*(?P<reason>\S.*)$")
ATTR_KEEP_DEAD_CODE_RE = re.compile(
    r"""\breason\s*=\s*"\s*keep\(\s*dead_code\s*\)\s*:\s*(?P<reason>[^"]*?\S[^"]*)"\s*"""
)
PLACEHOLDER_KEEP_REASONS = frozenset(
    {"todo", "tbd", "fixme", "none", "n/a", "na", "wip", "temp", "temporary"}
)
POST_MERGE_CLOSED_ISSUE_WARN_EVENTS = frozenset({"push", "schedule", "workflow_dispatch"})


def resolve_closed_issue_policy(policy: str, event_name: str = "") -> str:
    if policy in ("error", "warn"):
        return policy
    if policy != "auto":
        raise RustHygieneError(f"invalid closed-issue policy `{policy}` (expected auto, error, or warn)")
    return "warn" if event_name.strip().lower() in POST_MERGE_CLOSED_ISSUE_WARN_EVENTS else "error"


def _is_meaningful_keep_reason(raw_reason: str) -> bool:
    cleaned = raw_reason.strip().strip(".-:;()[]{}\"'` ")
    if len(cleaned) < 8:
        return False
    return cleaned.lower() not in PLACEHOLDER_KEEP_REASONS


def _has_valid_keep_dead_code_reason(
    comment_part: str,
    prev_comment_text: str,
    attr_text: str,
) -> bool:
    for candidate in (comment_part.strip(), prev_comment_text.strip()):
        m = KEEP_DEAD_CODE_RE.match(candidate)
        if m and _is_meaningful_keep_reason(m.group("reason")):
            return True
    m_attr = ATTR_KEEP_DEAD_CODE_RE.search(attr_text)
    if m_attr and _is_meaningful_keep_reason(m_attr.group("reason")):
        return True
    return False
LINE_COMMENT_RE = re.compile(r"//")
BLOCK_COMMENT_RE = re.compile(r"/\*.*?\*/", re.DOTALL)
LINE_COMMENT_STRIP_RE = re.compile(r"//[^\n]*")


def strip_comments_and_raw_strings(source: str) -> str:
    """Fast linear comment stripping (no catastrophic backtracking)."""
    if "/*" in source:
        source = BLOCK_COMMENT_RE.sub("", source)
    if "//" in source:
        source = LINE_COMMENT_STRIP_RE.sub("", source)
    return source


def load_workspace_crates(repo_root: Path) -> list[Path]:
    cargo_toml = repo_root / "Cargo.toml"
    if not cargo_toml.is_file() or tomllib is None:
        return sorted(
            p.parent
            for p in list((repo_root / "crates").glob("*/Cargo.toml"))
            + list((repo_root / "tools").glob("*/Cargo.toml"))
        )
    data = tomllib.loads(cargo_toml.read_text(encoding="utf-8"))
    members = data.get("workspace", {}).get("members", [])
    excludes = set(data.get("workspace", {}).get("exclude", []))
    crates: list[Path] = []
    seen: set[Path] = set()
    for member in members:
        if any(ch in member for ch in "*?["):
            matched = sorted(repo_root.glob(member))
        else:
            matched = [repo_root / member]
        for path in matched:
            rel = path.relative_to(repo_root).as_posix()
            if rel in excludes or not (path / "Cargo.toml").is_file():
                continue
            resolved = path.resolve()
            if resolved not in seen:
                seen.add(resolved)
                crates.append(resolved)
    return crates


def crate_entry_files(crate_dir: Path) -> list[Path]:
    entries: list[Path] = []
    for rel in ("build.rs", "src/lib.rs", "src/main.rs"):
        candidate = crate_dir / rel
        if candidate.is_file():
            entries.append(candidate.resolve())
    for sub in ("src/bin", "tests", "examples", "benches"):
        sub_dir = crate_dir / sub
        if not sub_dir.is_dir():
            continue
        for rs in sorted(sub_dir.glob("*.rs")):
            entries.append(rs.resolve())
        for main_rs in sorted(sub_dir.glob("*/main.rs")):
            entries.append(main_rs.resolve())
    cargo_toml = crate_dir / "Cargo.toml"
    if cargo_toml.is_file() and tomllib is not None:
        data = tomllib.loads(cargo_toml.read_text(encoding="utf-8"))
        lib_tbl = data.get("lib")
        if isinstance(lib_tbl, dict) and isinstance(lib_tbl.get("path"), str):
            p = (crate_dir / lib_tbl["path"]).resolve()
            if p.is_file():
                entries.append(p)
        for section in ("bin", "test", "example", "bench"):
            for item in data.get(section, []) or []:
                if isinstance(item, dict) and isinstance(item.get("path"), str):
                    p = (crate_dir / item["path"]).resolve()
                    if p.is_file():
                        entries.append(p)
    return entries


def module_search_dirs(file_path: Path, is_crate_root: bool, inline_stack: list[str]) -> list[Path]:
    stem = file_path.stem
    parent = file_path.parent
    if is_crate_root or stem == "mod":
        base = parent
    else:
        base = parent / stem
    if inline_stack:
        nested = base.joinpath(*inline_stack)
        return [nested, base, parent]
    return [base, parent]


def resolve_mod_candidates(
    file_path: Path,
    is_crate_root: bool,
    inline_stack: list[str],
    mod_name: str,
    explicit_path: str | None,
) -> list[Path]:
    dirs = module_search_dirs(file_path, is_crate_root, inline_stack)
    found: list[Path] = []
    if explicit_path:
        for base in dirs:
            candidate = (base / explicit_path).resolve()
            if candidate.is_file():
                found.append(candidate)
                break
        if not found:
            candidate = (file_path.parent / explicit_path).resolve()
            if candidate.is_file():
                found.append(candidate)
        return found

    for base in dirs:
        for rel in (f"{mod_name}.rs", f"{mod_name}/mod.rs"):
            candidate = (base / rel).resolve()
            if candidate.is_file():
                found.append(candidate)
                return found
    return found


MOD_OR_BRACE_RE = re.compile(
    r"""(?P<lbrace>\{)|(?P<rbrace>\})|"""
    r"""(?P<path_attr>\#\[path\s*=\s*"([^"]+)"\])|"""
    r"""(?P<mod_decl>\bmod\s+([A-Za-z_][A-Za-z0-9_]*)\s*(;|{))"""
)


def scan_file_references(file_path: Path, is_crate_root: bool) -> list[tuple[Path, bool]]:
    try:
        raw = file_path.read_text(encoding="utf-8")
    except OSError:
        return []
    if "mod " not in raw and "include!" not in raw:
        return []
    cleaned = strip_comments_and_raw_strings(raw)
    refs: list[tuple[Path, bool]] = []

    for m in INCLUDE_RE.finditer(cleaned):
        inc_path = m.group(1)
        if inc_path:
            candidate = (file_path.parent / inc_path).resolve()
            if candidate.is_file():
                refs.append((candidate, is_crate_root))

    inline_stack: list[tuple[str, int]] = []
    brace_depth = 0
    pending_path: str | None = None
    pending_path_depth = -1

    for m in MOD_OR_BRACE_RE.finditer(cleaned):
        if m.group("lbrace"):
            brace_depth += 1
            pending_path = None
        elif m.group("rbrace"):
            brace_depth = max(0, brace_depth - 1)
            pending_path = None
            while inline_stack and brace_depth < inline_stack[-1][1]:
                inline_stack.pop()
        elif m.group("path_attr"):
            pending_path = m.group(4)
            pending_path_depth = brace_depth
        elif m.group("mod_decl"):
            mod_name = m.group(6)
            delim = m.group(7)
            explicit_path = pending_path if pending_path_depth == brace_depth else None
            pending_path = None
            stack_names = [name for name, _ in inline_stack]
            if delim == ";":
                for target in resolve_mod_candidates(
                    file_path, is_crate_root, stack_names, mod_name, explicit_path
                ):
                    refs.append((target, False))
            else:
                brace_depth += 1
                inline_stack.append((explicit_path or mod_name, brace_depth))
    return refs


def check_orphan_rust_files(repo_root: Path) -> list[str]:
    crates = load_workspace_crates(repo_root)
    queue: list[tuple[Path, bool]] = []
    for crate_dir in crates:
        for entry in crate_entry_files(crate_dir):
            queue.append((entry, True))

    visited: set[tuple[Path, bool]] = set()
    visited_paths: set[Path] = set()
    while queue:
        current, is_root = queue.pop()
        if (current, is_root) in visited:
            continue
        visited.add((current, is_root))
        visited_paths.add(current)
        for nxt, nxt_is_root in scan_file_references(current, is_root):
            if (nxt, nxt_is_root) not in visited:
                queue.append((nxt, nxt_is_root))

    orphans: list[str] = []
    for crate_dir in crates:
        src_dir = crate_dir / "src"
        if not src_dir.is_dir():
            continue
        for rs_file in sorted(src_dir.rglob("*.rs")):
            resolved = rs_file.resolve()
            if resolved not in visited_paths:
                orphans.append(resolved.relative_to(repo_root.resolve()).as_posix())
    return sorted(orphans)


def is_test_source_path(rel_path: str) -> bool:
    parts = Path(rel_path).parts
    name = Path(rel_path).name
    if "tests" in parts or "benches" in parts or "examples" in parts:
        return True
    if name in ("tests.rs", "test.rs", "test_support.rs"):
        return True
    if name.endswith(("_tests.rs", "_test.rs", "_test_support.rs", "_test_stub.rs")) or name.startswith("tests_"):
        return True
    return False


ISSUE_REF_RE = re.compile(r"(?<![A-Za-z0-9_])#\d+\b")


class RustHygieneError(RuntimeError):
    """Raised when git diff or repository inputs cannot be evaluated."""


def _split_rust_code_and_comment(line_text: str) -> tuple[str, str]:
    """Split line at the first `//` outside string literals so URLs or comment prose don't misfire."""
    in_str = False
    escape = False
    i = 0
    n = len(line_text)
    while i < n:
        ch = line_text[i]
        if in_str:
            if escape:
                escape = False
            elif ch == "\\":
                escape = True
            elif ch == '"':
                in_str = False
            i += 1
            continue
        if ch == '"':
            in_str = True
            i += 1
            continue
        if ch == "/" and i + 1 < n and line_text[i + 1] == "/":
            return line_text[:i], line_text[i:]
        i += 1
    return line_text, ""


GITHUB_REPO_RE = re.compile(r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$")


def fetch_github_issue_status(
    repo: str,
    issue_num: int,
    token: str | None = None,
    *,
    max_retries: int = 2,
    timeout_s: float = 8.0,
    opener: Callable[..., object] | None = None,
    sleep_fn: Callable[[float], None] = time.sleep,
) -> tuple[str, str]:
    """Check whether `#<issue_num>` is an OPEN non-PR issue in `repo`.

    Returns `(status, detail)` where status is one of:
    `open`, `closed`, `is_pr`, `not_found`, or `warn` (transient API/network error after retries).
    """
    if not GITHUB_REPO_RE.fullmatch(repo) or ".." in repo.split("/"):
        return ("warn", f"invalid GitHub repository slug `{repo}`; skipping API lookup")
    if issue_num <= 0:
        return ("not_found", f"issue #{issue_num} is not a valid positive issue number")
    url = f"https://api.github.com/repos/{repo}/issues/{issue_num}"
    headers = {
        "Accept": "application/vnd.github+json",
        "User-Agent": "oasis7-check-rust-hygiene",
        "X-GitHub-Api-Version": "2022-11-28",
    }
    if token:
        headers["Authorization"] = f"Bearer {token}"

    open_fn = opener or urllib.request.urlopen
    last_err = ""
    for attempt in range(max_retries + 1):
        req = urllib.request.Request(url, headers=headers, method="GET")
        try:
            with open_fn(req, timeout=timeout_s) as resp:  # type: ignore[union-attr]
                raw = resp.read().decode("utf-8", errors="replace")
            payload = json.loads(raw)
            if not isinstance(payload, dict):
                return ("warn", f"unexpected GitHub API payload for #{issue_num}")
            if "pull_request" in payload:
                return ("is_pr", f"#{issue_num} is a pull request, not an open tracking issue")
            state = str(payload.get("state", "")).lower()
            if state == "open":
                return ("open", "")
            return ("closed", f"issue #{issue_num} is {state or 'not open'}")
        except urllib.error.HTTPError as exc:
            if exc.code == 404:
                return ("not_found", f"issue #{issue_num} does not exist in {repo}")
            last_err = f"HTTP {exc.code}"
            if exc.code in (403, 429, 500, 502, 503, 504) and attempt < max_retries:
                sleep_fn(0.5 * (attempt + 1))
                continue
            return ("warn", f"GitHub API returned {last_err} for #{issue_num}; degrading to warning")
        except (urllib.error.URLError, http.client.HTTPException, TimeoutError, OSError, json.JSONDecodeError) as exc:
            last_err = str(exc)
            if attempt < max_retries:
                sleep_fn(0.5 * (attempt + 1))
                continue
            return ("warn", f"GitHub API error for #{issue_num} ({last_err}); degrading to warning")
    return ("warn", f"GitHub API error for #{issue_num} ({last_err}); degrading to warning")


def check_allow_dead_code_comments(
    repo_root: Path,
    base: str,
    head: str,
    *,
    check_github_issues: bool = False,
    github_repo: str = "",
    github_token: str | None = None,
    issue_fetcher: Callable[[str, int, str | None], tuple[str, str]] | None = None,
    closed_issue_policy: str = "error",
) -> list[str]:
    if closed_issue_policy not in ("error", "warn"):
        raise RustHygieneError(f"invalid closed_issue_policy `{closed_issue_policy}` (expected error or warn)")
    for rev in (base, head):
        verify = subprocess.run(
            ["git", "-C", str(repo_root), "rev-parse", "--verify", f"{rev}^{{commit}}"],
            capture_output=True,
            text=True,
            check=False,
        )
        if verify.returncode != 0:
            raise RustHygieneError(f"invalid git revision `{rev}`: {verify.stderr.strip()}")

    mb = subprocess.run(
        ["git", "-C", str(repo_root), "merge-base", base, head],
        capture_output=True,
        text=True,
        check=False,
    )
    if mb.returncode != 0 or not mb.stdout.strip():
        raise RustHygieneError(
            f"unable to resolve merge-base between `{base}` and `{head}`: {mb.stderr.strip()}"
        )
    merge_base = mb.stdout.strip()

    cmd = [
        "git",
        "-C",
        str(repo_root),
        "-c",
        "core.quotePath=false",
        "diff",
        "--unified=1",
        "--diff-filter=ACMR",
        "--no-color",
        merge_base,
        head,
        "--",
        ":(glob)crates/*/src/**/*.rs",
        ":(glob)tools/*/src/**/*.rs",
    ]
    result = subprocess.run(cmd, capture_output=True, text=True, check=False)
    if result.returncode != 0:
        raise RustHygieneError(f"git diff failed ({result.returncode}): {result.stderr.strip()}")

    violations: list[str] = []
    referenced_entries: list[tuple[str, int, list[int], str]] = []
    touched_non_test_files: list[str] = []
    added_dark_lines: set[tuple[str, int]] = set()
    added_allow_lines: set[tuple[str, int]] = set()
    pending_dark_entry: tuple[str, int, list[int]] | None = None
    current_file: str | None = None
    prev_comment_text = ""
    current_line_no = 0
    hunk_re = re.compile(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,\d+)? @@")

    def flush_pending_dark() -> None:
        nonlocal pending_dark_entry
        if pending_dark_entry is not None:
            pf, pl, pnums = pending_dark_entry
            referenced_entries.append((pf, pl, pnums, "RUST_DARK_MARKER"))
            pending_dark_entry = None

    for raw_line in result.stdout.splitlines():
        if raw_line.startswith("diff --git ") or raw_line == "+++ /dev/null":
            flush_pending_dark()
            current_file = None
            prev_comment_text = ""
            continue
        if raw_line.startswith("+++ b/"):
            flush_pending_dark()
            current_file = raw_line[6:]
            prev_comment_text = ""
            if not is_test_source_path(current_file) and current_file not in touched_non_test_files:
                touched_non_test_files.append(current_file)
            continue
        if raw_line.startswith("@@"):
            flush_pending_dark()
            m = hunk_re.match(raw_line)
            current_line_no = int(m.group(1)) if m else 0
            prev_comment_text = ""
            continue
        if current_file is None or is_test_source_path(current_file):
            continue
        if raw_line.startswith("+") and not raw_line.startswith("+++"):
            text = raw_line[1:]
            code_part, comment_part = _split_rust_code_and_comment(text)
            m_attr = ALLOW_DEAD_CODE_RE.search(code_part)
            if m_attr:
                # Immediately preceding `// dark: #<issue>` pairs with this `#[allow(dead_code)]`.
                pending_dark_entry = None
                added_allow_lines.add((current_file, current_line_no))
                attr_text = m_attr.group(0)
                nums: list[int] = []
                for src in (comment_part, prev_comment_text, attr_text):
                    for raw_num in ISSUE_NUM_RE.findall(src):
                        num = int(raw_num)
                        if num not in nums:
                            nums.append(num)
                has_keep = _has_valid_keep_dead_code_reason(
                    comment_part, prev_comment_text, attr_text
                )
                if not nums and not has_keep:
                    violations.append(
                        f"{current_file}:{current_line_no} | RUST_ALLOW_DEAD_CODE_MISSING_ISSUE | "
                        "Add `#<open_issue>` (e.g. `// dark: #7863`) or "
                        "`// keep(dead_code): <permanent structural reason>` on the same or preceding line."
                    )
                if nums:
                    referenced_entries.append((current_file, current_line_no, nums, "RUST_ALLOW_DEAD_CODE"))
            else:
                flush_pending_dark()
                if DARK_COMMENT_RE.search(comment_part):
                    added_dark_lines.add((current_file, current_line_no))
                    if not ISSUE_REF_RE.search(comment_part):
                        violations.append(
                            f"{current_file}:{current_line_no} | RUST_DARK_MARKER_MISSING_ISSUE | "
                            "Add `#<issue>` to `// dark:` transitional marker (e.g. `// dark: #7863`)."
                        )
                    else:
                        dark_nums = [int(x) for x in dict.fromkeys(ISSUE_NUM_RE.findall(comment_part))]
                        if dark_nums:
                            pending_dark_entry = (current_file, current_line_no, dark_nums)
            if DARK_COMMENT_RE.search(comment_part):
                added_dark_lines.add((current_file, current_line_no))
            prev_comment_text = comment_part
            current_line_no += 1
        elif raw_line.startswith(" "):
            flush_pending_dark()
            _, prev_comment_text = _split_rust_code_and_comment(raw_line[1:])
            current_line_no += 1
    flush_pending_dark()

    if check_github_issues and github_repo:
        fetcher = issue_fetcher or fetch_github_issue_status
        cache: dict[int, tuple[str, str]] = {}
        warned: set[int] = set()
        for rel_file, line_no, nums, prefix in referenced_entries:
            statuses: list[tuple[int, str, str]] = []
            for num in nums:
                if num not in cache:
                    cache[num] = fetcher(github_repo, num, github_token)
                status, detail = cache[num]
                if status == "warn" and num not in warned:
                    print(f"check-rust-hygiene: WARN: {detail}", file=sys.stderr)
                    warned.add(num)
                statuses.append((num, status, detail))
            if any(st in ("open", "warn") for _, st, _ in statuses):
                continue
            if closed_issue_policy == "warn" and all(st == "closed" for _, st, _ in statuses):
                c_num, _, c_detail = statuses[0]
                print(
                    f"check-rust-hygiene: WARN: {rel_file}:{line_no} | {prefix}_ISSUE_CLOSED | "
                    f"Post-merge range retains #{c_num} ({c_detail}); retire or replace with an OPEN tracking issue.",
                    file=sys.stderr,
                )
                continue
            code_map = {"not_found": f"{prefix}_ISSUE_NOT_FOUND", "closed": f"{prefix}_ISSUE_CLOSED", "is_pr": f"{prefix}_REF_IS_PR"}
            first_num, first_st, first_detail = (
                next(((n, s, d) for n, s, d in statuses if s != "closed"), statuses[0])
                if closed_issue_policy == "warn"
                else statuses[0]
            )
            err_code = code_map.get(first_st, f"{prefix}_INVALID_ISSUE")
            violations.append(
                f"{rel_file}:{line_no} | {err_code} | "
                f"Referenced #{first_num} is invalid ({first_detail}); reference an OPEN tracking issue."
            )
        # Advisory warning on pre-existing stale `// dark: #<closed>` or `allow(dead_code)` `#<closed>` inside touched files
        for rel_file in touched_non_test_files:
            full_path = repo_root / rel_file
            if not full_path.is_file():
                continue
            prev_c_part = ""
            for idx, src_line in enumerate(full_path.read_text(encoding="utf-8", errors="replace").splitlines(), 1):
                code_p, c_part = _split_rust_code_and_comment(src_line)
                m_allow = ALLOW_DEAD_CODE_RE.search(code_p)
                if m_allow and (rel_file, idx) not in added_allow_lines:
                    a_nums: list[int] = []
                    for src in (c_part, prev_c_part, m_allow.group(0)):
                        for raw_num in ISSUE_NUM_RE.findall(src):
                            num = int(raw_num)
                            if num not in a_nums:
                                a_nums.append(num)
                    if a_nums:
                        a_statuses = []
                        for num in a_nums:
                            if num not in cache:
                                cache[num] = fetcher(github_repo, num, github_token)
                            a_statuses.append((num, *cache[num]))
                        if not any(st in ("open", "warn") for _, st, _ in a_statuses):
                            num0, _, det0 = a_statuses[0]
                            print(
                                f"check-rust-hygiene: WARN: {rel_file}:{idx} retains stale allow(dead_code) issue #{num0} ({det0}); retire or replace with an OPEN issue / keep(dead_code) reason.",
                                file=sys.stderr,
                            )
                elif DARK_COMMENT_RE.search(c_part) and (rel_file, idx) not in added_dark_lines:
                    d_nums = [int(x) for x in dict.fromkeys(ISSUE_NUM_RE.findall(c_part))]
                    if d_nums:
                        d_statuses = []
                        for num in d_nums:
                            if num not in cache:
                                cache[num] = fetcher(github_repo, num, github_token)
                            d_statuses.append((num, *cache[num]))
                        if not any(st in ("open", "warn") for _, st, _ in d_statuses):
                            num0, _, det0 = d_statuses[0]
                            print(
                                f"check-rust-hygiene: WARN: {rel_file}:{idx} retains stale `// dark: #{num0}` ({det0}); retire transitional marker.",
                                file=sys.stderr,
                            )
                prev_c_part = c_part

    return violations


def check_workspace_dark_markers(
    repo_root: Path,
    *,
    github_repo: str = "",
    github_token: str | None = None,
    issue_fetcher: Callable[[str, int, str | None], tuple[str, str]] | None = None,
) -> list[str]:
    """Full-workspace scan for bare or closed-issue `// dark:` markers in non-test `src/` files."""
    violations: list[str] = []
    entries: list[tuple[str, int, list[int]]] = []
    for crate_dir in load_workspace_crates(repo_root):
        src_dir = crate_dir / "src"
        if not src_dir.is_dir():
            continue
        for rs_file in sorted(src_dir.rglob("*.rs")):
            rel_file = rs_file.relative_to(repo_root).as_posix()
            if is_test_source_path(rel_file):
                continue
            for idx, line in enumerate(rs_file.read_text(encoding="utf-8", errors="replace").splitlines(), 1):
                _, comment_part = _split_rust_code_and_comment(line)
                if not DARK_COMMENT_RE.search(comment_part):
                    continue
                if not ISSUE_REF_RE.search(comment_part):
                    violations.append(
                        f"{rel_file}:{idx} | RUST_DARK_MARKER_MISSING_ISSUE | "
                        "Add `#<issue>` to `// dark:` transitional marker (e.g. `// dark: #7863`)."
                    )
                else:
                    nums = [int(x) for x in dict.fromkeys(ISSUE_NUM_RE.findall(comment_part))]
                    if nums:
                        entries.append((rel_file, idx, nums))

    if github_repo and entries:
        fetcher = issue_fetcher or fetch_github_issue_status
        cache: dict[int, tuple[str, str]] = {}
        warned: set[int] = set()
        for rel_file, line_no, nums in entries:
            statuses: list[tuple[int, str, str]] = []
            for num in nums:
                if num not in cache:
                    cache[num] = fetcher(github_repo, num, github_token)
                st, detail = cache[num]
                if st == "warn" and num not in warned:
                    print(f"check-rust-hygiene: WARN: {detail}", file=sys.stderr)
                    warned.add(num)
                statuses.append((num, st, detail))
            if any(st in ("open", "warn") for _, st, _ in statuses):
                continue
            code_map = {
                "not_found": "RUST_DARK_MARKER_ISSUE_NOT_FOUND",
                "closed": "RUST_DARK_MARKER_ISSUE_CLOSED",
                "is_pr": "RUST_DARK_MARKER_REF_IS_PR",
            }
            first_num, first_st, first_detail = statuses[0]
            err_code = code_map.get(first_st, "RUST_DARK_MARKER_INVALID_ISSUE")
            violations.append(
                f"{rel_file}:{line_no} | {err_code} | "
                f"Retained `// dark: #{first_num}` references invalid/closed issue ({first_detail}); retire dark marker."
            )
    return violations


def check_workspace_allow_dead_code(
    repo_root: Path,
    *,
    github_repo: str = "",
    github_token: str | None = None,
    issue_fetcher: Callable[[str, int, str | None], tuple[str, str]] | None = None,
) -> list[str]:
    """Full-workspace scan ensuring every non-test `#[allow(...dead_code...)]` has `#<open_issue>` or `// keep(dead_code): <reason>`."""
    violations: list[str] = []
    entries: list[tuple[str, int, list[int]]] = []
    for crate_dir in load_workspace_crates(repo_root):
        src_dir = crate_dir / "src"
        if not src_dir.is_dir():
            continue
        for rs_file in sorted(src_dir.rglob("*.rs")):
            rel_file = rs_file.relative_to(repo_root).as_posix()
            if is_test_source_path(rel_file):
                continue
            prev_comment_text = ""
            for idx, line in enumerate(rs_file.read_text(encoding="utf-8", errors="replace").splitlines(), 1):
                code_part, comment_part = _split_rust_code_and_comment(line)
                m_attr = ALLOW_DEAD_CODE_RE.search(code_part)
                if m_attr:
                    attr_text = m_attr.group(0)
                    nums: list[int] = []
                    for src in (comment_part, prev_comment_text, attr_text):
                        for raw_num in ISSUE_NUM_RE.findall(src):
                            num = int(raw_num)
                            if num not in nums:
                                nums.append(num)
                    has_keep = _has_valid_keep_dead_code_reason(
                        comment_part, prev_comment_text, attr_text
                    )
                    if not nums and not has_keep:
                        violations.append(
                            f"{rel_file}:{idx} | RUST_ALLOW_DEAD_CODE_MISSING_ISSUE | "
                            "Add `#<open_issue>` (e.g. `// dark: #7863`) or "
                            "`// keep(dead_code): <permanent structural reason>` on the same or preceding line."
                        )
                    if nums:
                        entries.append((rel_file, idx, nums))
                prev_comment_text = comment_part

    if github_repo and entries:
        fetcher = issue_fetcher or fetch_github_issue_status
        cache: dict[int, tuple[str, str]] = {}
        warned: set[int] = set()
        for rel_file, line_no, nums in entries:
            statuses: list[tuple[int, str, str]] = []
            for num in nums:
                if num not in cache:
                    cache[num] = fetcher(github_repo, num, github_token)
                st, detail = cache[num]
                if st == "warn" and num not in warned:
                    print(f"check-rust-hygiene: WARN: {detail}", file=sys.stderr)
                    warned.add(num)
                statuses.append((num, st, detail))
            if any(st in ("open", "warn") for _, st, _ in statuses):
                continue
            code_map = {
                "not_found": "RUST_ALLOW_DEAD_CODE_ISSUE_NOT_FOUND",
                "closed": "RUST_ALLOW_DEAD_CODE_ISSUE_CLOSED",
                "is_pr": "RUST_ALLOW_DEAD_CODE_REF_IS_PR",
            }
            first_num, first_st, first_detail = statuses[0]
            err_code = code_map.get(first_st, "RUST_ALLOW_DEAD_CODE_INVALID_ISSUE")
            violations.append(
                f"{rel_file}:{line_no} | {err_code} | "
                f"Retained allow(dead_code) references invalid/closed #{first_num} ({first_detail}); retire or replace with an OPEN issue / keep(dead_code) reason."
            )
    return violations


PATH_ATTR_RE = re.compile(r"""#\[\s*path\s*=\s*"([^"]+)"\s*\]""")
WORLD_TRANSITION_REF_RE = re.compile(r"\bworld::transition\b")
WASM_ABI_FORBIDDEN_BUSINESS_STEM_RE = re.compile(r"^(economy|recipe_substitution)(_.*)?$")
WASM_ABI_FORBIDDEN_BUSINESS_EXPORT_RE = re.compile(
    r"\b(?:mod\s+(economy|recipe_substitution)\b|pub\s+use\s+[^;]*\b(economy|recipe_substitution)\b)"
)


def _strip_comments_preserve_lines(source: str) -> str:
    """Strip Rust `/* ... */` and `// ...` comments while preserving 1-based line numbers."""
    if "/*" in source:
        source = BLOCK_COMMENT_RE.sub(lambda m: "\n" * m.group(0).count("\n"), source)
    if "//" in source:
        source = LINE_COMMENT_STRIP_RE.sub("", source)
    return source


def check_layering_guardrails(repo_root: Path) -> list[str]:
    """Enforce P0 and P1-B architecture layering invariants (#10687).

    1. `crates/oasis7_runtime/src/world/` must not reverse-mount files under
       `crates/oasis7_runtime/src/domains/` via `#[path = "..."]`.
    2. `crates/oasis7_runtime/src/domains/` must use `crate::transaction`
       instead of referencing `world::transition`.
    3. L0 `crates/oasis7_wasm_abi/src/` must stay free of upper-layer business
       modules (`economy*`, `recipe_substitution*`).
    """
    violations: list[str] = []

    world_dir = repo_root / "crates/oasis7_runtime/src/world"
    domains_dir = repo_root / "crates/oasis7_runtime/src/domains"
    if world_dir.is_dir() and domains_dir.is_dir():
        domains_resolved = domains_dir.resolve()
        for rs_file in sorted(world_dir.rglob("*.rs")):
            cleaned = _strip_comments_preserve_lines(rs_file.read_text(encoding="utf-8", errors="ignore"))
            rel = rs_file.relative_to(repo_root).as_posix()
            for match in PATH_ATTR_RE.finditer(cleaned):
                raw_target = match.group(1)
                resolved_target = (rs_file.parent / raw_target).resolve()
                if resolved_target.is_relative_to(domains_resolved):
                    line_no = cleaned.count("\n", 0, match.start()) + 1
                    violations.append(
                        f"{rel}:{line_no} | RUST_LAYERING_REVERSE_DOMAIN_PATH | "
                        f"world/ must not reverse-mount domains/ via #[path = \"{raw_target}\"]; "
                        "mount under domains/<context>/mod.rs instead (#10687 P1-B)."
                    )

    if domains_dir.is_dir():
        for rs_file in sorted(domains_dir.rglob("*.rs")):
            cleaned = _strip_comments_preserve_lines(rs_file.read_text(encoding="utf-8", errors="ignore"))
            rel = rs_file.relative_to(repo_root).as_posix()
            for idx, line in enumerate(cleaned.splitlines(), start=1):
                if WORLD_TRANSITION_REF_RE.search(line):
                    violations.append(
                        f"{rel}:{idx} | RUST_LAYERING_DOMAIN_WORLD_TRANSITION | "
                        "domains/ must import Tier-1 transaction types via `crate::transaction`, "
                        "not `world::transition` (#10687 P1-B)."
                    )

    abi_dir = repo_root / "crates/oasis7_wasm_abi/src"
    if abi_dir.is_dir():
        for rs_file in sorted(abi_dir.rglob("*.rs")):
            if WASM_ABI_FORBIDDEN_BUSINESS_STEM_RE.match(rs_file.stem):
                rel = rs_file.relative_to(repo_root).as_posix()
                violations.append(
                    f"{rel}:1 | RUST_LAYERING_WASM_ABI_BUSINESS_LEAK | "
                    f"L0 oasis7_wasm_abi must not host upper-layer business module `{rs_file.stem}`; "
                    "keep in oasis7_agent_api (#10687 P0)."
                )
        abi_lib = abi_dir / "lib.rs"
        if abi_lib.is_file():
            cleaned = _strip_comments_preserve_lines(abi_lib.read_text(encoding="utf-8", errors="ignore"))
            rel = abi_lib.relative_to(repo_root).as_posix()
            for match in WASM_ABI_FORBIDDEN_BUSINESS_EXPORT_RE.finditer(cleaned):
                leaked = match.group(1) or match.group(2)
                line_no = cleaned.count("\n", 0, match.start()) + 1
                violations.append(
                    f"{rel}:{line_no} | RUST_LAYERING_WASM_ABI_BUSINESS_LEAK | "
                    f"L0 oasis7_wasm_abi must not declare or re-export `{leaked}`; "
                    "keep business types in oasis7_agent_api (#10687 P0)."
                )

    return violations


TEST_TIER_FULL_HEAVY_MODULE_MIN_LOC = 300
TEST_TIER_FULL_HEAVY_MODULE_RATCHET: dict[str, int] = {
    "oasis7_runtime": 3,
    "oasis7_chain_runtime": 3,
    "oasis7_world_state": 0,
    "oasis7_runtime_agent_host": 0,
    "oasis7_runtime_host": 0,
    "oasis7_world_service": 0,
}
_PRIVATE_EXT_MOD_RE = re.compile(r"^\s*mod\s+(\w+)\s*;$")
_PATH_LINE_RE = re.compile(r'^#\[path\s*=\s*"([^"]+)"\]$')
_RUST_TEST_ATTR_RE = re.compile(r"#\[(?:tokio::)?test\b")
_RUST_PUB_ITEM_RE = re.compile(
    r"^\s*pub(?:\([^)]*\))?\s+(?:fn|struct|enum|const|static|type|mod|use)\b",
    re.MULTILINE,
)


def check_test_tier_full_ratchet(repo_root: Path) -> list[str]:
    """Enforce monotonic ceiling on ungated heavy (>= 300 LOC) private external test modules.

    Prevents silent PR-CI compile/runtime regressions across crates that already
    implement `test_tier_full` tiering (`oasis7_runtime`, `oasis7_chain_runtime`,
    `oasis7_world_state`, `oasis7_runtime_host`,
    `oasis7_world_service`). Ceilings may only be lowered over time.
    """
    violations: list[str] = []
    root_resolved = repo_root.resolve()
    for crate_name, max_allowed in TEST_TIER_FULL_HEAVY_MODULE_RATCHET.items():
        src_dir = repo_root / "crates" / crate_name / "src"
        if not src_dir.is_dir():
            continue
        ungated: list[tuple[int, str, str]] = []
        for rs_file in sorted(src_dir.rglob("*.rs")):
            if rs_file.is_symlink():
                continue
            txt = rs_file.read_text(encoding="utf-8", errors="ignore")
            lines = txt.splitlines()
            for idx, line in enumerate(lines):
                match = _PRIVATE_EXT_MOD_RE.match(line)
                if not match:
                    continue
                mod_name = match.group(1)
                cfg_idx: int | None = None
                path_val: str | None = None
                skip = False
                for back in range(idx - 1, max(-1, idx - 5), -1):
                    prev = lines[back].strip()
                    if prev == "#[cfg(test)]":
                        cfg_idx = back
                        break
                    pm = _PATH_LINE_RE.match(prev)
                    if pm:
                        path_val = pm.group(1)
                        continue
                    if prev.startswith("#[allow(") or prev == "":
                        continue
                    skip = True
                    break
                if skip or cfg_idx is None:
                    continue
                if path_val is not None:
                    target = rs_file.parent / path_val
                else:
                    stem = rs_file.stem
                    target = (
                        (rs_file.parent / f"{mod_name}.rs")
                        if stem in ("mod", "lib")
                        else (rs_file.parent / stem / f"{mod_name}.rs")
                    )
                    if not target.exists():
                        target = rs_file.parent / f"{mod_name}.rs"
                if target.is_symlink() or not target.is_file():
                    continue
                resolved_target = target.resolve()
                if not resolved_target.is_relative_to(root_resolved):
                    continue
                target_txt = resolved_target.read_text(encoding="utf-8", errors="ignore")
                loc = len(target_txt.splitlines())
                if loc < TEST_TIER_FULL_HEAVY_MODULE_MIN_LOC:
                    continue
                if not _RUST_TEST_ATTR_RE.search(target_txt):
                    continue
                if _RUST_PUB_ITEM_RE.search(target_txt):
                    continue
                if re.search(rf"\b{re.escape(mod_name)}::", txt):
                    continue
                ungated.append(
                    (
                        loc,
                        rs_file.resolve().relative_to(root_resolved).as_posix(),
                        resolved_target.relative_to(root_resolved).as_posix(),
                    )
                )
        if len(ungated) > max_allowed:
            ungated.sort(reverse=True)
            sample = ", ".join(f"{t} ({loc} LOC)" for loc, _, t in ungated[:5])
            violations.append(
                f"crates/{crate_name}/src:1 | RUST_TEST_TIER_FULL_RATCHET | "
                f"found {len(ungated)} ungated private external test module(s) >= {TEST_TIER_FULL_HEAVY_MODULE_MIN_LOC} LOC "
                f"(ceiling <= {max_allowed}): {sample}. "
                "Gate heavy test modules behind `#[cfg(all(test, feature = \"test_tier_full\"))]`."
            )
    return violations


def main(argv: list[str] | None = None, *, environ: Mapping[str, str] | None = None) -> int:
    env = os.environ if environ is None else environ
    parser = argparse.ArgumentParser(description="Check Rust workspace hygiene.")
    parser.add_argument("--repo-root", default=".", help="Repository root directory")
    parser.add_argument("--base", default=None, help="Optional git base ref for diff checks")
    parser.add_argument("--head", default=None, help="Optional git head ref for diff checks")
    parser.add_argument("--check-github-issues", action="store_true", help="Verify `#<issue>` references via GitHub API")
    parser.add_argument("--github-repo", default=None, help="GitHub owner/repo slug (defaults to $GITHUB_REPOSITORY)")
    parser.add_argument(
        "--closed-issue-policy",
        choices=("auto", "error", "warn"),
        default="auto",
        help="Closed-issue policy for --base..--head diffs: auto blocks PR/local checks and warns on push/schedule/workflow_dispatch",
    )
    parser.add_argument("--event-name", default=None, help="CI event name override for --closed-issue-policy=auto (defaults to $GITHUB_EVENT_NAME)")
    parser.add_argument("--audit-dark-markers", action="store_true", help="Audit all non-test workspace `// dark:` markers")
    parser.add_argument("--audit-allow-dead-code", action="store_true", help="Audit all non-test workspace `#[allow(...dead_code...)]` attributes")
    args = parser.parse_args(argv)

    if bool(args.base) != bool(args.head):
        print("check-rust-hygiene: ERROR: --base and --head must be supplied together", file=sys.stderr)
        return 2

    repo_root = Path(args.repo_root).resolve()
    if not repo_root.is_dir():
        print(f"check-rust-hygiene: ERROR: repository root does not exist: {repo_root}", file=sys.stderr)
        return 2

    github_repo = args.github_repo if args.github_repo is not None else env.get("GITHUB_REPOSITORY", "")
    event_name = args.event_name if args.event_name is not None else env.get("GITHUB_EVENT_NAME", "")
    token = env.get("GITHUB_TOKEN") or env.get("GH_TOKEN")
    orphans = check_orphan_rust_files(repo_root)
    layering_violations = check_layering_guardrails(repo_root)
    test_tier_violations = check_test_tier_full_ratchet(repo_root)
    antireg_violations: list[str] = []
    antireg_mod = None
    antireg_script = Path(__file__).resolve().parent / "check-rust-hygiene-antiregression.py"
    if antireg_script.is_file():
        import importlib.util as _antireg_util

        ar_spec = _antireg_util.spec_from_file_location("oasis7_rh_antireg", antireg_script)
        if ar_spec is not None and ar_spec.loader is not None:
            antireg_mod = _antireg_util.module_from_spec(ar_spec)
            ar_spec.loader.exec_module(antireg_mod)
            antireg_violations.extend(antireg_mod.check_ordinary_harness_costs_parity(repo_root))
            antireg_violations.extend(antireg_mod.check_ci_tests_feature_flags(repo_root))
            if hasattr(antireg_mod, 'check_workspace_test_tier_full_ledger'):
                antireg_violations.extend(antireg_mod.check_workspace_test_tier_full_ledger(repo_root))
    violations: list[str] = []
    deleted_doc_violations: list[str] = []
    if args.base and args.head:
        try:
            closed_policy = resolve_closed_issue_policy(args.closed_issue_policy, event_name)
            violations = check_allow_dead_code_comments(
                repo_root,
                args.base,
                args.head,
                check_github_issues=args.check_github_issues,
                github_repo=github_repo,
                github_token=token,
                closed_issue_policy=closed_policy,
            )
            impact_script = Path(__file__).resolve().parent / "check-governance-hygiene-impact.py"
            if impact_script.is_file():
                import importlib.util

                imp_spec = importlib.util.spec_from_file_location(
                    "oasis7_rh_impact", impact_script
                )
                if imp_spec is not None and imp_spec.loader is not None:
                    imp_mod = importlib.util.module_from_spec(imp_spec)
                    imp_spec.loader.exec_module(imp_mod)
                    del_findings = imp_mod.check_deleted_doc_references(
                        repo_root,
                        args.base,
                        args.head,
                        include_local_worktree=(env.get("OASIS7_LOCAL_CHECK") == "1"),
                    )
                    deleted_doc_violations.extend(
                        imp_mod.format_finding_line(f) for f in del_findings
                    )
            if antireg_mod is not None:
                antireg_violations.extend(
                    antireg_mod.check_diff_test_hygiene(repo_root, args.base, args.head)
                )
        except (RustHygieneError, ValueError, OSError) as exc:
            print(f"check-rust-hygiene: ERROR: {exc}", file=sys.stderr)
            return 2

    if args.audit_dark_markers:
        violations.extend(
            check_workspace_dark_markers(
                repo_root,
                github_repo=github_repo if args.check_github_issues else "",
                github_token=token,
            )
        )
    ws_dead_code_violations = check_workspace_allow_dead_code(
        repo_root,
        github_repo=(
            github_repo
            if (args.check_github_issues and (args.audit_dark_markers or args.audit_allow_dead_code))
            else ""
        ),
        github_token=token,
    )
    seen_keys = {v.split("|", 2)[0].strip() + "|" + v.split("|", 2)[1].strip() for v in violations if "|" in v}
    for item in ws_dead_code_violations:
        key = item.split("|", 2)[0].strip() + "|" + item.split("|", 2)[1].strip() if "|" in item else item
        if key not in seen_keys:
            seen_keys.add(key)
            violations.append(item)

    if orphans:
        print("check-rust-hygiene: FAIL: orphaned Rust source file(s) not reachable from any crate target:", file=sys.stderr)
        for path in orphans:
            print(f"  - {path}:1 | RUST_ORPHAN_SOURCE_FILE | Mount via `mod` / `include!` or delete unused source file.", file=sys.stderr)
    if layering_violations:
        print("check-rust-hygiene: FAIL: architecture layering guardrail violation(s):", file=sys.stderr)
        for item in layering_violations:
            print(f"  - {item}", file=sys.stderr)
    if test_tier_violations:
        print("check-rust-hygiene: FAIL: test_tier_full heavy-module ratchet violation(s):", file=sys.stderr)
        for item in test_tier_violations:
            print(f"  - {item}", file=sys.stderr)
    if violations:
        print("check-rust-hygiene: FAIL: allow(dead_code) addition(s) failed `#<issue>` hygiene check:", file=sys.stderr)
        for item in violations:
            print(f"  - {item}", file=sys.stderr)
    if deleted_doc_violations:
        print("check-rust-hygiene: FAIL: deleted repository path(s) still referenced in active documentation:", file=sys.stderr)
        for item in deleted_doc_violations:
            print(f"  - {item}", file=sys.stderr)
    if antireg_violations:
        print("check-rust-hygiene: FAIL: anti-regression CI/test hygiene violation(s):", file=sys.stderr)
        for item in antireg_violations:
            print(f"  - {item}", file=sys.stderr)
    if orphans or layering_violations or test_tier_violations or violations or deleted_doc_violations or antireg_violations:
        return 1

    print("check-rust-hygiene: OK (0 orphaned src/*.rs files)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
