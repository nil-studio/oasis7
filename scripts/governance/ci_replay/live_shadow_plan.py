#!/usr/bin/env python3
"""Live repository Git-diff -> `oasis7-ci plan`, downstream projection, & Rolling-PR reconciliation.

Builds `plan_request.toml` (including `[projection]` downstream scheduling contracts) dynamically
from trusted `policy_ref` Git blobs without any hardcoded workspace business crate literals,
invokes `oasis7-ci plan` (supporting both frozen `third_party/oasis7-ci` `v1.0.0` baseline and
candidate `tools/oasis7-ci` binaries), and reconciles obligations against frozen `oasis7-ci v1.0.0`
or optional legacy `python-v0` during pre-cutover shadow diffing.
"""

from __future__ import annotations

import argparse
from collections.abc import Mapping, Sequence
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time
import tomllib
from typing import Any

_GOV_DIR = Path(__file__).resolve().parents[1]
if str(_GOV_DIR) not in sys.path:
    sys.path.insert(0, str(_GOV_DIR))

from ci_launcher.oasis7_ci_launcher import package_frozen_rust_bundle, resolve_or_bootstrap_binary  # type: ignore[import-not-found]

if __package__ in (None, ""):
    from ci_replay.normalizer import (  # type: ignore[import-not-found]
        normalize_replay_output,
        normalize_v0_planner_output,
    )
    from ci_replay.obligation_auditor import audit_corpus, audit_sample  # type: ignore[import-not-found]
    from ci_replay.replay_runner import (  # type: ignore[import-not-found]
        _changed_paths_from_git,
        _invoke_v0_planner,
        extract_rolling_corpus,
    )
else:
    from .normalizer import normalize_replay_output, normalize_v0_planner_output
    from .obligation_auditor import audit_corpus, audit_sample
    from .replay_runner import _changed_paths_from_git, _invoke_v0_planner, extract_rolling_corpus

_RING_LABELS: tuple[str, str, str, str] = ("L0", "L1", "L2", "L3")
_FALLBACK_RUST_BUILD_IMAGE = (
    "ghcr.io/nil-studio/oasis7/ci-rust-build@sha256:"
    "986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c"
)
_FLEET_HEALTH_OSES: tuple[str, ...] = ("ubuntu-24.04", "windows-2022", "macos-15")
_FLEET_HEALTH_CHECKS: tuple[str, ...] = ("fleet_script", "hosted_access", "macos_signer", "host_cleanup")
_FLEET_HEALTH_CHECK_OSES: Mapping[str, tuple[str, ...]] = {
    "fleet_script": _FLEET_HEALTH_OSES,
    "hosted_access": _FLEET_HEALTH_OSES,
    "macos_signer": ("macos-15",),
    "host_cleanup": ("ubuntu-24.04", "macos-15"),
}
_FLEET_HEALTH_NON_CRATE_GLOBS: Mapping[str, tuple[str, ...]] = {
    "fleet_script": (
        "scripts/p2p-public-testnet-fleet-health*",
        "scripts/public-testnet-validator-triad-inventory.v1.json",
        "doc/p2p/blockchain/public-testnet-governed-bootstrap.runbook.md",
        "doc/testing/evidence/public-testnet-*",
    ),
    "macos_signer": (
        "scripts/ci-local-signer-tests.py",
        "scripts/local-signer/**",
    ),
    "host_cleanup": (
        "scripts/ci-runner-hygiene*",
    ),
}


def _bootstrap_budget_seconds(default: float = 30.0) -> float:
    raw = os.environ.get("OASIS7_CI_MAX_BOOTSTRAP_SECONDS", "").strip()
    if raw:
        try:
            val = float(raw)
            if val > 0:
                return val
        except ValueError:
            pass
    return default


def _toml_quote(text: str) -> str:
    escaped = (
        text.replace("\\", "\\\\")
        .replace('"', '\\"')
        .replace("\n", "\\n")
        .replace("\r", "\\r")
        .replace("\t", "\\t")
    )
    return f'"{escaped}"'


def _toml_str_list(items: Sequence[str]) -> str:
    return "[" + ", ".join(_toml_quote(item) for item in items) + "]"


def _toml_nested_str_list(rows: Sequence[Sequence[str]]) -> str:
    return "[" + ", ".join(_toml_str_list(row) for row in rows) + "]"


def _run_git(repo_root: Path, *args: str) -> subprocess.CompletedProcess[bytes]:
    return subprocess.run(
        ["git", "-C", str(repo_root), *args],
        capture_output=True,
        check=False,
        timeout=30.0,
    )


def _resolve_commit_hex(repo_root: Path, ref: str | None, fallback: str | None = None) -> str:
    for cand in (ref, fallback):
        if not cand:
            continue
        if len(cand) == 40 and all(ch in "0123456789abcdef" for ch in cand):
            return cand
        proc = _run_git(repo_root, "rev-parse", "--verify", f"{cand}^{{commit}}")
        if proc.returncode == 0:
            oid = proc.stdout.decode("ascii", errors="replace").strip()
            if len(oid) == 40:
                return oid
    return "0" * 40


def _git_blob_text(repo_root: Path, rev: str, rel_path: str) -> str | None:
    proc = _run_git(repo_root, "show", f"{rev}:{rel_path}")
    if proc.returncode != 0:
        return None
    return proc.stdout.decode("utf-8", errors="replace")


def read_phase3b_flags_from_policy(repo_root: Path) -> dict[str, bool]:
    """Read the three Sub-3b rollout flags from ci/policy.toml (all defaulting to False)."""
    defaults = {
        "enable_evidence_compile_dedup": False,
        "enable_inline_container_cache": False,
        "enable_rust_planner": False,
    }
    policy_path = repo_root / "ci" / "policy.toml"
    if not policy_path.is_file() or policy_path.is_symlink():
        return defaults
    doc = tomllib.loads(policy_path.read_text(encoding="utf-8"))
    ff = doc.get("feature_flags")
    if not isinstance(ff, Mapping):
        return defaults
    return {key: bool(ff.get(key) is True) for key in defaults}


def _resolve_pinned_rust_build_image(repo_root: Path) -> str:
    policy_path = repo_root / "ci" / "policy.toml"
    if policy_path.is_file() and not policy_path.is_symlink():
        doc = tomllib.loads(policy_path.read_text(encoding="utf-8"))
        images = doc.get("images")
        if isinstance(images, Mapping) and isinstance(images.get("ci_rust_build"), str):
            return images["ci_rust_build"]
    return _FALLBACK_RUST_BUILD_IMAGE


_CROSS_READER_CACHE: dict[tuple[str, str, tuple[tuple[str, str], ...]], dict[str, set[str]]] = {}


def _discover_cross_member_source_readers(
    repo_root: Path,
    policy_ref: str,
    member_path_by_pkg: Mapping[str, str],
) -> dict[str, set[str]]:
    """Discover cross-crate `.rs` source/test file readers (`include_str!`/`CARGO_MANIFEST_DIR`) at `policy_ref`."""
    rev_proc = subprocess.run(
        ["git", "-C", str(repo_root), "rev-parse", "--verify", f"{policy_ref}^{{commit}}"],
        capture_output=True,
        text=True,
        check=False,
    )
    commit_key = rev_proc.stdout.strip() if rev_proc.returncode == 0 else policy_ref
    sig = tuple(sorted(member_path_by_pkg.items()))
    cache_key = (str(repo_root), commit_key, sig)
    cached = _CROSS_READER_CACHE.get(cache_key)
    if cached is not None:
        return {k: set(v) for k, v in cached.items()}

    dir_to_pkg = {m_dir: pkg for pkg, m_dir in sig if m_dir}
    top_roots = sorted({m_dir.split("/", 1)[0] for m_dir in dir_to_pkg if "/" in m_dir})
    if not dir_to_pkg or not top_roots:
        return {}
    roots_alt = "|".join(re.escape(r) for r in top_roots)
    pattern = rf'"(\.\./)*(({roots_alt})/[A-Za-z0-9_-]+|[A-Za-z0-9_-]+)/(src|tests|Cargo\.toml|build\.rs)'
    grep_proc = subprocess.run(
        [
            "git",
            "-C",
            str(repo_root),
            "grep",
            "-I",
            "--no-color",
            "-E",
            pattern,
            commit_key,
            "--",
            "*.rs",
        ],
        capture_output=True,
        text=True,
        check=False,
    )
    edges: dict[str, set[str]] = {}
    if grep_proc.returncode == 0:
        sorted_dirs = sorted(dir_to_pkg.items(), key=lambda kv: -len(kv[0]))
        for raw_line in grep_proc.stdout.splitlines():
            parts = raw_line.split(":", 2)
            if len(parts) < 3:
                continue
            _, rel_file, content = parts
            if content.lstrip().startswith("//"):
                continue
            owner_pkg: str | None = None
            for m_dir, pkg in sorted_dirs:
                if rel_file.startswith(m_dir + "/"):
                    owner_pkg = pkg
                    break
            if owner_pkg is None:
                continue
            for m_dir, target_pkg in sorted_dirs:
                if target_pkg == owner_pkg:
                    continue
                leaf = m_dir.rsplit("/", 1)[-1]
                if f'"{m_dir}/' in content or f"/{m_dir}/" in content or f"../{leaf}/" in content:
                    edges.setdefault(owner_pkg, set()).add(target_pkg)

    _CROSS_READER_CACHE[cache_key] = {k: set(v) for k, v in edges.items()}
    return edges


def _compute_monotonic_rings(
    pkg_names: Sequence[str],
    deps_by_pkg: Mapping[str, set[str]],
    pinned_rings: Mapping[str, int],
) -> dict[str, int]:
    memo_ring: dict[str, int] = {}

    def _ring(node: str, visiting: frozenset[str]) -> int:
        if node in memo_ring:
            return memo_ring[node]
        if node in visiting:
            return pinned_rings.get(node, 0)
        nxt = visiting | {node}
        r_val = pinned_rings.get(node, 0)
        for dep in sorted(deps_by_pkg.get(node, ())):
            if dep in deps_by_pkg:
                r_val = max(r_val, _ring(dep, nxt))
        memo_ring[node] = min(3, r_val)
        return memo_ring[node]

    for name in sorted(pkg_names):
        _ring(name, frozenset())
    return memo_ring


_COMMENT_OR_STR_RE = re.compile(
    r"//[^\n]*|/\*[\s\S]*?\*/|\"(?:\\.|[^\"\\])*\"",
    re.MULTILINE,
)
_ATTR_OR_MOD_SIG_RE = re.compile(
    r"#\s*!?\s*\[[^\]]*\](?:\s*(?:pub(?:\s*\([^)]*\))?\s+|async\s+|unsafe\s+|const\s+)*(?:fn|mod|struct|enum|impl|use|type|trait)\s+[A-Za-z0-9_#]+)?"
    r"|\bmod\s+[A-Za-z0-9_#]+\s*;"
    r"|\binclude\s*!\s*\([^)]*\)",
    re.MULTILINE,
)
_CFG_OR_IGNORE_RE = re.compile(r"#\s*!?\s*\[\s*(?:cfg|cfg_attr|ignore)\b")


def _rust_test_policy_signature(source_text: str) -> tuple[tuple[str, ...], bool]:
    stripped = _COMMENT_OR_STR_RE.sub(" ", source_text)
    has_cfg_or_ignore = bool(_CFG_OR_IGNORE_RE.search(stripped))
    tokens = tuple(" ".join(m.group(0).split()) for m in _ATTR_OR_MOD_SIG_RE.finditer(stripped))
    return tokens, has_cfg_or_ignore


def _rust_test_policy_paths(
    repo_root: Path,
    base_ref: str | None,
    head_ref: str | None,
    changed_paths: Sequence[str],
    member_path_by_pkg: Mapping[str, str],
    vendor_patches: Mapping[str, Mapping[str, Any]],
) -> list[str]:
    if not base_ref or not head_ref:
        return []
    valid_prefixes = tuple(f"{p.rstrip('/')}/" for p in member_path_by_pkg.values() if p) + tuple(
        f"{str(vp.get('path_prefix', '')).rstrip('/')}/"
        for vp in vendor_patches.values()
        if vp.get("path_prefix")
    )
    if not valid_prefixes:
        return []
    matched: list[str] = []
    for rel_path in changed_paths:
        if not (rel_path.endswith(".rs") and rel_path.startswith(valid_prefixes)):
            continue
        before = _git_blob_text(repo_root, base_ref, rel_path) or ""
        after = _git_blob_text(repo_root, head_ref, rel_path) or ""
        if before == after:
            continue
        sig_before, cfg_before = _rust_test_policy_signature(before)
        sig_after, cfg_after = _rust_test_policy_signature(after)
        if sig_before != sig_after or cfg_before or cfg_after:
            matched.append(rel_path)
    return matched


def _workspace_member_feature_paths(
    root: Path,
    changed_paths: Sequence[str],
    member_paths: Sequence[str],
    comparisons: Sequence[tuple[str, str]],
) -> set[str]:
    manifests = {f"{path}/Cargo.toml" for path in member_paths}
    affected = set()
    for path in manifests.intersection(changed_paths):
        for before_ref, after_ref in comparisons:
            before = _git_blob_text(root, before_ref, path)
            after = _git_blob_text(root, after_ref, path)
            if before == after:
                continue
            try:
                same_features = (
                    before is not None
                    and after is not None
                    and tomllib.loads(before).get("features", {}) == tomllib.loads(after).get("features", {})
                )
            except tomllib.TOMLDecodeError:
                same_features = False
            if not same_features:
                affected.add(path)
                break
    return affected


