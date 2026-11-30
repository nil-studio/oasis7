"""Pure-stdlib Rust lexical scanner, module/include extractor, and three-valued cfg evaluator."""

from __future__ import annotations
import ast
from collections.abc import Mapping, Set as AbstractSet
from dataclasses import dataclass
import difflib
import hashlib
import json
import posixpath
import re
from typing import Literal
import unicodedata

_OPEN_TO_CLOSE = {"(": ")", "[": "]", "{": "}"}
_CLOSE_TO_OPEN = {v: k for k, v in _OPEN_TO_CLOSE.items()}
_IDENT_RE = re.compile(r"(?:r#)?[A-Za-z_][A-Za-z0-9_]*")


def _unquote_rust_string(token: str) -> str | None:
    if token.startswith(('b"', 'c"', 'br"', 'br#', 'cr"', 'cr#')):
        token = token[1:]
    if token.startswith("r"):
        idx = 1
        while idx < len(token) and token[idx] == "#":
            idx += 1
        if idx < len(token) and token[idx] == '"' and token.endswith('"' + "#" * (idx - 1)):
            return token[idx + 1 : len(token) - idx]
        return None
    if len(token) >= 2 and token[0] == '"' and token[-1] == '"':
        try:
            return ast.literal_eval(token)
        except (SyntaxError, ValueError):
            return token[1:-1]
    return None


def tokenize_rust_source(text: str) -> tuple[list[tuple[str, str, int]], dict[int, int]]:
    """Tokenize Rust source into (kind, value, line) tuples and matching delimiter map."""
    tokens: list[tuple[str, str, int]] = []
    closing: dict[int, int] = {}
    stack: list[tuple[str, int]] = []
    i, n, line = 0, len(text), 1
    while i < n:
        ch = text[i]
        if ch in " \t\r\n":
            line += ch == "\n"
            i += 1
            continue
        if ch == "/" and i + 1 < n and text[i + 1] == "/":
            nl = text.find("\n", i + 2)
            i = n if nl == -1 else nl
            continue
        if ch == "/" and i + 1 < n and text[i + 1] == "*":
            depth, i = 1, i + 2
            while i < n and depth > 0:
                if text[i] == "\n":
                    line += 1
                elif text[i : i + 2] == "/*":
                    depth += 1
                    i += 1
                elif text[i : i + 2] == "*/":
                    depth -= 1
                    i += 1
                i += 1
            continue
        raw_p = 1 if (ch == "r" and i + 1 < n and text[i + 1] in '"#') else (
            2 if (ch in "bc" and i + 2 < n and text[i + 1] == "r" and text[i + 2] in '"#') else 0)
        if raw_p:
            j = i + raw_p
            while j < n and text[j] == "#":
                j += 1
            if j < n and text[j] == '"':
                end_marker = '"' + "#" * (j - i - raw_p)
                end = text.find(end_marker, j + 1)
                raw_val = text[i:] if end == -1 else text[i : end + len(end_marker)]
                tokens.append(("string", raw_val, line))
                line += raw_val.count("\n")
                i = n if end == -1 else end + len(end_marker)
                continue
        if ch == '"' or (ch in "bc" and i + 1 < n and text[i + 1] == '"'):
            start, start_line, i = i, line, i + (1 if ch == '"' else 2)
            while i < n and text[i] != '"':
                if text[i] == "\\":
                    i += 1
                line += (i < n and text[i] == "\n")
                i += 1
            i = min(n, i + 1)
            tokens.append(("string", text[start:i], start_line))
            continue
        if ch == "'":
            if i + 2 < n and text[i + 1] == "\\" and text[i + 2] != "\n":
                end = text.find("'", i + 3)
                if end != -1 and end - i <= 12:
                    tokens.append(("char", text[i : end + 1], line))
                    i = end + 1
                    continue
            if i + 2 < n and text[i + 2] == "'" and text[i + 1] != "\n":
                tokens.append(("char", text[i : i + 3], line))
                i += 3
                continue
            m = _IDENT_RE.match(text, i + 1)
            if m:
                tokens.append(("lifetime", text[i : m.end()], line))
                i = m.end()
                continue
        m = _IDENT_RE.match(text, i)
        if m:
            tokens.append(("identifier", m.group(0), line))
            i = m.end()
            continue
        if ch in _OPEN_TO_CLOSE:
            stack.append((ch, len(tokens)))
            tokens.append(("delim", ch, line))
            i += 1
            continue
        if ch in _CLOSE_TO_OPEN:
            idx = len(tokens)
            tokens.append(("delim", ch, line))
            if stack and stack[-1][0] == _CLOSE_TO_OPEN[ch]:
                closing[stack.pop()[1]] = idx
            i += 1
            continue
        if text[i : i + 2] == "::":
            tokens.append(("punct", "::", line))
            i += 2
            continue
        tokens.append(("punct", ch, line))
        i += 1
    return tokens, closing


def _extract_out_dir_concat(inner: list[tuple[str, str, int]]) -> str | None:
    if len(inner) < 3 or inner[0][1] != "concat" or inner[1][1] != "!" or inner[2][1] not in ("(", "[", "{"):
        return None
    parts = [v for _, v, _ in inner[3:-1]]
    if "env" not in parts or '"OUT_DIR"' not in parts:
        return None
    literals = [_unquote_rust_string(v) for k, v, _ in inner[3:-1] if k == "string"]
    out_idx = next((idx for idx, val in enumerate(literals) if val == "OUT_DIR"), -1)
    suffix = [p for p in literals[out_idx + 1 :] if p is not None] if out_idx >= 0 else []
    return "".join(suffix) if suffix else None


def extract_source_inputs(text: str) -> tuple[list[dict], list[dict], bool]:
    """Extract mod declarations, include*! calls, and uncertain #[path] flags from Rust source."""
    tokens, closing = tokenize_rust_source(text)
    mods, includes, uncertain_paths, pending_path, i, n = [], [], False, None, 0, len(tokens)
    while i < n:
        kind, val, line = tokens[i]
        if val == "#" and i + 1 < n:
            open_idx = i + (2 if tokens[i + 1][1] == "!" else 1)
            if open_idx in closing and tokens[open_idx][1] == "[":
                end_idx = closing[open_idx]
                attr = tokens[open_idx + 1 : end_idx]
                if attr:
                    head = attr[0][1].removeprefix("r#")
                    if head == "path":
                        lit = (_unquote_rust_string(attr[2][1])
                               if len(attr) == 3 and attr[1][1] == "=" and attr[2][0] == "string" else None)
                        if lit is None:
                            uncertain_paths = True
                        else:
                            pending_path = lit
                    elif head == "cfg_attr" and any(t[0] == "identifier" and t[1].removeprefix("r#") == "path" for t in attr[1:]):
                        uncertain_paths = True
                i = end_idx + 1
                continue
        if kind == "identifier" and val == "mod" and i + 1 < n and tokens[i + 1][0] == "identifier":
            mod_name = tokens[i + 1][1].removeprefix("r#")
            nxt = tokens[i + 2][1] if i + 2 < n else ""
            if nxt in (";", "{"):
                if nxt == "{" and pending_path is not None:
                    uncertain_paths = True
                mods.append({"name": mod_name, "path": pending_path, "inline": nxt == "{", "line": line})
            pending_path = None
            i += 2
            continue
        if kind == "identifier" and val in ("include", "include_bytes", "include_str") and i + 2 < n and tokens[i + 1][1] == "!" and (i + 2) in closing:
            end_idx = closing[i + 2]
            inner = tokens[i + 3 : end_idx]
            lit = _unquote_rust_string(inner[0][1]) if len(inner) == 1 and inner[0][0] == "string" else None
            gen = None if lit is not None else _extract_out_dir_concat(inner)
            if lit is not None:
                includes.append({"macro": val, "kind": "literal", "path": lit, "line": line})
            elif gen is not None:
                includes.append({"macro": val, "kind": "generated", "path": gen, "line": line})
            else:
                includes.append({"macro": val, "kind": "unknown", "path": None, "line": line})
            i = end_idx + 1
            continue
        if val in (";", "{", "}"):
            pending_path = None
        i += 1
    return mods, includes, uncertain_paths


def _split_top_level_commas(tokens: list[tuple[str, str, int]]) -> list[list[tuple[str, str, int]]]:
    parts, cur, depth = [], [], 0
    for tok in tokens:
        depth += (tok[1] in "([{") - (tok[1] in ")]}")
        if tok[1] == "," and depth == 0:
            if cur:
                parts.append(cur)
                cur = []
            continue
        cur.append(tok)
    if cur:
        parts.append(cur)
    return parts


