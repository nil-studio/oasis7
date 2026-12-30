#!/usr/bin/env python3
"""Read-only test-value clue scanner and targeted pure-logic mutation/ablation runner (#8194, #8331).

Design guarantees:
1. Strictly read-only diagnostic tool — NEVER wired as a PR CI lexical gate,
   NEVER modifies `ci-base-images.yml`, and NEVER enforces an arbitrary
   mutation-score threshold.
2. Zero false positives on legitimate Rust & Oasis7 idioms:
   - Recognizes `-> Result<_, _>`, `#[should_panic]`, `proptest!` / `prop_assert*!`,
     `insta::assert_*!`, `assert_*` / `expect_*` / `verify_*` helpers, and `.unwrap_err()`.
   - Explicitly protects cross-process/archive wire-compatibility roundtrip tests
     (`oasis7_proto`, `oasis7_viewer_codec`, `oasis7_formal_protocol`,
     `oasis7_signer_protocol`, `roundtrip` / `wire` / `codec` / `compat` / `golden`).
   - Marks security, consensus, custody, and crash-recovery regressions as
     protected safety nets (`protected_safety_regression = True`).
3. Fixed-commit `--base/--head` diff audits read both changed line ranges and
   Rust source snapshots strictly from the resolved `head` Git commit object
   (never from mutable worktree files), distinguish `selected_files`,
   `scanned_files`, `excluded_files`, and `unreadable_files`, and fail closed
   if any required `head` object cannot be read (#8331).
4. Optional `cargo-mutants` wrapper degrades cleanly to `status: "skipped"` when
   uninstalled; controlled single-mutant & ablation pilot restores original file
   bytes in `finally` and records `killed`, `survived`, `equivalent_suspected`,
   `unviable`, and `timeout` with wall-clock timings.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import time
from pathlib import Path
from typing import Any


TEST_ATTR_RE = re.compile(
    r"#\[\s*(?:tokio::test|wasm_bindgen_test|test)\b[^\]]*\]"
)
SHOULD_PANIC_RE = re.compile(r"#\[\s*should_panic\b")
PROPTEST_BLOCK_RE = re.compile(r"\bproptest!\s*\{")
FN_HEADER_RE = re.compile(
    r"(?:pub(?:\s*\([^)]*\))?\s+)?(?:async\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)\s*\([^{;]*?\)(?:\s*->\s*([^{]+))?\s*\{"
    ,
    re.DOTALL,
)
RESULT_RET_RE = re.compile(r"\bResult\s*<")
ASSERTION_SIGNAL_RE = re.compile(
    r"(?:"
    r"\b(?:assert|assert_eq|assert_ne|debug_assert|debug_assert_eq|debug_assert_ne|"
    r"prop_assert|prop_assert_eq|prop_assert_ne|matches|panic|unreachable)\s*!"
    r"|\binsta::assert_[A-Za-z0-9_]*\s*!"
    r"|\b(?:assert|expect|verify|check)_[A-Za-z0-9_]*\s*\("
    r"|\.unwrap_err\s*\("
    r"|\.expect_err\s*\("
    r")"
)
WIRE_COMPAT_CRATES = frozenset(
    {
        "oasis7_proto",
        "oasis7_viewer_codec",
        "oasis7_formal_bft",
        "oasis7_formal_execution",
        "oasis7_formal_incremental",
        "oasis7_formal_protocol",
        "oasis7_signer_protocol",
    }
)
WIRE_COMPAT_NAME_RE = re.compile(
    r"(?:roundtrip|wire|codec|compat|golden|schema|cbor|serde_json|deserialize|serialize)",
    re.IGNORECASE,
)
SAFETY_NET_RE = re.compile(
    r"(?:security|consensus|bft|recovery|rollback|custody|quarantine|slash|replay|regression|crisis)",
    re.IGNORECASE,
)
SELF_PLAYTEST_CLAIM_RE = re.compile(r"(?:self_playtest|l4b_embodied)", re.IGNORECASE)
INTERNAL_BYPASS_RE = re.compile(
    r"(?:\bWorldState::|\bWorld::new\s*\(|\bapply_domain_event\b|\binstall_prepared_)"
)
CLIENT_SURFACE_RE = re.compile(
    r"(?:\boasis7_game_client\b|\boasis7_client_api\b|\boasis7_client_cli\b|\bPureApiClient\b|\bGameClient\b)"
)
LINE_COMMENT_RE = re.compile(r"//[^\n]*")
BLOCK_COMMENT_RE = re.compile(r"/\*.*?\*/", re.DOTALL)
POLICY_EXCLUDED_PREFIXES = ("third_party/", "vendor/", "target/")



_ANTIREG_CACHE: Any = None


def _load_antireg_helpers() -> Any:
    global _ANTIREG_CACHE
    if _ANTIREG_CACHE is None:
        import importlib.util as _ilu

        ar_path = Path(__file__).resolve().parent / "check-rust-hygiene-antiregression.py"
        spec = _ilu.spec_from_file_location("oasis7_test_audit_antireg", ar_path)
        if spec is None or spec.loader is None:
            raise RuntimeError(f"Unable to load {ar_path}")
        mod = _ilu.module_from_spec(spec)
        spec.loader.exec_module(mod)
        _ANTIREG_CACHE = mod
    return _ANTIREG_CACHE


class TestAuditError(RuntimeError):
    """Raised on invalid repository paths, git revisions, unreadable objects, or malformed pilot specs."""

    def __init__(self, message: str, *, partial_clues: dict[str, Any] | None = None) -> None:
        super().__init__(message)
        self.partial_clues = partial_clues


def _strip_comments(src: str) -> str:
    if "/*" in src:
        src = BLOCK_COMMENT_RE.sub(lambda m: "\n" * m.group(0).count("\n"), src)
    if "//" in src:
        src = LINE_COMMENT_RE.sub("", src)
    return src


def _find_matching_brace(text: str, open_idx: int) -> int:
    depth = 0
    in_str = False
    escape = False
    for idx in range(open_idx, len(text)):
        ch = text[idx]
        if in_str:
            if escape:
                escape = False
            elif ch == "\\":
                escape = True
            elif ch == '"':
                in_str = False
            continue
        if ch == '"':
            in_str = True
        elif ch == "{":
            depth += 1
        elif ch == "}":
            depth -= 1
            if depth == 0:
                return idx
    return len(text) - 1


def _crate_name_from_rel_path(rel_path: str) -> str:
    parts = rel_path.split("/")
    if len(parts) >= 2 and parts[0] in ("crates", "tools"):
        return parts[1]
    return ""


def _parse_test_functions(cleaned_source: str) -> list[dict[str, Any]]:
    tests: list[dict[str, Any]] = []
    pos = 0
    while True:
        m_attr = TEST_ATTR_RE.search(cleaned_source, pos)
        if not m_attr:
            break
        attr_start = m_attr.start()
        m_fn = FN_HEADER_RE.search(cleaned_source, m_attr.end())
        if not m_fn or (m_fn.start() - m_attr.end()) > 350:
            pos = m_attr.end()
            continue
        fn_name = m_fn.group(1)
        ret_type = (m_fn.group(2) or "").strip()
        brace_open = m_fn.end() - 1
        brace_close = _find_matching_brace(cleaned_source, brace_open)
        body = cleaned_source[brace_open + 1 : brace_close]
        line_no = cleaned_source.count("\n", 0, m_fn.start()) + 1
        own_attrs = cleaned_source[max(pos, attr_start - 160) : m_fn.start()]
        tests.append(
            {
                "name": fn_name,
                "line": line_no,
                "end_line": cleaned_source.count("\n", 0, brace_close) + 1,
                "returns_result": bool(RESULT_RET_RE.search(ret_type)),
                "should_panic": bool(SHOULD_PANIC_RE.search(own_attrs)),
                "body": body,
            }
        )
        pos = brace_close + 1
    return tests


def _resolve_commit_oid(repo_root: Path, rev: str) -> str:
    chk = subprocess.run(
        ["git", "-C", str(repo_root), "rev-parse", "--verify", f"{rev}^{{commit}}"],
        capture_output=True,
        text=True,
        check=False,
    )
    if chk.returncode != 0:
        raise TestAuditError(f"Invalid git revision `{rev}`: {chk.stderr.strip()}")
    return chk.stdout.strip()


def _diff_touched_rust_lines(
    repo_root: Path, base: str, head: str
) -> tuple[str, str, dict[str, set[int]]]:
    resolved_base = _resolve_commit_oid(repo_root, base)
    resolved_head = _resolve_commit_oid(repo_root, head)

    res = subprocess.run(
        [
            "git",
            "-C",
            str(repo_root),
            "-c",
            "core.quotePath=false",
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--unified=0",
            "--diff-filter=AMR",
            "--no-color",
            resolved_base,
            resolved_head,
            "--",
            "*.rs",
        ],
        capture_output=True,
        text=True,
        check=False,
    )
    if res.returncode != 0:
        raise TestAuditError(f"git diff failed: {res.stderr.strip()}")

    touched: dict[str, set[int]] = {}
    cur_file: str | None = None
    cur_line = 0
    hunk_re = re.compile(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@")
    for raw in res.stdout.splitlines():
        if raw.startswith("+++ b/"):
            cur_file = raw[6:]
            continue
        if raw.startswith("@@"):
            m = hunk_re.match(raw)
            cur_line = int(m.group(1)) if m else 0
            continue
        if cur_file and raw.startswith("+") and not raw.startswith("+++"):
            touched.setdefault(cur_file, set()).add(cur_line)
            cur_line += 1
    return resolved_base, resolved_head, touched


def _read_git_commit_blob_text(
    repo_root: Path, commit_oid: str, rel_path: str
) -> tuple[str | None, str | None]:
    ls_proc = subprocess.run(
        [
            "git",
            "-C",
            str(repo_root),
            "ls-tree",
            "-z",
            "--full-tree",
            commit_oid,
            "--",
            rel_path,
        ],
        capture_output=True,
        check=False,
    )
    if ls_proc.returncode != 0:
        err_txt = ls_proc.stderr.decode("utf-8", errors="replace").strip()
        return None, err_txt or f"git ls-tree failed for `{commit_oid}:{rel_path}`"
    entries = [entry for entry in ls_proc.stdout.split(b"\x00") if entry]
    matched_meta: str | None = None
    for entry in entries:
        if b"\t" not in entry:
            continue
        meta_b, path_b = entry.split(b"\t", 1)
        if path_b.decode("utf-8", errors="replace") == rel_path:
            matched_meta = meta_b.decode("ascii", errors="replace")
            break
    if matched_meta is None:
        return None, f"missing path `{rel_path}` in tree `{commit_oid}`"
    parts = matched_meta.split()
    if len(parts) != 3:
        return None, f"malformed tree entry `{matched_meta}` for `{rel_path}`"
    mode, obj_type, blob_oid = parts
    if obj_type != "blob" or mode not in ("100644", "100755"):
        return (
            None,
            f"expected regular file blob at `{commit_oid}:{rel_path}`, got `{mode} {obj_type}`",
        )

    blob_proc = subprocess.run(
        ["git", "-C", str(repo_root), "cat-file", "blob", blob_oid],
        capture_output=True,
        check=False,
    )
    if blob_proc.returncode != 0:
        err_txt = blob_proc.stderr.decode("utf-8", errors="replace").strip()
        return None, err_txt or f"git cat-file blob failed for `{blob_oid}` (`{rel_path}`)"
    return blob_proc.stdout.decode("utf-8", errors="replace"), None


def _normalize_diff_scan_prefixes(repo_root: Path, paths: list[str]) -> list[str]:
    """Normalize `--scan-path` filters lexically without following worktree symlinks."""
    root_str = os.path.normpath(os.path.abspath(str(repo_root)))
    prefixes: list[str] = []
    for raw_p in paths:
        if not raw_p or not raw_p.strip():
            raise TestAuditError("Scan path must not be empty")
        if os.path.isabs(raw_p):
            cand_norm = os.path.normpath(raw_p)
        else:
            cand_norm = os.path.normpath(os.path.join(root_str, raw_p))
        if cand_norm == root_str:
            prefixes.append("")
            continue
        rel_os = os.path.relpath(cand_norm, root_str)
        rel_posix = rel_os.replace(os.sep, "/")
        if rel_posix == ".." or rel_posix.startswith("../"):
            raise TestAuditError(f"Scan path escapes repository root: {raw_p}")
        prefixes.append(rel_posix.rstrip("/"))
    return prefixes


def scan_test_value_clues(
    repo_root: Path,
    *,
    paths: list[str] | None = None,
    base: str | None = None,
    head: str | None = None,
) -> dict[str, Any]:
    repo_root = repo_root.resolve()
    if not repo_root.is_dir():
        raise TestAuditError(f"Repository root does not exist: {repo_root}")

    touched_lines_map: dict[str, set[int]] | None = None
    resolved_base: str | None = None
    resolved_head: str | None = None
    if base is not None or head is not None:
        if not base or not head:
            raise TestAuditError("Both --base and --head are required for diff scanning")
        resolved_base, resolved_head, touched_lines_map = _diff_touched_rust_lines(
            repo_root, base, head
        )
        diff_paths = sorted(touched_lines_map.keys())
        if paths:
            prefixes = _normalize_diff_scan_prefixes(repo_root, paths)
            target_rel_paths = [
                rel
                for rel in diff_paths
                if any(not pfx or rel == pfx or rel.startswith(f"{pfx}/") for pfx in prefixes)
            ]
        else:
            target_rel_paths = diff_paths
    elif paths:
        collected: list[str] = []
        for raw_p in paths:
            target = (repo_root / raw_p).resolve()
            try:
                target.relative_to(repo_root)
            except ValueError as exc:
                raise TestAuditError(f"Scan path escapes repository root: {raw_p}") from exc
            if not target.exists():
                raise TestAuditError(f"Scan path does not exist: {raw_p}")
            if target.is_file() and target.suffix == ".rs":
                collected.append(target.relative_to(repo_root).as_posix())
            elif target.is_dir():
                for rs in sorted(target.rglob("*.rs")):
                    rel_rs = rs.relative_to(repo_root).as_posix()
                    if not rel_rs.startswith(".git/"):
                        collected.append(rel_rs)
        target_rel_paths = sorted(set(collected))
    else:
        collected = []
        for sub in ("crates", "tools"):
            d = repo_root / sub
            if d.is_dir():
                for rs in sorted(d.rglob("*.rs")):
                    collected.append(rs.relative_to(repo_root).as_posix())
        target_rel_paths = collected

    zero_assertion_candidates: list[dict[str, Any]] = []
    fake_self_playtest_candidates: list[dict[str, Any]] = []
    weak_is_err_candidates: list[dict[str, Any]] = []
    weak_is_err_by_crate: dict[str, int] = {}
    antireg = _load_antireg_helpers()
    protected_wire_compat_count = 0
    protected_safety_regression_count = 0
    scanned_test_fn_count = 0
    scanned_file_count = 0
    excluded_file_count = 0
    unreadable_files: list[str] = []
    unreadable_reasons: dict[str, str] = {}

    for rel in target_rel_paths:
        if rel.startswith(POLICY_EXCLUDED_PREFIXES):
            excluded_file_count += 1
            continue

        if resolved_head is not None:
            raw_src, read_err = _read_git_commit_blob_text(repo_root, resolved_head, rel)
            if raw_src is None:
                unreadable_files.append(rel)
                unreadable_reasons[rel] = read_err or "unreadable git blob"
                continue
        else:
            rs_path = repo_root / rel
            if not rs_path.is_file():
                unreadable_files.append(rel)
                unreadable_reasons[rel] = "not a regular file in worktree"
                continue
            try:
                raw_src = rs_path.read_text(encoding="utf-8", errors="replace")
            except OSError as exc:
                unreadable_files.append(rel)
                unreadable_reasons[rel] = str(exc)
                continue

        scanned_file_count += 1
        if "#[" not in raw_src:
            continue

        cleaned = _strip_comments(raw_src)
        file_has_proptest = bool(PROPTEST_BLOCK_RE.search(cleaned))
        crate_name = _crate_name_from_rel_path(rel)
        file_has_client_surface = bool(CLIENT_SURFACE_RE.search(cleaned))
        masked_src, line_comments = antireg._mask_rust_source_preserve_offsets(raw_src)
        masked_lines = masked_src.splitlines()
        nl_offsets = [m.start() for m in re.finditer(r"\n", masked_src)]
        file_weak_lines: list[int] = []
        for w_start, w_end in antireg._find_weak_is_err_assertions(masked_src):
            s_ln = antireg._offset_to_line(nl_offsets, w_start)
            e_ln = antireg._offset_to_line(nl_offsets, max(w_start, w_end - 1))
            if touched_lines_map is not None:
                ch_set = touched_lines_map.get(rel, set())
                if not any(ln in ch_set for ln in range(s_ln, e_ln + 1)):
                    continue
            dirs = antireg._candidate_directive_comments(masked_lines, line_comments, s_ln, e_ln)
            if not antireg._has_valid_any_err_keep(dirs):
                file_weak_lines.append(s_ln)

        for fn_info in _parse_test_functions(cleaned):
            if touched_lines_map is not None:
                changed_set = touched_lines_map.get(rel, set())
                if not any(fn_info["line"] <= ln <= fn_info["end_line"] for ln in changed_set):
                    continue

            scanned_test_fn_count += 1
            fn_name = fn_info["name"]
            full_label = f"{rel}::{fn_name}"
            is_wire_compat = (
                crate_name in WIRE_COMPAT_CRATES
                or bool(WIRE_COMPAT_NAME_RE.search(rel))
                or bool(WIRE_COMPAT_NAME_RE.search(fn_name))
            )
            is_safety_net = bool(SAFETY_NET_RE.search(rel) or SAFETY_NET_RE.search(fn_name))

            if is_wire_compat:
                protected_wire_compat_count += 1
            if is_safety_net:
                protected_safety_regression_count += 1

            has_effective_check = (
                fn_info["returns_result"]
                or fn_info["should_panic"]
                or file_has_proptest
                or bool(ASSERTION_SIGNAL_RE.search(fn_info["body"]))
            )

            if not has_effective_check and not is_wire_compat:
                zero_assertion_candidates.append(
                    {
                        "path": rel,
                        "line": fn_info["line"],
                        "test_name": fn_name,
                        "rule_id": "TEST_ZERO_EFFECTIVE_ASSERTION_CLUE",
                        "protected_safety_regression": is_safety_net,
                        "review_hint": (
                            "Add explicit post-condition / state invariant assertion or return `Result<_, _>` "
                            "(verify before touching if safety/recovery related)."
                        ),
                    }
                )

            for w_ln in file_weak_lines:
                if fn_info["line"] <= w_ln <= fn_info["end_line"]:
                    weak_is_err_candidates.append(
                        {
                            "path": rel,
                            "line": w_ln,
                            "crate": crate_name,
                            "test_name": fn_name,
                            "rule_id": "TEST_WEAK_IS_ERR_ASSERTION_CLUE",
                            "protected_safety_regression": is_safety_net,
                            "review_hint": (
                                "Prefer `matches!(res, Err(ExpectedVariant { .. }))` or exact error code check "
                                "over bare `.is_err()`, or document opaque error with `// keep(any_err): <reason>`."
                            ),
                        }
                    )
                    if crate_name:
                        weak_is_err_by_crate[crate_name] = weak_is_err_by_crate.get(crate_name, 0) + 1

            if SELF_PLAYTEST_CLAIM_RE.search(full_label):
                if INTERNAL_BYPASS_RE.search(fn_info["body"]) and not file_has_client_surface:
                    fake_self_playtest_candidates.append(
                        {
                            "path": rel,
                            "line": fn_info["line"],
                            "test_name": fn_name,
                            "rule_id": "TEST_FAKE_SELF_PLAYTEST_BOUNDARY_CLUE",
                            "review_hint": (
                                "Test name claims `self_playtest`/`l4b_embodied` while mutating internal `WorldState`/`World` "
                                "directly without client/API boundary; reclassify as unit/synthetic probe or route via client API."
                            ),
                        }
                    )

    result = {
        "scan_source": "git_commit" if resolved_head is not None else "worktree",
        "resolved_base": resolved_base,
        "resolved_head": resolved_head,
        "complete": len(unreadable_files) == 0,
        "selected_files": len(target_rel_paths),
        "scanned_files": scanned_file_count,
        "excluded_files": excluded_file_count,
        "unreadable_files": unreadable_files,
        "scanned_test_functions": scanned_test_fn_count,
        "protected_wire_compatibility_tests": protected_wire_compat_count,
        "protected_safety_or_incident_regressions": protected_safety_regression_count,
        "zero_assertion_candidates": zero_assertion_candidates,
        "fake_self_playtest_candidates": fake_self_playtest_candidates,
        "weak_is_err_candidates": weak_is_err_candidates,
        "weak_is_err_by_crate": dict(sorted(weak_is_err_by_crate.items())),
    }
    if unreadable_files:
        first_rel = unreadable_files[0]
        source_desc = (
            f"head commit `{resolved_head}`" if resolved_head is not None else "worktree"
        )
        raise TestAuditError(
            f"Incomplete test clue scan: failed to read {len(unreadable_files)} file(s) from "
            f"{source_desc} (first `{first_rel}`: {unreadable_reasons[first_rel]})",
            partial_clues=result,
        )
    return result


BUILTIN_PILOT_PRESETS: dict[str, dict[str, Any]] = {
    "iws_scheduler_v2": {
        "description": "Pure-logic IWS V2 wake-condition & continuation-proposal boundary/digest state machine in oasis7_agent_api",
        "target_file": "crates/oasis7_agent_api/src/iws_scheduler_v2.rs",
        "fast_command": ["cargo", "test", "-p", "oasis7_agent_api", "--lib"],
        "ablation_command": ["cargo", "test", "-p", "oasis7_agent_api", "--test", "contracts"],
        "timeout_seconds": 60,
        "mutants": [
            {
                "id": "M1_boundary_commitment_hex_len",
                "category": "boundary",
                "target": "s.len() == 64",
                "replacement": "s.len() >= 2",
                "notes": "Relaxes exact 64-hex-char SHA-256 commitment boundary in `IwsWakeEvaluationContextV2::at`.",
            },
            {
                "id": "M2_side_effect_evaluation_status",
                "category": "side_effect",
                "target": "status: evaluated.status,",
                "replacement": "status: \"ready\".into(),",
                "notes": "Forces `IwsWakeEvaluationV2.status` side effect to `ready` even when wake tick is still pending.",
            },
            {
                "id": "M3_boundary_value_bytes_512_cap",
                "category": "boundary",
                "target": ".is_some_and(|bytes| bytes.len() > 512)",
                "replacement": ".is_some_and(|bytes| bytes.len() > 1024)",
                "notes": "Relaxes 512-byte V2 state predicate cap to 1024 bytes (exposes that `vec![0; 513]` fails via trailing-byte CBOR parse rather than valid >512B CBOR).",
            },
            {
                "id": "M4_side_effect_skip_proposal_digest_check",
                "category": "side_effect",
                "target": "if raw.proposal_digest != self.proposal_digest_v2() {\n            return Err(WakeConditionError::new(\"continuation_proposal_invalid\"));\n        }",
                "replacement": "if false && raw.proposal_digest != self.proposal_digest_v2() {\n            return Err(WakeConditionError::new(\"continuation_proposal_invalid\"));\n        }",
                "notes": "Disables V2 continuation proposal digest verification (exposes missing local `oasis7_agent_api` test coverage).",
            },
            {
                "id": "M5_equivalent_redundant_len_guard",
                "category": "equivalent_candidate",
                "target": "if raw.wake_conditions.is_empty() || raw.wake_conditions.len() > 16 {\n            return Err(WakeConditionError::new(\"wake_conditions_empty\"));\n        }",
                "replacement": "if raw.wake_conditions.is_empty() {\n            return Err(WakeConditionError::new(\"wake_conditions_empty\"));\n        }",
                "suspected_equivalent_reason": "Downstream `IwsWakeConditionValidatorV2::validate_data_rows(&raw.wake_conditions)?` immediately enforces `conditions.len() > 16` (`wake_condition_invalid`), preserving rejection of >16 rows unless caller asserts the exact error code string.",
                "notes": "Redundant >16 length guard before `validate_data_rows`.",
            },
        ],
    }
}


def _run_cmd_timed(repo_root: Path, cmd: list[str], timeout_sec: float) -> tuple[str, int, float, str]:
    env = dict(os.environ, CARGO_TERM_COLOR="never")
    env.pop("RUSTC_WRAPPER", None)
    t0 = time.monotonic()
    try:
        res = subprocess.run(
            cmd,
            cwd=str(repo_root),
            env=env,
            capture_output=True,
            text=True,
            timeout=timeout_sec,
            check=False,
        )
    except subprocess.TimeoutExpired:
        return "timeout", -1, round(time.monotonic() - t0, 3), "exceeded timeout"
    if res.returncode != 0 and "toolchain" in res.stderr and "RUSTUP_TOOLCHAIN" not in env:
        env["RUSTUP_TOOLCHAIN"] = "stable"
        t0 = time.monotonic()
        try:
            res = subprocess.run(
                cmd,
                cwd=str(repo_root),
                env=env,
                capture_output=True,
                text=True,
                timeout=timeout_sec,
                check=False,
            )
        except subprocess.TimeoutExpired:
            return "timeout", -1, round(time.monotonic() - t0, 3), "exceeded timeout"
    dt = round(time.monotonic() - t0, 3)
    combined = (res.stdout + "\n" + res.stderr).strip()
    if res.returncode != 0 and ("error[" in res.stderr or "could not compile" in res.stderr):
        return "compile_error", res.returncode, dt, combined[-400:]
    return ("passed" if res.returncode == 0 else "failed"), res.returncode, dt, combined[-400:]


def run_controlled_mutation_pilot(
    repo_root: Path,
    spec: dict[str, Any],
) -> dict[str, Any]:
    repo_root = repo_root.resolve()
    rel_target = spec.get("target_file")
    fast_cmd = spec.get("fast_command")
    ablation_cmd = spec.get("ablation_command")
    timeout_sec = float(spec.get("timeout_seconds", 60))
    mutants = spec.get("mutants")

    if not isinstance(rel_target, str) or not isinstance(fast_cmd, list) or not isinstance(mutants, list):
        raise TestAuditError("Invalid pilot spec: requires `target_file`, `fast_command`, and `mutants`")

    target_path = repo_root / rel_target
    if not target_path.is_file():
        raise TestAuditError(f"Pilot target file does not exist: {rel_target}")

    original_text = target_path.read_text(encoding="utf-8")

    # 1. Baseline verification
    base_state, base_rc, base_sec, base_tail = _run_cmd_timed(repo_root, fast_cmd, timeout_sec)
    if base_state != "passed":
        raise TestAuditError(
            f"Baseline fast_command failed before mutation ({base_state}, rc={base_rc}): {base_tail}"
        )

    ablation_base_sec: float | None = None
    if isinstance(ablation_cmd, list) and ablation_cmd:
        ab_state, ab_rc, ab_sec, ab_tail = _run_cmd_timed(repo_root, ablation_cmd, timeout_sec)
        if ab_state != "passed":
            raise TestAuditError(
                f"Baseline ablation_command failed before mutation ({ab_state}, rc={ab_rc}): {ab_tail}"
            )
        ablation_base_sec = ab_sec

    outcomes: list[dict[str, Any]] = []
    counts = {
        "killed": 0,
        "survived": 0,
        "equivalent_suspected": 0,
        "unviable": 0,
        "timeout": 0,
    }
    fast_killed_ids: set[str] = set()
    ablation_killed_ids: set[str] = set()

    try:
        for m in mutants:
            m_id = str(m.get("id", "unnamed"))
            src_needle = m.get("target")
            replacement = m.get("replacement")
            if not isinstance(src_needle, str) or not isinstance(replacement, str):
                raise TestAuditError(f"Mutant `{m_id}` missing string `target` or `replacement`")
            if src_needle not in original_text:
                raise TestAuditError(f"Mutant `{m_id}` target snippet not found in {rel_target}")

            mutated_text = original_text.replace(src_needle, replacement, 1)
            target_path.write_text(mutated_text, encoding="utf-8")

            m_state, _, m_sec, _ = _run_cmd_timed(repo_root, fast_cmd, timeout_sec)
            ablation_state: str | None = None
            ablation_sec: float | None = None

            if m_state == "timeout":
                status = "timeout"
            elif m_state == "compile_error":
                status = "unviable"
            elif m_state == "failed":
                status = "killed"
                fast_killed_ids.add(m_id)
            else:
                if isinstance(ablation_cmd, list) and ablation_cmd:
                    ablation_state, _, ablation_sec, _ = _run_cmd_timed(repo_root, ablation_cmd, timeout_sec)
                    if ablation_state == "failed":
                        ablation_killed_ids.add(m_id)
                if ablation_state == "failed":
                    status = "killed"
                elif m.get("suspected_equivalent_reason"):
                    status = "equivalent_suspected"
                else:
                    status = "survived"

            if status == "killed" and isinstance(ablation_cmd, list) and ablation_cmd and ablation_state is None:
                ablation_state, _, ablation_sec, _ = _run_cmd_timed(repo_root, ablation_cmd, timeout_sec)
                if ablation_state == "failed":
                    ablation_killed_ids.add(m_id)

            counts[status] += 1
            outcomes.append(
                {
                    "id": m_id,
                    "category": m.get("category", "unspecified"),
                    "status": status,
                    "fast_suite_result": m_state,
                    "fast_suite_seconds": m_sec,
                    "ablation_suite_result": ablation_state,
                    "ablation_suite_seconds": ablation_sec,
                    "notes": m.get("suspected_equivalent_reason") or m.get("notes", ""),
                }
            )
    finally:
        target_path.write_text(original_text, encoding="utf-8")

    return {
        "target_file": rel_target,
        "baseline_fast_seconds": base_sec,
        "baseline_ablation_seconds": ablation_base_sec,
        "summary_counts": counts,
        "ablation_comparison": {
            "killed_by_fast_suite": sorted(fast_killed_ids),
            "killed_by_ablation_suite": sorted(ablation_killed_ids),
            "unique_marginal_kills_by_ablation_suite": sorted(ablation_killed_ids - fast_killed_ids),
        },
        "mutants": outcomes,
        "worktree_restored": target_path.read_text(encoding="utf-8") == original_text,
    }


OPTIONAL_TOOL_PREFLIGHT_COMMANDS: dict[str, str] = {
    "cargo_mutants": "cargo mutants --version",
}


def summarize_optional_tools(cargo_mutants_info: dict[str, Any]) -> dict[str, Any]:
    tools = {"cargo_mutants": cargo_mutants_info}
    executed = sorted(k for k, v in tools.items() if v.get("status") == "completed")
    skipped = sorted(k for k, v in tools.items() if v.get("status") == "skipped")
    not_requested = sorted(k for k, v in tools.items() if v.get("status") == "not_requested")
    preflight_commands = {
        k: str(tools[k].get("preflight_check_command") or OPTIONAL_TOOL_PREFLIGHT_COMMANDS[k])
        for k in skipped
        if tools[k].get("preflight_check_command") or k in OPTIONAL_TOOL_PREFLIGHT_COMMANDS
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


def run_optional_cargo_mutants(
    repo_root: Path,
    *,
    in_diff_path: str | None = None,
    which_fn: Any = shutil.which,
) -> dict[str, Any]:
    bin_path = which_fn("cargo-mutants")
    if bin_path is None:
        return {
            "status": "skipped",
            "reason": "optional external tool `cargo-mutants` is not installed locally (never hard-bound in CI)",
            "preflight_check_command": OPTIONAL_TOOL_PREFLIGHT_COMMANDS["cargo_mutants"],
        }
    cmd = [bin_path, "mutants", "--list"]
    if in_diff_path:
        cmd.extend(["--in-diff", in_diff_path])
    res = subprocess.run(cmd, cwd=str(repo_root), capture_output=True, text=True, check=False)
    return {
        "status": "completed",
        "exit_code": res.returncode,
        "listed_mutants_preview": [ln for ln in res.stdout.splitlines() if ln.strip()][:40],
    }


def _render_text(report: dict[str, Any]) -> str:
    clues = report["test_value_clues"]
    opt_summary = report.get("optional_tools_summary") or summarize_optional_tools(
        report["cargo_mutants"]
    )
    source_label = clues.get("scan_source", "worktree")
    if clues.get("resolved_head"):
        source_label = (
            f"{source_label} (base={clues.get('resolved_base')}, head={clues.get('resolved_head')})"
        )
    lines = [
        "=== Governance Test Value & Mutation Pilot Report (Read-Only) ===",
        (
            f"Optional tools status         : executed={opt_summary['executed_count']}, "
            f"skipped={opt_summary['skipped_count']}, not_requested={opt_summary['not_requested_count']} "
            f"(executed={','.join(opt_summary['executed']) or '(none)'}; "
            f"skipped={','.join(opt_summary['skipped']) or '(none)'})"
        ),
    ]
    if opt_summary["preflight_commands"]:
        hints = "; ".join(
            f"{name}: `{cmd}`" for name, cmd in opt_summary["preflight_commands"].items()
        )
        lines.append(f"Tool preflight checks         : {hints}")
    lines.extend(
        [
            f"Scan source                   : {source_label}",
            f"Scan completeness             : {'complete' if clues.get('complete', True) else 'INCOMPLETE'}",
            f"Selected Rust files           : {clues.get('selected_files', clues['scanned_files'])}",
            f"Scanned Rust files            : {clues['scanned_files']}",
            f"Policy-excluded Rust files    : {clues.get('excluded_files', 0)}",
            f"Unreadable Rust files         : {len(clues.get('unreadable_files', []))}",
            f"Scanned #[test] functions     : {clues['scanned_test_functions']}",
            f"Protected wire-compat tests   : {clues['protected_wire_compatibility_tests']}",
            f"Protected safety regressions  : {clues['protected_safety_or_incident_regressions']}",
            f"Zero-assertion clues          : {len(clues['zero_assertion_candidates'])}",
            f"Fake self_playtest clues      : {len(clues['fake_self_playtest_candidates'])}",
            f"Weak .is_err() clues          : {len(clues.get('weak_is_err_candidates', []))}",
        ]
    )
    for rel in clues.get("unreadable_files", [])[:20]:
        lines.append(f"  - UNREADABLE: {rel}")
    for item in clues["zero_assertion_candidates"][:20]:
        lines.append(
            f"  - {item['path']}:{item['line']} | {item['rule_id']} | `{item['test_name']}` (safety_net={item['protected_safety_regression']})"
        )
    for item in clues["fake_self_playtest_candidates"][:20]:
        lines.append(
            f"  - {item['path']}:{item['line']} | {item['rule_id']} | `{item['test_name']}`"
        )
    lines.append(f"cargo-mutants optional status : {report['cargo_mutants']['status']}")
    pilot = report.get("controlled_pilot")
    if pilot:
        lines.append(
            f"Controlled pilot ({pilot['target_file']}): baseline_fast={pilot['baseline_fast_seconds']}s, "
            f"counts={json.dumps(pilot['summary_counts'])}, restored={pilot['worktree_restored']}"
        )
    return "\n".join(lines)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Read-only test-value clue scanner and targeted pure-logic mutation/ablation pilot runner."
    )
    parser.add_argument("--repo-root", default=".", help="Repository root directory")
    parser.add_argument(
        "--scan-path",
        action="append",
        default=[],
        help="Optional relative file or directory to scan for test clues (repeatable)",
    )
    parser.add_argument("--base", default=None, help="Optional git base revision for diff-only test clue scan")
    parser.add_argument("--head", default=None, help="Optional git head revision for diff-only test clue scan")
    parser.add_argument(
        "--with-cargo-mutants",
        action="store_true",
        help="Optionally probe local `cargo-mutants` (gracefully skips if uninstalled)",
    )
    parser.add_argument(
        "--pilot-preset",
        choices=tuple(sorted(BUILTIN_PILOT_PRESETS.keys())),
        default=None,
        help="Run a built-in reversible pure-logic mutation & ablation pilot preset",
    )
    parser.add_argument(
        "--mutant-spec-json",
        default=None,
        help="Run a custom reversible mutation & ablation pilot from a JSON specification file",
    )
    parser.add_argument(
        "--format",
        choices=("text", "json"),
        default="text",
        help="Output format (default: text)",
    )
    args = parser.parse_args(argv)

    repo_root = Path(args.repo_root)
    cargo_mutants_info = (
        run_optional_cargo_mutants(repo_root)
        if args.with_cargo_mutants and repo_root.is_dir()
        else {"status": "not_requested"}
    )
    try:
        clues = scan_test_value_clues(
            repo_root,
            paths=args.scan_path or None,
            base=args.base,
            head=args.head,
        )
        pilot_result: dict[str, Any] | None = None
        if args.mutant_spec_json:
            spec_path = Path(args.mutant_spec_json)
            try:
                spec_data = json.loads(spec_path.read_text(encoding="utf-8"))
            except (OSError, json.JSONDecodeError) as exc:
                raise TestAuditError(f"Failed to read mutant spec JSON {spec_path}: {exc}") from exc
            pilot_result = run_controlled_mutation_pilot(repo_root, spec_data)
        elif args.pilot_preset:
            pilot_result = run_controlled_mutation_pilot(
                repo_root, BUILTIN_PILOT_PRESETS[args.pilot_preset]
            )
    except TestAuditError as exc:
        if exc.partial_clues is not None:
            incomplete_report = {
                "test_value_clues": exc.partial_clues,
                "cargo_mutants": cargo_mutants_info,
                "optional_tools_summary": summarize_optional_tools(cargo_mutants_info),
                "controlled_pilot": None,
                "error": str(exc),
            }
            if args.format == "json":
                print(json.dumps(incomplete_report, ensure_ascii=False, indent=2))
            else:
                print(_render_text(incomplete_report))
        print(f"check-governance-hygiene-test-audit: ERROR: {exc}", file=sys.stderr)
        return 2

    report = {
        "test_value_clues": clues,
        "cargo_mutants": cargo_mutants_info,
        "optional_tools_summary": summarize_optional_tools(cargo_mutants_info),
        "controlled_pilot": pilot_result,
    }
    if args.format == "json":
        print(json.dumps(report, ensure_ascii=False, indent=2))
    else:
        print(_render_text(report))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