import unicodedata

_RS_WS_RE = re.compile(r"\s+")
_RS_BSTEP_RE = re.compile(r"/\*|\*/")
_RS_RAW_RE = re.compile(r"(?:br|cr|r)(#*)\"")
_RS_SBODY_RE = re.compile(r"(?:[^\"\\]|\\.)*\"", re.DOTALL)
_RS_FIDENT_RE = re.compile(r"(?:r#)?(?:[^\W\d]|_)\w*")
_RS_SUF_RE = re.compile(r"(?:[^\W\d]|_)\w*")
_RS_NUM_RE = re.compile(r"[0-9][0-9_]*(?:\.[0-9_]+)?(?:[eE][+-]?[0-9_]+)?")
_RS_CHR_RE = re.compile(
    r"(?:b)?" + chr(39) + r"(?:[^" + chr(39) + r"\\\r\n]|\\(?:[nrt0\\" + chr(39) + r"\"]|x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}))" + chr(39)
)
_RS_PSTR_RE = re.compile(r"(?:b|c)?\"([^\"\\\r\n]*)\"")
_RS_PARG_RE = re.compile(r"\"([^\"\\\r\n]*)\"")
_RS_CENV_RE = re.compile(r"concat!\(env!\(\"(CARGO_MANIFEST_DIR|OUT_DIR)\",?\),\"([^\"\\\r\n]+)\",?\)")


def _rust_literal_path_strict(value: str) -> str | None:
    dq = chr(34)
    plain = re.fullmatch(r"\"([^\"\\]+)\"", value)
    raw = re.fullmatch(r"r(#+)\"(.*)\"\1", value)
    res: str | None = None
    if value.startswith("r" + dq) and value.endswith(dq):
        res = value[2:-1]
    elif plain:
        res = plain.group(1)
    elif raw:
        res = raw.group(2)
    if res is not None and not res.endswith(".rs"):
        return None
    return res


def _unescape_rust_cooked_string_token(token_val: str) -> str | None:
    dq = chr(34)
    sq = chr(39)
    bs = chr(92)
    q_start = token_val.find(dq)
    q_end = token_val.rfind(dq)
    if q_start == -1 or q_end <= q_start:
        return None
    body = token_val[q_start + 1 : q_end]
    out: list[str] = []
    i = 0
    n = len(body)
    while i < n:
        ch = body[i]
        if ch != bs:
            out.append(ch)
            i += 1
            continue
        i += 1
        if i >= n:
            return None
        esc = body[i]
        if esc in (dq, sq, bs, "0", "n", "r", "t", "\n", "\r"):
            if esc == "0":
                out.append("\0")
            elif esc == "n":
                out.append("\n")
            elif esc == "r":
                out.append("\r")
            elif esc == "t":
                out.append("\t")
            elif esc not in ("\n", "\r"):
                out.append(esc)
            i += 1
        elif esc == "x" and i + 2 < n:
            try:
                out.append(chr(int(body[i + 1 : i + 3], 16)))
            except ValueError:
                return None
            i += 3
        elif esc == "u" and i + 1 < n and body[i + 1] == "{":
            cb = body.find("}", i + 2)
            if cb == -1:
                return None
            try:
                out.append(chr(int(body[i + 2 : cb].replace("_", ""), 16)))
            except ValueError:
                return None
            i = cb + 1
        else:
            return None
    return "".join(out)


def _scan_rust_source_for_scale(source: str) -> tuple[list[str], set[str], bool, bool]:
    """Return (string_literals, declared_mod_names, has_opaque_or_uncertain, has_unresolved_include)."""
    dq = chr(34)
    sq = chr(39)
    tokens: list[tuple[str, str, int]] = []
    pos, slen = 0, len(source)

    def _add_lit(kind: str, s: int, e: int) -> int:
        if e < slen and (source[e] == "_" or source[e].isalpha() or not source[e].isascii()) and (m := _RS_SUF_RE.match(source, e)):
            e = m.end()
            if e < slen and not source[e].isascii():
                while e < slen and ("_" + source[e]).isidentifier():
                    e += 1
            kind = "suffixed_literal"
        tokens.append((kind, source[s:e], s))
        return e

    while pos < slen:
        if ws := _RS_WS_RE.match(source, pos):
            pos = ws.end()
            if pos >= slen:
                break
        start, ch = pos, source[pos]
        if ch == "/" and source.startswith("//", pos):
            nl = source.find("\n", pos + 2)
            pos = slen if nl < 0 else nl + 1
        elif ch == "/" and source.startswith("/*", pos):
            depth, pos = 1, pos + 2
            while depth:
                step = _RS_BSTEP_RE.search(source, pos)
                if step is None:
                    return [], set(), True, True
                depth = depth + (1 if step.group(0) == "/*" else -1)
                pos = step.end()
        elif ch in ("r", "b", "c") and (raw := _RS_RAW_RE.match(source, pos)):
            cd = dq + raw.group(1)
            end = source.find(cd, raw.end())
            if end < 0:
                return [], set(), True, True
            pos = _add_lit("string", start, end + len(cd))
        elif ch == dq or (ch in ("b", "c") and pos + 1 < slen and source[pos + 1] == dq):
            body = _RS_SBODY_RE.match(source, (pos if ch == dq else pos + 1) + 1)
            if body is None:
                return [], set(), True, True
            pos = _add_lit("string", start, body.end())
        elif (ch == sq or (ch == "b" and pos + 1 < slen and source[pos + 1] == sq)) and (cm := _RS_CHR_RE.match(source, pos)):
            pos = _add_lit("character", start, cm.end())
        elif "0" <= ch <= "9":
            nm = _RS_NUM_RE.match(source, pos)
            if nm is None:
                return [], set(), True, True
            pos = _add_lit("number", start, nm.end())
        elif (ch == "_" or ("a" <= ch <= "z") or ("A" <= ch <= "Z") or not ch.isascii()) and (im := _RS_FIDENT_RE.match(source, pos)):
            pos = im.end()
            if pos < slen and not source[pos].isascii():
                while pos < slen and ("_" + source[pos]).isidentifier():
                    pos += 1
            tokens.append(("identifier", source[start:pos], start))
        else:
            tokens.append(("punctuation", ch, pos))
            pos += 1

    closing: dict[int, int] = {}
    stack: list[int] = []
    pairs = {")": "(", "]": "[", "}": "{"}
    for idx, (kind, val, _) in enumerate(tokens):
        if kind == "punctuation" and val in ("(", "[", "{"):
            stack.append(idx)
        elif kind == "punctuation" and val in pairs:
            if not stack or tokens[stack[-1]][1] != pairs[val]:
                return [], set(), True, True
            closing[stack.pop()] = idx
    if stack:
        return [], set(), True, True

    literals: list[str] = []
    unresolved_inc = False
    inc_set = {"include", "include_str", "include_bytes"}
    for idx, (kind, val, _) in enumerate(tokens):
        if kind in ("string", "suffixed_literal") and dq in val:
            if kind == "suffixed_literal":
                return [], set(), True, True
            if lm := _RS_PSTR_RE.fullmatch(val):
                literals.append(lm.group(1))
            elif rm := _RS_RAW_RE.match(val):
                literals.append(val[rm.end() : -(len(rm.group(1)) + 1)])
            else:
                unesc = _unescape_rust_cooked_string_token(val)
                if unesc is None:
                    return [], set(), True, True
                literals.append(unesc)
        name = val.removeprefix("r#")
        if kind != "identifier" or name not in inc_set or idx + 1 >= len(tokens) or tokens[idx + 1][1] != "!":
            continue
        end = closing.get(idx + 2)
        cur = idx - 1
        ns: list[str] = []
        while cur > 0 and tokens[cur - 1][1] == tokens[cur][1] == ":" and cur - 2 >= 0 and tokens[cur - 2][0] == "identifier":
            ns.append(tokens[cur - 2][1].removeprefix("r#"))
            cur -= 3
        if cur > 0 and tokens[cur - 1][1] == tokens[cur][1] == ":":
            cur -= 2
        qual = (
            (idx > 1 and tokens[idx - 2][1] == tokens[idx - 1][1] == ":" and ns not in (["std"], ["core"]))
            or (cur >= 0 and tokens[cur][1] == "$")
        )
        call_kind = "unknown"
        if end is not None and not qual:
            args = tokens[idx + 3 : end]
            args = args[:-1] if (args and args[-1][1] == ",") else args
            expr = "".join(t[1] for t in args)
            call_path: str | None = None
            if len(args) == 1 and (pm := _RS_PARG_RE.fullmatch(expr)):
                call_kind = "literal"
                call_path = pm.group(1)
            elif cm := _RS_CENV_RE.fullmatch(expr):
                call_kind = "manifest" if cm.group(1) == "CARGO_MANIFEST_DIR" else "generated"
                call_path = cm.group(2)
        if (
            call_kind == "unknown"
            or (name == "include" and (call_kind not in ("literal", "manifest") or not (call_path or "").endswith(".rs")))
        ):
            unresolved_inc = True

    uncertain = False
    for idx, (_, tok, _) in enumerate(tokens[:-1]):
        if tok == "#":
            b_idx = -1
            is_inner = False
            if idx + 1 in closing and tokens[idx + 1][1] == "[":
                b_idx = idx + 1
            elif idx + 2 < len(tokens) and tokens[idx + 1][1] == "!" and (idx + 2) in closing and tokens[idx + 2][1] == "[":
                b_idx = idx + 2
                is_inner = True
            if b_idx != -1:
                vals = tuple(v.removeprefix("r#") if k == "identifier" else v for k, v, _ in tokens[b_idx + 1 : closing[b_idx]])
                if is_inner and ("path" in vals):
                    uncertain = True
                cur = closing[b_idx] + 1
                while cur < len(tokens) and tokens[cur][1] not in ("mod", "{", "}", ";"):
                    cur = closing[cur + 1] + 1 if (tokens[cur][1] == "#" and cur + 1 in closing) else cur + 1
                inl = bool(vals) and vals[0] == "path" and cur + 2 < len(tokens) and tokens[cur][1] == "mod" and tokens[cur + 2][1] == "{"
                if vals and (
                    (vals[0] == "path" and (len(vals) != 3 or vals[1] != "=" or _rust_literal_path_strict(vals[2]) is None))
                    or (vals[0] == "cfg_attr" and "path" in vals)
                    or inl
                ):
                    uncertain = True

    m_ranges = [
        (s, e)
        for s, e in closing.items()
        if (s and tokens[s - 1][1] == "!") or (s > 1 and tokens[s - 2][1] == "!" and tokens[s - 1][0] == "identifier")
    ]
    declared_mods: set[str] = set()
    opaque = False
    for idx, (kind, tok, _) in enumerate(tokens):
        norm = tok.removeprefix("r#") if kind == "identifier" else tok
        if kind == "identifier" and norm == "mod":
            is_inline_metavar_mod = (
                idx + 3 < len(tokens)
                and tokens[idx + 1][1] == "$"
                and tokens[idx + 2][0] == "identifier"
                and tokens[idx + 3][1] == "{"
            )
            if is_inline_metavar_mod:
                pass
            elif (
                idx + 2 >= len(tokens)
                or tokens[idx + 1][0] != "identifier"
                or tokens[idx + 2][1] not in (";", "{")
                or (tokens[idx + 2][1] == ";" and any(s < idx < e for s, e in m_ranges))
            ):
                opaque = True
            elif tokens[idx + 2][1] == ";":
                declared_mods.add(tokens[idx + 1][1].removeprefix("r#"))
        if kind == "identifier" and norm == "use":
            eu = next((j for j in range(idx + 1, len(tokens)) if tokens[j][1] == ";"), len(tokens))
            if any(v.removeprefix("r#") in inc_set for k, v, _ in tokens[idx + 1 : eu] if k == "identifier"):
                opaque = True
        if (
            (kind == "identifier" and norm in inc_set and (idx + 1 >= len(tokens) or tokens[idx + 1][1] != "!") and any(s < idx < e for s, e in m_ranges))
            or (
                tok == "$"
                and idx + 2 < len(tokens)
                and tokens[idx + 1][0] == "identifier"
                and tokens[idx + 2][1] == "!"
                and (
                    idx + 3 not in closing
                    or any(
                        ak == "string" or av in ("$", "!")
                        for ak, av, _ in tokens[idx + 4 : closing[idx + 3]]
                    )
                )
            )
            or (kind == "identifier" and (norm == "macro" or (not tok.isascii() and unicodedata.normalize("NFC", tok) != tok)))
        ):
            opaque = True

    return literals, declared_mods, (uncertain or opaque or unresolved_inc), unresolved_inc


def _scanned_rust_mentions_target(
    scanned: tuple[list[str], set[str], bool, bool],
    filename: str,
    stem: str,
) -> tuple[bool, bool]:
    lits, declared_mods, is_opaque, _ = scanned
    if is_opaque:
        return True, True
    lit_hit = any(filename in lit.replace(chr(92), "/") for lit in lits)
    mod_hit = stem in declared_mods
    return (lit_hit or mod_hit), False


def _sibling_mentions_test_file(source_text: str, filename: str, stem: str) -> bool:
    mentions, is_opaque = _scanned_rust_mentions_target(
        _scan_rust_source_for_scale(source_text),
        filename,
        stem,
    )
    return mentions or is_opaque