def eval_cfg_expr(
    expr_tokens: list[tuple[str, str, int]], *, target_archs: frozenset[str] = frozenset(),
    features: frozenset[str] = frozenset(), test: bool | None = None, extra_flags: frozenset[str] = frozenset(),
) -> bool | None:
    """Three-valued (True/False/None) evaluator for Rust cfg(...) predicate tokens."""
    if not expr_tokens:
        return None
    if len(expr_tokens) == 1 and expr_tokens[0][0] == "identifier":
        name = expr_tokens[0][1].removeprefix("r#")
        return test if name == "test" else (True if name in extra_flags else None)
    if len(expr_tokens) == 3 and expr_tokens[1][1] == "=" and expr_tokens[2][0] == "string":
        key, val = expr_tokens[0][1].removeprefix("r#"), _unquote_rust_string(expr_tokens[2][1])
        if val is None:
            return None
        if key == "feature":
            return val in features
        return (val in target_archs) if (key == "target_arch" and target_archs) else None
    if len(expr_tokens) >= 3 and expr_tokens[0][0] == "identifier" and expr_tokens[1][1] == "(" and expr_tokens[-1][1] == ")":
        op = expr_tokens[0][1].removeprefix("r#")
        vals = [eval_cfg_expr(a, target_archs=target_archs, features=features, test=test, extra_flags=extra_flags)
                for a in _split_top_level_commas(expr_tokens[2:-1])]
        if op == "not":
            return (not vals[0]) if len(vals) == 1 and vals[0] is not None else None
        if op == "all":
            return False if any(v is False for v in vals) else (True if all(v is True for v in vals) else None)
        if op == "any":
            return True if any(v is True for v in vals) else (False if all(v is False for v in vals) else None)
    return None


def classify_item_bodies(tokens: list[tuple[str, str, int]], closing: dict[int, int]) -> list[dict[str, object]]:
    """Classify struct/enum type_body and fn body token spans."""
    spans: list[dict[str, object]] = []
    i, n = 0, len(tokens)
    while i < n:
        kind, val, line = tokens[i]
        if kind == "identifier" and val in ("struct", "enum", "fn") and i + 1 < n and tokens[i + 1][0] == "identifier":
            j = i + 2
            while j < n and tokens[j][1] not in ("{", ";"):
                j = (closing[j] + 1) if (j in closing and tokens[j][1] in "([") else (j + 1)
            if j < n and tokens[j][1] == "{" and j in closing:
                spans.append({"kind": "body" if val == "fn" else "type_body", "item": val,
                              "name": tokens[i + 1][1].removeprefix("r#"), "start": j, "end": closing[j], "line": line})
                i = j + 1
                continue
        i += 1
    return spans


_WS_RE, _BSTEP_RE, _RAW_RE = re.compile(r"\s+"), re.compile(r"/\*|\*/"), re.compile(r'(?:br|cr|r)(#*)"')
_SBODY_RE, _FIDENT_RE = re.compile(r'(?:[^"\\]|\\.)*"', re.DOTALL), re.compile(r"(?:r#)?(?:[^\W\d]|_)\w*")
_SUF_RE, _NUM_RE = re.compile(r"(?:[^\W\d]|_)\w*"), re.compile(r"[0-9][0-9_]*(?:\.[0-9_]+)?(?:[eE][+-]?[0-9_]+)?")
_CHR_RE = re.compile(r"(?:b)?'(?:[^'\\\r\n]|\\(?:[nrt0\\'\"]|x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}))'")
_PSTR_RE, _PARG_RE = re.compile(r'(?:b|c)?"([^"\\\r\n]*)"'), re.compile(r'"([^"\\\r\n]*)"')
_CENV_RE = re.compile(r'concat!\(env!\("(CARGO_MANIFEST_DIR|OUT_DIR)",?\),"([^"\\\r\n]+)",?\)')


def rust_literal_path(v: str) -> str | None:
    p, r = re.fullmatch(r'"([^"\\]+)"', v), re.fullmatch(r'r(#+)"(.*)"\1', v)
    return v[2:-1] if (v.startswith('r"') and v.endswith('"')) else (p.group(1) if p else r.group(2) if r else None)


def scan_rust_source_inputs(source: str, return_tokens: bool = False, with_module_paths: bool = False, with_module_safety: bool = False):
    tokens: list[tuple[str, str, int]] = []
    pos, slen = 0, len(source)

    def add_lit(kind: str, s: int, e: int) -> int:
        if e < slen and (source[e] == "_" or source[e].isalpha() or not source[e].isascii()) and (m := _SUF_RE.match(source, e)):
            e = m.end()
            if e < slen and not source[e].isascii():
                while e < slen and ("_" + source[e]).isidentifier():
                    e += 1
            kind = "suffixed_literal"
        tokens.append((kind, source[s:e], s))
        return e

    while pos < slen:
        if ws := _WS_RE.match(source, pos):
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
                if (step := _BSTEP_RE.search(source, pos)) is None:
                    raise ValueError("unterminated Rust block comment")
                depth, pos = depth + (1 if step.group(0) == "/*" else -1), step.end()
        elif ch in ("r", "b", "c") and (raw := _RAW_RE.match(source, pos)):
            cd = '"' + raw.group(1)
            if (end := source.find(cd, raw.end())) < 0:
                raise ValueError("unterminated Rust raw string")
            pos = add_lit("string", start, end + len(cd))
        elif ch == '"' or (ch in ("b", "c") and pos + 1 < slen and source[pos + 1] == '"'):
            if (body := _SBODY_RE.match(source, (pos if ch == '"' else pos + 1) + 1)) is None:
                raise ValueError("unterminated Rust string")
            pos = add_lit("string", start, body.end())
        elif (ch == "'" or (ch == "b" and pos + 1 < slen and source[pos + 1] == "'")) and (cm := _CHR_RE.match(source, pos)):
            pos = add_lit("character", start, cm.end())
        elif "0" <= ch <= "9":
            pos = add_lit("number", start, _NUM_RE.match(source, pos).end())
        elif (ch == "_" or ("a" <= ch <= "z") or ("A" <= ch <= "Z") or not ch.isascii()) and (im := _FIDENT_RE.match(source, pos)):
            pos = im.end()
            if pos < slen and not source[pos].isascii():
                while pos < slen and ("_" + source[pos]).isidentifier():
                    pos += 1
            tokens.append(("identifier", source[start:pos], start))
        else:
            tokens.append(("punctuation", ch, pos)); pos += 1

    closing, stack, pairs = {}, [], {")": "(", "]": "[", "}": "{"}
    for idx, (kind, val, _) in enumerate(tokens):
        if kind == "punctuation" and val in ("(", "[", "{"):
            stack.append(idx)
        elif kind == "punctuation" and val in pairs:
            if not stack or tokens[stack[-1]][1] != pairs[val]:
                raise ValueError("unbalanced Rust token delimiters")
            closing[stack.pop()] = idx
    if stack:
        raise ValueError("unclosed Rust token delimiter")
    if return_tokens:
        return tokens, closing

    literals, lit_tokens, calls = [], [], []
    for idx, (kind, val, start) in enumerate(tokens):
        if kind == "string":
            prev = len(literals)
            if lm := _PSTR_RE.fullmatch(val):
                literals.append(lm.group(1))
            elif rm := _RAW_RE.match(val):
                literals.append(val[rm.end() : -(len(rm.group(1)) + 1)])
            if with_module_safety and len(literals) != prev:
                lit_tokens.append((idx, literals[-1]))
        name = val.removeprefix("r#")
        if kind != "identifier" or name not in ("include", "include_str", "include_bytes") or idx + 1 >= len(tokens) or tokens[idx + 1][1] != "!":
            continue
        end, cur, ns = closing.get(idx + 2), idx - 1, []
        call = {"macro": name, "kind": "unknown", "path": None, "line": source.count("\n", 0, start) + 1,
                "expression": source[start : tokens[end][2] + 1] if end is not None else val + "!"}
        while cur > 0 and tokens[cur - 1][1] == tokens[cur][1] == ":" and cur - 2 >= 0 and tokens[cur - 2][0] == "identifier":
            ns.append(tokens[cur - 2][1].removeprefix("r#")); cur -= 3
        if cur > 0 and tokens[cur - 1][1] == tokens[cur][1] == ":":
            cur -= 2
        qual = ((idx > 1 and tokens[idx - 2][1] == tokens[idx - 1][1] == ":" and ns not in (["std"], ["core"])) or (cur >= 0 and tokens[cur][1] == "$"))
        if end is not None and not qual:
            args = tokens[idx + 3 : end]
            args = args[:-1] if (args and args[-1][1] == ",") else args
            expr = "".join(t[1] for t in args)
            if len(args) == 1 and (pm := _PARG_RE.fullmatch(expr)):
                call.update(kind="literal", path=pm.group(1))
            elif cm := _CENV_RE.fullmatch(expr):
                call.update(kind="manifest" if cm.group(1) == "CARGO_MANIFEST_DIR" else "generated", path=cm.group(2))
        calls.append(call)
    if not with_module_paths:
        return literals, calls
    uncertain = False
    for idx, (_, tok, _) in enumerate(tokens[:-1]):
        if tok == "#" and idx + 1 in closing and tokens[idx + 1][1] == "[":
            vals = tuple(v.removeprefix("r#") if k == "identifier" else v for k, v, _ in tokens[idx + 2 : closing[idx + 1]])
            cur = closing[idx + 1] + 1
            while cur < len(tokens) and tokens[cur][1] not in ("mod", "{", "}", ";"):
                cur = closing[cur + 1] + 1 if (tokens[cur][1] == "#" and cur + 1 in closing) else cur + 1
            inl = bool(vals) and vals[0] == "path" and cur + 2 < len(tokens) and tokens[cur][1] == "mod" and tokens[cur + 2][1] == "{"
            uncertain |= bool(vals) and ((vals[0] == "path" and (len(vals) != 3 or vals[1] != "=" or rust_literal_path(vals[2]) is None)) or (vals[0] == "cfg_attr" and "path" in vals) or inl)
    if not with_module_safety:
        return literals, calls, uncertain
    m_ranges = [(s, e) for s, e in closing.items() if (s and tokens[s - 1][1] == "!") or (s > 1 and tokens[s - 2][1] == "!" and tokens[s - 1][0] == "identifier")]
    opaque = any(idx + 2 >= len(tokens) or tokens[idx + 1][0] != "identifier" or tokens[idx + 2][1] not in (";", "{") or any(s < idx < e for s, e in m_ranges) for idx, (k, t, _) in enumerate(tokens) if k == "identifier" and t == "mod")
    inc_set = {"include", "include_str", "include_bytes"}
    for idx, (kind, tok, _) in enumerate(tokens):
        if tok == "use":
            eu = next((j for j in range(idx + 1, len(tokens)) if tokens[j][1] == ";"), len(tokens))
            opaque |= any(v.removeprefix("r#") in inc_set for k, v, _ in tokens[idx + 1 : eu] if k == "identifier")
        opaque |= (kind == "identifier" and tok.removeprefix("r#") in inc_set and (idx + 1 >= len(tokens) or tokens[idx + 1][1] != "!") and any(s < idx < e for s, e in m_ranges)) or (tok == "$" and idx + 2 < len(tokens) and tokens[idx + 1][0] == "identifier" and tokens[idx + 2][1] == "!") or (kind == "identifier" and (tok == "macro" or (not tok.isascii() and unicodedata.normalize("NFC", tok) != tok)))
    data_lits = [lv for idx, lv in lit_tokens if not (idx >= 4 and idx + 1 < len(tokens) and [v for _, v, _ in tokens[idx - 4 : idx]] == ["#", "[", "path", "="] and tokens[idx + 1][1] == "]") and not (idx >= 3 and idx + 1 < len(tokens) and [v for _, v, _ in tokens[idx - 3 : idx]] == ["include", "!", "("] and tokens[idx + 1][1] in (",", ")"))]
    return literals, calls, uncertain, opaque, tuple(data_lits)


