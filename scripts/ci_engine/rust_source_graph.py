"""Pure-stdlib Rust lexical scanner, module/include extractor, and three-valued cfg evaluator."""

from __future__ import annotations
import ast
import hashlib
import json
import posixpath
import re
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


_CFG_IDENTIFIERS = ("cfg", "cfg_attr", "cfg_select", "cfg_if", "cfg_match")


def _is_plain_cfg_test_tokens(attr_tokens: list[tuple[str, str, int]]) -> bool:
    norm = [(k, v.removeprefix("r#") if k == "identifier" else v) for k, v, _ in attr_tokens]
    return norm == [("identifier", "cfg"), ("delim", "("), ("identifier", "test"), ("delim", ")")]


def _attr_mentions_cfg(attr_tokens: list[tuple[str, str, int]]) -> bool:
    return any(k == "identifier" and v.removeprefix("r#") in _CFG_IDENTIFIERS for k, v, _ in attr_tokens)


def _find_item_body_brace(
    tokens: list[tuple[str, str, int]],
    closing: dict[int, int],
    start_idx: int,
) -> int | None:
    """Locate the body '{' of a fn/impl/trait/struct/enum/union/mod header, skipping const-generic '{...}'."""
    n = len(tokens)
    cur = start_idx
    angle_depth = 0
    while cur < n:
        val = tokens[cur][1]
        if val in ("(", "[") and cur in closing:
            cur = closing[cur] + 1
            continue
        if val == "<":
            angle_depth += 1
            cur += 1
            continue
        if val == ">" and angle_depth > 0 and not (cur > 0 and tokens[cur - 1][1] in ("-", "=")):
            angle_depth -= 1
            cur += 1
            continue
        if val == "{" and cur in closing:
            end_b = closing[cur]
            if angle_depth > 0 or (end_b + 1 < n and tokens[end_b + 1][1] in (">", "where", "+", ":", ",")):
                cur = end_b + 1
                continue
            return cur
        if val == ";" and angle_depth == 0:
            return None
        if val in (")", "]", "}"):
            return None
        cur += 1
    return None


def _collect_item_container_and_fn_braces(
    tokens: list[tuple[str, str, int]],
    closing: dict[int, int],
) -> tuple[set[int], set[int]]:
    """Return (item_container_braces, fn_body_braces) for mod/impl/trait/extern blocks and fn bodies."""
    n = len(tokens)
    item_containers: set[int] = set()
    fn_bodies: set[int] = set()
    i = 0
    while i < n:
        kind, val, _ = tokens[i]
        ident = val.removeprefix("r#") if kind == "identifier" else ""
        if ident == "mod" and i + 2 < n and tokens[i + 1][0] == "identifier" and tokens[i + 2][1] == "{" and (i + 2) in closing:
            item_containers.add(i + 2)
            i += 3
            continue
        if ident in ("impl", "trait"):
            b = _find_item_body_brace(tokens, closing, i + 1)
            if b is not None:
                item_containers.add(b)
            i += 1
            continue
        if ident == "extern":
            nxt = i + 2 if (i + 1 < n and tokens[i + 1][0] == "string") else i + 1
            if nxt < n and tokens[nxt][1] == "{" and nxt in closing:
                item_containers.add(nxt)
            i += 1
            continue
        if ident == "fn" and i + 1 < n and tokens[i + 1][0] == "identifier":
            b = _find_item_body_brace(tokens, closing, i + 2)
            if b is not None:
                fn_bodies.add(b)
            i += 2
            continue
        i += 1
    return item_containers, fn_bodies


