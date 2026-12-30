#!/usr/bin/env python3
"""Helper AST evaluators and workspace `test_tier_full` ledger checks (#11492).

Split from `scripts/check-rust-hygiene-antiregression.py` to stay well within the
1,200-LOC repository script ceiling while providing:
1. Recursive `#[cfg(...)]` / `#[cfg_attr(...)]` boolean predicate evaluation so nested
   platform clauses (`any(unix, windows)`) and conditional `cfg(...)` attributes are
   evaluated accurately.
2. Balanced-delimiter + generic-argument (`::<A, B>` / `<T as Trait>`) aware assertion
   splitting and polarity analysis catching bare `assert!(res.is_err())`,
   `assert!(!res.is_ok())`, `assert_eq!(res.is_ok(), false)`, etc. in L0/L1 security
   and consensus packages.
3. Workspace `scripts/check-rust-hygiene-tier-full-ledger.json` monotonic ceiling enforcement.
"""

from __future__ import annotations

import json
import re
from pathlib import Path
from typing import Callable

KEEP_ANY_ERR_RE = re.compile(
    r"^//(?![/!])\s*keep\(\s*any_err\s*\)\s*:\s*(?P<reason>\S.*)$"
)
ASSERT_MACRO_HEAD_RE = re.compile(
    r"\b(?P<macro>(?:debug_|prop_)?assert(?:_eq|_ne)?)\s*!\s*(?P<open>[(\[{])"
)
CFG_TEST_TIER_FULL_RE = re.compile(
    r"""#\s*!?\s*\[\s*cfg(?:_attr)?\s*\([^\]]*\bfeature\s*=\s*"test_tier_full"[^\]]*\)\]""",
    re.DOTALL,
)
SECURITY_CONSENSUS_CRATES = frozenset(
    {
        "oasis7_bft_protocol",
        "oasis7_cas",
        "oasis7_consensus",
        "oasis7_consensus_membership",
        "oasis7_consensus_tendermint",
        "oasis7_custody_core",
        "oasis7_formal_bft",
        "oasis7_formal_protocol",
        "oasis7_local_signer",
        "oasis7_node_types",
        "oasis7_protected_bft",
        "oasis7_secure_envelope",
        "oasis7_signer_protocol",
    }
)
SECURITY_RUNTIME_PATH_TOKENS = (
    "auth",
    "permission",
    "capability",
    "delegation",
    "revocation",
    "admission",
    "identity",
    "signer",
    "rules_enforcement",
)
_MATCHING_CLOSE = {"(": ")", "[": "]", "{": "}"}


def is_security_consensus_test_scope(rel_path: str) -> bool:
    parts = rel_path.split("/")
    if len(parts) < 3 or parts[0] != "crates":
        return False
    crate_name = parts[1]
    if crate_name in SECURITY_CONSENSUS_CRATES:
        return True
    if crate_name == "oasis7_runtime":
        lower_rel = rel_path.lower()
        return any(tok in lower_rel for tok in SECURITY_RUNTIME_PATH_TOKENS)
    return False


def _find_balanced_close(text: str, open_idx: int) -> int:
    stack: list[str] = []
    for idx in range(open_idx, len(text)):
        ch = text[idx]
        if ch in _MATCHING_CLOSE:
            stack.append(_MATCHING_CLOSE[ch])
        elif ch in (")", "]", "}"):
            if not stack or stack[-1] != ch:
                return -1
            stack.pop()
            if not stack:
                return idx
    return -1


def _has_matching_generic_angle_close(expr: str, open_lt_idx: int, require_as_kw: bool = False) -> bool:
    """Verify `<` at `open_lt_idx` closes with `>` at the same `([{` depth before `;` or unmatched close."""
    paren_depth = 0
    angle_depth = 0
    n = len(expr)
    i = open_lt_idx
    while i < n:
        ch = expr[i]
        if ch in "([{":
            paren_depth += 1
            i += 1
            continue
        if ch in ")]}":
            if paren_depth == 0:
                return False
            paren_depth -= 1
            i += 1
            continue
        if paren_depth == 0:
            if ch == ";":
                return False
            if ch == "-" and i + 1 < n and expr[i + 1] == ">":
                i += 2
                continue
            if ch == "=" and i + 1 < n and expr[i + 1] == ">":
                i += 2
                continue
            if ch == "<":
                if i + 1 < n and expr[i + 1] in ("=", "<", "-"):
                    return False
                angle_depth += 1
                i += 1
                continue
            if ch == ">":
                angle_depth -= 1
                if angle_depth == 0:
                    segment = expr[open_lt_idx + 1 : i]
                    if require_as_kw and not re.search(r"\bas\b", segment):
                        return False
                    return True
                i += 1
                continue
        i += 1
    return False