def make_bracket_ancestor_lookup(tokens: list[tuple[str, str, int]], closing: dict[int, int], cache: dict | None = None):
    """Build (and optionally cache by closing-dict identity) an O(depth) enclosing-delimiter lookup."""
    if cache is not None:
        cached = cache.get(id(closing))
        if cached is not None and cached[0] is closing:
            return cached[1]
    enclosing: list[int | None] = [None] * len(tokens)
    parent_map: dict[int, int | None] = {}
    stack: list[tuple[int, int]] = []
    for idx in range(len(tokens)):
        if stack and stack[-1][1] == idx:
            stack.pop()
        enclosing[idx] = stack[-1][0] if stack else None
        if idx in closing:
            parent_map[idx] = enclosing[idx]
            stack.append((idx, closing[idx]))

    def ancestors(idx: int) -> list[int]:
        res: list[int] = []
        cur = enclosing[idx] if 0 <= idx < len(enclosing) else None
        while cur is not None:
            res.append(cur)
            cur = parent_map[cur]
        return res

    if cache is not None:
        cache[id(closing)] = (closing, ancestors)
    return ancestors


def index_rust_lexical_scopes(tokens: list[tuple[str, str, int]], closing: dict[int, int], ancestors_of):
    """Index inline modules, qualified item/let/function owners, and macro token-tree spans."""
    modules = [
        (idx + 2, closing[idx + 2], tokens[idx + 1][1].removeprefix("r#"))
        for idx, (_, val, _) in enumerate(tokens[:-2])
        if val == "mod" and tokens[idx + 1][0] == "identifier" and tokens[idx + 2][1] == "{" and idx + 2 in closing
    ]
    module_braces = {start for start, _, _ in modules}

    def module_path(idx: int) -> tuple[str, ...]:
        return tuple(name for start, end, name in modules if start < idx < end)

    item_owners, occurrences, ordinary_context = {}, {}, set()
    item_kinds = {"fn", "mod", "struct", "enum", "trait", "type", "const", "static", "impl", "use"}
    for idx, (_, val, _) in enumerate(tokens[:-1]):
        if val not in item_kinds and not (val == "include" and tokens[idx + 1][1] == "!"):
            continue
        key = (val, "::".join((*module_path(idx), tokens[idx + 1][1].removeprefix("r#"))))
        occ = occurrences.get(key, 0)
        occurrences[key] = occ + 1
        item_owners[idx] = (*key, occ)
        if not any(b not in module_braces for b in ancestors_of(idx)):
            ordinary_context.add(item_owners[idx])

    function_bodies, function_starts, function_body_by_left = [], {}, {}
    for start, owner in item_owners.items():
        if owner[0] != "fn":
            continue
        cur = start + 2
        while cur < len(tokens) and tokens[cur][1] not in ("{", ";"):
            cur = (closing[cur] + 1) if (cur in closing and tokens[cur][1] in ("(", "[")) else (cur + 1)
        if cur in closing and tokens[cur][1] == "{":
            entry = (cur, closing[cur], owner)
            function_bodies.append(entry)
            function_body_by_left.setdefault(cur, entry)
            function_starts[cur] = start

    statement_owners, statement_occurrences, statement_context = {}, {}, {}
    for start, (_, val, _) in enumerate(tokens):
        if val != "let":
            continue
        ancs = ancestors_of(start)
        inner_left = next((b for b in ancs if b in function_body_by_left), None)
        if inner_left is None:
            continue
        left, right, fn_owner = function_body_by_left[inner_left]
        if any(right < closing[op] and tokens[op][1] == "{" and op not in module_braces for op in ancestors_of(left)):
            continue
        if any(left < op and closing[op] <= right and tokens[op][1] == "{" for op in ancs):
            continue
        end = start + 1
        while end < right and tokens[end][1] != ";":
            end = (closing[end] + 1) if end in closing else (end + 1)
        if end >= right:
            continue
        ident = hashlib.sha256(json.dumps([t for _, t, _ in tokens[start : end + 1]], ensure_ascii=True, separators=(",", ":")).encode()).hexdigest()
        s_key = (fn_owner, ident)
        s_occ = statement_occurrences.get(s_key, 0)
        statement_occurrences[s_key] = s_occ + 1
        statement_owners[start] = ("statement", f"{fn_owner[1]}#{fn_owner[2]}::let:{ident}", s_occ)
        if fn_owner in ordinary_context:
            statement_context[statement_owners[start]] = (fn_owner, function_starts[left], start)

    reverse_closing = {end: start for start, end in closing.items()}

    def declaration_start(start: int) -> int:
        while start:
            prev = tokens[start - 1][1]
            if prev in ("pub", "async", "const", "unsafe", "extern", "default"):
                start -= 1
            elif tokens[start - 1][0] == "string" and start > 1 and tokens[start - 2][1] == "extern":
                start -= 2
            elif prev in ("]", ")") and start - 1 in reverse_closing:
                op = reverse_closing[start - 1]
                if op == 0 or tokens[op - 1][1] != ("#" if prev == "]" else "pub"):
                    break
                start = op - 1
            else:
                break
        return start

    def direct_declaration(start: int) -> bool:
        return start == 0 or tokens[start - 1][1] in ("{", "}", ";")

    plain_impls, impl_occurrences = {}, {}
    for start, owner in item_owners.items():
        if owner[0] != "impl":
            continue
        end = start + 1
        while end < len(tokens) and tokens[end][1] not in ("{", ";"):
            end += 1
        hdr = tokens[start + 1 : end]
        if (not direct_declaration(declaration_start(start)) or end not in closing or tokens[end][1] != "{"
                or len(hdr) % 3 != 1 or any(k != "identifier" if off % 3 == 0 else v != ":" for off, (k, v, _) in enumerate(hdr))):
            continue
        ikey = (module_path(start), tuple(v for _, v, _ in tokens[declaration_start(start) : end]))
        iocc = impl_occurrences.get(ikey, 0)
        impl_occurrences[ikey] = iocc + 1
        plain_impls[end] = (ikey, iocc)

    stable_functions, fn_occurrences = {}, {}
    for left, right, _ in function_bodies:
        start = function_starts[left]
        parents = [op for op in ancestors_of(start) if right < closing[op] and op not in module_braces]
        if len(parents) > 1 or (parents and parents[0] not in plain_impls):
            continue
        dstart = declaration_start(start)
        mods_here = tuple(item_owners[op - 2] for op, stop, _ in modules if op < dstart < stop)
        ctx = (mods_here, plain_impls.get(parents[0]) if parents else None, tuple(v for _, v, _ in tokens[dstart:left]))
        focc = fn_occurrences.get(ctx, 0)
        fn_occurrences[ctx] = focc + 1
        fhash = hashlib.sha256(json.dumps((ctx, focc, [v for _, v, _ in tokens[left : right + 1]]), ensure_ascii=True, separators=(",", ":")).encode()).hexdigest()
        stable_functions[left] = (dstart, right, fhash)

    macro_ranges = [
        (op, stop) for op, stop in closing.items()
        if (op and tokens[op - 1][1] == "!") or (op > 1 and tokens[op - 2][1] == "!" and tokens[op - 1][0] == "identifier")
    ]
    macro_openings = {op for op, _ in macro_ranges}
    statement_context = {ow: ctx for ow, ctx in statement_context.items() if not any(b in macro_openings for b in ancestors_of(ctx[2]))}
    return {
        "modules": modules, "module_braces": module_braces, "module_path": module_path,
        "item_owners": item_owners, "ordinary_context": ordinary_context,
        "function_bodies": function_bodies, "function_starts": function_starts, "function_body_by_left": function_body_by_left,
        "statement_owners": statement_owners, "statement_context": statement_context,
        "declaration_start": declaration_start, "direct_declaration": direct_declaration,
        "stable_functions": stable_functions, "macro_ranges": macro_ranges, "macro_openings": macro_openings,
    }