def _attached_attr_scope_end(
    tokens: list[tuple[str, str, int]],
    closing: dict[int, int],
    attr_hash_idx: int,
    end_bracket: int,
    ancestors_of,
    item_container_braces: set[int],
) -> int:
    n = len(tokens)
    ancs = ancestors_of(attr_hash_idx)
    min_end = end_bracket
    non_item_ancs = [b for b in ancs if b not in item_container_braces and b in closing]
    if non_item_ancs:
        min_end = max(min_end, max(closing[b] for b in non_item_ancs))
    cur = end_bracket + 1
    while cur + 1 < n and tokens[cur][1] == "#" and (cur + 1) in closing and tokens[cur + 1][1] == "[":
        cur = closing[cur + 1] + 1
    if cur >= n:
        return max(min_end, max(0, n - 1))
    if tokens[cur][1] == "{" and cur in closing:
        return max(min_end, closing[cur])
    kw_idx = cur
    while kw_idx < n:
        val = tokens[kw_idx][1]
        if val == "pub":
            kw_idx += 1
            if kw_idx < n and tokens[kw_idx][1] == "(" and kw_idx in closing:
                kw_idx = closing[kw_idx] + 1
        elif val in ("async", "unsafe", "default"):
            kw_idx += 1
        elif val == "const" and kw_idx + 1 < n and tokens[kw_idx + 1][1] in ("fn", "unsafe", "async", "extern"):
            kw_idx += 1
        elif val == "extern":
            if kw_idx + 1 < n and tokens[kw_idx + 1][1] == "crate":
                kw_idx += 1
                break
            kw_idx += 2 if (kw_idx + 1 < n and tokens[kw_idx + 1][0] == "string") else 1
        else:
            break
    if kw_idx < n and tokens[kw_idx][1] == "{" and kw_idx in closing:
        return max(min_end, closing[kw_idx])
    lead_kw = tokens[kw_idx][1].removeprefix("r#") if kw_idx < n and tokens[kw_idx][0] == "identifier" else ""
    if lead_kw in ("let", "const", "static", "type", "use", "crate"):
        scan = kw_idx + 1
        while scan < n:
            if scan in closing:
                scan = closing[scan] + 1
                continue
            if tokens[scan][1] == ";":
                return max(min_end, scan)
            if tokens[scan][1] in (")", "]", "}"):
                return max(min_end, end_bracket, scan - 1)
            scan += 1
        return max(min_end, n - 1)
    if lead_kw in ("fn", "struct", "enum", "union", "trait", "impl", "mod"):
        scan = kw_idx + 1
        angle_depth = 0
        while scan < n:
            val = tokens[scan][1]
            if val in ("(", "[") and scan in closing:
                scan = closing[scan] + 1
                continue
            if val == "<":
                angle_depth += 1
                scan += 1
                continue
            if val == ">" and angle_depth > 0 and not (scan > 0 and tokens[scan - 1][1] in ("-", "=")):
                angle_depth -= 1
                scan += 1
                continue
            if val == "{" and scan in closing:
                end_b = closing[scan]
                if angle_depth > 0 or (end_b + 1 < n and tokens[end_b + 1][1] in (">", "where", "+", ":", ",")):
                    scan = end_b + 1
                    continue
                return max(min_end, end_b)
            if val == ";" and angle_depth == 0:
                return max(min_end, scan)
            if val in (")", "]", "}"):
                return max(min_end, end_bracket, scan - 1)
            scan += 1
        return max(min_end, n - 1)
    scan = kw_idx
    while scan < n:
        val = tokens[scan][1]
        if val in ("(", "[") and scan in closing:
            scan = closing[scan] + 1
            continue
        if val == "{" and scan in closing:
            end_b = closing[scan]
            if end_b + 1 < n and tokens[end_b + 1][1] == ";":
                return max(min_end, end_b + 1)
            return max(min_end, end_b)
        if val == ";":
            return max(min_end, scan)
        if val in (")", "]", "}"):
            return max(min_end, end_bracket, scan - 1)
        scan += 1
    return max(min_end, n - 1)