def _opens_generic_angle(expr: str, idx: int, angle_depth: int) -> bool:
    """Return True when `<` at `idx` opens a turbofish, nested type generic, or `<T as Trait>` path."""
    n = len(expr)
    if idx + 1 < n and expr[idx + 1] in ("<", "=", "-"):
        return False
    prev = idx - 1
    while prev >= 0 and expr[prev].isspace():
        prev -= 1
    # 1. Turbofish `::<...>`
    if prev >= 1 and expr[prev - 1 : prev + 1] == "::":
        return _has_matching_generic_angle_close(expr, idx)
    # 2. Nested type generic `HashMap<K, V>` while already inside `<...>`
    if angle_depth > 0 and prev >= 0 and (expr[prev].isalnum() or expr[prev] == "_"):
        return _has_matching_generic_angle_close(expr, idx)
    # 3. Qualified path `<Type as Trait>::...` at expression or type argument boundary
    if prev < 0 or expr[prev] in "<([,;!&*=|:":
        return _has_matching_generic_angle_close(expr, idx, require_as_kw=True)
    return False


def _split_top_level_delim(expr: str, sep: str) -> list[str]:
    parts: list[str] = []
    depth = 0
    angle_depth = 0
    start = 0
    i = 0
    n = len(expr)
    sep_len = len(sep)
    while i < n:
        ch = expr[i]
        if ch in "([{":
            depth += 1
            i += 1
            continue
        if ch in ")]}":
            depth = max(0, depth - 1)
            i += 1
            continue
        if depth == 0:
            if angle_depth > 0 and ch == "-" and i + 1 < n and expr[i + 1] == ">":
                i += 2
                continue
            if ch == "<" and _opens_generic_angle(expr, i, angle_depth):
                angle_depth += 1
                i += 1
                continue
            if angle_depth > 0 and ch == ">":
                angle_depth -= 1
                i += 1
                continue
            if angle_depth == 0 and expr.startswith(sep, i):
                parts.append(expr[start:i])
                i += sep_len
                start = i
                continue
        i += 1
    parts.append(expr[start:])
    return parts


def _eval_cfg_predicate(pred: str, full_enabled: bool) -> tuple[bool, bool]:
    """Return `(can_be_true, can_be_false)` under `test = True` and `test_tier_full = full_enabled`."""
    s = pred.strip()
    if not s:
        return (True, False)
    m_call = re.match(r"^(?P<op>all|any|not)\s*\(", s)
    if m_call:
        open_idx = m_call.end() - 1
        close_idx = _find_balanced_close(s, open_idx)
        if close_idx == len(s) - 1:
            op = m_call.group("op")
            inner = s[open_idx + 1 : close_idx]
            if op == "not":
                ct, cf = _eval_cfg_predicate(inner, full_enabled)
                return (cf, ct)
            args = [a.strip() for a in _split_top_level_delim(inner, ",") if a.strip()]
            if op == "all":
                if not args:
                    return (True, False)
                evals = [_eval_cfg_predicate(a, full_enabled) for a in args]
                return (all(ct for ct, _ in evals), any(cf for _, cf in evals))
            if op == "any":
                if not args:
                    return (False, True)
                evals = [_eval_cfg_predicate(a, full_enabled) for a in args]
                return (any(ct for ct, _ in evals), all(cf for _, cf in evals))
    if re.fullmatch(r"test", s):
        return (True, False)
    if re.fullmatch(r'feature\s*=\s*"test_tier_full"', s):
        return (True, False) if full_enabled else (False, True)
    return (True, True)


