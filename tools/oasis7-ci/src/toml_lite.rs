//! Deterministic, strongly-validated pure-Rust TOML subset parser.
//!
//! Supports `#` comments, `[section]`, `[section.subsection]`, `[[array_of_tables]]`,
//! dotted keys, basic/literal strings, integers, booleans, inline arrays `[...]`,
//! and inline tables `{ key = val, ... }`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub type TomlTable = BTreeMap<String, TomlValue>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TomlValue {
    Str(String),
    Int(i64),
    Bool(bool),
    Array(Vec<TomlValue>),
    Table(TomlTable),
}

impl TomlValue {
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s),
            _ => None,
        }
    }
    #[must_use]
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Self::Int(v) => Some(*v),
            _ => None,
        }
    }
    #[must_use]
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(v) => Some(*v),
            _ => None,
        }
    }
    #[must_use]
    pub fn as_array(&self) -> Option<&[TomlValue]> {
        match self {
            Self::Array(v) => Some(v),
            _ => None,
        }
    }
    #[must_use]
    pub fn as_table(&self) -> Option<&TomlTable> {
        match self {
            Self::Table(t) => Some(t),
            _ => None,
        }
    }
    #[must_use]
    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::Str(_) => "string",
            Self::Int(_) => "integer",
            Self::Bool(_) => "boolean",
            Self::Array(_) => "array",
            Self::Table(_) => "table",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TomlError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for TomlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "TOML parse error at line {}: {}",
            self.line, self.message
        )
    }
}

impl std::error::Error for TomlError {}

fn err_at<T>(line: usize, msg: impl Into<String>) -> Result<T, TomlError> {
    Err(TomlError {
        line,
        message: msg.into(),
    })
}

pub fn parse_toml(input: &str) -> Result<TomlTable, TomlError> {
    if input.contains('\0') {
        return err_at(1, "NUL byte is not allowed in TOML input");
    }
    Parser::new(input).parse_document()
}