def _span_clean_of_non_test_cfg(
    tokens: list[tuple[str, str, int]],
    closing: dict[int, int],
    c_start: int,
    c_end: int,
) -> bool:
    n = len(tokens)
    ancestors_of = make_bracket_ancestor_lookup(tokens, closing)
    item_container_braces, fn_body_braces = _collect_item_container_and_fn_braces(tokens, closing)
    reverse_closing = {end_idx: open_idx for open_idx, end_idx in closing.items()}

    # 1. Inspect changed token slice directly for non-#[cfg(test)] cfg*, include*!, or macro definitions.
    idx = c_start
    while idx < c_end:
        kind, val, _ = tokens[idx]
        ident = val.removeprefix("r#") if kind == "identifier" else ""
        if ident in ("include", "include_str", "include_bytes") and idx + 1 < n and tokens[idx + 1][1] == "!":
            return False
        if ident in ("macro_rules", "macro"):
            return False
        if ident in _CFG_IDENTIFIERS:
            if not (
                ident == "cfg"
                and idx >= 2
                and tokens[idx - 2][1] == "#"
                and tokens[idx - 1][1] == "["
                and (idx - 1) in closing
                and idx - 2 >= c_start
                and closing[idx - 1] < c_end
                and _is_plain_cfg_test_tokens(tokens[idx : closing[idx - 1]])
            ):
                return False
        idx += 1

    # 2. Check all attributes in the file for inner #![cfg...] or outer #[cfg...] enclosing the edit.
    for h, (_, val, _) in enumerate(tokens):
        if val != "#":
            continue
        is_inner = h + 2 < n and tokens[h + 1][1] == "!" and tokens[h + 2][1] == "["
        open_b = (h + 2) if is_inner else (h + 1 if h + 1 < n and tokens[h + 1][1] == "[" else -1)
        if open_b not in closing:
            continue
        end_b = closing[open_b]
        inner = tokens[open_b + 1 : end_b]
        if not _attr_mentions_cfg(inner):
            continue
        if is_inner:
            if not _is_plain_cfg_test_tokens(inner):
                return False
            continue
        if _is_plain_cfg_test_tokens(inner):
            continue
        scope_end = _attached_attr_scope_end(tokens, closing, h, end_b, ancestors_of, item_container_braces)
        if c_start == c_end:
            if h < c_start <= scope_end:
                return False
        else:
            if max(h, c_start) <= min(scope_end, c_end - 1):
                return False

    # 3. Reject edits overlapping declarative macro definitions, include*!/cfg*! macros,
    #    macro invocations containing attributes, or item-scope macro invocations outside fn bodies.
    for tok_i, (kind, val, _) in enumerate(tokens):
        if kind == "identifier" and val == "macro":
            m_end = tok_i
            while m_end < n:
                if m_end in closing and tokens[m_end][1] == "{":
                    m_end = closing[m_end]
                    break
                if m_end in closing:
                    m_end = closing[m_end] + 1
                    continue
                if tokens[m_end][1] == ";":
                    break
                m_end += 1
            overlaps = (tok_i < c_start <= m_end) if c_start == c_end else (max(tok_i, c_start) <= min(m_end, c_end - 1))
            if overlaps:
                return False

    for op, stop in closing.items():
        if op > 0 and tokens[op - 1][1] == "!":
            bang_idx = op - 1
        elif op > 1 and tokens[op - 2][1] == "!" and tokens[op - 1][0] == "identifier":
            bang_idx = op - 2
        else:
            continue
        m_name = tokens[bang_idx - 1][1].removeprefix("r#") if bang_idx > 0 and tokens[bang_idx - 1][0] == "identifier" else ""
        path_start = bang_idx - 1 if m_name else bang_idx
        while path_start >= 2 and tokens[path_start - 1][1] == "::" and tokens[path_start - 2][0] == "identifier":
            path_start -= 2
        if path_start >= 1 and tokens[path_start - 1][1] == "::":
            path_start -= 1
        m_start = path_start
        while m_start >= 2 and tokens[m_start - 1][1] == "]" and (m_start - 1) in reverse_closing:
            attr_open = reverse_closing[m_start - 1]
            if attr_open >= 1 and tokens[attr_open - 1][1] == "#":
                m_start = attr_open - 1
            else:
                break
        m_end = stop + 1 if (stop + 1 < n and tokens[stop + 1][1] == ";") else stop
        overlaps = (m_start < c_start <= m_end) if c_start == c_end else (max(m_start, c_start) <= min(m_end, c_end - 1))
        if not overlaps:
            continue
        in_fn_body = any(b in fn_body_braces for b in ancestors_of(bang_idx))
        has_inner_hash = any(tv == "#" for _, tv, _ in tokens[op + 1 : stop])
        if (
            not in_fn_body
            or has_inner_hash
            or m_name in ("macro_rules", "include", "include_str", "include_bytes", *_CFG_IDENTIFIERS)
            or _attr_mentions_cfg(tokens[m_start : m_end + 1])
        ):
            return False
    return True