@dataclass(frozen=True)
class DarkSliceProofResult:
    tier: Literal["D1", "D2", "fallback"]
    owner_packages: tuple[str, ...]
    dark_module_filters: dict[str, tuple[str, ...]]
    added_test_targets: dict[str, tuple[str, ...]]
    expect_nonempty_lib_tests: dict[str, bool]
    fallback_reason: str | None = None


_GLOBAL_SIDE_EFFECT_ATTRS = frozenset({
    "macro_export", "no_mangle", "export_name", "link_section", "used", "global_allocator", "panic_handler",
})
_MANIFEST_OR_BUILD_NAMES = frozenset({"Cargo.toml", "Cargo.lock", "build.rs"})


def _dark_fallback(reason: str, owner_packages: tuple[str, ...] = ()) -> DarkSliceProofResult:
    return DarkSliceProofResult("fallback", tuple(sorted(owner_packages)), {}, {}, {}, reason)


def _normalize_rel_path(path: str) -> str | None:
    if not path or path.startswith("/") or "\\" in path:
        return None
    norm = posixpath.normpath(path)
    return None if (norm in (".", "..") or norm.startswith("../") or norm.startswith("/")) else norm


def _rebuild_closing(tokens: list[tuple[str, str, int]]) -> dict[int, int]:
    closing, stack = {}, []
    for idx, (_, val, _) in enumerate(tokens):
        if val in _OPEN_TO_CLOSE:
            stack.append((val, idx))
        elif val in _CLOSE_TO_OPEN and stack and stack[-1][0] == _CLOSE_TO_OPEN[val]:
            closing[stack.pop()[1]] = idx
    return closing


def _cfg_expr_implies_test(expr: list[tuple[str, str, int]]) -> bool:
    if not expr:
        return False
    if len(expr) == 1 and expr[0][0] == "identifier":
        return expr[0][1].removeprefix("r#") == "test"
    if len(expr) >= 3 and expr[0][0] == "identifier" and expr[1][1] == "(" and expr[-1][1] == ")":
        op = expr[0][1].removeprefix("r#")
        args = _split_top_level_commas(expr[2:-1])
        if op == "all":
            return any(_cfg_expr_implies_test(a) for a in args)
        if op == "any":
            return bool(args) and all(_cfg_expr_implies_test(a) for a in args)
    return False


def _is_pure_cfg_test_attr(attr_tokens: list[tuple[str, str, int]]) -> bool:
    if len(attr_tokens) < 4 or attr_tokens[0][0] != "identifier" or attr_tokens[0][1].removeprefix("r#") != "cfg" or attr_tokens[1][1] != "(" or attr_tokens[-1][1] != ")":
        return False
    return _cfg_expr_implies_test(attr_tokens[2:-1])


def _strip_cfg_test_items(tokens: list[tuple[str, str, int]], closing: dict[int, int]):
    live, test_spans, mod_stack, i, n = [], [], [], 0, len(tokens)
    while i < n:
        while mod_stack and i >= mod_stack[-1][0]:
            mod_stack.pop()
        if tokens[i][1] == "#" and i + 1 < n and tokens[i + 1][1] == "[" and (i + 1) in closing:
            chain_start, is_test_only = i, False
            while i < n and tokens[i][1] == "#" and i + 1 < n and tokens[i + 1][1] == "[" and (i + 1) in closing:
                end_attr = closing[i + 1]
                is_test_only |= _is_pure_cfg_test_attr(tokens[i + 2 : end_attr])
                i = end_attr + 1
            if is_test_only:
                j, item_end = i, n - 1
                while j < n:
                    if j in closing and tokens[j][1] in ("(", "["):
                        j = closing[j] + 1
                    elif j in closing and tokens[j][1] == "{":
                        item_end = closing[j]; break
                    elif tokens[j][1] == ";":
                        item_end = j; break
                    else:
                        j += 1
                test_spans.append((chain_start, item_end, tuple(name for _, name in mod_stack)))
                i = item_end + 1
                continue
            live.extend(tokens[chain_start:i])
            continue
        if tokens[i][0] == "identifier" and tokens[i][1] == "mod" and i + 2 < n and tokens[i + 1][0] == "identifier" and tokens[i + 2][1] == "{" and (i + 2) in closing:
            mod_stack.append((closing[i + 2], tokens[i + 1][1].removeprefix("r#")))
            live.extend(tokens[i : i + 3]); i += 3
            continue
        live.append(tokens[i]); i += 1
    return live, _rebuild_closing(live), test_spans


def _attr_head_names(attr_tokens: list[tuple[str, str, int]], *, recurse_cfg_attr: bool = False) -> set[str]:
    names, idx, parts = set(), 0, []
    while idx < len(attr_tokens) and attr_tokens[idx][0] == "identifier":
        parts.append(attr_tokens[idx][1].removeprefix("r#"))
        idx += 1
        if idx < len(attr_tokens) and attr_tokens[idx][1] == "::":
            idx += 1
        else:
            break
    if parts:
        head = parts[-1]
        names.add(head)
        if head == "unsafe" and idx < len(attr_tokens) and attr_tokens[idx][1] == "(" and attr_tokens[-1][1] == ")":
            names.update(_attr_head_names(attr_tokens[idx + 1 : -1], recurse_cfg_attr=recurse_cfg_attr))
        elif recurse_cfg_attr and head == "cfg_attr" and idx < len(attr_tokens) and attr_tokens[idx][1] == "(" and attr_tokens[-1][1] == ")":
            for nested in _split_top_level_commas(attr_tokens[idx + 1 : -1])[1:]:
                names.update(_attr_head_names(nested, recurse_cfg_attr=True))
    return names


def _has_global_side_effects(tokens: list[tuple[str, str, int]], closing: dict[int, int]) -> bool:
    i, n = 0, len(tokens)
    while i < n:
        kind, val, _ = tokens[i]
        if val == "#" and i + 1 < n:
            open_idx = i + (2 if tokens[i + 1][1] == "!" else 1)
            if open_idx in closing and tokens[open_idx][1] == "[":
                if _attr_head_names(tokens[open_idx + 1 : closing[open_idx]], recurse_cfg_attr=True) & _GLOBAL_SIDE_EFFECT_ATTRS:
                    return True
                i = closing[open_idx] + 1; continue
        if kind == "identifier" and val == "extern" and i + 2 < n and tokens[i + 1][0] == "string" and tokens[i + 2][1] == "fn":
            return True
        i += 1
    return False


def _consume_visibility(tokens: list[tuple[str, str, int]], closing: dict[int, int], idx: int) -> tuple[str, int]:
    if idx < len(tokens) and tokens[idx][0] == "identifier" and tokens[idx][1] == "pub":
        if idx + 1 < len(tokens) and tokens[idx + 1][1] == "(" and (idx + 1) in closing:
            return "restricted", closing[idx + 1] + 1
        return "public", idx + 1
    return "private", idx