_SCALE_BLOB_SCAN_CACHE: dict[str, tuple[list[str], set[str], bool, bool] | None] = {}
_SCALE_OUTSIDE_BLOB_CACHE: dict[str, tuple[list[str], bool]] = {}


def _batch_read_git_blobs_utf8(root: Path, blob_oids: Sequence[str]) -> dict[str, str] | None:
    unique_oids = sorted({oid for oid in blob_oids if oid})
    if not unique_oids:
        return {}
    stdin_payload = ("\n".join(unique_oids) + "\n").encode("ascii")
    try:
        proc = subprocess.run(
            ["git", "-C", str(root), "cat-file", "--batch"],
            input=stdin_payload,
            capture_output=True,
            check=False,
            timeout=30.0,
        )
    except (OSError, subprocess.SubprocessError):
        return None
    if proc.returncode != 0:
        return None
    raw = proc.stdout
    pos = 0
    n = len(raw)
    out: dict[str, str] = {}
    for _ in unique_oids:
        nl = raw.find(b"\n", pos)
        if nl == -1:
            return None
        hdr = raw[pos:nl].decode("ascii", errors="replace").split()
        if len(hdr) != 3 or hdr[1] != "blob" or not hdr[2].isdigit():
            return None
        oid = hdr[0]
        size = int(hdr[2])
        body_start = nl + 1
        body_end = body_start + size
        if body_end > n or (body_end < n and raw[body_end : body_end + 1] != b"\n"):
            return None
        try:
            out[oid] = raw[body_start:body_end].decode("utf-8")
        except UnicodeDecodeError:
            return None
        pos = body_end + 1
    return out


def _needs_outside_full_rust_scan(src: str) -> bool:
    return (
        ".rs" in src
        or "\\x" in src
        or "\\u" in src
        or "\\\n" in src
        or "\\\r" in src
        or "include" in src
        or "macro" in src
        or "$" in src
        or not src.isascii()
        or ("#" in src and ("path" in src or "cfg_attr" in src))
    )


def _is_scale_contract_exempt(
    root: Path,
    comparisons: Sequence[tuple[str | None, str | None]],
    clean_changed: Sequence[str],
    scale_contract: Mapping[str, Any],
    member_path_by_pkg: Mapping[str, str],
    deps_by_pkg: Mapping[str, set[str]],
) -> bool:
    import posixpath

    targets = [t for t in (scale_contract.get("targets") or ()) if isinstance(t, Mapping)]
    if not targets or not clean_changed:
        return False
    owners = {str(t.get("package")) for t in targets if isinstance(t.get("package"), str) and t.get("package")}
    if not owners:
        return False
    reaches_owner: set[str] = set(owners)
    changed = True
    while changed:
        changed = False
        for pkg, direct_deps in deps_by_pkg.items():
            if pkg in reaches_owner:
                for dep in direct_deps:
                    if dep not in reaches_owner:
                        reaches_owner.add(dep)
                        changed = True

    sorted_members = sorted(
        ((pkg, mdir.rstrip("/")) for pkg, mdir in member_path_by_pkg.items() if mdir),
        key=lambda item: len(item[1]),
        reverse=True,
    )
    relevant: list[tuple[str, str, str]] = []
    for cp in clean_changed:
        owner_match = next(
            ((pkg, mdir) for pkg, mdir in sorted_members if cp == mdir or cp.startswith(mdir + "/")),
            None,
        )
        if owner_match is None:
            return False
        pkg, mdir = owner_match
        if pkg in reaches_owner:
            relevant.append((cp, pkg, mdir))

    if not relevant:
        return True

    target_names_by_owner: dict[str, set[str]] = {}
    for t in targets:
        pkg = str(t.get("package") or "")
        tk = str(t.get("target_kind") or "")
        tn = str(t.get("target_name") or "")
        if tk == "test" and tn:
            target_names_by_owner.setdefault(pkg, set()).add(tn)
        elif tk != "lib":
            return False

    refs = sorted(
        {
            r
            for pair in comparisons
            for r in pair
            if isinstance(r, str) and r.strip()
        }
    )
    if not refs:
        return False

    def _norm_pkg_path(mdir: str, rel_p: str) -> str:
        cleaned = rel_p.replace(chr(92), "/")
        return posixpath.normpath(posixpath.join(mdir, cleaned) if mdir else cleaned)

    def _load_repo_tree_at_ref(ref_oid: str) -> dict[str, tuple[str, str]] | None:
        ls_proc = _run_git(root, "ls-tree", "-r", "-z", ref_oid)
        if ls_proc.returncode != 0:
            return None
        try:
            decoded_out = ls_proc.stdout.decode("utf-8")
        except UnicodeDecodeError:
            return None
        entries_by_path: dict[str, tuple[str, str]] = {}
        for rec in decoded_out.split("\0"):
            if not rec:
                continue
            if "\t" not in rec:
                return None
            meta, entry_path = rec.split("\t", 1)
            meta_parts = meta.split(" ")
            if len(meta_parts) < 3 or not entry_path:
                return None
            mode, _obj_type, blob_oid = meta_parts[0], meta_parts[1], meta_parts[2]
            if mode == "120000":
                return None
            entries_by_path[entry_path] = (mode, blob_oid)
        return entries_by_path

    known_member_dirs = {d for _, d in sorted_members if d}

    def _collect_extra_dep_dirs(base_dir: str, tbl_root: Mapping[str, Any], out_dirs: set[str]) -> bool:
        def _check_dep_map(dep_map: Any) -> bool:
            if dep_map is None:
                return True
            if not isinstance(dep_map, Mapping):
                return False
            for dep_spec in dep_map.values():
                if isinstance(dep_spec, Mapping) and "path" in dep_spec:
                    raw_p = dep_spec.get("path")
                    if not isinstance(raw_p, str) or not raw_p.strip():
                        return False
                    norm_dep = _norm_pkg_path(base_dir, raw_p)
                    if norm_dep.startswith(".."):
                        return False
                    if norm_dep not in known_member_dirs and not norm_dep.startswith("vendor/"):
                        out_dirs.add(norm_dep)
            return True

        for dep_sec in ("dependencies", "dev-dependencies", "build-dependencies"):
            if not _check_dep_map(tbl_root.get(dep_sec)):
                return False
        tgt_tbl = tbl_root.get("target")
        if tgt_tbl is not None:
            if not isinstance(tgt_tbl, Mapping):
                return False
            for tgt_cfg in tgt_tbl.values():
                if not isinstance(tgt_cfg, Mapping):
                    return False
                for dep_sec in ("dependencies", "dev-dependencies", "build-dependencies"):
                    if not _check_dep_map(tgt_cfg.get(dep_sec)):
                        return False
        return True

    def _parse_and_validate_member_manifest(
        pkg_dir: str,
        manifest_text: str | None,
        extra_dep_dirs: set[str] | None = None,
    ) -> tuple[Mapping[str, Any], set[str]] | None:
        if not manifest_text:
            return None
        try:
            manifest = tomllib.loads(manifest_text)
        except tomllib.TOMLDecodeError:
            return None
        sink = extra_dep_dirs if extra_dep_dirs is not None else set()
        if not _collect_extra_dep_dirs(pkg_dir, manifest, sink):
            return None
        explicit_roots: set[str] = set()
        pkg_tbl = manifest.get("package")
        if pkg_tbl is not None and not isinstance(pkg_tbl, Mapping):
            return None
        pkg_map = pkg_tbl if isinstance(pkg_tbl, Mapping) else {}
        if "build" in pkg_map:
            b_decl = pkg_map.get("build")
            if isinstance(b_decl, str):
                if not b_decl.strip():
                    return None
                explicit_roots.add(_norm_pkg_path(pkg_dir, b_decl))
            elif not isinstance(b_decl, bool):
                return None
        if "lib" in manifest:
            lib_tbl = manifest.get("lib")
            if not isinstance(lib_tbl, Mapping):
                return None
            if "path" in lib_tbl:
                l_path = lib_tbl.get("path")
                if not isinstance(l_path, str) or not l_path.strip():
                    return None
                explicit_roots.add(_norm_pkg_path(pkg_dir, l_path))
        for section_key in ("bin", "test", "bench", "example"):
            if section_key not in manifest:
                continue
            sec_arr = manifest.get(section_key)
            if not isinstance(sec_arr, Sequence) or isinstance(sec_arr, (str, bytes)):
                return None
            for sdecl in sec_arr:
                if not isinstance(sdecl, Mapping):
                    return None
                if "path" in sdecl:
                    s_path = sdecl.get("path")
                    if not isinstance(s_path, str) or not s_path.strip():
                        return None
                    explicit_roots.add(_norm_pkg_path(pkg_dir, s_path))
        if any(not r_path.endswith(".rs") for r_path in explicit_roots):
            return None
        return manifest, explicit_roots

    def _resolve_owner_scale_roots_at_ref(
        pkg: str,
        mdir: str,
        pkg_tree_entries: set[str],
        manifest_text: str | None,
    ) -> set[str] | None:
        parsed = _parse_and_validate_member_manifest(mdir, manifest_text)
        if parsed is None:
            return None
        manifest, explicit_roots = parsed
        pkg_tbl = manifest.get("package") if isinstance(manifest.get("package"), Mapping) else {}
        autotests = pkg_tbl.get("autotests", True) is not False
        integ_by_name: dict[str, str] = {}
        if autotests:
            tests_prefix = f"{mdir}/tests/" if mdir else "tests/"
            for entry in pkg_tree_entries:
                if not (entry.startswith(tests_prefix) and entry.endswith(".rs")):
                    continue
                sub = entry[len(tests_prefix) :]
                sub_parts = sub.split("/")
                if len(sub_parts) == 1 and sub_parts[0][:-3]:
                    integ_by_name[sub_parts[0][:-3]] = entry
                elif len(sub_parts) == 2 and sub_parts[1] == "main.rs" and sub_parts[0]:
                    integ_by_name[sub_parts[0]] = entry
        raw_tests = manifest.get("test")
        if isinstance(raw_tests, Sequence) and not isinstance(raw_tests, (str, bytes)):
            for decl in raw_tests:
                if not isinstance(decl, Mapping):
                    return None
                t_name = decl.get("name")
                if not isinstance(t_name, str) or not t_name:
                    return None
                t_path = decl.get("path")
                if isinstance(t_path, str) and t_path:
                    integ_by_name[t_name] = _norm_pkg_path(mdir, t_path)
                elif t_name not in integ_by_name:
                    integ_by_name[t_name] = _norm_pkg_path(mdir, f"tests/{t_name}.rs")

        roots: set[str] = set()
        if "lib" in manifest or pkg_tbl.get("autolib", True) is not False:
            lib_tbl = manifest.get("lib") if isinstance(manifest.get("lib"), Mapping) else {}
            lib_rel = lib_tbl.get("path") if isinstance(lib_tbl.get("path"), str) and lib_tbl.get("path") else "src/lib.rs"
            roots.add(_norm_pkg_path(mdir, lib_rel))
        build_decl = pkg_tbl.get("build")
        if isinstance(build_decl, str) and build_decl:
            roots.add(_norm_pkg_path(mdir, build_decl))
        elif build_decl is not False:
            roots.add(_norm_pkg_path(mdir, "build.rs"))
        if pkg_tbl.get("autobins", True) is not False:
            roots.add(_norm_pkg_path(mdir, "src/main.rs"))
            bins_prefix = f"{mdir}/src/bin/" if mdir else "src/bin/"
            for entry in pkg_tree_entries:
                if entry.startswith(bins_prefix) and entry.endswith(".rs"):
                    roots.add(entry)
        for section_key in ("bin", "bench", "example"):
            sec_arr = manifest.get(section_key)
            if isinstance(sec_arr, Sequence) and not isinstance(sec_arr, (str, bytes)):
                for sdecl in sec_arr:
                    if isinstance(sdecl, Mapping) and isinstance(sdecl.get("path"), str) and sdecl["path"]:
                        roots.add(_norm_pkg_path(mdir, sdecl["path"]))
        for req_tname in target_names_by_owner.get(pkg, set()):
            resolved_tpath = integ_by_name.get(req_tname)
            if not resolved_tpath:
                return None
            roots.add(resolved_tpath)
        if any(not r_path.endswith(".rs") or (mdir and not r_path.startswith(f"{mdir}/")) for r_path in roots):
            return None
        return roots

    tree_cache: dict[str, dict[str, tuple[str, str]] | None] = {}
    outside_opaque_cache: dict[tuple[str, str], tuple[bool, set[str]]] = {}
    ref_manifest_roots_cache: dict[str, dict[str, set[str]] | None] = {}
    member_prefixes = tuple(f"{d}/" for _, d in sorted_members if d)

    def _load_validated_member_roots_at_ref(
        ref_oid: str,
        entries_by_path: Mapping[str, tuple[str, str]],
    ) -> dict[str, set[str]] | None:
        if ref_oid in ref_manifest_roots_cache:
            return ref_manifest_roots_cache[ref_oid]
        pending_dirs: list[str] = [m_dir for _m_pkg, m_dir in sorted_members if m_dir]
        seen_dirs: set[str] = set(pending_dirs)
        roots_by_dir: dict[str, set[str]] = {}
        extra_dirs: set[str] = set()

        root_entry = entries_by_path.get("Cargo.toml")
        if root_entry is not None:
            if root_entry[0] not in ("100644", "100755"):
                ref_manifest_roots_cache[ref_oid] = None
                return None
            root_blobs = _batch_read_git_blobs_utf8(root, [root_entry[1]])
            if not root_blobs or not root_blobs.get(root_entry[1]):
                ref_manifest_roots_cache[ref_oid] = None
                return None
            try:
                root_toml = tomllib.loads(root_blobs[root_entry[1]])
            except tomllib.TOMLDecodeError:
                ref_manifest_roots_cache[ref_oid] = None
                return None
            if "package" in root_toml and "" not in known_member_dirs:
                ref_manifest_roots_cache[ref_oid] = None
                return None
            ws_tbl = root_toml.get("workspace")
            if isinstance(ws_tbl, Mapping) and not _collect_extra_dep_dirs("", ws_tbl, extra_dirs):
                ref_manifest_roots_cache[ref_oid] = None
                return None
            if not _collect_extra_dep_dirs("", root_toml, extra_dirs):
                ref_manifest_roots_cache[ref_oid] = None
                return None
            for ed in sorted(extra_dirs):
                if ed and ed not in seen_dirs:
                    seen_dirs.add(ed)
                    pending_dirs.append(ed)

        idx_cursor = 0
        while idx_cursor < len(pending_dirs):
            batch_dirs = pending_dirs[idx_cursor:]
            idx_cursor = len(pending_dirs)
            manifest_paths: list[tuple[str, str]] = []
            for m_dir in batch_dirs:
                m_rel = f"{m_dir}/Cargo.toml"
                m_entry = entries_by_path.get(m_rel)
                if m_entry is None:
                    if m_dir not in known_member_dirs or any(p.startswith(f"{m_dir}/") for p in entries_by_path):
                        ref_manifest_roots_cache[ref_oid] = None
                        return None
                    continue
                if m_entry[0] not in ("100644", "100755"):
                    ref_manifest_roots_cache[ref_oid] = None
                    return None
                manifest_paths.append((m_dir, m_entry[1]))
            blobs = _batch_read_git_blobs_utf8(root, [oid for _, oid in manifest_paths])
            if blobs is None:
                ref_manifest_roots_cache[ref_oid] = None
                return None
            discovered: set[str] = set()
            for m_dir, m_oid in manifest_paths:
                parsed = _parse_and_validate_member_manifest(m_dir, blobs.get(m_oid), discovered)
                if parsed is None:
                    ref_manifest_roots_cache[ref_oid] = None
                    return None
                _, exp_roots = parsed
                for r_path in exp_roots:
                    r_entry = entries_by_path.get(r_path)
                    if r_entry is None or r_entry[0] not in ("100644", "100755"):
                        ref_manifest_roots_cache[ref_oid] = None
                        return None
                roots_by_dir[m_dir] = exp_roots
            for ed in sorted(discovered):
                if ed and ed not in seen_dirs:
                    seen_dirs.add(ed)
                    pending_dirs.append(ed)

        ref_manifest_roots_cache[ref_oid] = roots_by_dir
        return roots_by_dir

    def _ensure_blobs_scanned(
        oids_to_scan: set[str],
        preloaded_texts: Mapping[str, str] | None = None,
    ) -> bool:
        missing = [oid for oid in oids_to_scan if oid not in _SCALE_BLOB_SCAN_CACHE]
        if not missing:
            return True
        texts = dict(preloaded_texts) if preloaded_texts else {}
        to_fetch = [oid for oid in missing if oid not in texts]
        if to_fetch:
            fetched = _batch_read_git_blobs_utf8(root, to_fetch)
            if fetched is None or any(oid not in fetched for oid in to_fetch):
                return False
            texts.update(fetched)
        for oid in missing:
            _SCALE_BLOB_SCAN_CACHE[oid] = _scan_rust_source_for_scale(texts[oid])
        return True

    def _inspect_outside_pkg_at_ref(
        ref_oid: str,
        mdir: str,
        entries_by_path: Mapping[str, tuple[str, str]],
    ) -> tuple[bool, set[str]]:
        cache_key = (ref_oid, mdir)
        if cache_key in outside_opaque_cache:
            return outside_opaque_cache[cache_key]
        validated_roots = _load_validated_member_roots_at_ref(ref_oid, entries_by_path)
        if validated_roots is None:
            outside_opaque_cache[cache_key] = (True, set())
            return (True, set())
        if not mdir or not member_prefixes:
            res = (False, set())
            outside_opaque_cache[cache_key] = res
            return res
        own_prefix = f"{mdir}/"
        other_oids: set[str] = set()
        for other_dir, exp_roots in validated_roots.items():
            if other_dir == mdir:
                continue
            for r_path in exp_roots:
                if r_path == mdir or r_path.startswith(own_prefix):
                    outside_opaque_cache[cache_key] = (True, set())
                    return (True, set())
                other_oids.add(entries_by_path[r_path][1])
        inspected_prefixes = tuple(f"{d}/" for d in validated_roots if d) or member_prefixes
        for entry_path, (mode, blob_oid) in entries_by_path.items():
            if not entry_path.endswith(".rs") or entry_path.startswith(own_prefix):
                continue
            if not entry_path.startswith(inspected_prefixes):
                continue
            if mode not in ("100644", "100755"):
                outside_opaque_cache[cache_key] = (True, set())
                return (True, set())
            other_oids.add(blob_oid)

        uncached_oids = [
            oid
            for oid in other_oids
            if oid not in _SCALE_BLOB_SCAN_CACHE and oid not in _SCALE_OUTSIDE_BLOB_CACHE
        ]
        if uncached_oids:
            texts = _batch_read_git_blobs_utf8(root, uncached_oids)
            if texts is None or len(texts) != len(uncached_oids):
                outside_opaque_cache[cache_key] = (True, set())
                return (True, set())
            for oid, src in texts.items():
                if _needs_outside_full_rust_scan(src):
                    full_sc = _scan_rust_source_for_scale(src)
                    _SCALE_BLOB_SCAN_CACHE[oid] = full_sc
                else:
                    _SCALE_OUTSIDE_BLOB_CACHE[oid] = ([], False)

        all_outside_lits: set[str] = set()
        for oid in other_oids:
            if oid in _SCALE_BLOB_SCAN_CACHE:
                sc = _SCALE_BLOB_SCAN_CACHE[oid]
                if sc is None or sc[2]:
                    outside_opaque_cache[cache_key] = (True, set())
                    return (True, set())
                lits_iter = sc[0]
            else:
                out_sc = _SCALE_OUTSIDE_BLOB_CACHE.get(oid)
                if out_sc is None or out_sc[1]:
                    outside_opaque_cache[cache_key] = (True, set())
                    return (True, set())
                lits_iter = out_sc[0]
            for lit in lits_iter:
                if ".rs" in lit:
                    all_outside_lits.add(lit.replace(chr(92), "/"))
        res = (False, all_outside_lits)
        outside_opaque_cache[cache_key] = res
        return res

    for cp, pkg, mdir in relevant:
        if pkg not in owners or not cp.endswith(".rs"):
            return False
        rel_in_pkg = cp[len(mdir) + 1 :] if mdir else cp
        parts = rel_in_pkg.split("/")
        if len(parts) != 2 or parts[0] != "tests":
            return False
        stem = parts[1][:-3]
        if not stem or stem in target_names_by_owner.get(pkg, set()):
            return False
        seen_in_any_ref = False
        for ref_oid in refs:
            if ref_oid not in tree_cache:
                tree_cache[ref_oid] = _load_repo_tree_at_ref(ref_oid)
            entries_by_path = tree_cache[ref_oid]
            if entries_by_path is None:
                return False
            pkg_prefix = f"{mdir}/" if mdir else ""
            pkg_tree_entries: set[str] = set()
            for entry_path, (mode, _oid) in entries_by_path.items():
                if not pkg_prefix or entry_path.startswith(pkg_prefix):
                    if mode not in ("100644", "100755"):
                        return False
                    pkg_tree_entries.add(entry_path)
            if cp in pkg_tree_entries:
                seen_in_any_ref = True
            manifest_rel = f"{mdir}/Cargo.toml" if mdir else "Cargo.toml"
            manifest_entry = entries_by_path.get(manifest_rel)
            if manifest_entry is None:
                return False
            manifest_blobs = _batch_read_git_blobs_utf8(root, [manifest_entry[1]])
            if not manifest_blobs:
                return False
            scale_roots = _resolve_owner_scale_roots_at_ref(
                pkg,
                mdir,
                pkg_tree_entries,
                manifest_blobs.get(manifest_entry[1]),
            )
            if scale_roots is None or cp in scale_roots:
                return False
            pkg_rs_entries = sorted(
                entry for entry in pkg_tree_entries if entry.endswith(".rs") or entry in scale_roots
            )
            pkg_rs_oids = {entries_by_path[e][1] for e in pkg_rs_entries}
            if not _ensure_blobs_scanned(pkg_rs_oids):
                return False
            outside_opaque, outside_rs_lits = _inspect_outside_pkg_at_ref(ref_oid, mdir, entries_by_path)
            if outside_opaque:
                return False

            queue = [cp]
            visited = {cp}
            while queue:
                cur = queue.pop()
                if cur in scale_roots:
                    return False
                cur_base = posixpath.basename(cur)
                cur_stem = (
                    posixpath.basename(posixpath.dirname(cur))
                    if cur_base == "mod.rs"
                    else cur_base[:-3]
                )
                if not cur_stem:
                    return False
                if any(cur_base in lit for lit in outside_rs_lits):
                    return False
                for parent in pkg_rs_entries:
                    if parent == cur or parent in visited:
                        continue
                    scanned = _SCALE_BLOB_SCAN_CACHE.get(entries_by_path[parent][1])
                    if scanned is None:
                        return False
                    mentions, is_opaque = _scanned_rust_mentions_target(scanned, cur_base, cur_stem)
                    if is_opaque:
                        return False
                    if mentions:
                        if parent in scale_roots:
                            return False
                        visited.add(parent)
                        queue.append(parent)
        if not seen_in_any_ref:
            return False
    return True