def is_unconditional_test_only_rust_diff(before_text: str, after_text: str) -> bool:
    """Return True iff the Rust diff neither modifies nor sits inside non-#[cfg(test)] gates."""
    try:
        scan_rust_source_inputs(before_text, return_tokens=True)
        scan_rust_source_inputs(after_text, return_tokens=True)
    except ValueError:
        return False
    b_toks, b_closing = tokenize_rust_source(before_text)
    a_toks, a_closing = tokenize_rust_source(after_text)
    if sum(1 for _, v, _ in b_toks if v in "([{") != len(b_closing):
        return False
    if sum(1 for _, v, _ in a_toks if v in "([{") != len(a_closing):
        return False
    b_pairs = [(k, v) for k, v, _ in b_toks]
    a_pairs = [(k, v) for k, v, _ in a_toks]
    b_len, a_len = len(b_pairs), len(a_pairs)
    prefix = 0
    min_len = min(b_len, a_len)
    while prefix < min_len and b_pairs[prefix] == a_pairs[prefix]:
        prefix += 1
    suffix = 0
    while (
        suffix < (b_len - prefix)
        and suffix < (a_len - prefix)
        and b_pairs[b_len - 1 - suffix] == a_pairs[a_len - 1 - suffix]
    ):
        suffix += 1
    b_end = b_len - suffix
    a_end = a_len - suffix
    return (
        _span_clean_of_non_test_cfg(b_toks, b_closing, prefix, b_end)
        and _span_clean_of_non_test_cfg(a_toks, a_closing, prefix, a_end)
    )


def _join_pkg_rel(pkg_dir: str, sub: str) -> str:
    return posixpath.normpath(posixpath.join(pkg_dir, sub) if pkg_dir else sub)