def _parse_top_level_dark_insertions(
    ins_tokens: list[tuple[str, str, int]], file_rel: str, inline_mod_path: tuple[str, ...],
    added_src_files: AbstractSet[str], allow_d2: bool,
) -> Literal["D1", "D2", "fallback"]:
    if not ins_tokens:
        return "D1"
    closing, tier, i, n = _rebuild_closing(ins_tokens), "D1", 0, len(ins_tokens)
    base_dir = posixpath.dirname(file_rel) if (file_rel.endswith("/lib.rs") or file_rel.endswith("/mod.rs")) else file_rel[:-3]
    if inline_mod_path:
        base_dir = posixpath.join(base_dir, *inline_mod_path)
    while i < n:
        while i < n and ins_tokens[i][1] == "#" and i + 1 < n and ins_tokens[i + 1][1] == "[" and (i + 1) in closing:
            attr = ins_tokens[i + 2 : closing[i + 1]]
            names = _attr_head_names(attr, recurse_cfg_attr=True)
            if (names & _GLOBAL_SIDE_EFFECT_ATTRS) or "path" in names:
                return "fallback"
            i = closing[i + 1] + 1
        vis, i = _consume_visibility(ins_tokens, closing, i)
        if i >= n or ins_tokens[i][0] != "identifier":
            return "fallback"
        kw = ins_tokens[i][1]
        if kw == "mod":
            if i + 2 >= n or ins_tokens[i + 1][0] != "identifier" or ins_tokens[i + 2][1] != ";":
                return "fallback"
            mod_name = ins_tokens[i + 1][1].removeprefix("r#")
            if posixpath.join(base_dir, f"{mod_name}.rs") not in added_src_files and posixpath.join(base_dir, mod_name, "mod.rs") not in added_src_files:
                return "fallback"
            if vis == "public":
                if not allow_d2:
                    return "fallback"
                tier = "D2"
            i += 3; continue
        if kw in ("struct", "enum", "type") and i + 1 < n and ins_tokens[i + 1][0] == "identifier":
            if not allow_d2:
                return "fallback"
            tier, j, ended = "D2", i + 2, False
            while j < n:
                if j in closing and ins_tokens[j][1] in ("(", "["):
                    j = closing[j] + 1
                elif j in closing and ins_tokens[j][1] == "{":
                    i, ended = closing[j] + 1, True; break
                elif ins_tokens[j][1] == ";":
                    i, ended = j + 1, True; break
                else:
                    j += 1
            if not ended:
                return "fallback"
            continue
        return "fallback"
    return tier


def _collect_defined_types_and_traits(tokens: list[tuple[str, str, int]]) -> tuple[set[str], set[str]]:
    dts, dtrs = set(), set()
    for i in range(len(tokens) - 1):
        if tokens[i][0] == "identifier" and tokens[i + 1][0] == "identifier":
            name = tokens[i + 1][1].removeprefix("r#")
            if tokens[i][1] in ("struct", "enum", "union"):
                dts.add(name)
            elif tokens[i][1] == "trait":
                dtrs.add(name)
    return dts, dtrs


def _extract_primary_type_ident(seg: list[tuple[str, str, int]]) -> str | None:
    i, n = 0, len(seg)
    while i < n and (seg[i][0] == "lifetime" or seg[i][1] in ("!", "&", "*", "mut", "const", "dyn")):
        i += 1
    if i >= n or seg[i][0] != "identifier":
        return None
    last = seg[i][1].removeprefix("r#")
    i += 1
    while i + 1 < n and seg[i][1] == "::" and seg[i + 1][0] == "identifier":
        last = seg[i + 1][1].removeprefix("r#"); i += 2
    return last


def _check_impl_coherence(tokens: list[tuple[str, str, int]], closing: dict[int, int], defined_types: AbstractSet[str], defined_traits: AbstractSet[str]) -> bool:
    i, n = 0, len(tokens)
    while i < n:
        if tokens[i][0] == "identifier" and tokens[i][1] == "impl" and (i == 0 or tokens[i - 1][1] in ("{", "}", ";", "]", "unsafe")):
            j, brace_idx = i + 1, None
            while j < n:
                if j in closing and tokens[j][1] in ("(", "["):
                    j = closing[j] + 1
                elif tokens[j][1] == "{" and j in closing:
                    brace_idx = j; break
                elif tokens[j][1] == ";":
                    break
                else:
                    j += 1
            if brace_idx is not None:
                header, h_idx = tokens[i + 1 : brace_idx], 0
                if h_idx < len(header) and header[h_idx][1] == "<":
                    depth, h_idx = 1, h_idx + 1
                    while h_idx < len(header) and depth > 0:
                        depth += (header[h_idx][1] == "<") - (header[h_idx][1] == ">"); h_idx += 1
                body_hdr, depth, for_idx = header[h_idx:], 0, None
                for k_idx, (tk, tv, _) in enumerate(body_hdr):
                    depth += (tv in "<([") - (tv in ">)]")
                    if depth == 0 and tk == "identifier" and tv == "where":
                        body_hdr = body_hdr[:k_idx]; break
                    if depth == 0 and tk == "identifier" and tv == "for" and for_idx is None:
                        for_idx = k_idx
                if for_idx is not None:
                    if _extract_primary_type_ident(body_hdr[:for_idx]) not in defined_traits and _extract_primary_type_ident(body_hdr[for_idx + 1 :]) not in defined_types:
                        return False
                elif _extract_primary_type_ident(body_hdr) not in defined_types:
                    return False
                i = brace_idx + 1; continue
        i += 1
    return True


def _has_runnable_test_attr(tokens: list[tuple[str, str, int]], closing: dict[int, int]) -> bool:
    i, n = 0, len(tokens)
    while i < n:
        if tokens[i][1] == "#" and i + 1 < n and tokens[i + 1][1] == "[" and (i + 1) in closing:
            has_test = has_ignore = False
            while i < n and tokens[i][1] == "#" and i + 1 < n and tokens[i + 1][1] == "[" and (i + 1) in closing:
                names = _attr_head_names(tokens[i + 2 : closing[i + 1]])
                has_test |= "test" in names
                has_ignore |= "ignore" in names
                i = closing[i + 1] + 1
            if has_test and not has_ignore:
                return True
            continue
        i += 1
    return False


def _module_path_from_src_rel(crate_rel: str) -> str:
    rel = crate_rel.removeprefix("src/").removesuffix(".rs")
    return "" if rel == "lib" else (rel[:-4] if rel.endswith("/mod") else rel).replace("/", "::")


def _extract_test_span_filter_prefix(file_mod: str, span_tokens: list[tuple[str, str, int]]) -> str | None:
    closing, i, n = _rebuild_closing(span_tokens), 0, len(span_tokens)
    while i < n and span_tokens[i][1] == "#" and i + 1 < n and span_tokens[i + 1][1] == "[" and (i + 1) in closing:
        i = closing[i + 1] + 1
    _, i = _consume_visibility(span_tokens, closing, i)
    if i + 1 < n and span_tokens[i][0] == "identifier" and span_tokens[i + 1][0] == "identifier":
        kw, name = span_tokens[i][1], span_tokens[i + 1][1].removeprefix("r#")
        if kw == "mod":
            return f"{file_mod}::{name}::" if file_mod else f"{name}::"
        if kw == "fn":
            return f"{file_mod}::{name}" if file_mod else name
    return f"{file_mod}::" if file_mod else None


def _collapse_module_prefixes(prefixes: set[str]) -> tuple[str, ...]:
    kept: list[str] = []
    for pref in sorted(prefixes):
        if not any(existing.endswith("::") and pref.startswith(existing) for existing in kept):
            kept.append(pref)
    return tuple(kept)


def _split_top_level_items(tokens: list[tuple[str, str, int]], closing: dict[int, int]) -> list[list[tuple[str, str, int]]]:
    items, i, n = [], 0, len(tokens)
    while i < n:
        start = i
        while i < n and tokens[i][1] == "#" and i + 1 < n and tokens[i + 1][1] in ("[", "!"):
            open_idx = i + (2 if tokens[i + 1][1] == "!" else 1)
            if open_idx in closing and tokens[open_idx][1] == "[":
                i = closing[open_idx] + 1; continue
            break
        while i < n:
            if i in closing and tokens[i][1] in ("(", "["):
                i = closing[i] + 1
            elif i in closing and tokens[i][1] == "{":
                i = closing[i] + 1; break
            elif tokens[i][1] == ";":
                i += 1; break
            else:
                i += 1
        items.append(tokens[start:i])
    return items


def _item_header_and_brace(item: list[tuple[str, str, int]]) -> tuple[str | None, str | None, int | None]:
    closing, i, n = _rebuild_closing(item), 0, len(item)
    while i < n and item[i][1] == "#" and i + 1 < n and item[i + 1][1] == "[" and (i + 1) in closing:
        i = closing[i + 1] + 1
    _, i = _consume_visibility(item, closing, i)
    if i + 1 >= n or item[i][0] != "identifier" or item[i + 1][0] != "identifier":
        return None, None, None
    kw, name = item[i][1], item[i + 1][1].removeprefix("r#")
    if kw not in ("struct", "mod"):
        return kw, name, None
    j = i + 2
    while j < n and item[j][1] not in ("{", ";"):
        j = (closing[j] + 1) if (j in closing and item[j][1] in ("(", "[")) else (j + 1)
    return (kw, name, j) if (j < n and item[j][1] == "{" and closing.get(j) == n - 1) else (kw, name, None)


