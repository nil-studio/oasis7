//! Domain-neutral Rust lexical tokenizer and source-level rule evaluator (`source_rules` &
//! `anchor_reference_rules`), maintaining zero business literals (`R1`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use crate::json_lite::{JsonValue, jput, jput_str};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenKind {
    Identifier,
    Literal,
    Lifetime,
    Delim,
    Punct,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RustToken {
    pub kind: TokenKind,
    pub value: String,
    pub line: usize,
}

impl RustToken {
    #[must_use]
    pub fn normalized_ident(&self) -> &str {
        if self.kind == TokenKind::Identifier {
            self.value.strip_prefix("r#").unwrap_or(&self.value)
        } else {
            &self.value
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TopLevelFunction {
    pub name: String,
    pub line: usize,
    pub brace_start: usize,
    pub brace_end: usize,
}

pub fn tokenize_rust_source(
    source: &str,
) -> Result<(Vec<RustToken>, BTreeMap<usize, usize>), String> {
    tokenize_rust_inner(source, false)
}

pub fn tokenize_rust_fragment(source: &str) -> Result<Vec<RustToken>, String> {
    tokenize_rust_inner(source, true).map(|(toks, _)| toks)
}

fn tokenize_rust_inner(
    source: &str,
    allow_unclosed_delims: bool,
) -> Result<(Vec<RustToken>, BTreeMap<usize, usize>), String> {
    let bytes = source.as_bytes();
    let n = bytes.len();
    let mut i = 0;
    let mut line = 1usize;
    let mut tokens: Vec<RustToken> = Vec::new();
    let mut delim_stack: Vec<(u8, usize)> = Vec::new();
    let mut closing: BTreeMap<usize, usize> = BTreeMap::new();

    if bytes.starts_with(b"#!") && bytes.get(2) != Some(&b'[') {
        while i < n && bytes[i] != b'\n' {
            i += 1;
        }
    }

    while i < n {
        let b = bytes[i];
        if b == b'\n' {
            line += 1;
            i += 1;
            continue;
        }
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Line comment
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            i += 2;
            while i < n && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Nested block comment
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            let start_line = line;
            i += 2;
            let mut depth = 1usize;
            while i < n && depth > 0 {
                if bytes[i] == b'\n' {
                    line += 1;
                    i += 1;
                } else if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if depth != 0 {
                return Err(format!(
                    "unterminated Rust block comment starting at line {start_line}"
                ));
            }
            continue;
        }

        // Raw strings: r"...", r#"..."#, br#"..."#, cr#"..."#
        if let Some((end_idx, newlines)) = try_scan_raw_string(bytes, i)? {
            let tok_line = line;
            tokens.push(RustToken {
                kind: TokenKind::Literal,
                value: source[i..end_idx].to_string(),
                line: tok_line,
            });
            line += newlines;
            i = end_idx;
            continue;
        }

        // Byte / C string prefix: b"...", c"..."
        if matches!(b, b'b' | b'c') && bytes.get(i + 1) == Some(&b'"') {
            let tok_line = line;
            let (end_idx, newlines) = scan_quoted_string(bytes, i + 2, tok_line)?;
            tokens.push(RustToken {
                kind: TokenKind::Literal,
                value: source[i..end_idx].to_string(),
                line: tok_line,
            });
            line += newlines;
            i = end_idx;
            continue;
        }

        // Normal string literal "..."
        if b == b'"' {
            let tok_line = line;
            let (end_idx, newlines) = scan_quoted_string(bytes, i + 1, tok_line)?;
            tokens.push(RustToken {
                kind: TokenKind::Literal,
                value: source[i..end_idx].to_string(),
                line: tok_line,
            });
            line += newlines;
            i = end_idx;
            continue;
        }

        // Byte char literal b'...'
        if b == b'b'
            && bytes.get(i + 1) == Some(&b'\'')
            && let Some((end_idx, newlines)) = try_scan_char_literal(bytes, i + 1)
        {
            tokens.push(RustToken {
                kind: TokenKind::Literal,
                value: source[i..end_idx].to_string(),
                line,
            });
            line += newlines;
            i = end_idx;
            continue;
        }

        // Char literal vs lifetime: 'a' / '\n' vs 'a / 'static
        if b == b'\'' {
            if let Some((end_idx, newlines)) = try_scan_char_literal(bytes, i) {
                tokens.push(RustToken {
                    kind: TokenKind::Literal,
                    value: source[i..end_idx].to_string(),
                    line,
                });
                line += newlines;
                i = end_idx;
                continue;
            }
            let mut end = i + 1;
            if bytes.get(end..end + 2) == Some(b"r#") {
                end += 2;
            }
            while end < n && is_ident_continue_byte(bytes[end]) {
                end += 1;
            }
            if end > i + 1 {
                tokens.push(RustToken {
                    kind: TokenKind::Lifetime,
                    value: source[i..end].to_string(),
                    line,
                });
                i = end;
                continue;
            }
        }

        // Raw identifier r#ident
        if b == b'r'
            && bytes.get(i + 1) == Some(&b'#')
            && bytes.get(i + 2).is_some_and(|c| is_ident_start_byte(*c))
        {
            let mut end = i + 3;
            while end < n && is_ident_continue_byte(bytes[end]) {
                end += 1;
            }
            tokens.push(RustToken {
                kind: TokenKind::Identifier,
                value: source[i..end].to_string(),
                line,
            });
            i = end;
            continue;
        }

        // Identifier (ASCII or Unicode XID approximation)
        if b.is_ascii() {
            if is_ident_start_byte(b) {
                let mut end = i + 1;
                while end < n && is_ident_continue_byte(bytes[end]) {
                    end += 1;
                }
                tokens.push(RustToken {
                    kind: TokenKind::Identifier,
                    value: source[i..end].to_string(),
                    line,
                });
                i = end;
                continue;
            }
        } else {
            let ch = source[i..].chars().next().unwrap();
            if ch.is_alphabetic() {
                let mut end = i + ch.len_utf8();
                while end < n {
                    let c2 = source[end..].chars().next().unwrap();
                    if c2.is_alphanumeric() || c2 == '_' {
                        end += c2.len_utf8();
                    } else {
                        break;
                    }
                }
                tokens.push(RustToken {
                    kind: TokenKind::Identifier,
                    value: source[i..end].to_string(),
                    line,
                });
                i = end;
                continue;
            }
        }

        // Numeric literal
        if b.is_ascii_digit() {
            let mut end = i + 1;
            while end < n
                && (bytes[end].is_ascii_alphanumeric()
                    || bytes[end] == b'_'
                    || (bytes[end] == b'.'
                        && bytes.get(end + 1).is_some_and(|nx| nx.is_ascii_digit())))
            {
                end += 1;
            }
            tokens.push(RustToken {
                kind: TokenKind::Literal,
                value: source[i..end].to_string(),
                line,
            });
            i = end;
            continue;
        }

        // Delimiters
        if matches!(b, b'(' | b'[' | b'{') {
            let idx = tokens.len();
            tokens.push(RustToken {
                kind: TokenKind::Delim,
                value: (b as char).to_string(),
                line,
            });
            delim_stack.push((b, idx));
            i += 1;
            continue;
        }
        if matches!(b, b')' | b']' | b'}') {
            let expected_open = match b {
                b')' => b'(',
                b']' => b'[',
                _ => b'{',
            };
            let Some((open_ch, open_idx)) = delim_stack.pop() else {
                return Err(format!(
                    "unmatched closing delimiter '{}' at line {line}",
                    b as char
                ));
            };
            if open_ch != expected_open {
                return Err(format!(
                    "mismatched delimiter '{}' (opened '{}') at line {line}",
                    b as char, open_ch as char
                ));
            }
            let close_idx = tokens.len();
            tokens.push(RustToken {
                kind: TokenKind::Delim,
                value: (b as char).to_string(),
                line,
            });
            closing.insert(open_idx, close_idx);
            i += 1;
            continue;
        }

        // Multi-char punctuation (preserve `::` as single punct token matching Python tokenizer!)
        if b == b':' && bytes.get(i + 1) == Some(&b':') {
            tokens.push(RustToken {
                kind: TokenKind::Punct,
                value: "::".to_string(),
                line,
            });
            i += 2;
            continue;
        }
        let ch = source[i..].chars().next().unwrap();
        tokens.push(RustToken {
            kind: TokenKind::Punct,
            value: ch.to_string(),
            line,
        });
        i += ch.len_utf8();
    }

    if !allow_unclosed_delims && let Some((open_ch, open_idx)) = delim_stack.pop() {
        return Err(format!(
            "unclosed delimiter '{}' opened at line {}",
            open_ch as char, tokens[open_idx].line
        ));
    }

    Ok((tokens, closing))
}

fn is_ident_start_byte(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_continue_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn scan_quoted_string(
    bytes: &[u8],
    mut pos: usize,
    start_line: usize,
) -> Result<(usize, usize), String> {
    let mut newlines = 0usize;
    while pos < bytes.len() {
        match bytes[pos] {
            b'\\' => {
                pos += 1;
                if pos < bytes.len() {
                    if bytes[pos] == b'\n' {
                        newlines += 1;
                    }
                    pos += 1;
                }
            }
            b'"' => return Ok((pos + 1, newlines)),
            b'\n' => {
                newlines += 1;
                pos += 1;
            }
            _ => pos += 1,
        }
    }
    Err(format!(
        "unterminated string literal starting at line {start_line}"
    ))
}

fn try_scan_raw_string(bytes: &[u8], start: usize) -> Result<Option<(usize, usize)>, String> {
    let mut p = start;
    if matches!(bytes.get(p), Some(b'b' | b'c')) && bytes.get(p + 1) == Some(&b'r') {
        p += 2;
    } else if bytes.get(p) == Some(&b'r') {
        p += 1;
    } else {
        return Ok(None);
    }
    let mut hashes = 0usize;
    while bytes.get(p) == Some(&b'#') {
        hashes += 1;
        p += 1;
    }
    if bytes.get(p) != Some(&b'"') {
        return Ok(None);
    }
    p += 1;
    let mut newlines = 0usize;
    while p < bytes.len() {
        if bytes[p] == b'\n' {
            newlines += 1;
            p += 1;
            continue;
        }
        if bytes[p] == b'"' {
            let mut ok = true;
            for h in 0..hashes {
                if bytes.get(p + 1 + h) != Some(&b'#') {
                    ok = false;
                    break;
                }
            }
            if ok {
                return Ok(Some((p + 1 + hashes, newlines)));
            }
        }
        p += 1;
    }
    Err("unterminated raw string literal".to_string())
}

fn try_scan_char_literal(bytes: &[u8], quote_pos: usize) -> Option<(usize, usize)> {
    let n = bytes.len();
    let p = quote_pos + 1;
    if p >= n {
        return None;
    }
    if bytes[p] == b'\\' {
        if p + 1 >= n || matches!(bytes[p + 1], b'\n' | b'\r') {
            return None;
        }
        let mut cur = p + 2;
        while cur < n
            && bytes[cur] != b'\''
            && !matches!(bytes[cur], b'\n' | b'\r')
            && cur - p <= 14
        {
            cur += 1;
        }
        if cur < n && bytes[cur] == b'\'' {
            return Some((cur + 1, 0));
        }
        return None;
    }
    let tail = std::str::from_utf8(&bytes[p..]).ok()?;
    let ch = tail.chars().next()?;
    if ch == '\'' || ch == '\n' || ch == '\r' {
        return None;
    }
    let after = p + ch.len_utf8();
    if bytes.get(after) == Some(&b'\'') {
        Some((after + 1, 0))
    } else {
        None
    }
}

fn is_cfg_test_attr(attr_tokens: &[RustToken]) -> bool {
    if attr_tokens.len() != 4 {
        return false;
    }
    attr_tokens[0].kind == TokenKind::Identifier
        && attr_tokens[0].normalized_ident() == "cfg"
        && attr_tokens[1].kind == TokenKind::Delim
        && attr_tokens[1].value == "("
        && attr_tokens[2].kind == TokenKind::Identifier
        && attr_tokens[2].normalized_ident() == "test"
        && attr_tokens[3].kind == TokenKind::Delim
        && attr_tokens[3].value == ")"
}

pub fn extract_top_level_functions(
    tokens: &[RustToken],
    closing: &BTreeMap<usize, usize>,
) -> Result<Vec<TopLevelFunction>, String> {
    let mut functions = Vec::new();
    let mut pending_cfg_test = false;
    let mut i = 0usize;
    let n = tokens.len();

    while i < n {
        let tok = &tokens[i];
        if tok.kind == TokenKind::Punct && tok.value == "#" && i + 1 < n {
            let open_idx = if tokens[i + 1].value == "!" {
                i + 2
            } else {
                i + 1
            };
            if open_idx < n && tokens[open_idx].value == "[" {
                let end_idx = *closing
                    .get(&open_idx)
                    .ok_or_else(|| "unclosed Rust attribute delimiter".to_string())?;
                if open_idx == i + 1 && is_cfg_test_attr(&tokens[open_idx + 1..end_idx]) {
                    pending_cfg_test = true;
                }
                i = end_idx + 1;
                continue;
            }
        }
        if tok.kind == TokenKind::Identifier
            && tok.value == "fn"
            && i + 1 < n
            && tokens[i + 1].kind == TokenKind::Identifier
        {
            let fn_name = tokens[i + 1].normalized_ident().to_string();
            let fn_line = tokens[i + 1].line;
            let mut j = i + 2;
            let mut brace_idx = None;
            while j < n {
                if tokens[j].kind == TokenKind::Delim
                    && matches!(tokens[j].value.as_str(), "(" | "[")
                {
                    let close = *closing
                        .get(&j)
                        .ok_or_else(|| format!("unclosed delimiter in signature of {fn_name}"))?;
                    j = close + 1;
                    continue;
                }
                if tokens[j].kind == TokenKind::Delim && tokens[j].value == "{" {
                    brace_idx = Some(j);
                    break;
                }
                if tokens[j].kind == TokenKind::Punct && tokens[j].value == ";" {
                    break;
                }
                j += 1;
            }
            if let Some(b_idx) = brace_idx {
                let body_end = *closing
                    .get(&b_idx)
                    .ok_or_else(|| format!("unclosed function body for {fn_name}"))?;
                if !pending_cfg_test {
                    functions.push(TopLevelFunction {
                        name: fn_name,
                        line: fn_line,
                        brace_start: b_idx,
                        brace_end: body_end,
                    });
                }
                pending_cfg_test = false;
                i = body_end + 1;
                continue;
            }
            pending_cfg_test = false;
            i = j + 1;
            continue;
        }
        if tok.kind == TokenKind::Delim && tok.value == "{" {
            let end_idx = *closing
                .get(&i)
                .ok_or_else(|| "unclosed top-level block delimiter".to_string())?;
            pending_cfg_test = false;
            i = end_idx + 1;
            continue;
        }
        if tok.kind == TokenKind::Punct && tok.value == ";" {
            pending_cfg_test = false;
        }
        i += 1;
    }
    Ok(functions)
}

const NON_MACRO_PREFIX_KEYWORDS: &[&str] = &[
    "if", "return", "while", "match", "in", "break", "yield", "else", "as",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BodyFinding {
    pub construct: String,
    pub line: usize,
    pub reason: String,
}

pub fn scan_function_body(
    body_tokens: &[RustToken],
    forbidden_paths: &[Vec<String>],
    forbidden_calls: &BTreeSet<String>,
    forbidden_methods: &BTreeSet<String>,
    forbidden_macros: &BTreeSet<String>,
    allowed_macros: &BTreeSet<String>,
) -> (Vec<BodyFinding>, Vec<BodyFinding>) {
    let mut findings = Vec::new();
    let mut gaps = Vec::new();
    let n = body_tokens.len();

    for (idx, tok) in body_tokens.iter().enumerate() {
        if tok.kind != TokenKind::Identifier {
            continue;
        }
        let ident = tok.normalized_ident();
        if !NON_MACRO_PREFIX_KEYWORDS.contains(&ident)
            && idx + 2 < n
            && body_tokens[idx + 1].kind == TokenKind::Punct
            && body_tokens[idx + 1].value == "!"
            && body_tokens[idx + 2].kind == TokenKind::Delim
            && matches!(body_tokens[idx + 2].value.as_str(), "(" | "[" | "{")
        {
            if forbidden_macros.contains(ident) {
                findings.push(BodyFinding {
                    construct: format!("{ident}!"),
                    line: tok.line,
                    reason: "forbidden macro".to_string(),
                });
            } else if !allowed_macros.contains(ident) {
                gaps.push(BodyFinding {
                    construct: format!("{ident}!"),
                    line: tok.line,
                    reason: "unsupported macro expansion in registered boundary".to_string(),
                });
            }
            continue;
        }

        for seq in forbidden_paths {
            if seq.first().map(String::as_str) != Some(ident) {
                continue;
            }
            let mut matched = true;
            let mut cursor = idx;
            for seg in &seq[1..] {
                if cursor + 2 >= n
                    || body_tokens[cursor + 1].kind != TokenKind::Punct
                    || body_tokens[cursor + 1].value != "::"
                    || body_tokens[cursor + 2].kind != TokenKind::Identifier
                    || body_tokens[cursor + 2].normalized_ident() != seg
                {
                    matched = false;
                    break;
                }
                cursor += 2;
            }
            if matched {
                findings.push(BodyFinding {
                    construct: seq.join("::"),
                    line: tok.line,
                    reason: "forbidden path".to_string(),
                });
            }
        }

        if forbidden_calls.contains(ident) {
            findings.push(BodyFinding {
                construct: ident.to_string(),
                line: tok.line,
                reason: "forbidden call".to_string(),
            });
        }
        if forbidden_methods.contains(ident)
            && idx > 0
            && body_tokens[idx - 1].kind == TokenKind::Punct
            && body_tokens[idx - 1].value == "."
            && idx + 1 < n
            && body_tokens[idx + 1].kind == TokenKind::Delim
            && body_tokens[idx + 1].value == "("
        {
            findings.push(BodyFinding {
                construct: format!(".{ident}()"),
                line: tok.line,
                reason: "forbidden method call".to_string(),
            });
        }
        if ident == "ToString"
            && forbidden_methods.contains("to_string")
            && idx + 2 < n
            && body_tokens[idx + 1].kind == TokenKind::Punct
            && body_tokens[idx + 1].value == "::"
            && body_tokens[idx + 2].kind == TokenKind::Identifier
            && body_tokens[idx + 2].normalized_ident() == "to_string"
        {
            findings.push(BodyFinding {
                construct: "ToString::to_string".to_string(),
                line: tok.line,
                reason: "forbidden method call".to_string(),
            });
        }
    }
    (findings, gaps)
}

pub fn verify_upstream_anchor(repo_root: &Path, upstream: &str) -> Result<(), String> {
    let Some((rel_path, anchor)) = upstream.split_once('#') else {
        return Err("upstream must include path#anchor".to_string());
    };
    if anchor.contains('#') || rel_path.is_empty() || anchor.is_empty() {
        return Err("upstream must include path#anchor".to_string());
    }
    let full = repo_root.join(rel_path);
    let text = fs::read_to_string(&full).map_err(|_| format!("missing upstream: {upstream}"))?;
    if text.contains(anchor) {
        return Ok(());
    }
    for line in text.lines() {
        if line.starts_with('#') {
            let trimmed = line.trim_start_matches(['#', ' ']).trim();
            let mut slug = String::new();
            for ch in trimmed.chars() {
                if ch.is_alphanumeric() || ch == '_' || ch == '-' {
                    for lc in ch.to_lowercase() {
                        slug.push(lc);
                    }
                } else if ch == ' ' {
                    slug.push('-');
                }
            }
            if slug == anchor {
                return Ok(());
            }
        }
    }
    Err(format!("missing upstream: {upstream}"))
}

pub fn evaluate_source_rule_json(
    repo_root: &Path,
    rule_obj: &BTreeMap<String, JsonValue>,
) -> Result<Vec<JsonValue>, String> {
    let key = rule_obj
        .get("key")
        .and_then(JsonValue::as_str)
        .ok_or("invalid source rule key")?;
    let upstream = rule_obj
        .get("upstream")
        .and_then(JsonValue::as_str)
        .ok_or("invalid source rule upstream")?;
    verify_upstream_anchor(repo_root, upstream)?;
    let owner = rule_obj
        .get("owner")
        .and_then(JsonValue::as_str)
        .unwrap_or("");
    let level = rule_obj
        .get("level")
        .and_then(JsonValue::as_str)
        .unwrap_or("error");
    if !matches!(level, "error" | "warning") {
        return Err(format!("invalid source rule level: {level}"));
    }
    let file_rel = rule_obj
        .get("file")
        .and_then(JsonValue::as_str)
        .ok_or("invalid source rule file")?;
    let allowed_entries = json_str_vec(rule_obj.get("allowed_entries"))?;
    let exceptions = json_str_vec(rule_obj.get("exceptions"))?;

    let make_ctx = || {
        let mut m = BTreeMap::new();
        jput(&mut m, "rule", JsonValue::Str(key.to_string()));
        jput_str(&mut m, "view", "source_rule");
        jput(&mut m, "file", JsonValue::Str(file_rel.to_string()));
        jput(&mut m, "upstream", JsonValue::Str(upstream.to_string()));
        jput(&mut m, "owner", JsonValue::Str(owner.to_string()));
        jput(&mut m, "level", JsonValue::Str(level.to_string()));
        jput(
            &mut m,
            "allowed_entries",
            JsonValue::Array(
                allowed_entries
                    .iter()
                    .cloned()
                    .map(JsonValue::Str)
                    .collect(),
            ),
        );
        jput(
            &mut m,
            "exceptions",
            JsonValue::Array(exceptions.iter().cloned().map(JsonValue::Str).collect()),
        );
        m
    };

    let target_path = repo_root.join(file_rel);
    if !target_path.is_file() {
        let mut m = make_ctx();
        jput_str(&mut m, "status", "inspection_error");
        jput_str(&mut m, "reason", "registered source file not found");
        return Ok(vec![JsonValue::Object(m)]);
    }

    let extracted = match fs::read_to_string(&target_path)
        .map_err(|e| e.to_string())
        .and_then(|txt| {
            let (toks, cls) = tokenize_rust_source(&txt)?;
            let fns = extract_top_level_functions(&toks, &cls)?;
            Ok((toks, fns))
        }) {
        Ok(pair) => pair,
        Err(err) => {
            let mut m = make_ctx();
            jput_str(&mut m, "status", "inspection_error");
            jput(&mut m, "reason", JsonValue::Str(err));
            return Ok(vec![JsonValue::Object(m)]);
        }
    };
    let (tokens, all_fns) = extracted;

    let prefixes = json_str_vec(rule_obj.get("function_prefixes"))?;
    let exact_vec = json_str_vec(rule_obj.get("functions"))?;
    let exact_names: BTreeSet<String> = exact_vec.into_iter().collect();

    let matched_fns: Vec<&TopLevelFunction> = all_fns
        .iter()
        .filter(|f| exact_names.contains(&f.name) || prefixes.iter().any(|p| f.name.starts_with(p)))
        .collect();

    let mut seen_names = BTreeSet::new();
    let mut duplicates = BTreeSet::new();
    for f in &matched_fns {
        if !seen_names.insert(f.name.clone()) {
            duplicates.insert(f.name.clone());
        }
    }
    if !duplicates.is_empty() {
        let mut m = make_ctx();
        jput_str(&mut m, "status", "inspection_error");
        jput_str(
            &mut m,
            "reason",
            format!(
                "duplicate registered function definitions: {}",
                duplicates.into_iter().collect::<Vec<_>>().join(", ")
            ),
        );
        return Ok(vec![JsonValue::Object(m)]);
    }

    let missing_exact: Vec<String> = exact_names.difference(&seen_names).cloned().collect();
    let missing_prefixes: Vec<String> = prefixes
        .iter()
        .filter(|p| !seen_names.iter().any(|n| n.starts_with(*p)))
        .cloned()
        .collect();
    if !missing_exact.is_empty() || !missing_prefixes.is_empty() {
        let mut reasons = Vec::new();
        if !missing_exact.is_empty() {
            reasons.push(format!("missing functions: {}", missing_exact.join(", ")));
        }
        if !missing_prefixes.is_empty() {
            reasons.push(format!(
                "no functions matched prefixes: {}",
                missing_prefixes.join(", ")
            ));
        }
        let mut m = make_ctx();
        jput_str(&mut m, "status", "inspection_error");
        m.insert("reason".to_string(), JsonValue::Str(reasons.join("; ")));
        return Ok(vec![JsonValue::Object(m)]);
    }

    let forbidden_paths = json_nested_str_vec(rule_obj.get("forbidden_paths"))?;
    let forbidden_calls: BTreeSet<String> = json_str_vec(rule_obj.get("forbidden_calls"))?
        .into_iter()
        .collect();
    let forbidden_methods: BTreeSet<String> = json_str_vec(rule_obj.get("forbidden_methods"))?
        .into_iter()
        .collect();
    let forbidden_macros: BTreeSet<String> = json_str_vec(rule_obj.get("forbidden_macros"))?
        .into_iter()
        .collect();
    let allowed_macros: BTreeSet<String> = json_str_vec(rule_obj.get("allowed_macros"))?
        .into_iter()
        .collect();

    let mut results = Vec::new();
    for f in matched_fns {
        let body = &tokens[f.brace_start + 1..f.brace_end];
        let (findings, gaps) = scan_function_body(
            body,
            &forbidden_paths,
            &forbidden_calls,
            &forbidden_methods,
            &forbidden_macros,
            &allowed_macros,
        );
        for finding in findings {
            let mut m = make_ctx();
            jput_str(
                &mut m,
                "status",
                if level == "error" {
                    "violation"
                } else {
                    "warning"
                }
                .to_string(),
            );
            jput(&mut m, "function", JsonValue::Str(f.name.clone()));
            jput(
                &mut m,
                "function_line",
                JsonValue::Int(i64::try_from(f.line).unwrap_or(0)),
            );
            jput(
                &mut m,
                "line",
                JsonValue::Int(i64::try_from(finding.line).unwrap_or(0)),
            );
            jput(&mut m, "construct", JsonValue::Str(finding.construct));
            jput(&mut m, "reason", JsonValue::Str(finding.reason));
            results.push(JsonValue::Object(m));
        }
        for gap in gaps {
            let mut m = make_ctx();
            jput_str(&mut m, "status", "coverage_gap");
            jput(&mut m, "function", JsonValue::Str(f.name.clone()));
            jput(
                &mut m,
                "function_line",
                JsonValue::Int(i64::try_from(f.line).unwrap_or(0)),
            );
            jput(
                &mut m,
                "line",
                JsonValue::Int(i64::try_from(gap.line).unwrap_or(0)),
            );
            jput(&mut m, "construct", JsonValue::Str(gap.construct));
            jput(&mut m, "reason", JsonValue::Str(gap.reason));
            results.push(JsonValue::Object(m));
        }
    }

    if results.is_empty() {
        let mut m = make_ctx();
        jput(&mut m, "status", JsonValue::Str("pass".to_string()));
        jput(
            &mut m,
            "checked_functions",
            JsonValue::Array(seen_names.into_iter().map(JsonValue::Str).collect()),
        );
        results.push(JsonValue::Object(m));
    }
    Ok(results)
}

pub(crate) fn json_str_vec(val: Option<&JsonValue>) -> Result<Vec<String>, String> {
    let Some(v) = val else {
        return Ok(Vec::new());
    };
    let arr = v.as_array().ok_or("expected JSON string array")?;
    arr.iter()
        .map(|item| {
            item.as_str()
                .map(ToString::to_string)
                .ok_or_else(|| "expected string element".to_string())
        })
        .collect()
}

fn json_nested_str_vec(val: Option<&JsonValue>) -> Result<Vec<Vec<String>>, String> {
    let Some(v) = val else {
        return Ok(Vec::new());
    };
    let arr = v.as_array().ok_or("expected nested JSON array")?;
    arr.iter().map(|inner| json_str_vec(Some(inner))).collect()
}