def _append_projection_toml_sections(
    lines: list[str],
    *,
    root: Path,
    policy_ref: str,
    base_ref: str | None,
    head_ref: str | None,
    tested_ref: str | None,
    clean_changed: Sequence[str],
    test_policy_paths: Sequence[str],
    member_path_by_pkg: Mapping[str, str],
    deps_by_pkg: Mapping[str, set[str]],
    comparisons: Sequence[tuple[str | None, str | None]],
    scope_cfg: Mapping[str, Any],
) -> None:
    policy_sha = _resolve_commit_hex(root, policy_ref)
    source_sha = _resolve_commit_hex(root, head_ref, policy_sha)
    tested_sha = _resolve_commit_hex(root, tested_ref or head_ref, source_sha)
    base_sha = _resolve_commit_hex(root, base_ref, policy_sha)

    configured_groups = [
        str(g) for g in (scope_cfg.get("groups") or ()) if isinstance(g, str) and g.strip()
    ]
    policy_stays_req = bool(
        scope_cfg.get("ordinary_required_tier_lock_version") == 1
        or scope_cfg.get("ordinary_unconditional_test_policy_version") == 1
    )
    pure_rust_source_diff = bool(clean_changed) and all(
        not (
            p in {"Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "build.rs"}
            or p.endswith(("/Cargo.toml", "/Cargo.lock", "/build.rs"))
            or p.startswith((".github/", "scripts/", "ci/", "docker/"))
        )
        for p in clean_changed
    )

    lines.extend(
        [
            "",
            "[projection]",
            f"base_sha = {_toml_quote(base_sha)}",
            f"source_sha = {_toml_quote(source_sha)}",
            f"tested_sha = {_toml_quote(tested_sha)}",
            f"policy_sha = {_toml_quote(policy_sha)}",
            f"configured_groups = {_toml_str_list(configured_groups)}",
            f"test_policy_changed = {'true' if bool(test_policy_paths) else 'false'}",
            f"test_policy_paths = {_toml_str_list(sorted(set(test_policy_paths)))}",
            f"policy_stays_in_required_tier = {'true' if policy_stays_req else 'false'}",
        ]
    )

    int_keys = (
        ("ordinary_required_tier_lock_version", "ordinary_required_tier_lock_version"),
        ("ordinary_artifact_partition_version", "ordinary_artifact_partition_version"),
        ("ordinary_artifact_delivery_version", "ordinary_artifact_delivery_version"),
        ("ordinary_dynamic_partition_version", "ordinary_dynamic_partition_version"),
        ("ordinary_controls_in_rust_baseline_version", "ordinary_controls_in_rust_baseline_version"),
        ("ordinary_universal_sharding_version", "ordinary_universal_sharding_version"),
        ("ordinary_main_fast_cache_writer_version", "ordinary_main_fast_cache_writer_version"),
        ("contract_job_consolidation_version", "contract_job_consolidation_version"),
        ("command_center_offline_version", "command_center_offline_version"),
        ("native_domain_consolidation_version", "native_domain_consolidation_version"),
        ("workspace_support_partition_version", "workspace_support_partition_version"),
        ("workspace_support_direct_gate_version", "workspace_support_direct_gate_version"),
        ("fleet_health_subcontracts_version", "fleet_health_subcontracts_version"),
        ("python_control_contract_version", "python_control_contract_version"),
        ("formal_full_profiles_only_version", "formal_full_profiles_only_version"),
        ("fast_test_inventory_version", "full_fast_test_inventory_version"),
        ("ordinary_case_prefix_contract_version", "ordinary_case_prefix_contract_version"),
    )
    for src_k, dst_k in int_keys:
        val = scope_cfg.get(src_k)
        if type(val) is int and val > 0:
            lines.append(f"{dst_k} = {val}")

    scale_c = scope_cfg.get("ordinary_scale_contract")
    scale_targets: list[Mapping[str, Any]] = []
    if isinstance(scale_c, Mapping) and type(scale_c.get("version")) is int and scale_c["version"] > 0:
        raw_scale_targets = scale_c.get("targets")
        if isinstance(raw_scale_targets, Sequence) and not isinstance(raw_scale_targets, (str, bytes)):
            scale_targets = [t for t in raw_scale_targets if isinstance(t, Mapping)]
        if scale_targets:
            scale_exempt = _is_scale_contract_exempt(
                root,
                comparisons,
                clean_changed,
                scale_c,
                member_path_by_pkg,
                deps_by_pkg,
            )
            lines.append(f"risk_test_inventory_version = {int(scale_c['version'])}")
            lines.append(f"risk_targets_exempt = {'true' if scale_exempt else 'false'}")

    pkg_caps_check = scope_cfg.get("package_capabilities") if isinstance(scope_cfg.get("package_capabilities"), Mapping) else {}
    touches_non_ord_or_wasm = any(
        (not bool(cap_e.get("ordinary_package", True)) or bool(cap_e.get("required_wasm_build", False)))
        for pkg_n, m_dir in member_path_by_pkg.items()
        if m_dir and any(cp == m_dir or cp.startswith(m_dir + "/") for cp in clean_changed)
        for cap_e in [pkg_caps_check.get(pkg_n) if isinstance(pkg_caps_check.get(pkg_n), Mapping) else {}]
    )
    if (
        scope_cfg.get("architecture_artifact_build_policy_version") == 1
        and pure_rust_source_diff
        and not test_policy_paths
        and not touches_non_ord_or_wasm
    ):
        # Candidate capability hint only; oasis7-ci plan enforces full post-selection eligibility
        # (targeted scope, empty required_wasm & formal_suites, and bounded ordinary group set).
        lines.append('architecture_build_policy = "ordinary-targets"')
        lines.append("architecture_build_policy_version = 2")

    cc_fast = [str(p) for p in (scope_cfg.get("command_center_fast_paths") or ()) if isinstance(p, str)]
    if cc_fast:
        lines.append(f"command_center_fast_globs = {_toml_str_list(cc_fast)}")

    signer_sets = [
        [str(item) for item in row if isinstance(item, str)]
        for row in (scope_cfg.get("workspace_support_signer_image_profile_sets") or ())
        if isinstance(row, Sequence) and not isinstance(row, (str, bytes))
    ]
    if signer_sets:
        lines.append(f"signer_image_profile_sets = {_toml_nested_str_list(signer_sets)}")

    res_map = scope_cfg.get("resources")
    if isinstance(res_map, Mapping) and res_map:
        lines.extend(["", "[projection.group_resources]"])
        for grp in sorted(res_map.keys()):
            r_vals = res_map[grp]
            if isinstance(grp, str) and isinstance(r_vals, Sequence) and not isinstance(r_vals, (str, bytes)):
                lines.append(f"{grp} = {_toml_str_list([str(x) for x in r_vals if isinstance(x, str)])}")

    pkg_caps = scope_cfg.get("package_capabilities") if isinstance(scope_cfg.get("package_capabilities"), Mapping) else {}
    for pkg_name in sorted(set(pkg_caps.keys()) | set(member_path_by_pkg.keys())):
        cap = pkg_caps.get(pkg_name) if isinstance(pkg_caps.get(pkg_name), Mapping) else {}
        sp = cap.get("support_profile") if isinstance(cap.get("support_profile"), Mapping) else {}
        split = cap.get("splittable_lib_harness") if isinstance(cap.get("splittable_lib_harness"), Mapping) else {}
        m_dir = member_path_by_pkg.get(pkg_name, "")
        is_root_pkg = m_dir in {"", "."}
        compact_excl = bool(cap.get("compact_non_runtime_excluded")) or is_root_pkg
        alias = split.get("logical_alias") if isinstance(split.get("logical_alias"), str) else None
        v2_anchor = bool(split.get("universal_v2_anchor"))
        part = str(sp.get("partition", "other")) if sp else "other"
        extra_feats = [str(f) for f in (sp.get("extra_features") or ()) if isinstance(f, str)]
        wasm_sets = [
            [str(f) for f in fset if isinstance(f, str)]
            for fset in (sp.get("wasm_compile_feature_sets") or ())
            if isinstance(fset, Sequence) and not isinstance(fset, (str, bytes))
        ]
        if alias or v2_anchor or compact_excl or sp:
            lines.extend(
                [
                    "",
                    "[[projection.package_meta]]",
                    f"name = {_toml_quote(pkg_name)}",
                    f"support_partition = {_toml_quote(part if part in {'other', 'custody'} else 'other')}",
                    f"support_extra_features = {_toml_str_list(extra_feats)}",
                    f"support_wasm_compile_feature_sets = {_toml_nested_str_list(wasm_sets)}",
                    f"universal_v2_anchor = {'true' if v2_anchor else 'false'}",
                    f"compact_non_runtime_excluded = {'true' if compact_excl else 'false'}",
                ]
            )
            if alias:
                lines.append(f"logical_harness_alias = {_toml_quote(alias)}")

    hc = scope_cfg.get("ordinary_harness_costs")
    if isinstance(hc, Mapping):
        hc_ver = int(hc.get("version", 1))
        fb_ms = int(hc.get("fallback_ms", 15000))
        raw_hc_json = json.dumps(hc, separators=(",", ":"), sort_keys=True, ensure_ascii=True)
        lines.extend(
            [
                "",
                "[projection.harness_costs]",
                f"version = {hc_ver}",
                f"fallback_ms = {fb_ms}",
                "compact_budget_ms = 60000",
                f"raw_json = {_toml_quote(raw_hc_json)}",
            ]
        )
        for row in hc.get("harnesses") or ():
            if not isinstance(row, Mapping):
                continue
            pkg_v = str(row.get("package") or "")
            tk_v = str(row.get("target_kind") or "")
            tn_v = str(row.get("target_name") or "")
            var_v = str(row.get("variant") or "")
            mode_v = str(row.get("mode") or "")
            sel_v = str(row.get("selector") or "")
            el_v = row.get("elapsed_ms")
            if pkg_v and tk_v and tn_v and var_v and mode_v and isinstance(el_v, int) and el_v >= 0:
                lines.extend(
                    [
                        "",
                        "[[projection.harness_costs.harnesses]]",
                        f"package = {_toml_quote(pkg_v)}",
                        f"target_kind = {_toml_quote(tk_v)}",
                        f"target_name = {_toml_quote(tn_v)}",
                        f"variant = {_toml_quote(var_v)}",
                        f"mode = {_toml_quote(mode_v)}",
                        f"selector = {_toml_quote(sel_v)}",
                        f"elapsed_ms = {el_v}",
                    ]
                )

    if scope_cfg.get("fleet_health_subcontracts_version") == 1:
        fh_pkgs = scope_cfg.get("fleet_health_subcontract_packages")
        fh_map = fh_pkgs if isinstance(fh_pkgs, Mapping) else {}
        lines.extend(
            [
                "",
                "[projection.fleet_health]",
                'group_name = "fleet_health"',
                f"all_checks = {_toml_str_list(_FLEET_HEALTH_CHECKS)}",
                f"all_oses = {_toml_str_list(_FLEET_HEALTH_OSES)}",
                'windows_rollout_group = "windows_rollout"',
                'windows_rollout_os = "windows-2022"',
                "",
                "[projection.fleet_health.check_oses]",
            ]
        )
        for chk, os_tuple in _FLEET_HEALTH_CHECK_OSES.items():
            lines.append(f"{chk} = {_toml_str_list(os_tuple)}")
        if fh_map:
            lines.extend(["", "[projection.fleet_health.package_checks]"])
            for chk in sorted(fh_map.keys()):
                vals = fh_map[chk]
                if isinstance(chk, str) and isinstance(vals, Sequence) and not isinstance(vals, (str, bytes)):
                    lines.append(f"{chk} = {_toml_str_list([str(x) for x in vals if isinstance(x, str)])}")
        for chk, base_globs in _FLEET_HEALTH_NON_CRATE_GLOBS.items():
            globs_list = list(base_globs)
            for pkg_n in fh_map.get(chk) or ():
                if isinstance(pkg_n, str) and pkg_n in member_path_by_pkg:
                    globs_list.append(f"{member_path_by_pkg[pkg_n]}/**")
            lines.extend(
                [
                    "",
                    "[[projection.fleet_health.path_rules]]",
                    f"check = {_toml_quote(chk)}",
                    f"globs = {_toml_str_list(globs_list)}",
                ]
            )

    raw_formal = _git_blob_text(root, policy_ref, "scripts/ci-formal-process-suites.json")
    formal_cfg: Mapping[str, Any] = json.loads(raw_formal) if raw_formal else {}
    suites_dict = formal_cfg.get("suites") if isinstance(formal_cfg.get("suites"), Mapping) else {}
    all_suites = sorted(str(s) for s in suites_dict.keys())
    if all_suites:
        overrides = formal_cfg.get("case_shards") if isinstance(formal_cfg.get("case_shards"), Mapping) else {}
        env_batches = (
            formal_cfg.get("environment_formal_batches")
            if isinstance(formal_cfg.get("environment_formal_batches"), Mapping)
            else {}
        )
        explicit_by_bin: dict[str, set[str]] = {}
        for entries in suites_dict.values():
            if isinstance(entries, Sequence):
                for ent in entries:
                    if isinstance(ent, Mapping) and isinstance(ent.get("binary"), str) and isinstance(ent.get("name"), str):
                        explicit_by_bin.setdefault(ent["binary"], set()).add(ent["name"])
        suite_shards: dict[str, set[str]] = {s: {s} for s in all_suites}
        for s_name, entries in suites_dict.items():
            if isinstance(entries, Sequence):
                for ent in entries:
                    if isinstance(ent, Mapping):
                        b_name = str(ent.get("binary") or "")
                        c_name = str(ent.get("name") or "")
                        dest = (overrides.get(b_name) or {}).get(c_name, s_name) if isinstance(overrides.get(b_name), Mapping) else s_name
                        if isinstance(dest, str) and dest in suite_shards:
                            suite_shards[str(s_name)].add(dest)
        for b_name, s_owner in env_batches.items():
            if isinstance(s_owner, str) and s_owner in suite_shards and isinstance(overrides.get(b_name), Mapping):
                exp = explicit_by_bin.get(str(b_name), set())
                for c_name, dest in overrides[b_name].items():
                    if c_name not in exp and isinstance(dest, str) and dest in suite_shards:
                        suite_shards[s_owner].add(dest)

        def_cases = scope_cfg.get("formal_deferred_ordinary_cases")
        def_cases_json = json.dumps(def_cases if isinstance(def_cases, Mapping) else {}, separators=(",", ":"), sort_keys=True)
        fast_targets_map = scope_cfg.get("ordinary_fast_targets")
        fft_list = (
            [fast_targets_map[k] for k in sorted(fast_targets_map.keys())]
            if isinstance(fast_targets_map, Mapping)
            else []
        )
        fft_json = json.dumps(fft_list, separators=(",", ":"), sort_keys=True)
        lines.extend(
            [
                "",
                "[projection.formal]",
                'group_name = "formal_process"',
                f"all_suites = {_toml_str_list(all_suites)}",
                f"deferred_ordinary_cases_json = {_toml_quote(def_cases_json)}",
                f"full_fast_targets_json = {_toml_quote(fft_json)}",
                "",
                "[projection.formal.suite_shards]",
            ]
        )
        for s_key in sorted(suite_shards.keys()):
            lines.append(f"{s_key} = {_toml_str_list(sorted(suite_shards[s_key]))}")
        for rr in scope_cfg.get("formal_risk_rules") or ():
            if isinstance(rr, Mapping):
                m_globs = [str(g) for g in (rr.get("match") or ()) if isinstance(g, str)]
                m_suites = [str(s) for s in (rr.get("suites") or ()) if isinstance(s, str)]
                m_reason = str(rr.get("reason") or "")
                if m_globs:
                    lines.extend(
                        [
                            "",
                            "[[projection.formal.risk_rules]]",
                            f"globs = {_toml_str_list(m_globs)}",
                            f"suites = {_toml_str_list(m_suites)}",
                            f"reason = {_toml_quote(m_reason)}",
                        ]
                    )

    py_contracts = scope_cfg.get("python_control_contracts")
    if isinstance(py_contracts, Mapping):
        for c_path in sorted(py_contracts.keys()):
            spec = py_contracts[c_path]
            if isinstance(c_path, str) and isinstance(spec, Mapping):
                c_grp = str(spec.get("group") or "")
                c_tests = [str(t) for t in (spec.get("tests") or ()) if isinstance(t, str)]
                if c_grp and c_tests:
                    lines.extend(
                        [
                            "",
                            "[[projection.python_control_contracts]]",
                            f"path = {_toml_quote(c_path)}",
                            f"group = {_toml_quote(c_grp)}",
                            f"tests = {_toml_str_list(c_tests)}",
                        ]
                    )

    pg = scope_cfg.get("postgres_test_contract")
    if isinstance(pg, Mapping) and isinstance(pg.get("target"), Mapping):
        pg_target = pg["target"]
        proof_refs = sorted({r for r in (base_sha, source_sha, tested_sha, policy_sha) if r != "0" * 40}) or [policy_sha]
        pg_mod = str(pg.get("module") or "")
        pg_src = str(pg.get("source") or "")
        present_any = False
        for ref_oid in proof_refs:
            ls_proc = _run_git(root, "ls-tree", "--name-only", ref_oid, "--", pg_mod, pg_src)
            if ls_proc.returncode == 0 and ls_proc.stdout.strip():
                present_any = True
                break
        if pg_mod and pg_src:
            lines.extend(
                [
                    "",
                    "[projection.postgres_contract]",
                    f"version = {int(pg.get('version', 1))}",
                    f"group = {_toml_quote(str(pg.get('group', 'distfs')))}",
                    f"runner = {_toml_quote(str(pg.get('runner', 'scripts/ci-postgres.py')))}",
                    f"server_version_num = {int(pg.get('server_version_num', 170000))}",
                    f"module = {_toml_quote(pg_mod)}",
                    f"source = {_toml_quote(pg_src)}",
                    f"case = {_toml_quote(str(pg.get('case', '')))}",
                    f"target_package = {_toml_quote(str(pg_target.get('package', '')))}",
                    f"target_kind = {_toml_quote(str(pg_target.get('target_kind', 'lib')))}",
                    f"target_name = {_toml_quote(str(pg_target.get('target_name', '')))}",
                    f"required = {'true' if present_any else 'false'}",
                    f"proof_refs = {_toml_str_list(proof_refs)}",
                ]
            )

    for st in scale_targets:
        st_pkg = str(st.get("package") or "")
        st_kind = str(st.get("target_kind") or "")
        st_name = str(st.get("target_name") or "")
        st_df = bool(st.get("default_features", True))
        st_feats = [str(f) for f in (st.get("features") or ()) if isinstance(f, str)]
        st_cases = [str(c) for c in (st.get("cases") or ()) if isinstance(c, str)]
        if st_pkg and st_kind in {"test", "lib"} and st_name and st_cases:
            lines.extend(
                [
                    "",
                    "[[projection.risk_targets]]",
                    f"package = {_toml_quote(st_pkg)}",
                    f"target_kind = {_toml_quote(st_kind)}",
                    f"target_name = {_toml_quote(st_name)}",
                    f"default_features = {'true' if st_df else 'false'}",
                    f"features = {_toml_str_list(st_feats)}",
                    f"cases = {_toml_str_list(st_cases)}",
                ]
            )


def build_live_plan_request_toml(
    repo_root: Path | str,
    *,
    policy_ref: str = "HEAD",
    changed_files: Sequence[str],
    sample_id: str = "live-diff",
    profile: str = "pr-fast",
    flags: Mapping[str, bool] | None = None,
    base_ref: str | None = None,
    head_ref: str | None = None,
    tested_ref: str | None = None,
    include_projection: bool = False,
    snapshot_comparisons: Sequence[tuple[str, str]] | None = None,
) -> str:
    """Build a strongly-typed `oasis7-ci plan` request TOML from trusted `policy_ref` blobs."""
    root = Path(repo_root)
    if root.is_symlink():
        raise ValueError(f"repo_root must not be a symlink: {root}")
    root = root.resolve()

    eff_flags = read_phase3b_flags_from_policy(root)
    if flags is not None:
        for k in tuple(eff_flags.keys()):
            if k in flags:
                eff_flags[k] = bool(flags[k])

    raw_root_cargo = _git_blob_text(root, policy_ref, "Cargo.toml")
    if not raw_root_cargo:
        raise ValueError(f"cannot read Cargo.toml at policy_ref={policy_ref!r}")
    cargo_toml = tomllib.loads(raw_root_cargo)
    ws_tbl = cargo_toml.get("workspace") if isinstance(cargo_toml.get("workspace"), Mapping) else {}
    ws_members = [str(m).rstrip("/") for m in (ws_tbl.get("members") or ())]

    ws_dep_aliases: dict[str, str] = {}
    for dep_key, spec in (ws_tbl.get("dependencies") or {}).items():
        if isinstance(spec, Mapping) and isinstance(spec.get("package"), str):
            ws_dep_aliases[dep_key] = spec["package"]
        else:
            ws_dep_aliases[dep_key] = dep_key

    vendor_patches: dict[str, dict[str, Any]] = {}
    patch_root = cargo_toml.get("patch")
    if isinstance(patch_root, Mapping):
        for source_tbl in patch_root.values():
            if isinstance(source_tbl, Mapping):
                for dep_key, spec in source_tbl.items():
                    if isinstance(spec, Mapping) and isinstance(spec.get("path"), str):
                        crate_name = str(spec.get("package") or dep_key)
                        vendor_patches[crate_name] = {
                            "crate_name": crate_name,
                            "direct_consumers": set(),
                            "groups": [],
                            "path_prefix": spec["path"].rstrip("/"),
                        }

    member_path_by_pkg: dict[str, str] = {}
    raw_member_tomls: dict[str, Mapping[str, Any]] = {}
    pinned_rings: dict[str, int] = {}

    for rel_member in ws_members:
        raw_m = _git_blob_text(root, policy_ref, f"{rel_member}/Cargo.toml")
        if not raw_m:
            continue
        m_toml = tomllib.loads(raw_m)
        pkg_tbl = m_toml.get("package")
        if isinstance(pkg_tbl, Mapping) and isinstance(pkg_tbl.get("name"), str):
            pkg_name = pkg_tbl["name"]
            member_path_by_pkg[pkg_name] = rel_member
            raw_member_tomls[pkg_name] = m_toml
            meta_ci = (
                (pkg_tbl.get("metadata") or {}).get("ci")
                if isinstance(pkg_tbl.get("metadata"), Mapping)
                else None
            )
            if isinstance(meta_ci, Mapping) and meta_ci.get("ring") in _RING_LABELS:
                pinned_rings[pkg_name] = _RING_LABELS.index(meta_ci["ring"])

    ws_pkg_names = set(member_path_by_pkg.keys())
    normal_deps_by_pkg: dict[str, set[str]] = {name: set() for name in ws_pkg_names}
    deps_by_pkg: dict[str, set[str]] = {name: set() for name in ws_pkg_names}

    for pkg_name, m_toml in raw_member_tomls.items():
        normal_sections: list[Mapping[str, Any]] = []
        dev_sections: list[Mapping[str, Any]] = []
        for sec_name in ("dependencies", "build-dependencies"):
            sec_tbl = m_toml.get(sec_name)
            if isinstance(sec_tbl, Mapping):
                normal_sections.append(sec_tbl)
        dev_tbl = m_toml.get("dev-dependencies")
        if isinstance(dev_tbl, Mapping):
            dev_sections.append(dev_tbl)
        target_tbl = m_toml.get("target")
        if isinstance(target_tbl, Mapping):
            for cfg_tbl in target_tbl.values():
                if isinstance(cfg_tbl, Mapping):
                    for sec_name in ("dependencies", "build-dependencies"):
                        sec_tbl = cfg_tbl.get(sec_name)
                        if isinstance(sec_tbl, Mapping):
                            normal_sections.append(sec_tbl)
                    cfg_dev_tbl = cfg_tbl.get("dev-dependencies")
                    if isinstance(cfg_dev_tbl, Mapping):
                        dev_sections.append(cfg_dev_tbl)

        for is_normal, sec_group in ((True, normal_sections), (False, dev_sections)):
            for sec_tbl in sec_group:
                for dep_key, spec in sec_tbl.items():
                    if isinstance(spec, Mapping):
                        lookup = str(spec.get("package") or dep_key)
                        dep_name = ws_dep_aliases.get(lookup, lookup) if spec.get("workspace") is True else lookup
                    else:
                        dep_name = dep_key
                    if dep_name in ws_pkg_names and dep_name != pkg_name:
                        deps_by_pkg[pkg_name].add(dep_name)
                        if is_normal:
                            normal_deps_by_pkg[pkg_name].add(dep_name)
                    if dep_name in vendor_patches:
                        vendor_patches[dep_name]["direct_consumers"].add(pkg_name)

    for reader_pkg, read_targets in _discover_cross_member_source_readers(
        root, policy_ref, member_path_by_pkg
    ).items():
        if reader_pkg in deps_by_pkg:
            deps_by_pkg[reader_pkg].update(t for t in read_targets if t in ws_pkg_names and t != reader_pkg)

    rings_by_pkg = _compute_monotonic_rings(sorted(ws_pkg_names), normal_deps_by_pkg, pinned_rings)

    raw_scope_cfg = _git_blob_text(root, policy_ref, "scripts/ci-required-scope.json")
    scope_cfg_mut: dict[str, Any] = dict(json.loads(raw_scope_cfg)) if raw_scope_cfg else {}
    if "ordinary_harness_costs" not in scope_cfg_mut:
        raw_hc_cfg = _git_blob_text(root, policy_ref, "scripts/ci-ordinary-harness-costs.json")
        if raw_hc_cfg:
            loaded_hc = json.loads(raw_hc_cfg)
            if isinstance(loaded_hc, Mapping):
                hc_val = loaded_hc.get("ordinary_harness_costs") if isinstance(loaded_hc.get("ordinary_harness_costs"), Mapping) else loaded_hc
                if isinstance(hc_val, Mapping):
                    scope_cfg_mut["ordinary_harness_costs"] = hc_val
    scope_cfg: Mapping[str, Any] = scope_cfg_mut
    pkg_caps = scope_cfg.get("package_capabilities") if isinstance(scope_cfg.get("package_capabilities"), Mapping) else {}
    pkg_groups = scope_cfg.get("package_groups") if isinstance(scope_cfg.get("package_groups"), Mapping) else {}
    hd_rows = scope_cfg.get("ordinary_host_docker_targets") or ()

    cargo_lock_raw = _git_blob_text(root, policy_ref, "Cargo.lock") or ""
    lock_sha = hashlib.sha256(cargo_lock_raw.encode("utf-8")).hexdigest()
    toolchain_raw = _git_blob_text(root, policy_ref, "rust-toolchain.toml") or ""
    rustc_hash = hashlib.sha256(toolchain_raw.encode("utf-8")).hexdigest()
    rust_build_img = _resolve_pinned_rust_build_image(root)

    all_groups = sorted(
        {
            "baseline",
            "rust_baseline",
            "macos_package_contract",
            *(
                str(g)
                for g in ((scope_cfg.get("groups") or scope_cfg.get("known_groups") or ()))
                if isinstance(g, str) and g.strip()
            ),
        }
    )
    clean_changed = [p for p in changed_files if p.strip()]
    direct_policy_hits = [
        p
        for p in clean_changed
        if p
        in {
            "Cargo.toml",
            "Cargo.lock",
            "rust-toolchain.toml",
            "scripts/ci-required-scope.json",
            "scripts/plan-rust-required-scope.py",
            "scripts/ci-test-artifacts.py",
            "scripts/ci-tests.sh",
        }
        or p.endswith("/Cargo.toml")
        or p.startswith(".github/workflows/")
    ]
    comparisons = (
        list(snapshot_comparisons)
        if snapshot_comparisons is not None
        else ([(base_ref, head_ref)] if (base_ref and head_ref) else [])
    )
    # A known member manifest with a changed [features] table needs the
    # same full fallback that the trusted Python planner requires.
    import fnmatch as _fnm
    _scoped_keys = set((scope_cfg.get("scoped_control_paths") or {}).keys())
    _ctrl_pats = ("rust-toolchain*", "scripts/ci-*", "scripts/build-*", "*/world/artifacts/*", "world/artifacts/*", "scripts/check-local.py", "scripts/ci_process_runner.py")
    full_triggers = ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", *[
        p for p in clean_changed
        if p not in _scoped_keys and any(_fnm.fnmatchcase(p, pat) for pat in _ctrl_pats)
    ]]
    for _r in scope_cfg.get("rules") or ():
        if isinstance(_r, Mapping) and _r.get("full") is True:
            for _g in (_r.get("match") or ()):
                if isinstance(_g, str) and _g not in full_triggers:
                    full_triggers.append(_g)
    full_triggers.extend(sorted(_workspace_member_feature_paths(
        root, clean_changed, list(member_path_by_pkg.values()), comparisons
    )))
    rs_policy_set: set[str] = set()
    for cmp_before, cmp_after in comparisons:
        rs_policy_set.update(
            _rust_test_policy_paths(
                root,
                cmp_before,
                cmp_after,
                clean_changed,
                member_path_by_pkg,
                vendor_patches,
            )
        )
    rs_policy_hits = sorted(rs_policy_set)
    test_policy_paths = sorted(set(direct_policy_hits) | set(rs_policy_hits))
    inferred_test_policy = bool(test_policy_paths)

    lines: list[str] = [
        "schema_version = 1",
        f"sample_id = {_toml_quote(sample_id)}",
        f"profile = {_toml_quote(profile)}",
        f"changed_files = {_toml_str_list(clean_changed)}",
        "policy_violations = []",
        f"test_policy_changed = {'true' if inferred_test_policy else 'false'}",
        "",
        "[phase3b_flags]",
        f"enable_inline_container_cache = {'true' if eff_flags['enable_inline_container_cache'] else 'false'}",
        f"enable_rust_planner = {'true' if eff_flags['enable_rust_planner'] else 'false'}",
        f"enable_evidence_compile_dedup = {'true' if eff_flags['enable_evidence_compile_dedup'] else 'false'}",
        "",
        "[routing]",
        'baseline_groups = ["baseline"]',
        'rust_selected_groups = ["rust_baseline"]',
        'docs_globs = ["doc/**", "AGENTS.md", "*.md", ".agents/**"]',
        'docs_groups = ["baseline"]',
        f"global_full_trigger_globs = {_toml_str_list(full_triggers)}",
        f"all_full_groups = {_toml_str_list(all_groups)}",
        "enforce_ring_hierarchy = false",
        "",
        "[images]",
        f"ci_rust_build = {_toml_quote(rust_build_img)}",
        "",
        "[[jobs]]",
        'job_id = "cache-maintenance"',
        'execution_plane = "container"',
        'container_image_role = "ci_rust_build"',
        "",
        "[[jobs]]",
        'job_id = "compile-and-artifact-build"',
        'execution_plane = "container"',
        'container_image_role = "ci_rust_build"',
        "",
        "[[cache_families]]",
        'family_name = "rust-workspace-container"',
        'version_epoch = "v1"',
        'writer_job = "cache-maintenance"',
        'allowed_reader_jobs = ["compile-and-artifact-build"]',
        'execution_plane = "container"',
        'container_image_role = "ci_rust_build"',
        'abi_env_keys = ["CARGO_LOCK_SHA256", "RUSTC_VERSION_HASH"]',
        "retired = false",
        "",
        "[abi_env]",
        f"CARGO_LOCK_SHA256 = {_toml_quote(lock_sha)}",
        f"RUSTC_VERSION_HASH = {_toml_quote(rustc_hash)}",
    ]

    for pkg_name in sorted(ws_pkg_names):
        cap = pkg_caps.get(pkg_name) if isinstance(pkg_caps.get(pkg_name), Mapping) else {}
        ordinary = bool(cap.get("ordinary_package", True))
        groups = [str(g) for g in (pkg_groups.get(pkg_name) or ()) if isinstance(g, str)]
        sp_raw = cap.get("support_profile")
        sp_id: str | None = None
        sp_host = False
        if isinstance(sp_raw, Mapping) and isinstance(sp_raw.get("profile_id"), str):
            sp_id = sp_raw["profile_id"]
            sp_host = bool(sp_raw.get("requires_host_runner", False))

        hd_targets = [
            f"{pkg_name}:{row.get('target_kind', 'test')}:{row.get('target_name', pkg_name)}"
            for row in hd_rows
            if isinstance(row, Mapping) and row.get("package") == pkg_name
        ]
        hd_fixtures = [str(fx) for fx in (cap.get("host_docker_wasm_fixtures") or ()) if isinstance(fx, str)]
        needs_hd = bool(cap.get("full_tier_requires_host_docker", False) or hd_targets or hd_fixtures)
        if inferred_test_policy and (cap.get("full_tier_requires_host_docker", False) or hd_fixtures):
            hd_partitions = ["native-0", "native-1", "native-2", "native-3"]
        elif hd_targets:
            hd_partitions = ["native-0"]
        else:
            hd_partitions = []
        req_wasm = bool(cap.get("required_wasm_build", False))

        lines.extend(
            [
                "",
                "[[packages]]",
                f"name = {_toml_quote(pkg_name)}",
                f"path_prefix = {_toml_quote(member_path_by_pkg[pkg_name])}",
                f"ring = {_toml_quote(_RING_LABELS[rings_by_pkg[pkg_name]])}",
                f"deps = {_toml_str_list(sorted(deps_by_pkg[pkg_name]))}",
                f"ordinary_package = {'true' if ordinary else 'false'}",
                f"groups = {_toml_str_list(groups)}",
                f"support_requires_host = {'true' if sp_host else 'false'}",
                f"required_wasm = {'true' if req_wasm else 'false'}",
                f"needs_host_docker = {'true' if needs_hd else 'false'}",
                f"host_docker_targets = {_toml_str_list(sorted(hd_targets))}",
                f"host_docker_partitions = {_toml_str_list(hd_partitions)}",
                f"host_docker_wasm_fixtures = {_toml_str_list(sorted(hd_fixtures))}",
            ]
        )
        if sp_id is not None:
            lines.append(f"support_profile = {_toml_quote(sp_id)}")

    sp_owner_by_id: dict[str, str] = {}
    for pkg_name in sorted(ws_pkg_names):
        cap = pkg_caps.get(pkg_name) if isinstance(pkg_caps.get(pkg_name), Mapping) else {}
        sp_raw = cap.get("support_profile")
        if isinstance(sp_raw, Mapping) and isinstance(sp_raw.get("profile_id"), str):
            sp_owner_by_id[sp_raw["profile_id"]] = pkg_name

    sp_paths_map = scope_cfg.get("workspace_support_profile_paths")
    if isinstance(sp_paths_map, Mapping):
        for prof_id, prof_globs in sorted(sp_paths_map.items()):
            owner_pkg = sp_owner_by_id.get(str(prof_id))
            if owner_pkg and isinstance(prof_globs, Sequence) and not isinstance(prof_globs, (str, bytes)):
                g_items = [
                    str(g)
                    for g in prof_globs
                    if isinstance(g, str) and g not in {"Cargo.toml", "Cargo.lock", "rust-toolchain.toml"}
                ]
                if g_items:
                    lines.extend(
                        [
                            "",
                            "[[route_rules]]",
                            f"globs = {_toml_str_list(g_items)}",
                            'groups = ["workspace_support"]',
                            f"packages = {_toml_str_list([owner_pkg])}",
                            "test_policy = false",
                        ]
                    )

    scoped_ctrl = scope_cfg.get("scoped_control_paths")
    if isinstance(scoped_ctrl, Mapping):
        for ctrl_path, ctrl_groups in sorted(scoped_ctrl.items()):
            if isinstance(ctrl_path, str) and isinstance(ctrl_groups, Sequence):
                g_list = [str(g) for g in ctrl_groups if isinstance(g, str)]
                if g_list:
                    lines.extend(
                        [
                            "",
                            "[[route_rules]]",
                            f"globs = {_toml_str_list([ctrl_path])}",
                            f"groups = {_toml_str_list(g_list)}",
                            "packages = []",
                            "test_policy = false",
                        ]
                    )

    for rule in scope_cfg.get("rules") or ():
        if not isinstance(rule, Mapping):
            continue
        globs = [str(g) for g in (rule.get("match") or ()) if isinstance(g, str)]
        groups = [str(g) for g in (rule.get("groups") or ()) if isinstance(g, str)]
        if "packaging_contracts" in groups and "macos_package_contract" not in groups:
            groups.append("macos_package_contract")
        rule_pkgs = [str(p) for p in (rule.get("packages") or ()) if isinstance(p, str)]
        if rule.get("reason") == "independent_bin_runtime_callers":
            # These external callers can exercise the full ordinary runtime
            # inventory even when the diff names no owning Cargo package.
            # Keep the trusted inventories on the targeted route so mixed
            # changes cannot narrow coverage to the changed Rust crate.
            rule_pkgs = sorted({
                *rule_pkgs,
                *scope_cfg["oasis7_required_packages"],
                *scope_cfg["oasis7_required_wasm_packages"],
            })
        if globs and not groups and not rule_pkgs and rule.get("full") is not True:
            groups = ["baseline"]
        if globs and (groups or rule_pkgs):
            lines.extend(
                [
                    "",
                    "[[route_rules]]",
                    f"globs = {_toml_str_list(globs)}",
                    f"groups = {_toml_str_list(groups)}",
                    f"packages = {_toml_str_list(rule_pkgs)}",
                    f"test_policy = {'true' if rule.get('test_policy') is True else 'false'}",
                ]
            )

    for crate_name in sorted(vendor_patches):
        vp = vendor_patches[crate_name]
        lines.extend(
            [
                "",
                "[[vendor_patches]]",
                f"path_prefix = {_toml_quote(vp['path_prefix'])}",
                f"crate_name = {_toml_quote(vp['crate_name'])}",
                f"direct_consumers = {_toml_str_list(sorted(vp['direct_consumers']))}",
                f"groups = {_toml_str_list(vp['groups'])}",
            ]
        )

    if include_projection:
        _append_projection_toml_sections(
            lines,
            root=root,
            policy_ref=policy_ref,
            base_ref=base_ref,
            head_ref=head_ref,
            tested_ref=tested_ref,
            clean_changed=clean_changed,
            test_policy_paths=rs_policy_hits,
            member_path_by_pkg=member_path_by_pkg,
            deps_by_pkg=deps_by_pkg,
            comparisons=comparisons,
            scope_cfg=scope_cfg,
        )

    return "\n".join(lines) + "\n"