def _diff_module_items(
    base_tokens: list[tuple[str, str, int]], base_closing: dict[int, int],
    head_tokens: list[tuple[str, str, int]], head_closing: dict[int, int], *,
    rel_path: str, inline_mod_path: tuple[str, ...], added_src_files: AbstractSet[str],
    allow_d2: bool, extra_defined_types: set[str],
) -> Literal["D1", "D2", "fallback"]:
    b_items, h_items = _split_top_level_items(base_tokens, base_closing), _split_top_level_items(head_tokens, head_closing)
    b_sigs = [tuple((k, v) for k, v, _ in it) for it in b_items]
    h_sigs = [tuple((k, v) for k, v, _ in it) for it in h_items]
    if b_sigs == h_sigs:
        return "D1"
    tier: Literal["D1", "D2"] = "D1"

    def accept_inserted(items: list[list[tuple[str, str, int]]]) -> bool:
        nonlocal tier
        for h_item in items:
            ins_tier = _parse_top_level_dark_insertions(h_item, rel_path, inline_mod_path, added_src_files, allow_d2)
            if ins_tier == "fallback":
                return False
            if ins_tier == "D2":
                tier = "D2"
                extra_defined_types.update(_collect_defined_types_and_traits(h_item)[0])
        return True

    for tag, i1, i2, j1, j2 in difflib.SequenceMatcher(None, b_sigs, h_sigs, autojunk=False).get_opcodes():
        if tag == "equal":
            continue
        if tag == "delete" or (tag == "insert" and not accept_inserted(h_items[j1:j2])):
            return "fallback"
        if tag == "insert":
            continue
        h_chunk, h_cursor = h_items[j1:j2], 0
        for b_item in b_items[i1:i2]:
            b_kw, b_name, b_brace = _item_header_and_brace(b_item)
            if b_kw != "mod" or b_brace is None:
                return "fallback"
            match_idx = next((k for k in range(h_cursor, len(h_chunk)) if _item_header_and_brace(h_chunk[k])[:2] == (b_kw, b_name) and _item_header_and_brace(h_chunk[k])[2] is not None), None)
            if match_idx is None or not accept_inserted(h_chunk[h_cursor:match_idx]):
                return "fallback"
            h_item = h_chunk[match_idx]
            h_brace = _item_header_and_brace(h_item)[2]
            assert h_brace is not None
            if [(k, v) for k, v, _ in b_item[:b_brace]] != [(k, v) for k, v, _ in h_item[:h_brace]]:
                return "fallback"
            b_inner, h_inner = b_item[b_brace + 1 : -1], h_item[h_brace + 1 : -1]
            sub = _diff_module_items(b_inner, _rebuild_closing(b_inner), h_inner, _rebuild_closing(h_inner), rel_path=rel_path, inline_mod_path=(*inline_mod_path, b_name), added_src_files=added_src_files, allow_d2=allow_d2, extra_defined_types=extra_defined_types)
            if sub == "fallback":
                return "fallback"
            if sub == "D2":
                tier = "D2"
            h_cursor = match_idx + 1
        if not accept_inserted(h_chunk[h_cursor:]):
            return "fallback"
    return tier


def prove_dark_slice_isolation(
    *, changed_files: Mapping[str, tuple[str | None, str | None]], package_roots: Mapping[str, str],
    forbidden_paths: AbstractSet[str], max_owner_packages: int = 3,
    proc_macro_packages: AbstractSet[str] = frozenset(), allow_d2_public_additive: bool = True,
) -> DarkSliceProofResult:
    """Prove whether a candidate diff is an isolated Dark slice (D1 / D2) or must fail-closed."""
    if not changed_files or max_owner_packages < 1:
        return _dark_fallback("manifest_or_control_path_changed")
    norm_forbidden = {p for raw in forbidden_paths if (p := _normalize_rel_path(raw)) is not None}
    norm_roots = sorted(((pkg, r.strip("/")) for pkg, r in package_roots.items()), key=lambda it: (-len(it[1]), it[0]))

    def owner_of(rel_path: str) -> tuple[str, str] | None:
        for pkg, root in norm_roots:
            if not root:
                return pkg, rel_path
            if rel_path.startswith(root + "/"):
                return pkg, rel_path[len(root) + 1 :]
        return None

    # Step 1: Path and manifest gate
    parsed_files, owners, added_src_by_pkg, added_tests_by_pkg = {}, set(), {}, {}
    for raw_path, (base_text, head_text) in changed_files.items():
        rel_path = _normalize_rel_path(raw_path)
        if rel_path is None or rel_path in norm_forbidden or posixpath.basename(rel_path) in _MANIFEST_OR_BUILD_NAMES or not rel_path.endswith(".rs"):
            return _dark_fallback("manifest_or_control_path_changed")
        matched = owner_of(rel_path)
        if matched is None or matched[0] in proc_macro_packages or matched[1] == "src/main.rs" or matched[1].startswith("src/bin/") or not (matched[1].startswith("src/") or matched[1].startswith("tests/")) or (base_text is None and head_text is None):
            return _dark_fallback("manifest_or_control_path_changed")
        owners.add(matched[0])
        parsed_files[rel_path] = (matched[0], matched[1], base_text, head_text)
    owner_packages = tuple(sorted(owners))
    if not (1 <= len(owner_packages) <= max_owner_packages):
        return _dark_fallback("manifest_or_control_path_changed", owner_packages)
    for rel_path, (pkg, crate_rel, base_text, head_text) in parsed_files.items():
        if head_text is None:
            return _dark_fallback("existing_live_item_modified", owner_packages)
        if crate_rel.startswith("tests/"):
            sub = crate_rel.removeprefix("tests/")
            if "/" in sub:
                return _dark_fallback("uncertain_module_or_include", owner_packages)
            added_tests_by_pkg.setdefault(pkg, set()).add(sub.removesuffix(".rs"))
        elif base_text is None:
            added_src_by_pkg.setdefault(pkg, set()).add(rel_path)

    # Step 2: Module path determinism gate
    tokenized_head, tokenized_base = {}, {}
    for rel_path, (pkg, _, base_text, head_text) in parsed_files.items():
        try:
            scan_rust_source_inputs(head_text, return_tokens=True)
            if base_text is not None:
                scan_rust_source_inputs(base_text, return_tokens=True)
        except ValueError:
            return _dark_fallback("uncertain_module_or_include", owner_packages)
        head_mods, head_includes, head_uncertain = extract_source_inputs(head_text)
        if head_uncertain:
            return _dark_fallback("uncertain_module_or_include", owner_packages)
        file_dir, pkg_added = posixpath.dirname(rel_path), added_src_by_pkg.get(pkg, set())
        if base_text is None:
            if any((_normalize_rel_path(posixpath.join(file_dir, m["path"])) not in pkg_added) for m in head_mods if m["path"] is not None):
                return _dark_fallback("uncertain_module_or_include", owner_packages)
            if any(c["kind"] in ("generated", "unknown") or c["path"] is None or (_normalize_rel_path(posixpath.join(file_dir, c["path"])) not in pkg_added) for c in head_includes):
                return _dark_fallback("uncertain_module_or_include", owner_packages)
        else:
            base_mods, base_includes, base_uncertain = extract_source_inputs(base_text)
            if base_uncertain:
                return _dark_fallback("uncertain_module_or_include", owner_packages)
            base_path_mods = {(m["name"], m["path"]) for m in base_mods if m["path"] is not None}
            if any(m["path"] is not None and (m["name"], m["path"]) not in base_path_mods for m in head_mods):
                return _dark_fallback("uncertain_module_or_include", owner_packages)
            base_inc_sigs = {(c["macro"], c["kind"], c["path"]) for c in base_includes}
            if any(c["kind"] in ("generated", "unknown") or c["path"] is None or ((c["macro"], c["kind"], c["path"]) not in base_inc_sigs and _normalize_rel_path(posixpath.join(file_dir, c["path"])) not in pkg_added) for c in head_includes):
                return _dark_fallback("uncertain_module_or_include", owner_packages)
            tokenized_base[rel_path] = tokenize_rust_source(base_text)
        tokenized_head[rel_path] = tokenize_rust_source(head_text)

    # Step 3: Existing .rs file incremental classification
    overall_tier: Literal["D1", "D2"] = "D1"
    changed_test_spans_by_file, extra_defined_types_by_pkg = {}, {}
    for rel_path, (pkg, crate_rel, base_text, _) in parsed_files.items():
        if base_text is None or crate_rel.startswith("tests/"):
            continue
        b_toks, b_close = tokenized_base[rel_path]
        h_toks, h_close = tokenized_head[rel_path]
        b_live, b_live_close, b_test_spans = _strip_cfg_test_items(b_toks, b_close)
        h_live, h_live_close, h_test_spans = _strip_cfg_test_items(h_toks, h_close)
        base_test_sigs = {(encl, tuple((k, v) for k, v, _ in b_toks[s : e + 1])) for s, e, encl in b_test_spans}
        for s, e, encl in h_test_spans:
            if (encl, tuple((k, v) for k, v, _ in h_toks[s : e + 1])) not in base_test_sigs:
                changed_test_spans_by_file.setdefault(rel_path, []).append((encl, h_toks[s : e + 1]))
        file_tier = _diff_module_items(b_live, b_live_close, h_live, h_live_close, rel_path=rel_path, inline_mod_path=(), added_src_files=added_src_by_pkg.get(pkg, set()), allow_d2=allow_d2_public_additive, extra_defined_types=extra_defined_types_by_pkg.setdefault(pkg, set()))
        if file_tier == "fallback":
            return _dark_fallback("existing_live_item_modified", owner_packages)
        if file_tier == "D2":
            overall_tier = "D2"

    # Step 4: Added dark module global side-effect & Coherence gate
    defined_types_by_pkg = {pkg: set(extra_defined_types_by_pkg.get(pkg, set())) for pkg in owner_packages}
    defined_traits_by_pkg = {pkg: set() for pkg in owner_packages}
    added_live_by_pkg: dict[str, list[tuple[list[tuple[str, str, int]], dict[int, int]]]] = {pkg: [] for pkg in owner_packages}
    for rel_path, (pkg, crate_rel, base_text, _) in parsed_files.items():
        if base_text is not None and not crate_rel.startswith("tests/"):
            continue
        h_toks, h_close = tokenized_head[rel_path]
        if _has_global_side_effects(h_toks, h_close):
            return _dark_fallback("global_symbol_or_macro_export", owner_packages)
        if base_text is None and crate_rel.startswith("src/"):
            h_live, h_live_close, _ = _strip_cfg_test_items(h_toks, h_close)
            dt, dtr = _collect_defined_types_and_traits(h_live)
            defined_types_by_pkg[pkg].update(dt)
            defined_traits_by_pkg[pkg].update(dtr)
            added_live_by_pkg[pkg].append((h_live, h_live_close))
    for pkg in owner_packages:
        if any(not _check_impl_coherence(hl, hc, defined_types_by_pkg[pkg], defined_traits_by_pkg[pkg]) for hl, hc in added_live_by_pkg[pkg]):
            return _dark_fallback("external_trait_coherence_risk", owner_packages)

    # Step 5: Unit test filter prefix derivation & non-empty assertion flag
    dark_module_filters, expect_nonempty_lib_tests, added_test_targets = {}, {}, {}
    for pkg in owner_packages:
        prefixes, has_tests = set(), False
        for rel_path, (f_pkg, crate_rel, base_text, _) in parsed_files.items():
            if f_pkg != pkg or not crate_rel.startswith("src/"):
                continue
            file_mod = _module_path_from_src_rel(crate_rel)
            if base_text is None:
                if file_mod:
                    prefixes.add(f"{file_mod}::")
                has_tests |= _has_runnable_test_attr(*tokenized_head[rel_path])
            else:
                for encl, span_toks in changed_test_spans_by_file.get(rel_path, ()):
                    full_mod = "::".join(p for p in (file_mod, *encl) if p)
                    if pref := _extract_test_span_filter_prefix(full_mod, span_toks):
                        prefixes.add(pref)
                    has_tests |= _has_runnable_test_attr(span_toks, _rebuild_closing(span_toks))
        if prefixes:
            dark_module_filters[pkg] = _collapse_module_prefixes(prefixes)
        expect_nonempty_lib_tests[pkg] = has_tests
        if added_tests_by_pkg.get(pkg):
            added_test_targets[pkg] = tuple(sorted(added_tests_by_pkg[pkg]))

    return DarkSliceProofResult(overall_tier, owner_packages, dark_module_filters, added_test_targets, expect_nonempty_lib_tests, None)