struct Parser<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    line: usize,
    root: TomlTable,
    current_path: Vec<String>,
    explicit_tables: BTreeSet<Vec<String>>,
    dotted_tables: BTreeSet<Vec<String>>,
    sealed_values: BTreeSet<Vec<String>>,
    aot_paths: BTreeSet<Vec<String>>,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
            line: 1,
            root: TomlTable::new(),
            current_path: Vec::new(),
            explicit_tables: BTreeSet::new(),
            dotted_tables: BTreeSet::new(),
            sealed_values: BTreeSet::new(),
            aot_paths: BTreeSet::new(),
        }
    }

    fn err<T>(&self, msg: impl Into<String>) -> Result<T, TomlError> {
        err_at(self.line, msg)
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.pos + offset).copied()
    }

    fn skip_inline_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t')) {
            self.pos += 1;
        }
    }

    fn skip_comment_to_eol(&mut self) -> Result<(), TomlError> {
        if self.peek() == Some(b'#') {
            self.pos += 1;
            while let Some(b) = self.peek() {
                if b == b'\n' || b == b'\r' {
                    break;
                }
                if b < 0x20 && b != b'\t' {
                    return self.err("control character forbidden inside TOML comment");
                }
                self.pos += 1;
            }
        }
        Ok(())
    }

    fn try_consume_newline(&mut self) -> Result<bool, TomlError> {
        match self.peek() {
            Some(b'\n') => {
                self.pos += 1;
                self.line += 1;
                Ok(true)
            }
            Some(b'\r') => {
                if self.peek_at(1) != Some(b'\n') {
                    return self.err("bare CR without LF is invalid in TOML");
                }
                self.pos += 2;
                self.line += 1;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    fn consume_newline_or_eof(&mut self) -> Result<(), TomlError> {
        self.skip_inline_ws();
        self.skip_comment_to_eol()?;
        if self.peek().is_none() || self.try_consume_newline()? {
            return Ok(());
        }
        self.err(format!(
            "unexpected trailing token '{}' after TOML statement",
            self.bytes[self.pos] as char
        ))
    }

    fn skip_ws_and_comments_multiline(&mut self) -> Result<(), TomlError> {
        loop {
            self.skip_inline_ws();
            self.skip_comment_to_eol()?;
            if !self.try_consume_newline()? {
                break;
            }
        }
        Ok(())
    }

    fn parse_document(&mut self) -> Result<TomlTable, TomlError> {
        while self.pos < self.bytes.len() {
            self.skip_ws_and_comments_multiline()?;
            if self.pos >= self.bytes.len() {
                break;
            }
            if self.peek() == Some(b'[') {
                if self.peek_at(1) == Some(b'[') {
                    self.parse_aot_header()?;
                } else {
                    self.parse_table_header()?;
                }
            } else {
                let stmt_line = self.line;
                let key_path = self.parse_key_path()?;
                self.skip_inline_ws();
                if self.peek() != Some(b'=') {
                    return err_at(stmt_line, "expected '=' after key");
                }
                self.pos += 1;
                self.skip_inline_ws();
                let val = self.parse_value()?;
                self.consume_newline_or_eof()?;
                let base = self.current_path.clone();
                self.insert_key_value(&base, &key_path, val, stmt_line)?;
            }
        }
        Ok(std::mem::take(&mut self.root))
    }

    fn parse_table_header(&mut self) -> Result<(), TomlError> {
        let hline = self.line;
        self.pos += 1;
        let path = self.parse_key_path()?;
        self.skip_inline_ws();
        if self.peek() != Some(b']') {
            return err_at(hline, "expected closing ']' in table header");
        }
        self.pos += 1;
        self.consume_newline_or_eof()?;

        if self.is_defined_or_sealed(&path) {
            return err_at(
                hline,
                format!("duplicate or conflicting table [{}]", path.join(".")),
            );
        }
        let _ = navigate_or_create_table(&mut self.root, &path, &self.sealed_values, hline)?;
        self.explicit_tables.insert(path.clone());
        self.current_path = path;
        Ok(())
    }

    fn parse_aot_header(&mut self) -> Result<(), TomlError> {
        let hline = self.line;
        self.pos += 2;
        let path = self.parse_key_path()?;
        self.skip_inline_ws();
        if self.peek() != Some(b']') || self.peek_at(1) != Some(b']') {
            return err_at(hline, "expected closing ']]' in array-of-tables header");
        }
        self.pos += 2;
        self.consume_newline_or_eof()?;

        if self.sealed_values.contains(&path)
            || self.explicit_tables.contains(&path)
            || self.dotted_tables.contains(&path)
        {
            return err_at(
                hline,
                format!(
                    "cannot redefine [{}] as [[{}]]",
                    path.join("."),
                    path.join(".")
                ),
            );
        }

        let (parent_path, last_key) = path.split_at(path.len() - 1);
        let parent_tbl =
            navigate_or_create_table(&mut self.root, parent_path, &self.sealed_values, hline)?;
        let entry = parent_tbl
            .entry(last_key[0].clone())
            .or_insert_with(|| TomlValue::Array(Vec::new()));
        let TomlValue::Array(items) = entry else {
            return err_at(
                hline,
                format!("cannot append [[{}]] into non-array", path.join(".")),
            );
        };
        items.push(TomlValue::Table(TomlTable::new()));

        for set in [
            &mut self.explicit_tables,
            &mut self.dotted_tables,
            &mut self.sealed_values,
            &mut self.aot_paths,
        ] {
            set.retain(|p| !(p.len() > path.len() && p.starts_with(&path)));
        }
        self.aot_paths.insert(path.clone());
        self.current_path = path;
        Ok(())
    }

    fn is_defined_or_sealed(&self, path: &Vec<String>) -> bool {
        self.sealed_values.contains(path)
            || self.explicit_tables.contains(path)
            || self.dotted_tables.contains(path)
            || self.aot_paths.contains(path)
    }

    fn insert_key_value(
        &mut self,
        base_path: &[String],
        rel_key: &[String],
        val: TomlValue,
        stmt_line: usize,
    ) -> Result<(), TomlError> {
        let mut prefix = base_path.to_vec();
        for seg in &rel_key[..rel_key.len() - 1] {
            prefix.push(seg.clone());
            if self.sealed_values.contains(&prefix) || self.aot_paths.contains(&prefix) {
                return err_at(
                    stmt_line,
                    format!("cannot extend sealed key '{}'", prefix.join(".")),
                );
            }
            self.dotted_tables.insert(prefix.clone());
        }

        let leaf = &rel_key[rel_key.len() - 1];
        let mut leaf_path = prefix.clone();
        leaf_path.push(leaf.clone());
        if self.is_defined_or_sealed(&leaf_path) {
            return err_at(
                stmt_line,
                format!("duplicate key '{}'", leaf_path.join(".")),
            );
        }

        let target_tbl =
            navigate_or_create_table(&mut self.root, &prefix, &self.sealed_values, stmt_line)?;
        if target_tbl.contains_key(leaf) {
            return err_at(
                stmt_line,
                format!("duplicate key '{}'", leaf_path.join(".")),
            );
        }
        record_sealed_tree(&mut self.sealed_values, &leaf_path, &val);
        target_tbl.insert(leaf.clone(), val);
        Ok(())
    }

    fn parse_key_path(&mut self) -> Result<Vec<String>, TomlError> {
        let mut parts = Vec::new();
        loop {
            self.skip_inline_ws();
            parts.push(self.parse_single_key()?);
            self.skip_inline_ws();
            if self.peek() == Some(b'.') {
                self.pos += 1;
            } else {
                break;
            }
        }
        Ok(parts)
    }

    fn parse_single_key(&mut self) -> Result<String, TomlError> {
        match self.peek() {
            Some(b'"') => {
                if self.peek_at(1) == Some(b'"') && self.peek_at(2) == Some(b'"') {
                    return self.err("multi-line strings are not allowed as TOML keys");
                }
                self.parse_string(b'"', false)
            }
            Some(b'\'') => {
                if self.peek_at(1) == Some(b'\'') && self.peek_at(2) == Some(b'\'') {
                    return self.err("multi-line literal strings are not allowed as TOML keys");
                }
                self.parse_string(b'\'', false)
            }
            Some(b) if is_bare_key_byte(b) => {
                let start = self.pos;
                while matches!(self.peek(), Some(c) if is_bare_key_byte(c)) {
                    self.pos += 1;
                }
                Ok(self.src[start..self.pos].to_string())
            }
            _ => self.err("expected bare or quoted TOML key"),
        }
    }

    fn parse_value(&mut self) -> Result<TomlValue, TomlError> {
        match self.peek() {
            Some(q @ (b'"' | b'\'')) => {
                let multi = self.peek_at(1) == Some(q) && self.peek_at(2) == Some(q);
                self.parse_string(q, multi).map(TomlValue::Str)
            }
            Some(b'[') => self.parse_inline_array(),
            Some(b'{') => self.parse_inline_table(),
            Some(b't' | b'f') => self.parse_boolean(),
            Some(b'+' | b'-' | b'0'..=b'9') => self.parse_integer(),
            Some(other) => self.err(format!("unexpected value start '{}'", other as char)),
            None => self.err("unexpected end of input while parsing value"),
        }
    }

    fn parse_string(&mut self, quote: u8, multiline: bool) -> Result<String, TomlError> {
        let is_basic = quote == b'"';
        self.pos += if multiline { 3 } else { 1 };
        if multiline {
            let _ = self.try_consume_newline()?;
        }
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if multiline {
                if b == quote && self.peek_at(1) == Some(quote) && self.peek_at(2) == Some(quote) {
                    self.pos += 3;
                    return Ok(out);
                }
                if self.try_consume_newline()? {
                    out.push('\n');
                    continue;
                }
            } else {
                if b == quote {
                    self.pos += 1;
                    return Ok(out);
                }
                if b == b'\n' || b == b'\r' {
                    return self.err("unterminated single-line string");
                }
            }
            if is_basic && b == b'\\' {
                self.pos += 1;
                if multiline && matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
                    let mut saw_nl = false;
                    while self.peek() == Some(b' ') || self.peek() == Some(b'\t') || {
                        let nl = self.try_consume_newline()?;
                        saw_nl |= nl;
                        nl
                    } {
                        if matches!(self.peek(), Some(b' ' | b'\t')) {
                            self.pos += 1;
                        }
                    }
                    if !saw_nl {
                        return self.err("invalid line-ending backslash escape");
                    }
                } else {
                    out.push(self.parse_escape_sequence()?);
                }
                continue;
            }
            if b < 0x20 && b != b'\t' {
                return self.err("control character forbidden in string");
            }
            let Some(ch) = self.src[self.pos..].chars().next() else {
                break;
            };
            self.pos += ch.len_utf8();
            out.push(ch);
        }
        self.err("unterminated string literal")
    }

    fn parse_escape_sequence(&mut self) -> Result<char, TomlError> {
        let Some(esc) = self.peek() else {
            return self.err("unterminated escape sequence");
        };
        self.pos += 1;
        match esc {
            b'b' => Ok('\x08'),
            b't' => Ok('\t'),
            b'n' => Ok('\n'),
            b'f' => Ok('\x0c'),
            b'r' => Ok('\r'),
            b'"' => Ok('"'),
            b'\\' => Ok('\\'),
            b'u' => self.parse_unicode_escape(4),
            b'U' => self.parse_unicode_escape(8),
            other => self.err(format!("invalid string escape '\\{}'", other as char)),
        }
    }

    fn parse_unicode_escape(&mut self, digits: usize) -> Result<char, TomlError> {
        if self.pos + digits > self.bytes.len() {
            return self.err("truncated unicode escape");
        }
        let slice = &self.src[self.pos..self.pos + digits];
        if !slice.bytes().all(|b| b.is_ascii_hexdigit()) {
            return self.err(format!("invalid hex in unicode escape '{slice}'"));
        }
        self.pos += digits;
        let code = u32::from_str_radix(slice, 16).unwrap_or(u32::MAX);
        char::from_u32(code).ok_or_else(|| TomlError {
            line: self.line,
            message: format!("invalid unicode scalar value U+{code:04X}"),
        })
    }

    fn parse_boolean(&mut self) -> Result<TomlValue, TomlError> {
        let rest = &self.src[self.pos..];
        for (kw, val) in [("true", true), ("false", false)] {
            if let Some(after) = rest.strip_prefix(kw)
                && is_value_boundary(after.as_bytes().first().copied())
            {
                self.pos += kw.len();
                return Ok(TomlValue::Bool(val));
            }
        }
        self.err("invalid boolean literal")
    }

    fn parse_integer(&mut self) -> Result<TomlValue, TomlError> {
        let start = self.pos;
        while !is_value_boundary(self.peek()) {
            self.pos += 1;
        }
        let raw = &self.src[start..self.pos];
        let digits = raw.strip_prefix(['+', '-']).unwrap_or(raw);
        if digits.is_empty()
            || digits.starts_with('_')
            || digits.ends_with('_')
            || digits.contains("__")
            || !digits.bytes().all(|b| b.is_ascii_digit() || b == b'_')
        {
            return self.err(format!("invalid integer literal '{raw}'"));
        }
        let cleaned = raw.replace('_', "");
        let unsigned = cleaned.strip_prefix(['+', '-']).unwrap_or(&cleaned);
        if unsigned.len() > 1 && unsigned.starts_with('0') {
            return self.err(format!("leading zeros are invalid in TOML integer '{raw}'"));
        }
        cleaned
            .parse::<i64>()
            .map(TomlValue::Int)
            .map_err(|_| TomlError {
                line: self.line,
                message: format!("integer literal out of 64-bit signed range: '{raw}'"),
            })
    }

    fn parse_inline_array(&mut self) -> Result<TomlValue, TomlError> {
        self.pos += 1;
        let mut items = Vec::new();
        loop {
            self.skip_ws_and_comments_multiline()?;
            if self.peek() == Some(b']') {
                self.pos += 1;
                return Ok(TomlValue::Array(items));
            }
            items.push(self.parse_value()?);
            self.skip_ws_and_comments_multiline()?;
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(TomlValue::Array(items));
                }
                _ => return self.err("expected ',' or ']' inside array"),
            }
        }
    }

    fn parse_inline_table(&mut self) -> Result<TomlValue, TomlError> {
        let tbl_line = self.line;
        self.pos += 1;
        let mut tbl = TomlTable::new();
        let mut local_sealed = BTreeSet::new();
        self.skip_inline_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(TomlValue::Table(tbl));
        }
        loop {
            self.skip_inline_ws();
            let key_path = self.parse_key_path()?;
            self.skip_inline_ws();
            if self.peek() != Some(b'=') {
                return err_at(tbl_line, "expected '=' inside inline table");
            }
            self.pos += 1;
            self.skip_inline_ws();
            let val = self.parse_value()?;

            let (prefix, leaf_slice) = key_path.split_at(key_path.len() - 1);
            let leaf = &leaf_slice[0];
            if local_sealed.contains(&key_path) {
                return err_at(
                    tbl_line,
                    format!("duplicate key '{}' in inline table", key_path.join(".")),
                );
            }
            let dest = navigate_or_create_table(&mut tbl, prefix, &local_sealed, tbl_line)?;
            if dest.contains_key(leaf) {
                return err_at(
                    tbl_line,
                    format!("duplicate key '{}' in inline table", key_path.join(".")),
                );
            }
            record_sealed_tree(&mut local_sealed, &key_path, &val);
            dest.insert(leaf.clone(), val);

            self.skip_inline_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                    self.skip_inline_ws();
                    if self.peek() == Some(b'}') {
                        return err_at(
                            tbl_line,
                            "trailing comma is not allowed in TOML 1.0 inline tables",
                        );
                    }
                }
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(TomlValue::Table(tbl));
                }
                _ => {
                    return err_at(
                        tbl_line,
                        "expected ',' or '}' inside single-line inline table",
                    );
                }
            }
        }
    }
}