def _extract_effective_cfg_gate_predicates(meta_item: str) -> list[str]:
    """Extract effective `cfg(...)` predicate expressions introduced by `cfg(...)` or `cfg_attr(...)`."""
    s = meta_item.strip()
    m_head = re.match(r"^(?P<kind>cfg_attr|cfg)\s*\(", s)
    if not m_head:
        return []
    open_idx = m_head.end() - 1
    close_idx = _find_balanced_close(s, open_idx)
    if close_idx != len(s) - 1:
        return []
    inner = s[open_idx + 1 : close_idx]
    if m_head.group("kind") == "cfg":
        return [inner]
    args = [a.strip() for a in _split_top_level_delim(inner, ",") if a.strip()]
    if len(args) < 2:
        return []
    cond = args[0]
    emitted: list[str] = []
    for sub_attr in args[1:]:
        for sub_pred in _extract_effective_cfg_gate_predicates(sub_attr):
            emitted.append(f"any(not({cond}), {sub_pred})")
    return emitted


def _is_exclusive_test_tier_full_gate(attr_text: str) -> bool:
    """Return True when a `#[cfg(...)]` or `#[cfg_attr(..., cfg(...))]` gates tests out of `pr-fast`."""
    m_bracket = re.match(r"^#\s*!?\s*\[", attr_text.strip())
    if not m_bracket:
        return False
    open_b = attr_text.find("[")
    close_b = _find_balanced_close(attr_text, open_b)
    if close_b < 0:
        return False
    meta = attr_text[open_b + 1 : close_b].strip()
    preds = _extract_effective_cfg_gate_predicates(meta)
    if not preds:
        return False
    combined = preds[0] if len(preds) == 1 else f"all({', '.join(preds)})"
    can_true_full, _ = _eval_cfg_predicate(combined, full_enabled=True)
    can_true_fast, _ = _eval_cfg_predicate(combined, full_enabled=False)
    return can_true_full and not can_true_fast


def _has_valid_any_err_keep(
    candidates: list[str], is_meaningful_reason: Callable[[str], bool]
) -> bool:
    for candidate in candidates:
        m = KEEP_ANY_ERR_RE.match(candidate)
        if m and is_meaningful_reason(m.group("reason")):
            return True
    return False


def _strip_outer_parens(expr: str) -> str:
    s = expr.strip()
    while len(s) >= 2 and s[0] == "(" and s[-1] == ")":
        if _find_balanced_close(s, 0) == len(s) - 1:
            s = s[1:-1].strip()
        else:
            break
    return s


def _invert_weak_polarity(pol: str | None) -> str | None:
    if pol == "weak_err":
        return "ok_check"
    if pol == "ok_check":
        return "weak_err"
    return None


def _eval_weak_result_polarity(raw_expr: str) -> str | None:
    """Classify result assertions as `'weak_err'` (`is_err()` / `!is_ok()`), `'ok_check'`, or `None`."""
    s = _strip_outer_parens(raw_expr)
    if not s:
        return None
    if s.startswith("!") and not s.startswith("!="):
        return _invert_weak_polarity(_eval_weak_result_polarity(s[1:]))
    eq_parts = _split_top_level_delim(s, "==")
    if len(eq_parts) == 2:
        lhs, rhs = _strip_outer_parens(eq_parts[0]), _strip_outer_parens(eq_parts[1])
        if lhs == "true":
            return _eval_weak_result_polarity(rhs)
        if rhs == "true":
            return _eval_weak_result_polarity(lhs)
        if lhs == "false":
            return _invert_weak_polarity(_eval_weak_result_polarity(rhs))
        if rhs == "false":
            return _invert_weak_polarity(_eval_weak_result_polarity(lhs))
        return None
    ne_parts = _split_top_level_delim(s, "!=")
    if len(ne_parts) == 2:
        lhs, rhs = _strip_outer_parens(ne_parts[0]), _strip_outer_parens(ne_parts[1])
        if lhs == "false":
            return _eval_weak_result_polarity(rhs)
        if rhs == "false":
            return _eval_weak_result_polarity(lhs)
        if lhs == "true":
            return _invert_weak_polarity(_eval_weak_result_polarity(rhs))
        if rhs == "true":
            return _invert_weak_polarity(_eval_weak_result_polarity(lhs))
        return None
    if len(eq_parts) > 1 or len(ne_parts) > 1:
        return None
    or_parts = [c.strip() for c in _split_top_level_delim(s, "||") if c.strip()]
    if len(or_parts) > 1:
        pols = [_eval_weak_result_polarity(c) for c in or_parts]
        if all(p == "weak_err" for p in pols):
            return "weak_err"
        if all(p == "ok_check" for p in pols):
            return "ok_check"
        return None
    and_parts = [c.strip() for c in _split_top_level_delim(s, "&&") if c.strip()]
    if len(and_parts) > 1:
        pols = [_eval_weak_result_polarity(c) for c in and_parts]
        if all(p == "weak_err" for p in pols):
            return "weak_err"
        if all(p == "ok_check" for p in pols):
            return "ok_check"
        return None
    if re.search(r"\.\s*is_err\s*\(\s*\)\s*$", s):
        return "weak_err"
    if re.search(r"\.\s*is_ok\s*\(\s*\)\s*$", s):
        return "ok_check"
    return None


