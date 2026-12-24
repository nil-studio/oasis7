//! Cargo dep-info (`.d`) path unescaping, validation, and checkout-root rewriting.

pub fn unescape_dep_info_paths(raw: &str) -> Result<Vec<String>, String> {
    let folded = raw.replace("\\\r\n", " ").replace("\\\n", " ");
    let mut paths = Vec::new();
    for line in folded.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let after_colon = find_dep_info_colon(trimmed)
            .map(|idx| &trimmed[idx + 1..])
            .unwrap_or(trimmed);
        let bytes = after_colon.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= bytes.len() {
                break;
            }
            let mut token = Vec::new();
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                if bytes[i] == b'\\' {
                    i += 1;
                    if i >= bytes.len() {
                        return Err("dangling escape in dep-info file".to_string());
                    }
                    token.push(bytes[i]);
                    i += 1;
                } else {
                    token.push(bytes[i]);
                    i += 1;
                }
            }
            let s = String::from_utf8(token)
                .map_err(|_| "non-UTF-8 path in dep-info file".to_string())?;
            if !s.is_empty() {
                paths.push(s);
            }
        }
    }
    Ok(paths)
}

fn find_dep_info_colon(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b':' {
            return Some(i);
        }
        i += 1;
    }
    None
}

pub fn escape_dep_info_path(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            ' ' | '\\' | '#' | '$' | ':' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

pub fn validate_and_rewrite_dep_info(
    content: &str,
    old_root: &str,
    new_root: &str,
    cargo_roots: &[String],
) -> Result<String, String> {
    let folded = content.replace("\\\r\n", " ").replace("\\\n", " ");
    let mut out_lines = Vec::new();
    let old_prefix = old_root.trim_end_matches('/');
    let new_prefix = new_root.trim_end_matches('/');
    let norm_cargo: Vec<&str> = cargo_roots
        .iter()
        .map(|s| s.trim_end_matches('/'))
        .filter(|s| !s.is_empty())
        .collect();

    for line in folded.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some(colon_idx) = find_dep_info_colon(line) else {
            return Err("invalid dep-info line missing ':' separator".to_string());
        };
        let target_raw = unescape_single_token(line[..colon_idx].trim())?;
        let target_rewritten =
            rewrite_dep_token(&target_raw, old_prefix, new_prefix, &norm_cargo, true)?;
        let deps = unescape_dep_info_paths(&line[colon_idx..])?;
        let mut rewritten_deps = Vec::with_capacity(deps.len());
        for dep in deps {
            rewritten_deps.push(escape_dep_info_path(&rewrite_dep_token(
                &dep,
                old_prefix,
                new_prefix,
                &norm_cargo,
                false,
            )?));
        }
        out_lines.push(format!(
            "{}: {}",
            escape_dep_info_path(&target_rewritten),
            rewritten_deps.join(" ")
        ));
    }
    Ok(if out_lines.is_empty() {
        String::new()
    } else {
        format!("{}\n", out_lines.join("\n"))
    })
}

fn unescape_single_token(raw: &str) -> Result<String, String> {
    let bytes = raw.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 1;
            if i >= bytes.len() {
                return Err("dangling escape in dep-info target".to_string());
            }
            out.push(bytes[i]);
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "non-UTF-8 dep-info target".to_string())
}

fn rewrite_dep_token(
    tok: &str,
    old_root: &str,
    new_root: &str,
    cargo_roots: &[&str],
    allow_relative: bool,
) -> Result<String, String> {
    if tok.contains('\0') || tok.contains('\\') {
        return Err(format!("unsafe dep-info path: {tok}"));
    }
    for seg in tok.split('/') {
        if seg == ".." {
            return Err(format!("dep-info traversal forbidden: {tok}"));
        }
    }
    if tok == old_root {
        return Ok(new_root.to_string());
    }
    if let Some(rest) = tok
        .strip_prefix(old_root)
        .and_then(|s| s.strip_prefix('/'))
    {
        return Ok(format!("{new_root}/{rest}"));
    }
    if tok.starts_with('/') {
        if tok == new_root
            || tok
                .strip_prefix(new_root)
                .is_some_and(|s| s.starts_with('/'))
        {
            return Ok(tok.to_string());
        }
        for cr in cargo_roots {
            if tok == *cr || tok.strip_prefix(*cr).is_some_and(|s| s.starts_with('/')) {
                return Ok(tok.to_string());
            }
        }
        return Err(format!("out-of-root dep-info dependency forbidden: {tok}"));
    }
    if allow_relative || !tok.is_empty() {
        Ok(tok.to_string())
    } else {
        Err("empty dep-info path".to_string())
    }
}