def _build_candidate_tool_binary(repo_root: Path, cache_root: Path) -> Path:
    staged_bundle = cache_root / "candidate_tool_bundle"
    budget = _bootstrap_budget_seconds(30.0)
    if not (staged_bundle / "RELEASE_MANIFEST.json").is_file():
        tool_src = repo_root / "tools" / "oasis7-ci"
        ci_ver = str(tomllib.loads((tool_src / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"])
        with tempfile.TemporaryDirectory(prefix="oasis7-ci-clean-src-") as clean_tmp:
            clean_src = Path(clean_tmp) / "oasis7-ci"
            clean_src.mkdir(parents=True, exist_ok=True)
            for entry in sorted(tool_src.iterdir(), key=lambda p: p.name):
                if entry.name in {"target", ".git"}:
                    continue
                if entry.is_symlink():
                    raise RuntimeError(f"symlink forbidden in tools/oasis7-ci: {entry}")
                dst_entry = clean_src / entry.name
                if entry.is_dir():
                    shutil.copytree(entry, dst_entry, symlinks=True)
                else:
                    shutil.copy2(entry, dst_entry, follow_symlinks=False)
            package_frozen_rust_bundle(
                clean_src,
                staged_bundle,
                ci_version=ci_ver,
                measure_host_binary=True,
                overwrite=True,
            )
    res = resolve_or_bootstrap_binary(
        staged_bundle,
        cache_root=cache_root,
        max_bootstrap_seconds=budget,
        verify_manifest_bin_sha=True,
    )
    return res.binary_path


def _resolve_frozen_binary(
    repo_root: Path,
    *,
    binary_path: Path | None = None,
    cache_root: Path | None = None,
    prebuilt_bin_dir: Path | None = Path("/opt/oasis7-ci"),
    prefer_candidate_source: bool = False,
) -> Path:
    if binary_path is not None:
        return binary_path.resolve()
    eff_cache = cache_root or (Path(tempfile.gettempdir()) / "oasis7-ci-plan-bridge-cache")
    eff_cache.mkdir(parents=True, exist_ok=True)
    if prefer_candidate_source:
        debug_bin = repo_root / "tools" / "oasis7-ci" / "target" / "debug" / "oasis7-ci"
        if debug_bin.is_file() and not debug_bin.is_symlink() and os.access(debug_bin, os.X_OK):
            return debug_bin.resolve()
        return _build_candidate_tool_binary(repo_root, eff_cache)

    bundle_dir = repo_root / "third_party" / "oasis7-ci"
    eff_prebuilt = prebuilt_bin_dir if (prebuilt_bin_dir is not None and prebuilt_bin_dir.is_dir()) else None
    budget = _bootstrap_budget_seconds(30.0)
    if (bundle_dir / "RELEASE_MANIFEST.json").is_file():
        try:
            res = resolve_or_bootstrap_binary(
                bundle_dir,
                cache_root=eff_cache,
                prebuilt_bin_dir=eff_prebuilt,
                max_bootstrap_seconds=budget,
                verify_manifest_bin_sha=True,
            )
            return res.binary_path
        except Exception:
            pass
    return _build_candidate_tool_binary(repo_root, eff_cache)


def _parse_github_outputs_txt(raw_text: str) -> dict[str, str]:
    parsed: dict[str, str] = {}
    for line in raw_text.splitlines():
        if "=" in line:
            k, v = line.split("=", 1)
            parsed[k] = v
    return parsed


def run_live_plan_for_diff(
    repo_root: Path | str,
    *,
    base_ref: str | None = None,
    head_ref: str = "HEAD",
    tested_ref: str | None = None,
    policy_ref: str | None = None,
    profile: str = "pr-fast",
    sample_id: str = "live-diff",
    flags: Mapping[str, bool] | None = None,
    binary_path: Path | None = None,
    cache_root: Path | None = None,
    include_selection_projection: bool = False,
    output_selection_path: Path | None = None,
    github_output_path: Path | None = None,
    prefer_candidate_source: bool = False,
) -> dict[str, Any]:
    """Execute `oasis7-ci plan` on a live `(base_ref, head_ref)` diff or full profile."""
    root = Path(repo_root)
    if root.is_symlink():
        raise ValueError(f"repo_root must not be a symlink: {root}")
    root = root.resolve()
    is_full_profile = profile in {"periodic-full", "candidate-full"}
    eff_policy_ref = policy_ref or base_ref or head_ref

    if is_full_profile:
        changed_paths: list[str] = []
    else:
        if not base_ref:
            return {
                "failure_reason": "base_ref is required for fast profiles",
                "sample_id": sample_id,
                "status": "incomplete_coverage",
            }
        changed_paths, diff_err = _changed_paths_from_git(root, base_ref, head_ref)
        if diff_err is not None:
            return {
                "failure_reason": diff_err,
                "sample_id": sample_id,
                "status": "incomplete_coverage",
            }

    wants_proj = (
        include_selection_projection
        or output_selection_path is not None
        or github_output_path is not None
    )
    req_toml = build_live_plan_request_toml(
        root,
        policy_ref=eff_policy_ref,
        changed_files=changed_paths,
        sample_id=sample_id,
        profile=profile,
        flags=flags,
        base_ref=base_ref,
        head_ref=head_ref,
        tested_ref=tested_ref or head_ref,
        include_projection=wants_proj,
    )
    bin_file = _resolve_frozen_binary(
        root,
        binary_path=binary_path,
        cache_root=cache_root,
        prefer_candidate_source=prefer_candidate_source or wants_proj,
    )

    with tempfile.TemporaryDirectory(prefix="oasis7-ci-live-plan-") as tmp_str:
        tmp_dir = Path(tmp_str)
        req_path = tmp_dir / "plan_request.toml"
        req_path.write_text(req_toml, encoding="utf-8")
        sel_file = output_selection_path or (tmp_dir / "selection.json")
        gh_file = github_output_path or (tmp_dir / "selection-outputs.txt")
        cmd = [str(bin_file), "plan", "--input", str(req_path), "--json"]
        if wants_proj:
            cmd.extend(["--output-selection", str(sel_file), "--github-output", str(gh_file)])
        proc = subprocess.run(
            cmd,
            capture_output=True,
            text=True,
            check=False,
            timeout=60.0,
        )
        proj_payload: dict[str, Any] | None = None
        if wants_proj and proc.returncode == 0 and sel_file.is_file() and gh_file.is_file():
            raw_sel = sel_file.read_text(encoding="utf-8")
            raw_gh = gh_file.read_text(encoding="utf-8")
            proj_payload = {
                "github_outputs": _parse_github_outputs_txt(raw_gh),
                "raw_github_outputs": raw_gh,
                "raw_selection_json": raw_sel,
                "selection": json.loads(raw_sel),
            }

    if not proc.stdout.strip():
        return {
            "failure_reason": (proc.stderr or "empty stdout from oasis7-ci plan").strip(),
            "sample_id": sample_id,
            "status": "incomplete_coverage",
        }
    raw_json = json.loads(proc.stdout)
    out: dict[str, Any] = {
        "changed_paths": changed_paths,
        "normalized": normalize_replay_output(
            sample_id,
            raw_json,
            default_carrier_kind="rust-cli-v1",
        ),
        "raw_rust_plan": raw_json,
        "returncode": proc.returncode,
        "sample_id": sample_id,
    }
    if proj_payload is not None:
        out["selection_projection"] = proj_payload
    return out


def compare_selection_projection_shadow(
    v0_selection: Mapping[str, Any],
    rust_selection: Mapping[str, Any],
) -> dict[str, Any]:
    """Compare scheduling-critical invariants between v0 and Rust `selection.json` outputs."""
    mismatches: list[dict[str, Any]] = []
    v0_groups = set(v0_selection.get("groups") or ())
    rust_groups = set(rust_selection.get("groups") or ())
    missing_groups = sorted(v0_groups - rust_groups)
    if missing_groups:
        mismatches.append({"field": "groups", "missing": missing_groups})

    v0_pkgs = set(v0_selection.get("oasis7_required_packages") or ())
    rust_pkgs = set(rust_selection.get("oasis7_required_packages") or ())
    missing_pkgs = sorted(v0_pkgs - rust_pkgs)
    if missing_pkgs:
        mismatches.append({"field": "oasis7_required_packages", "missing": missing_pkgs})

    v0_wasm = set(v0_selection.get("oasis7_required_wasm_packages") or ())
    rust_wasm = set(rust_selection.get("oasis7_required_wasm_packages") or ())
    missing_wasm = sorted(v0_wasm - rust_wasm)
    if missing_wasm:
        mismatches.append({"field": "oasis7_required_wasm_packages", "missing": missing_wasm})

    v0_sup = set(v0_selection.get("workspace_support_profiles") or ())
    rust_sup = set(rust_selection.get("workspace_support_profiles") or ())
    missing_sup = sorted(v0_sup - rust_sup)
    if missing_sup:
        mismatches.append({"field": "workspace_support_profiles", "missing": missing_sup})

    for exact_key in ("execution_profile", "fast_plan_version", "check_inventory_version", "source_sha", "tested_sha", "policy_sha"):
        if v0_selection.get(exact_key) != rust_selection.get(exact_key):
            mismatches.append(
                {
                    "field": exact_key,
                    "rust": rust_selection.get(exact_key),
                    "v0": v0_selection.get(exact_key),
                }
            )

    v0_risk_ver = v0_selection.get("risk_test_inventory_version")
    rust_risk_ver = rust_selection.get("risk_test_inventory_version")
    if v0_risk_ver is not None and rust_risk_ver != v0_risk_ver:
        mismatches.append(
            {
                "field": "risk_test_inventory_version",
                "rust": rust_risk_ver,
                "v0": v0_risk_ver,
            }
        )

    v0_risk_targets = v0_selection.get("ordinary_risk_targets")
    rust_risk_targets = rust_selection.get("ordinary_risk_targets")
    if isinstance(v0_risk_targets, Sequence) and not isinstance(v0_risk_targets, (str, bytes)) and len(v0_risk_targets) > 0:
        rust_list = (
            list(rust_risk_targets)
            if isinstance(rust_risk_targets, Sequence) and not isinstance(rust_risk_targets, (str, bytes))
            else []
        )
        missing_risk = [t for t in v0_risk_targets if t not in rust_list]
        if missing_risk:
            mismatches.append(
                {
                    "field": "ordinary_risk_targets",
                    "missing": missing_risk,
                    "rust": rust_risk_targets,
                    "v0": list(v0_risk_targets),
                }
            )

    v0_ord_c = v0_selection.get("ordinary_execution_contract")
    rust_ord_c = rust_selection.get("ordinary_execution_contract")
    if isinstance(v0_ord_c, Mapping) and isinstance(rust_ord_c, Mapping):
        if v0_ord_c.get("candidate_container_eligible") is False and rust_ord_c.get("candidate_container_eligible") is not False:
            mismatches.append(
                {
                    "field": "ordinary_execution_contract.candidate_container_eligible",
                    "rust": rust_ord_c.get("candidate_container_eligible"),
                    "v0": False,
                }
            )

    return {
        "mismatches": mismatches,
        "parity_passed": len(mismatches) == 0,
        "rust_group_count": len(rust_groups),
        "rust_scope": rust_selection.get("scope"),
        "v0_group_count": len(v0_groups),
        "v0_scope": v0_selection.get("scope"),
    }


def run_rolling_shadow_plan_audit(
    repo_root: Path | str,
    *,
    count: int = 10,
    flags: Mapping[str, bool] | None = None,
    binary_path: Path | None = None,
    baseline_binary_path: Path | None = None,
    baseline_carrier: str = "rust-cli-v1",
    cache_root: Path | None = None,
) -> dict[str, Any]:
    """Run `oasis7-ci plan` across recent first-parent merged PRs and reconcile against stable baseline.

    Defaults `baseline_carrier` to `"rust-cli-v1"` (reconciling against frozen `third_party/oasis7-ci`
    `v1.0.0` without calling `scripts/plan-rust-required-scope.py`); also accepts `"python-v0"` or `"auto"`.
    """
    if baseline_carrier not in {"rust-cli-v1", "python-v0", "auto"}:
        raise ValueError(f"unsupported baseline_carrier: {baseline_carrier!r}")
    root = Path(repo_root)
    if root.is_symlink():
        raise ValueError(f"repo_root must not be a symlink: {root}")
    root = root.resolve()

    cand_bin = _resolve_frozen_binary(
        root,
        binary_path=binary_path,
        cache_root=cache_root,
        prefer_candidate_source=(binary_path is None),
    )
    planner_script = root / "scripts" / "plan-rust-required-scope.py"
    eff_baseline_carrier = baseline_carrier
    if eff_baseline_carrier == "auto":
        eff_baseline_carrier = (
            "rust-cli-v1"
            if (root / "third_party" / "oasis7-ci" / "RELEASE_MANIFEST.json").is_file() or not planner_script.is_file()
            else "python-v0"
        )
    if eff_baseline_carrier == "python-v0" and not planner_script.is_file():
        raise FileNotFoundError(f"missing legacy python-v0 planner script: {planner_script}")

    base_rust_bin: Path | None = None
    if eff_baseline_carrier == "rust-cli-v1":
        base_rust_bin = _resolve_frozen_binary(
            root,
            binary_path=baseline_binary_path,
            cache_root=cache_root,
            prefer_candidate_source=False,
        )

    rolling = extract_rolling_corpus(root, count=count, first_parent_all=True)

    t0 = time.monotonic()
    sample_rows: list[dict[str, Any]] = []
    evaluated: list[dict[str, Any]] = []

    for sample in rolling["samples"]:
        sid = str(sample["sample_id"])
        if not sample.get("preserved_material_complete"):
            sample_rows.append(audit_sample(sample, None, None))
            continue
        res = run_live_plan_for_diff(
            root,
            base_ref=sample["base_sha"],
            head_ref=sample["head_sha"],
            policy_ref="HEAD",
            profile=sample["profile"],
            sample_id=sid,
            flags=flags,
            binary_path=cand_bin,
        )
        cand_norm = res.get("normalized")
        if eff_baseline_carrier == "rust-cli-v1":
            assert base_rust_bin is not None
            base_res = run_live_plan_for_diff(
                root,
                base_ref=sample["base_sha"],
                head_ref=sample["head_sha"],
                policy_ref="HEAD",
                profile=sample["profile"],
                sample_id=sid,
                flags=flags,
                binary_path=base_rust_bin,
            )
            base_norm = base_res.get("normalized") or {}
        else:
            v0_raw = _invoke_v0_planner(
                planner_script,
                root,
                base_ref=sample["base_sha"],
                head_ref=sample["head_sha"],
                policy_ref="HEAD",
                profile=sample["profile"],
            )
            base_norm = normalize_v0_planner_output(sid, v0_raw)

        aud_row = audit_sample(sample, base_norm, cand_norm)
        sample_rows.append(aud_row)
        evaluated.append(
            {
                "audit_status": aud_row["status"],
                "baseline_carrier": eff_baseline_carrier,
                "baseline_scope": base_norm.get("scope") if isinstance(base_norm, Mapping) else None,
                "candidate_scope": cand_norm.get("scope") if isinstance(cand_norm, Mapping) else None,
                "candidate_status": cand_norm.get("status") if isinstance(cand_norm, Mapping) else "incomplete_coverage",
                "changed_path_count": len(sample["changed_paths"]),
                "regressions": aud_row.get("regressions", []),
                "rollout_flags": (res.get("raw_rust_plan") or {}).get("rollout_flags"),
                "sample_id": sid,
            }
        )

    elapsed = time.monotonic() - t0
    corpus_audit = audit_corpus(sample_rows, offline_replay_seconds=elapsed)
    all_planned = all(item["candidate_status"] in ("ok", "rejected") for item in evaluated)
    return {
        "all_samples_planned": all_planned and rolling["incomplete_coverage_count"] == 0,
        "baseline_carrier": eff_baseline_carrier,
        "elapsed_seconds": round(elapsed, 6),
        "evaluated_count": len(evaluated),
        "incomplete_coverage_count": rolling["incomplete_coverage_count"],
        "obligation_audit": corpus_audit,
        "obligation_gate_passed": bool(corpus_audit.get("gate_passed") is True),
        "requested_count": count,
        "samples": evaluated,
        "schema_version": 1,
    }


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)

    p_diff = sub.add_parser("plan-diff", help="Run oasis7-ci plan on a live git diff.")
    p_diff.add_argument("--repo-root", type=Path, default=Path.cwd())
    p_diff.add_argument("--base-ref", default=None)
    p_diff.add_argument("--head-ref", default="HEAD")
    p_diff.add_argument("--tested-ref", default=None)
    p_diff.add_argument("--policy-ref", default=None)
    p_diff.add_argument("--profile", default="pr-fast")
    p_diff.add_argument("--include-projection", action="store_true")
    p_diff.add_argument("--output-selection", type=Path, default=None)
    p_diff.add_argument("--github-output", type=Path, default=None)
    p_diff.add_argument("--output", type=Path, default=None)

    p_roll = sub.add_parser("rolling-shadow", help="Run oasis7-ci plan across recent first-parent merged PRs.")
    p_roll.add_argument("--repo-root", type=Path, default=Path.cwd())
    p_roll.add_argument("--count", type=int, default=10)
    p_roll.add_argument("--baseline-carrier", choices=("rust-cli-v1", "python-v0", "auto"), default="rust-cli-v1")
    p_roll.add_argument("--output", type=Path, default=None)

    args = parser.parse_args(list(argv) if argv is not None else None)
    if args.command == "plan-diff":
        out = run_live_plan_for_diff(
            args.repo_root,
            base_ref=args.base_ref,
            head_ref=args.head_ref,
            tested_ref=args.tested_ref,
            policy_ref=args.policy_ref,
            profile=args.profile,
            include_selection_projection=args.include_projection,
            output_selection_path=args.output_selection,
            github_output_path=args.github_output,
        )
    else:
        out = run_rolling_shadow_plan_audit(
            args.repo_root,
            count=args.count,
            baseline_carrier=args.baseline_carrier,
        )

    encoded = json.dumps(out, sort_keys=True, indent=2) + "\n"
    if args.output is not None:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(encoded, encoding="utf-8")
    else:
        sys.stdout.write(encoded)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