# This parser is deliberately a lower bound on provable Rust topology. It does
# not expand macros or choose a cfg universe. A token outside a candidate is
# evidence against isolation, not a name-resolution query.
_GRAPH_ATTRS = frozenset({
    "allow", "warn", "deny", "forbid", "expect", "cfg", "doc", "inline",
    "cold", "must_use", "deprecated", "repr", "test", "ignore", "should_panic",
    "non_exhaustive", "track_caller", "automatically_derived",
})
_GRAPH_DERIVES = frozenset({
    "Clone", "Copy", "Debug", "Default", "Eq", "Hash", "Ord",
    "PartialEq", "PartialOrd",
})
_GRAPH_BUILTIN_MACROS = frozenset({
    "assert", "assert_eq", "assert_ne", "cfg", "column", "compile_error",
    "concat", "debug_assert", "debug_assert_eq", "debug_assert_ne", "dbg",
    "env", "file", "format", "format_args", "line", "matches", "module_path",
    "option_env", "panic", "print", "println", "eprint", "eprintln",
    "stringify", "todo", "unimplemented", "unreachable", "vec", "write", "writeln",
})


@dataclass(frozen=True)
class _ModuleTreeNode:
    file: str
    declaration: tuple[str, int] | None
    restricted: bool
    tokens: tuple[tuple[str, str, int], ...]


@dataclass(frozen=True)
class CrateModuleGraph:
    """Deterministic module tree for one Cargo target in a fixed source snapshot.

    Paths are canonical and relative to the crate. A physical Rust file may
    only be mounted once in the target; every apparent 'mod' must be accounted
    for. The caller must supply the complete snapshot and validate the Cargo
    targets and any non-Rust build inputs before relying on a proof.
    """

    modules: Mapping[tuple[str, ...], _ModuleTreeNode]
    files: Mapping[str, tuple[str, ...]]

    @classmethod
    def from_sources(cls, sources: Mapping[str, str], entry: str = "src/lib.rs") -> "CrateModuleGraph":
        modules: dict[tuple[str, ...], _ModuleTreeNode] = {}
        files: dict[str, tuple[str, ...]] = {}
        if any(p != _normalize_rel_path(p) or not p.endswith(".rs") for p in sources):
            raise ValueError("noncanonical Rust source path")

        def visit_file(file, mod, directory, declaration, restricted):
            if file in files or file not in sources:
                raise ValueError("missing, cyclic, or aliased module file")
            files[file] = mod
            tokens, _ = scan_rust_source_inputs(sources[file], return_tokens=True)
            # Exact comparison of Rust identifiers is not enough for NFC
            # aliases. Reject such lexemes instead of carrying hidden aliasing.
            if any(k == "identifier" and unicodedata.normalize("NFC", v) != v for k, v, _ in tokens):
                raise ValueError("nonnormalized Rust identifier")
            visit_items(file, mod, tokens, directory, posixpath.dirname(file), declaration, restricted)

        def visit_items(file, mod, tokens, directory, path_directory, declaration, restricted):
            if mod in modules:
                raise ValueError("duplicate module under cfg or ambiguous attachment")
            closing, retained, cursor = _rebuild_closing(tokens), [], 0
            while cursor + 2 < len(tokens) and [v for _, v, _ in tokens[cursor:cursor + 3]] == ["#", "!", "["]:
                end = closing[cursor + 2] + 1
                retained.extend(tokens[cursor:end])
                cursor = end
            body = tokens[cursor:]
            for item in _split_top_level_items(body, _rebuild_closing(body)):
                inner, i, path = _rebuild_closing(item), 0, None
                while i + 1 < len(item) and item[i][1] == "#" and item[i + 1][1] == "[":
                    end = inner[i + 1]
                    attr = item[i + 2:end]
                    names = _attr_head_names(attr, recurse_cfg_attr=True)
                    if "path" in names:
                        if path is not None or len(attr) != 3 or [a[1] for a in attr[:2]] != ["path", "="]:
                            raise ValueError("dynamic module path")
                        path = rust_literal_path(attr[2][1])
                        if not path or path != _normalize_rel_path(path) or not path.endswith(".rs"):
                            raise ValueError("invalid literal module path")
                    i = end + 1
                vis, i = _consume_visibility(item, inner, i)
                if i >= len(item) or item[i][1] != "mod":
                    if path is not None or any(k == "identifier" and v == "mod" for k, v, _ in item):
                        raise ValueError("unaccounted module declaration")
                    retained.extend(item)
                    continue
                if i + 2 >= len(item) or item[i + 1][0] != "identifier":
                    raise ValueError("invalid module declaration")
                name = item[i + 1][1].removeprefix("r#")
                child = (*mod, name)
                source_decl = (file, item[i + 1][2])
                child_restricted = vis != "public"
                tail = item[i + 2][1]
                if tail == "{" and inner.get(i + 2) == len(item) - 1 and path is None:
                    subdir = posixpath.join(directory, name)
                    visit_items(file, child, item[i + 3:-1], subdir, subdir, source_decl, child_restricted)
                    retained.extend(item[:i + 3])
                    retained.append(item[-1])
                elif tail == ";" and i + 3 == len(item):
                    if path is not None:
                        actual = posixpath.join(path_directory, path)
                        subdir = posixpath.dirname(actual)
                    else:
                        possible = (posixpath.join(directory, name + ".rs"),
                                    posixpath.join(directory, name, "mod.rs"))
                        hits = [p for p in possible if p in sources]
                        if len(hits) != 1:
                            raise ValueError("missing or ambiguous conventional module file")
                        actual = hits[0]
                        subdir = posixpath.join(directory, name)
                    visit_file(actual, child, subdir, source_decl, child_restricted)
                    retained.extend(item)
                else:
                    raise ValueError("unsupported module declaration")
            modules[mod] = _ModuleTreeNode(file, declaration, restricted, tuple(retained))

        try:
            visit_file(entry, (), posixpath.dirname(entry), None, False)
        except RecursionError as e:
            raise ValueError("Rust module tree is too deep") from e
        return cls(modules, files)