def _is_bare_is_err_clause(raw_expr: str) -> bool:
    return _eval_weak_result_polarity(raw_expr) == "weak_err"


def _find_weak_is_err_assertions(masked_source: str) -> list[tuple[int, int]]:
    """Return `(start_offset, end_offset)` for bare `.is_err()` / `!.is_ok()` assertion macros."""
    spans: list[tuple[int, int]] = []
    for m in ASSERT_MACRO_HEAD_RE.finditer(masked_source):
        macro_name = m.group("macro")
        open_idx = m.end() - 1
        close_idx = _find_balanced_close(masked_source, open_idx)
        if close_idx < 0:
            continue
        inner = masked_source[open_idx + 1 : close_idx]
        args = _split_top_level_delim(inner, ",")
        if not args:
            continue
        is_weak = False
        if macro_name.endswith("_eq") and len(args) >= 2:
            a0, a1 = _strip_outer_parens(args[0]), _strip_outer_parens(args[1])
            is_weak = (
                (a0 == "true" and _eval_weak_result_polarity(a1) == "weak_err")
                or (a1 == "true" and _eval_weak_result_polarity(a0) == "weak_err")
                or (a0 == "false" and _eval_weak_result_polarity(a1) == "ok_check")
                or (a1 == "false" and _eval_weak_result_polarity(a0) == "ok_check")
            )
        elif macro_name.endswith("_ne") and len(args) >= 2:
            a0, a1 = _strip_outer_parens(args[0]), _strip_outer_parens(args[1])
            is_weak = (
                (a0 == "false" and _eval_weak_result_polarity(a1) == "weak_err")
                or (a1 == "false" and _eval_weak_result_polarity(a0) == "weak_err")
                or (a0 == "true" and _eval_weak_result_polarity(a1) == "ok_check")
                or (a1 == "true" and _eval_weak_result_polarity(a0) == "ok_check")
            )
        elif not macro_name.endswith(("_eq", "_ne")):
            cond = _strip_outer_parens(args[0])
            or_clauses = [c.strip() for c in _split_top_level_delim(cond, "||") if c.strip()]
            and_clauses = [
                sub.strip()
                for orc in or_clauses
                for sub in _split_top_level_delim(orc, "&&")
                if sub.strip()
            ]
            if and_clauses and all(_is_bare_is_err_clause(c) for c in and_clauses):
                is_weak = True
        if is_weak:
            spans.append((m.start(), close_idx + 1))
    return spans