fn is_bare_key_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn is_value_boundary(next: Option<u8>) -> bool {
    matches!(
        next,
        None | Some(b' ' | b'\t' | b'\r' | b'\n' | b'#' | b',' | b']' | b'}')
    )
}

fn record_sealed_tree(sealed: &mut BTreeSet<Vec<String>>, prefix: &[String], val: &TomlValue) {
    sealed.insert(prefix.to_vec());
    if let TomlValue::Table(sub) = val {
        for (k, v) in sub {
            let mut next = prefix.to_vec();
            next.push(k.clone());
            record_sealed_tree(sealed, &next, v);
        }
    }
}

fn navigate_or_create_table<'a>(
    root: &'a mut TomlTable,
    path: &[String],
    sealed_values: &BTreeSet<Vec<String>>,
    line: usize,
) -> Result<&'a mut TomlTable, TomlError> {
    let mut cur = root;
    let mut traversed = Vec::with_capacity(path.len());
    for seg in path {
        traversed.push(seg.clone());
        let joined = traversed.join(".");
        if sealed_values.contains(&traversed) {
            return err_at(line, format!("cannot reopen sealed value '{joined}'"));
        }
        let val = cur
            .entry(seg.clone())
            .or_insert_with(|| TomlValue::Table(TomlTable::new()));
        cur = match val {
            TomlValue::Table(t) => t,
            TomlValue::Array(items) => match items.last_mut() {
                Some(TomlValue::Table(t)) => t,
                _ => return err_at(line, format!("cannot index non-table array '{joined}'")),
            },
            other => {
                return err_at(
                    line,
                    format!("'{joined}' already defined as {}", other.kind_name()),
                );
            }
        };
    }
    Ok(cur)
}