def _collect_package_target_roots(
    pkg_dir: str,
    pkg_sources: dict[str, str],
    manifest: dict,
) -> tuple[set[str], set[str]]:
    """Return (unconditional_test_compiled_roots, gated_or_non_test_roots) for a Cargo package manifest."""
    uncond: set[str] = set()
    gated: set[str] = set()
    pkg_tbl = manifest.get("package") if isinstance(manifest.get("package"), dict) else {}
    pkg_name = pkg_tbl.get("name") if isinstance(pkg_tbl.get("name"), str) else ""

    if isinstance(manifest.get("lib"), dict):
        lib_tbl = manifest["lib"]
        lib_path = _join_pkg_rel(pkg_dir, lib_tbl.get("path", "src/lib.rs"))
        if lib_path in pkg_sources:
            lib_gated = (
                bool(lib_tbl.get("required-features"))
                or not lib_tbl.get("test", True)
                or not lib_tbl.get("harness", True)
            )
            (gated if lib_gated else uncond).add(lib_path)
    elif pkg_tbl.get("autolib", True):
        default_lib = _join_pkg_rel(pkg_dir, "src/lib.rs")
        if default_lib in pkg_sources:
            uncond.add(default_lib)

    target_specs = (
        ("bin", "autobins", "src/bin", True, True),
        ("test", "autotests", "tests", False, True),
        ("example", "autoexamples", "examples", False, False),
        ("bench", "autobenches", "benches", False, False),
    )
    for key, auto_key, subdir, allow_src_main, compiled_by_tests in target_specs:
        explicit_paths: set[str] = set()
        explicit_names: set[str] = set()
        entries = manifest.get(key)
        if isinstance(entries, list):
            for entry in entries:
                if not isinstance(entry, dict):
                    continue
                t_name = entry.get("name")
                if isinstance(t_name, str) and t_name:
                    explicit_names.add(t_name)
                raw_path = entry.get("path")
                if isinstance(raw_path, str) and raw_path:
                    resolved = _join_pkg_rel(pkg_dir, raw_path)
                elif isinstance(t_name, str) and t_name:
                    cand_a = _join_pkg_rel(pkg_dir, f"{subdir}/{t_name}.rs")
                    cand_b = _join_pkg_rel(pkg_dir, f"{subdir}/{t_name}/main.rs")
                    cand_main = _join_pkg_rel(pkg_dir, "src/main.rs")
                    if cand_a in pkg_sources:
                        resolved = cand_a
                    elif cand_b in pkg_sources:
                        resolved = cand_b
                    elif allow_src_main and (not pkg_name or t_name == pkg_name) and cand_main in pkg_sources:
                        resolved = cand_main
                    else:
                        continue
                else:
                    continue
                if resolved in pkg_sources:
                    explicit_paths.add(resolved)
                    entry_gated = (
                        not compiled_by_tests
                        or bool(entry.get("required-features"))
                        or not entry.get("test", True)
                        or not entry.get("harness", True)
                    )
                    (gated if entry_gated else uncond).add(resolved)
        if pkg_tbl.get(auto_key, True):
            if allow_src_main:
                src_main = _join_pkg_rel(pkg_dir, "src/main.rs")
                if (
                    src_main in pkg_sources
                    and src_main not in explicit_paths
                    and (not pkg_name or pkg_name not in explicit_names)
                ):
                    (uncond if compiled_by_tests else gated).add(src_main)
            sub_prefix = _join_pkg_rel(pkg_dir, subdir) + "/"
            for candidate in pkg_sources:
                if not candidate.startswith(sub_prefix) or candidate in explicit_paths:
                    continue
                rest = candidate[len(sub_prefix) :]
                parts = rest.split("/")
                if len(parts) == 1 and parts[0].endswith(".rs"):
                    stem = parts[0][:-3]
                elif len(parts) == 2 and parts[1] == "main.rs":
                    stem = parts[0]
                else:
                    continue
                if not stem or stem.startswith(".") or stem in explicit_names:
                    continue
                (uncond if compiled_by_tests else gated).add(candidate)
    uncond -= gated
    return uncond, gated