def check_workspace_test_tier_full_ledger_impl(
    repo_root: Path,
    allowed_categories: frozenset[str],
    is_meaningful_reason: Callable[[str], bool],
    mask_rust_source: Callable[[str], tuple[str, dict[int, str]]],
    offset_to_line: Callable[[list[int], int], int],
    candidate_directive_comments: Callable[[list[str], dict[int, str], int, int], list[str]],
    has_valid_tier_full_reason: Callable[[list[str]], bool],
) -> list[str]:
    """Reconcile workspace `test_tier_full` gates against inline reasons or `check-rust-hygiene-tier-full-ledger.json`."""
    ledger_path = repo_root / "scripts" / "check-rust-hygiene-tier-full-ledger.json"
    if not ledger_path.is_file():
        return []
    try:
        ledger_doc = json.loads(ledger_path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as exc:
        return [
            f"scripts/check-rust-hygiene-tier-full-ledger.json:1 | RUST_TEST_TIER_FULL_LEDGER_INVALID | "
            f"Failed to parse JSON ledger: {exc}"
        ]
    files_map = ledger_doc.get("files") if isinstance(ledger_doc, dict) else None
    if not isinstance(files_map, dict):
        return [
            "scripts/check-rust-hygiene-tier-full-ledger.json:1 | RUST_TEST_TIER_FULL_LEDGER_INVALID | "
            "Expected top-level `files` mapping."
        ]

    violations: list[str] = []
    for rel_key, meta in sorted(files_map.items()):
        if not isinstance(meta, dict):
            violations.append(
                f"scripts/check-rust-hygiene-tier-full-ledger.json:1 | RUST_TEST_TIER_FULL_LEDGER_INVALID | "
                f"Entry `{rel_key}` must be an object."
            )
            continue
        cat = str(meta.get("category", "")).strip().lower()
        reason = str(meta.get("reason", "")).strip()
        ceiling = meta.get("max_unannotated_sites")
        if (
            cat not in allowed_categories
            or not is_meaningful_reason(reason)
            or type(ceiling) is not int
            or ceiling < 1
        ):
            violations.append(
                f"scripts/check-rust-hygiene-tier-full-ledger.json:1 | RUST_TEST_TIER_FULL_LEDGER_INVALID | "
                f"Entry `{rel_key}` requires valid category in {sorted(allowed_categories)}, "
                f"non-placeholder reason (>= 8 chars), and integer `max_unannotated_sites >= 1`."
            )

    for sub in ("crates", "tools"):
        base_dir = repo_root / sub
        if not base_dir.is_dir():
            continue
        for rs_file in sorted(base_dir.rglob("*.rs")):
            if rs_file.is_symlink():
                continue
            try:
                raw_src = rs_file.read_text(encoding="utf-8")
            except OSError:
                continue
            if "test_tier_full" not in raw_src:
                continue
            rel_file = rs_file.relative_to(repo_root).as_posix()
            masked_src, line_comments = mask_rust_source(raw_src)
            masked_lines = masked_src.splitlines()
            newline_offsets = [m.start() for m in re.finditer(r"\n", masked_src)]
            unannotated_lines: list[int] = []
            for m_cfg in CFG_TEST_TIER_FULL_RE.finditer(masked_src):
                if not _is_exclusive_test_tier_full_gate(m_cfg.group(0)):
                    continue
                s_ln = offset_to_line(newline_offsets, m_cfg.start())
                e_ln = offset_to_line(newline_offsets, max(m_cfg.start(), m_cfg.end() - 1))
                directives = candidate_directive_comments(masked_lines, line_comments, s_ln, e_ln)
                if not has_valid_tier_full_reason(directives):
                    unannotated_lines.append(s_ln)

            if not unannotated_lines:
                continue
            entry = files_map.get(rel_file)
            if not isinstance(entry, dict):
                first_ln = unannotated_lines[0]
                violations.append(
                    f"{rel_file}:{first_ln} | RUST_TEST_TIER_FULL_MISSING_REASON | "
                    f"Found {len(unannotated_lines)} unannotated `test_tier_full` gate(s); "
                    "add `// tier_full(<io|docker|wasm_fixture|slow|subprocess|network>): <reason>` "
                    "(or ungate fast < 1s pure-memory unit tests into `pr-fast`)."
                )
            else:
                max_sites = entry.get("max_unannotated_sites")
                if type(max_sites) is int and len(unannotated_lines) > max_sites:
                    first_ln = unannotated_lines[0]
                    violations.append(
                        f"{rel_file}:{first_ln} | RUST_TEST_TIER_FULL_LEDGER_GROWTH | "
                        f"Unannotated `test_tier_full` sites grew from ledger ceiling {max_sites} "
                        f"to {len(unannotated_lines)}; annotate new site(s) with "
                        "`// tier_full(<io|docker|wasm_fixture|slow|subprocess|network>): <reason>`."
                    )
    return violations