def _tree_tokens_are_transparent(tokens, *, macros_allowed):
    """Reject unmodeled code generation, hidden paths and emitted symbols."""
    for item in _split_top_level_items(tokens, _rebuild_closing(tokens)):
        closing = _rebuild_closing(item)
        for i, (kind, value, _) in enumerate(item):
            if kind == "identifier" and value in ("macro", "macro_rules", "extern"):
                return False
            if kind == "identifier" and i + 1 < len(item) and item[i + 1][1] == "!":
                # Only unqualified builtin names; local macro definitions and
                # imports capable of shadowing them are rejected below.
                if (not macros_allowed or value not in _GRAPH_BUILTIN_MACROS
                        or (i and item[i - 1][1] in (":", "$", "."))):
                    return False
            if value != "#":
                continue
            bracket = i + (2 if i + 1 < len(item) and item[i + 1][1] == "!" else 1)
            if bracket not in closing or item[bracket][1] != "[":
                return False
            attr = [v for _, v, _ in item[bracket + 1:closing[bracket]]]
            if not attr:
                return False
            head = attr[0]
            if head == "derive":
                if (len(attr) < 4 or attr[1] != "(" or attr[-1] != ")"
                        or not set(attr[2:-1]) <= (_GRAPH_DERIVES | {","})):
                    return False
            elif head not in _GRAPH_ATTRS and head != "path":
                return False
            elif len(attr) > 1 and attr[1] == ":":
                return False
        # Unknown imports/globs can shadow builtin macros through the macro
        # namespace. References are still scanned for names in normal crates.
        if macros_allowed and any(v == "use" for _, v, _ in item):
            if any(v.removeprefix("r#") in (_GRAPH_BUILTIN_MACROS | _GRAPH_DERIVES)
                   or v == "*" for _, v, _ in item):
                return False
    return True


def dark_module_graph_is_transparent(graph: CrateModuleGraph) -> bool:
    """Check the no-opaque-expansion precondition for negative graph edges."""
    return all(_tree_tokens_are_transparent(n.tokens, macros_allowed=True)
               for n in graph.modules.values())


def _tree_local_impls(tokens):
    # Resolve only direct, unqualified nominal types declared in this precise
    # module. Do not accept a same-name type from a different scope, a type
    # parameter, type alias, blanket impl, tuple or qualified target.
    close = _rebuild_closing(tokens)
    items = _split_top_level_items(tokens, close)
    defined = {name for item in items
               for keyword, name, _ in [_item_header_and_brace(item)]
               if keyword in ("struct", "enum", "union")
               # A disabled declaration can coexist with a live imported
               # type of the same name. Never use it to discharge an impl.
               and not any(k == "identifier" and v.removeprefix("r#") in ("cfg", "cfg_attr")
                           for k, v, _ in item)}
    for item in items:
        inner = _rebuild_closing(item)
        seen = set()
        for i, (k, v, _) in enumerate(item):
            if k == "identifier" and v == "impl" and (i == 0 or item[i - 1][1] in ("]", "unsafe", "}", "{", ";")):
                seen.add(i)
                j = i + 1
                while j < len(item) and item[j][1] not in ("{", ";"):
                    j = inner[j] + 1 if j in inner else j + 1
                header = [v.removeprefix("r#") for _, v, _ in item[i + 1:j]]
                if j == len(item) or inner.get(j) != len(item) - 1:
                    return False
                if len(header) == 3 and header[1] == "for" and header[0].isidentifier():
                    header = header[2:]
                if len(header) != 1 or header[0] not in defined:
                    return False
        if len(seen) > 1:
            return False
    return True


def prove_existing_dark_subtrees(
    base_sources: Mapping[str, str],
    tested_sources: Mapping[str, str],
) -> tuple[str, ...] | None:
    """Return proven private library module prefixes, or fail closed.

    This is intentionally separate from additive D2 and from plan activation.
    Unknown targets, linked files, includes, macros and external API changes
    need their own affirmative proof, not absence of an identifier in a diff.
    """
    changed = {p for p in base_sources.keys() | tested_sources.keys()
               if base_sources.get(p) != tested_sources.get(p)}
    if not changed or "src/lib.rs" in changed:
        return None
    try:
        old, new = (CrateModuleGraph.from_sources(s) for s in (base_sources, tested_sources))
    except ValueError:
        return None

    # Unmapped files may be another Cargo target or an implicit #[path] alias.
    if any(set(sources) != graph.files.keys()
           or any(not _tree_tokens_are_transparent(n.tokens, macros_allowed=True)
                  for n in graph.modules.values())
           for graph, sources in ((old, base_sources), (new, tested_sources))):
        return None

    def under(node, root):
        return node[:len(root)] == root

    def eligible(graph, name):
        target = graph.modules[name]
        if not target.restricted or target.declaration is None:
            return False
        for mod, node in graph.modules.items():
            inside = under(mod, name)
            tokens = node.tokens
            if inside:
                if not _tree_local_impls(tokens):
                    return False
                continue
            for k, value, pos in tokens:
                if (k == "identifier" and value.removeprefix("r#") == name[-1]
                        and (node.file, pos) != target.declaration):
                    return False
        return True

    candidates = set()
    for file in changed:
        if file in old.files and file in new.files and old.files[file] != new.files[file]:
            return None
        owner = old.files.get(file) or new.files.get(file)
        if not owner:
            return None
        candidates.update(owner[:n] for n in range(1, len(owner) + 1))
    covered, proven = set(), []
    for name in sorted(candidates, key=lambda key: (len(key), key)):
        if name not in old.modules or name not in new.modules:
            continue
        affected = {p for p in changed if any(p in g.files and under(g.files[p], name) for g in (old, new))}
        if affected <= covered:
            continue
        # An inline root shares a physical file. It is reached through
        # its containing out-of-line root; never waive edits to the container.
        if not all(name == old.files.get(g.modules[name].file) == new.files.get(g.modules[name].file)
                   for g in (old, new)):
            continue
        if not eligible(old, name) or not eligible(new, name):
            continue
        covered.update(affected)
        proven.append("::".join(name) + "::")
    return tuple(sorted(proven)) if covered == changed else None


def dark_integration_test_targets(
    sources: Mapping[str, str],
    changed_helpers: AbstractSet[str],
) -> tuple[str, ...] | None:
    """Conservatively map existing helper paths to their Cargo test roots.

    Uncertain dynamic inputs use every conventional test root; None asks the
    caller to keep the ordinary route when roots or changed paths are unknown.
    """
    roots = []
    for path in sorted(sources):
        parts = path.split("/")
        if parts[0] != "tests":
            continue
        if len(parts) == 2 and parts[1].endswith(".rs"):
            roots.append((path, parts[1].removesuffix(".rs")))
        elif len(parts) == 3 and parts[2] == "main.rs":
            roots.append((path, parts[1]))
    all_targets = tuple(sorted(target for _, target in roots))
    if (not all_targets or len(all_targets) != len(set(all_targets))
            or not changed_helpers or not changed_helpers <= sources.keys()):
        return None
    selected, covered = [], set()
    for entry, target in roots:
        try:
            graph = CrateModuleGraph.from_sources(sources, entry=entry)
        except ValueError:
            return all_targets
        if any(not _tree_tokens_are_transparent(n.tokens, macros_allowed=True)
               for n in graph.modules.values()):
            return all_targets
        reached = changed_helpers & graph.files.keys()
        if reached:
            selected.append(target)
            covered.update(reached)
    return tuple(sorted(selected)) if covered == changed_helpers else all_targets