def package_rust_path_is_unconditional_or_cfg_test(
    rel_path: str,
    pkg_dir: str,
    pkg_sources: dict[str, str],
    manifest: dict,
) -> bool:
    """Verify rel_path reaches an unconditional --tests target root via only unconditional/#[cfg(test)] mod mounts."""
    if (
        not isinstance(rel_path, str)
        or not rel_path.endswith(".rs")
        or rel_path == "build.rs"
        or rel_path.endswith("/build.rs")
        or rel_path not in pkg_sources
        or not isinstance(manifest, dict)
    ):
        return False
    pkg_tbl = manifest.get("package") if isinstance(manifest.get("package"), dict) else {}
    custom_build = pkg_tbl.get("build")
    if isinstance(custom_build, str) and custom_build and _join_pkg_rel(pkg_dir, custom_build) == rel_path:
        return False

    uncond_roots, gated_roots = _collect_package_target_roots(pkg_dir, pkg_sources, manifest)
    if rel_path in gated_roots or not uncond_roots:
        return False
    all_roots = uncond_roots | gated_roots

    incoming: dict[str, list[tuple[str, bool]]] = {}

    for parent_path, parent_text in pkg_sources.items():
        try:
            scan_rust_source_inputs(parent_text, return_tokens=True)
        except ValueError:
            return False
        toks, closing = tokenize_rust_source(parent_text)
        n = len(toks)
        if sum(1 for _, v, _ in toks if v in "([{") != len(closing):
            return False
        ancestors_of = make_bracket_ancestor_lookup(toks, closing)

        # Reject package-wide conditional #[cfg_attr(..., path = ...)] redirects, non-#[cfg(test)]
        # inner #![cfg...] attributes on rel_path, and non-literal non-OUT_DIR include!(...) calls.
        for idx, (kind, val, _) in enumerate(toks):
            if val == "#":
                is_inner = idx + 2 < n and toks[idx + 1][1] == "!" and toks[idx + 2][1] == "["
                open_b = (idx + 2) if is_inner else (idx + 1 if idx + 1 < n and toks[idx + 1][1] == "[" else -1)
                if open_b in closing:
                    inner = toks[open_b + 1 : closing[open_b]]
                    if inner and inner[0][0] == "identifier" and inner[0][1].removeprefix("r#") == "cfg_attr":
                        if any(t[0] == "identifier" and t[1].removeprefix("r#") == "path" for t in inner[1:]):
                            return False
                    if is_inner and parent_path == rel_path:
                        if _attr_mentions_cfg(inner) and not _is_plain_cfg_test_tokens(inner):
                            return False
            if (
                kind == "identifier"
                and val.removeprefix("r#") == "include"
                and idx + 2 < n
                and toks[idx + 1][1] == "!"
                and (idx + 2) in closing
            ):
                inc_inner = toks[idx + 3 : closing[idx + 2]]
                if len(inc_inner) == 1 and inc_inner[0][0] == "string":
                    lit = _unquote_rust_string(inc_inner[0][1])
                    if lit is None:
                        return False
                    inc_target = posixpath.normpath(posixpath.join(posixpath.dirname(parent_path), lit))
                    incoming.setdefault(inc_target, []).append((parent_path, False))
                elif _extract_out_dir_concat(inc_inner) is None:
                    return False

        # Collect inline modules and external mod mounts with full bracket-ancestry validation.
        inline_mod_by_brace: dict[int, tuple[str, bool]] = {}
        pending_attrs: list[list[tuple[str, str, int]]] = []
        i = 0
        while i < n:
            kind, val, _ = toks[i]
            if val == "#":
                is_inner = i + 2 < n and toks[i + 1][1] == "!" and toks[i + 2][1] == "["
                open_b = (i + 2) if is_inner else (i + 1 if i + 1 < n and toks[i + 1][1] == "[" else -1)
                if open_b in closing:
                    if not is_inner:
                        pending_attrs.append(toks[open_b + 1 : closing[open_b]])
                    i = closing[open_b] + 1
                    continue
            if val in ("pub", "unsafe", "default"):
                if val == "pub" and i + 1 < n and toks[i + 1][1] == "(" and (i + 1) in closing:
                    i = closing[i + 1] + 1
                else:
                    i += 1
                continue
            if kind == "identifier" and val == "mod" and i + 2 < n and toks[i + 1][0] == "identifier":
                mod_name = toks[i + 1][1].removeprefix("r#")
                delim = toks[i + 2][1]
                attrs_here = pending_attrs
                pending_attrs = []
                enclosing_delims = ancestors_of(i)
                if delim == "{" and (i + 2) in closing:
                    if any(bool(a) and a[0][1].removeprefix("r#") == "path" for a in attrs_here):
                        return False
                    ancestors_ok = all(b in inline_mod_by_brace and inline_mod_by_brace[b][1] for b in enclosing_delims)
                    own_attrs_ok = not any(
                        _attr_mentions_cfg(a) and not _is_plain_cfg_test_tokens(a) for a in attrs_here
                    )
                    inline_mod_by_brace[i + 2] = (mod_name, ancestors_ok and own_attrs_ok)
                    i += 3
                    continue
                if delim == ";":
                    inline_names = tuple(
                        inline_mod_by_brace[b][0]
                        for b in reversed(enclosing_delims)
                        if b in inline_mod_by_brace
                    )
                    edge_safe = all(
                        b in inline_mod_by_brace and inline_mod_by_brace[b][1] for b in enclosing_delims
                    )
                    path_attrs = [a for a in attrs_here if a and a[0][1].removeprefix("r#") == "path"]
                    for a in attrs_here:
                        if _attr_mentions_cfg(a) and not _is_plain_cfg_test_tokens(a):
                            edge_safe = False
                    if path_attrs:
                        lit = (
                            _unquote_rust_string(path_attrs[0][2][1])
                            if len(path_attrs) == 1
                            and len(path_attrs[0]) == 3
                            and path_attrs[0][1][1] == "="
                            and path_attrs[0][2][0] == "string"
                            else None
                        )
                        if lit is None:
                            return False
                        if not inline_names:
                            resolved = posixpath.normpath(posixpath.join(posixpath.dirname(parent_path), lit))
                            targets = [resolved] if resolved in pkg_sources else []
                            edge_safe &= len(targets) == 1
                        else:
                            edge_safe = False
                            base_dirs = {
                                posixpath.dirname(parent_path),
                                parent_path.removesuffix(".rs"),
                            }
                            targets = [
                                c
                                for bd in base_dirs
                                for c in (posixpath.normpath(posixpath.join(bd, *inline_names, lit)),)
                                if c in pkg_sources
                            ]
                    else:
                        is_root_or_mod = parent_path in all_roots or posixpath.basename(parent_path) in (
                            "lib.rs",
                            "main.rs",
                            "mod.rs",
                        )
                        base_dir = (
                            posixpath.dirname(parent_path)
                            if is_root_or_mod
                            else parent_path.removesuffix(".rs")
                        )
                        prefix = posixpath.join(base_dir, *inline_names, mod_name)
                        targets = [c for c in (prefix + ".rs", prefix + "/mod.rs") if c in pkg_sources]
                        edge_safe &= len(targets) == 1
                        if mod_name == "mod" and any(t == prefix + ".rs" for t in targets):
                            edge_safe = False
                    for t in targets:
                        incoming.setdefault(t, []).append((parent_path, edge_safe))
                    i += 3
                    continue
            pending_attrs = []
            i += 1

    memo: dict[str, bool] = {}

    def reaches_unconditional_root(cur: str, visiting: frozenset[str]) -> bool:
        if cur in memo:
            return memo[cur]
        if cur in visiting or cur in gated_roots or cur not in pkg_sources:
            return False
        cur_text = pkg_sources[cur]
        cur_toks, cur_closing = tokenize_rust_source(cur_text)
        for idx, (_, val, _) in enumerate(cur_toks):
            if val == "#" and idx + 2 < len(cur_toks) and cur_toks[idx + 1][1] == "!" and (idx + 2) in cur_closing:
                inner = cur_toks[idx + 3 : cur_closing[idx + 2]]
                if _attr_mentions_cfg(inner) and not _is_plain_cfg_test_tokens(inner):
                    memo[cur] = False
                    return False
        refs = incoming.get(cur, [])
        if not refs:
            ok = cur in uncond_roots
            memo[cur] = ok
            return ok
        ok = all(edge_ok and reaches_unconditional_root(parent, visiting | {cur}) for parent, edge_ok in refs)
        memo[cur] = ok
        return ok

    return reaches_unconditional_root(rel_path, frozenset())
