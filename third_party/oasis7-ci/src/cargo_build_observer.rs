//! Cargo companion binary lexical dependency scanner (`scan-bin-deps`) and
//! `--unit-graph` / JSON build stream observer (`parse-build-stream`).
//!
//! Uses `crate::rust_lexer` and `std` only (`R1`, `R2`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use crate::json_lite::{JsonValue, parse_json_strict};
use crate::rust_lexer::{RustToken, TokenKind, tokenize_rust_source};
use crate::toml_lite::{TomlValue, parse_toml};

fn unquote_rust_str(lit: &str) -> Option<String> {
    if let Some(inner) = lit.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next()? {
                    '\\' => out.push('\\'),
                    '"' => out.push('"'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    _ => return None,
                }
            } else {
                out.push(c);
            }
        }
        return Some(out);
    }
    if let Some(rest) = lit.strip_prefix('r') {
        let hashes = rest.bytes().take_while(|&b| b == b'#').count();
        let after = &rest[hashes..];
        if let Some(body) = after.strip_prefix('"') {
            let suffix = format!("\"{}", "#".repeat(hashes));
            if let Some(inner) = body.strip_suffix(&suffix) {
                return Some(inner.to_string());
            }
        }
    }
    None
}

fn extract_bin_exe_from_str(s: &str, used: &mut BTreeSet<String>, uncertain: &mut bool) {
    let prefix = "CARGO_BIN_EXE_";
    let mut rest = s;
    while let Some(pos) = rest.find(prefix) {
        let after = &rest[pos + prefix.len()..];
        let name_len = after
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
            .count();
        if name_len == 0 {
            *uncertain = true;
            rest = after;
        } else {
            used.insert(after[..name_len].to_string());
            rest = &after[name_len..];
        }
    }
}

fn parse_path_attr_value(tokens: &[RustToken], attr_start: usize) -> Option<(String, usize)> {
    // Expects: # [ path = "literal" ]
    if tokens.get(attr_start)?.value != "#" {
        return None;
    }
    if tokens.get(attr_start + 1)?.value != "[" {
        return None;
    }
    if tokens.get(attr_start + 2)?.normalized_ident() != "path" {
        return None;
    }
    if tokens.get(attr_start + 3)?.value != "=" {
        return None;
    }
    let lit = tokens.get(attr_start + 4)?;
    if lit.kind != TokenKind::Literal {
        return None;
    }
    if tokens.get(attr_start + 5)?.value != "]" {
        return None;
    }
    let val = unquote_rust_str(&lit.value)?;
    Some((val, attr_start + 6))
}

fn skip_attrs(tokens: &[RustToken], mut idx: usize) -> usize {
    while idx < tokens.len() && tokens[idx].value == "#" && tokens.get(idx + 1).is_some_and(|t| t.value == "[") {
        let mut depth = 0usize;
        idx += 1;
        while idx < tokens.len() {
            if tokens[idx].value == "[" {
                depth += 1;
            } else if tokens[idx].value == "]" {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    idx += 1;
                    break;
                }
            }
            idx += 1;
        }
    }
    idx
}

fn skip_visibility(tokens: &[RustToken], mut idx: usize) -> usize {
    if tokens.get(idx).is_some_and(|t| t.kind == TokenKind::Identifier && t.normalized_ident() == "pub") {
        idx += 1;
        if tokens.get(idx).is_some_and(|t| t.value == "(") {
            let mut depth = 0usize;
            while idx < tokens.len() {
                if tokens[idx].value == "(" {
                    depth += 1;
                } else if tokens[idx].value == ")" {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        idx += 1;
                        break;
                    }
                }
                idx += 1;
            }
        }
    }
    idx
}

fn scan_rust_test_cargo_bin_exe_deps(entry_file: &Path) -> (BTreeSet<String>, bool) {
    let mut used = BTreeSet::new();
    let mut visited = BTreeSet::new();
    let entry_root = entry_file.canonicalize().unwrap_or_else(|_| entry_file.to_path_buf());
    let mut stack = vec![(entry_root.clone(), false)];
    let base_dir = entry_file.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut uncertain = false;

    while let Some((path, is_included)) = stack.pop() {
        if visited.contains(&(path.clone(), is_included)) {
            continue;
        }
        if !path.is_file() {
            uncertain = true;
            continue;
        }
        visited.insert((path.clone(), is_included));
        let Ok(text) = fs::read_to_string(&path) else {
            uncertain = true;
            continue;
        };
        let Ok((tokens, closing)) = tokenize_rust_source(&text) else {
            uncertain = true;
            continue;
        };

        let parent = path.parent().unwrap_or(&base_dir);
        let stem_dir = path.with_extension("");
        let mut i = 0usize;
        let mut covered_mod_idx = BTreeSet::new();
        let mut inline_dirs: Vec<(usize, PathBuf)> = Vec::new();

        while i < tokens.len() {
            while let Some(&(end_idx, _)) = inline_dirs.last() {
                if i >= end_idx {
                    inline_dirs.pop();
                } else {
                    break;
                }
            }
            let cur_dir = inline_dirs.last().map(|(_, d)| d.clone());
            let tok = &tokens[i];
            // 1. env!("CARGO_BIN_EXE_...") / option_env!("CARGO_BIN_EXE_...") with (), [], or {}
            if tok.kind == TokenKind::Identifier
                && matches!(tok.normalized_ident(), "env" | "option_env")
                && tokens.get(i + 1).is_some_and(|t| t.value == "!")
            {
                let close_delim = match tokens.get(i + 2).map(|t| t.value.as_str()) {
                    Some("(") => Some(")"),
                    Some("[") => Some("]"),
                    Some("{") => Some("}"),
                    _ => None,
                };
                if let Some(expected_close) = close_delim
                    && let Some(arg) = tokens.get(i + 3)
                    && arg.kind == TokenKind::Literal
                    && let Some(s) = unquote_rust_str(&arg.value)
                {
                    if s.contains("CARGO_BIN_EXE_") {
                        extract_bin_exe_from_str(&s, &mut used, &mut uncertain);
                    }
                    if tokens
                        .get(i + 4)
                        .is_some_and(|t| t.value != expected_close && t.value != ",")
                    {
                        uncertain = true;
                    }
                } else {
                    uncertain = true;
                }
            }
            // Any other string literal referencing CARGO_BIN_EXE_ (or unparseable escape)
            else if tok.kind == TokenKind::Literal
                && (tok.value.starts_with('"')
                    || tok.value.starts_with("r\"")
                    || tok.value.starts_with("r#"))
            {
                if let Some(s) = unquote_rust_str(&tok.value) {
                    if s.contains("CARGO_BIN_EXE_") {
                        extract_bin_exe_from_str(&s, &mut used, &mut uncertain);
                    }
                } else {
                    uncertain = true;
                }
            }

            // 2. include!("...") / include!["..."] / include!{"..."}
            if tok.kind == TokenKind::Identifier
                && tok.normalized_ident() == "include"
                && tokens.get(i + 1).is_some_and(|t| t.value == "!")
            {
                let close_delim = match tokens.get(i + 2).map(|t| t.value.as_str()) {
                    Some("(") => Some(")"),
                    Some("[") => Some("]"),
                    Some("{") => Some("}"),
                    _ => None,
                };
                if let Some(expected_close) = close_delim
                    && let Some(arg) = tokens.get(i + 3)
                    && arg.kind == TokenKind::Literal
                    && tokens.get(i + 4).is_some_and(|t| t.value == expected_close)
                    && let Some(rel) = unquote_rust_str(&arg.value)
                {
                    let inc_path = parent.join(rel);
                    stack.push((inc_path.canonicalize().unwrap_or(inc_path), true));
                } else {
                    uncertain = true;
                }
            }

            // 3. #[cfg_attr(..., path = "...")] can redirect module resolution
            if tok.value == "#"
                && tokens.get(i + 1).is_some_and(|t| t.value == "[")
                && tokens
                    .get(i + 2)
                    .is_some_and(|t| t.kind == TokenKind::Identifier && t.normalized_ident() == "cfg_attr")
            {
                let mut depth = 0usize;
                let mut k = i + 1;
                let mut mentions_path = false;
                while k < tokens.len() {
                    let tv = &tokens[k];
                    if tv.value == "[" {
                        depth += 1;
                    } else if tv.value == "]" {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            break;
                        }
                    } else if tv.kind == TokenKind::Identifier && tv.normalized_ident() == "path" {
                        mentions_path = true;
                        break;
                    }
                    k += 1;
                }
                if mentions_path {
                    uncertain = true;
                }
            }

            // 4. #[path = "..."] [attrs...] [pub...] mod foo; or mod foo { ... }
            let is_path_attr = tok.value == "#"
                && tokens.get(i + 1).is_some_and(|t| t.value == "[")
                && tokens
                    .get(i + 2)
                    .is_some_and(|t| t.kind == TokenKind::Identifier && t.normalized_ident() == "path");
            if is_path_attr && parse_path_attr_value(&tokens, i).is_none() {
                uncertain = true;
            }
            if let Some((rel, after_attr)) = parse_path_attr_value(&tokens, i) {
                let mut j = skip_attrs(&tokens, after_attr);
                j = skip_visibility(&tokens, j);
                if tokens.get(j).is_some_and(|t| t.kind == TokenKind::Identifier && t.normalized_ident() == "mod")
                    && tokens.get(j + 1).is_some_and(|t| t.kind == TokenKind::Identifier)
                {
                    let delim = tokens.get(j + 2).map(|t| t.value.as_str());
                    if delim == Some(";") {
                        covered_mod_idx.insert(j);
                        let hits: Vec<PathBuf> = if let Some(idir) = cur_dir.as_deref() {
                            let c = idir.join(&rel);
                            if c.is_file() { vec![c.canonicalize().unwrap_or(c)] } else { vec![] }
                        } else {
                            [parent.join(&rel), stem_dir.join(&rel), base_dir.join(&rel)]
                                .into_iter()
                                .filter(|c| c.is_file())
                                .map(|c| c.canonicalize().unwrap_or(c))
                                .collect()
                        };
                        if hits.is_empty() {
                            uncertain = true;
                        } else {
                            stack.extend(hits.into_iter().map(|h| (h, false)));
                        }
                    } else if delim == Some("{")
                        && let Some(&close_idx) = closing.get(&(j + 2))
                    {
                        covered_mod_idx.insert(j);
                        let next_dir = cur_dir.as_deref().unwrap_or(parent).join(&rel);
                        inline_dirs.push((close_idx, next_dir));
                    }
                }
            }

            if is_included && tok.kind == TokenKind::Identifier && tok.normalized_ident() == "mod" {
                uncertain = true;
            }

            // 5. Bare `mod foo;` or inline `mod foo { ... }`
            if tok.kind == TokenKind::Identifier
                && tok.normalized_ident() == "mod"
                && !covered_mod_idx.contains(&i)
                && let Some(name_tok) = tokens.get(i + 1)
                && name_tok.kind == TokenKind::Identifier
            {
                let mname = name_tok.normalized_ident();
                let delim = tokens.get(i + 2).map(|t| t.value.as_str());
                if delim == Some(";") {
                    let hits: Vec<PathBuf> = if let Some(idir) = cur_dir.as_deref() {
                        [idir.join(format!("{mname}.rs")), idir.join(mname).join("mod.rs")]
                            .into_iter()
                            .filter(|c| c.is_file())
                            .map(|c| c.canonicalize().unwrap_or(c))
                            .collect()
                    } else {
                        [
                            parent.join(format!("{mname}.rs")),
                            parent.join(mname).join("mod.rs"),
                            stem_dir.join(format!("{mname}.rs")),
                            stem_dir.join(mname).join("mod.rs"),
                            base_dir.join(format!("{mname}.rs")),
                            base_dir.join(mname).join("mod.rs"),
                        ]
                        .into_iter()
                        .filter(|c| c.is_file())
                        .map(|c| c.canonicalize().unwrap_or(c))
                        .collect()
                    };
                    if hits.is_empty() {
                        uncertain = true;
                    } else {
                        stack.extend(hits.into_iter().map(|h| (h, false)));
                    }
                } else if delim == Some("{")
                    && let Some(&close_idx) = closing.get(&(i + 2))
                {
                    let next_dir = if let Some(idir) = cur_dir.as_deref() {
                        idir.join(mname)
                    } else if path == entry_root
                        || path.file_name().and_then(|s| s.to_str()) == Some("mod.rs")
                        || path.file_name().and_then(|s| s.to_str()) == Some("main.rs")
                        || path.file_name().and_then(|s| s.to_str()) == Some("lib.rs")
                    {
                        parent.join(mname)
                    } else {
                        stem_dir.join(mname)
                    };
                    inline_dirs.push((close_idx, next_dir));
                }
            }
            i += 1;
        }
    }
    (used, uncertain)
}

fn has_active_tests(entry: &BTreeMap<String, JsonValue>) -> bool {
    let tests: BTreeSet<&str> = entry
        .get("tests")
        .and_then(JsonValue::as_array)
        .map(|a| a.iter().filter_map(JsonValue::as_str).collect())
        .unwrap_or_default();
    let ignored: BTreeSet<&str> = entry
        .get("ignored_tests")
        .and_then(JsonValue::as_array)
        .map(|a| a.iter().filter_map(JsonValue::as_str).collect())
        .unwrap_or_default();
    tests.difference(&ignored).next().is_some()
}

pub fn run_scan_bin_deps(args: &[String]) -> Result<(), String> {
    let mut root_dir: Option<PathBuf> = None;
    let mut input_path: Option<PathBuf> = None;
    let mut required_path: Option<PathBuf> = None;
    let mut extra_companions: BTreeSet<String> = BTreeSet::new();
    let mut allow_missing = false;

    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        let next_val = |idx: &mut usize, name: &str| -> Result<String, String> {
            *idx += 1;
            args.get(*idx)
                .cloned()
                .ok_or_else(|| format!("missing value for {name}"))
        };
        match flag {
            "--root" => root_dir = Some(PathBuf::from(next_val(&mut i, flag)?)),
            "--input" => input_path = Some(PathBuf::from(next_val(&mut i, flag)?)),
            "--required-companions" => required_path = Some(PathBuf::from(next_val(&mut i, flag)?)),
            "--companion-logical" => {
                extra_companions.insert(next_val(&mut i, flag)?);
            }
            "--allow-missing-companions" => allow_missing = true,
            other => return Err(format!("unknown argument '{other}' for scan-bin-deps")),
        }
        i += 1;
    }
    let root = root_dir.ok_or("--root <dir> is required")?;
    let input = input_path.ok_or("--input <json> is required")?;

    let raw = fs::read_to_string(&input)
        .map_err(|e| format!("cannot read input '{}': {e}", input.display()))?;
    let parsed = parse_json_strict(&raw)?;
    let mut top_obj = parsed
        .as_object()
        .ok_or("scan-bin-deps input must be a JSON object")?
        .clone();
    let has_binaries_key = top_obj
        .get("binaries")
        .is_some_and(|v| v.as_object().is_some());
    let mut binaries = if has_binaries_key {
        top_obj.get("binaries").unwrap().as_object().unwrap().clone()
    } else {
        top_obj.clone()
    };

    let required_map: BTreeMap<String, BTreeMap<String, BTreeSet<String>>> = if let Some(rp) = required_path {
        let rtext = fs::read_to_string(&rp)
            .map_err(|e| format!("cannot read required-companions '{}': {e}", rp.display()))?;
        let rjson = parse_json_strict(&rtext)?;
        let mut out = BTreeMap::new();
        if let Some(pkgs) = rjson.as_object() {
            for (pkg, tests_v) in pkgs {
                let mut tmap = BTreeMap::new();
                if let Some(tobj) = tests_v.as_object() {
                    for (tname, arr_v) in tobj {
                        let set: BTreeSet<String> = arr_v
                            .as_array()
                            .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                            .unwrap_or_default();
                        tmap.insert(tname.clone(), set);
                    }
                }
                out.insert(pkg.clone(), tmap);
            }
        }
        out
    } else {
        BTreeMap::new()
    };

    let mut companions_by_pkg: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut tests_by_pkg: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (logical, entry_v) in &binaries {
        let Some(entry) = entry_v.as_object() else {
            continue;
        };
        let Some(pkg) = entry.get("package").and_then(JsonValue::as_str).filter(|s| !s.is_empty()) else {
            continue;
        };
        let is_test = entry.get("test").and_then(JsonValue::as_bool).unwrap_or(false);
        let is_ordinary = entry.get("ordinary").and_then(JsonValue::as_bool).unwrap_or(false);
        let target_kind: Vec<&str> = entry
            .get("target_kind")
            .and_then(JsonValue::as_array)
            .map(|a| a.iter().filter_map(JsonValue::as_str).collect())
            .unwrap_or_default();
        if !is_test && (logical.starts_with("required-executable-") || extra_companions.contains(logical)) {
            companions_by_pkg
                .entry(pkg.to_string())
                .or_default()
                .push(logical.clone());
        } else if is_ordinary && is_test && target_kind == ["test"] && has_active_tests(entry) {
            tests_by_pkg
                .entry(pkg.to_string())
                .or_default()
                .push(logical.clone());
        }
    }

    // Verify explicitly declared required companions first.
    for (pkg, test_logicals) in &tests_by_pkg {
        let available: BTreeSet<String> = companions_by_pkg
            .get(pkg)
            .into_iter()
            .flatten()
            .filter_map(|l| {
                binaries
                    .get(l)
                    .and_then(JsonValue::as_object)
                    .and_then(|o| o.get("target"))
                    .and_then(JsonValue::as_str)
                    .map(str::to_string)
            })
            .collect();
        if let Some(pkg_req) = required_map.get(pkg) {
            for tl in test_logicals {
                let tname = binaries[tl]
                    .as_object()
                    .and_then(|o| o.get("target"))
                    .and_then(JsonValue::as_str)
                    .unwrap_or("");
                if let Some(req) = pkg_req.get(tname) {
                    let missing: Vec<&String> = req.difference(&available).collect();
                    if !missing.is_empty() {
                        let list: Vec<&str> = missing.iter().map(|s| s.as_str()).collect();
                        return Err(format!(
                            "missing Cargo companion for {pkg}/{tname}: {}",
                            list.join(", ")
                        ));
                    }
                }
            }
        }
    }

    // Scan each package's integration tests lexically.
    let mut all_pkgs: BTreeSet<String> = companions_by_pkg.keys().cloned().collect();
    all_pkgs.extend(tests_by_pkg.keys().cloned());
    for pkg in all_pkgs {
        let comp_logicals = companions_by_pkg.get(&pkg).cloned().unwrap_or_default();
        let test_logicals = tests_by_pkg.get(&pkg).cloned().unwrap_or_default();
        if comp_logicals.is_empty() && test_logicals.is_empty() {
            continue;
        }
        let cwd_rel = comp_logicals
            .iter()
            .chain(test_logicals.iter())
            .find_map(|l| {
                binaries
                    .get(l)
                    .and_then(JsonValue::as_object)
                    .and_then(|o| o.get("cwd"))
                    .and_then(JsonValue::as_str)
                    .map(str::to_string)
            });
        let Some(cwd_rel) = cwd_rel else {
            continue;
        };
        let pkg_dir = root.join(cwd_rel);
        let manifest_path = pkg_dir.join("Cargo.toml");
        if !manifest_path.is_file() {
            continue;
        }
        let Ok(manifest_text) = fs::read_to_string(&manifest_path) else {
            continue;
        };
        let Ok(toml) = parse_toml(&manifest_text) else {
            continue;
        };
        let mut explicit_paths: BTreeMap<String, PathBuf> = BTreeMap::new();
        if let Some(tests_arr) = toml.get("test").and_then(TomlValue::as_array) {
            for item in tests_arr {
                if let Some(tbl) = item.as_table()
                    && let Some(name) = tbl.get("name").and_then(TomlValue::as_str)
                    && let Some(p) = tbl.get("path").and_then(TomlValue::as_str)
                {
                    explicit_paths.insert(name.to_string(), pkg_dir.join(p));
                }
            }
        }
        let comp_names: BTreeSet<String> = comp_logicals
            .iter()
            .filter_map(|l| {
                binaries
                    .get(l)
                    .and_then(JsonValue::as_object)
                    .and_then(|o| o.get("target"))
                    .and_then(JsonValue::as_str)
                    .map(str::to_string)
            })
            .collect();

        let mut pkg_used = BTreeSet::new();
        let mut pkg_uncertain = false;

        for tl in &test_logicals {
            let Some(tname) = binaries
                .get(tl)
                .and_then(JsonValue::as_object)
                .and_then(|o| o.get("target"))
                .and_then(JsonValue::as_str)
                .map(str::to_string)
            else {
                pkg_uncertain = true;
                continue;
            };
            let root_rs = explicit_paths.get(&tname).cloned().or_else(|| {
                let c1 = pkg_dir.join("tests").join(format!("{tname}.rs"));
                if c1.is_file() {
                    return Some(c1);
                }
                let c2 = pkg_dir.join("tests").join(&tname).join("main.rs");
                if c2.is_file() {
                    return Some(c2);
                }
                None
            });
            let Some(root_rs) = root_rs.filter(|p| p.is_file()) else {
                pkg_uncertain = true;
                continue;
            };
            let (used, uncertain) = scan_rust_test_cargo_bin_exe_deps(&root_rs);
            if !allow_missing && !used.is_empty() {
                let missing: Vec<&String> = used.difference(&comp_names).collect();
                if !missing.is_empty() {
                    let list: Vec<&str> = missing.iter().map(|s| s.as_str()).collect();
                    return Err(format!(
                        "missing Cargo companion for {pkg}/{tname}: {}",
                        list.join(", ")
                    ));
                }
            }
            let deps: Vec<JsonValue> = if uncertain {
                pkg_uncertain = true;
                comp_names.iter().cloned().map(JsonValue::Str).collect()
            } else {
                let inter: Vec<String> = comp_names.intersection(&used).cloned().collect();
                for d in &inter {
                    pkg_used.insert(d.clone());
                }
                inter.into_iter().map(JsonValue::Str).collect()
            };
            if let Some(JsonValue::Object(obj)) = binaries.get_mut(tl) {
                obj.insert("cargo_bin_exe_deps".to_string(), JsonValue::Array(deps));
            }
        }

        if !pkg_uncertain && !comp_logicals.is_empty() {
            for cl in &comp_logicals {
                let target_name = binaries
                    .get(cl)
                    .and_then(JsonValue::as_object)
                    .and_then(|o| o.get("target"))
                    .and_then(JsonValue::as_str)
                    .unwrap_or("");
                if !pkg_used.contains(target_name)
                    && let Some(JsonValue::Object(obj)) = binaries.get_mut(cl)
                {
                    obj.insert(
                        "unused_companion_executable".to_string(),
                        JsonValue::Bool(true),
                    );
                }
            }
        }
    }

    if has_binaries_key {
        top_obj.insert("binaries".to_string(), JsonValue::Object(binaries));
        println!("{}", JsonValue::Object(top_obj).to_compact_json());
    } else {
        println!("{}", JsonValue::Object(binaries).to_compact_json());
    }
    Ok(())
}

fn extract_fingerprint_hex16(filename: &str) -> Option<String> {
    let base = filename.rsplit('/').next().unwrap_or(filename);
    let stem = base.split('.').next().unwrap_or(base);
    if let Some((_, cand)) = stem.rsplit_once('-')
        && cand.len() == 16
        && cand.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Some(cand.to_string());
    }
    None
}

fn is_local_manifest(manifest_path: &str, root: Option<&Path>) -> bool {
    if let Some(r) = root {
        let p = Path::new(manifest_path);
        p.starts_with(r)
    } else {
        false
    }
}

pub fn run_parse_build_stream(args: &[String]) -> Result<(), String> {
    let mut root_dir: Option<PathBuf> = None;
    let mut unit_graph_path: Option<PathBuf> = None;
    let mut messages_path: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        let next_val = |idx: &mut usize, name: &str| -> Result<String, String> {
            *idx += 1;
            args.get(*idx)
                .cloned()
                .ok_or_else(|| format!("missing value for {name}"))
        };
        match flag {
            "--root" => root_dir = Some(PathBuf::from(next_val(&mut i, flag)?)),
            "--unit-graph" => unit_graph_path = Some(PathBuf::from(next_val(&mut i, flag)?)),
            "--messages" => messages_path = Some(PathBuf::from(next_val(&mut i, flag)?)),
            other => return Err(format!("unknown argument '{other}' for parse-build-stream")),
        }
        i += 1;
    }

    let resolved_root = root_dir.map(|r| r.canonicalize().unwrap_or(r));
    let mut out = BTreeMap::new();

    if let Some(ug_path) = unit_graph_path {
        let text = fs::read_to_string(&ug_path)
            .map_err(|e| format!("cannot read unit-graph '{}': {e}", ug_path.display()))?;
        let val = parse_json_strict(&text)?;
        let obj = val
            .as_object()
            .ok_or("unit-graph JSON must be an object")?;
        let units = obj
            .get("units")
            .and_then(JsonValue::as_array)
            .ok_or("unit-graph missing units array")?;
        let mut local_units = 0usize;
        let mut dep_units = 0usize;
        let mut profiles = BTreeSet::new();
        for u in units {
            let Some(uobj) = u.as_object() else {
                continue;
            };
            let pkg_id = uobj.get("pkg_id").and_then(JsonValue::as_str).unwrap_or("");
            let is_local = if let Some(ref r) = resolved_root {
                let r_str = r.to_string_lossy();
                pkg_id.contains(r_str.as_ref())
            } else {
                pkg_id.starts_with("path+file://")
            };
            if is_local {
                local_units += 1;
            } else {
                dep_units += 1;
            }
            if let Some(prof) = uobj.get("profile").and_then(JsonValue::as_object) {
                let opt = prof.get("opt_level").and_then(JsonValue::as_str).unwrap_or("?");
                let dbg = prof
                    .get("debuginfo")
                    .map(|v| v.to_compact_json())
                    .unwrap_or_else(|| "null".to_string());
                profiles.insert(format!("opt={opt},debug={dbg}"));
            }
        }
        let mut ug_summary = BTreeMap::new();
        ug_summary.insert("unit_count".to_string(), JsonValue::Int(units.len() as i64));
        ug_summary.insert("local_units".to_string(), JsonValue::Int(local_units as i64));
        ug_summary.insert("dependency_units".to_string(), JsonValue::Int(dep_units as i64));
        ug_summary.insert(
            "profiles".to_string(),
            JsonValue::Array(profiles.into_iter().map(JsonValue::Str).collect()),
        );
        out.insert("unit_graph".to_string(), JsonValue::Object(ug_summary));
    }

    let read_stream = messages_path.is_some() || out.is_empty();
    if read_stream {
        let reader: Box<dyn BufRead> = if let Some(mp) = messages_path {
            let f = File::open(&mp)
                .map_err(|e| format!("cannot open messages '{}': {e}", mp.display()))?;
            Box::new(BufReader::new(f))
        } else {
            Box::new(BufReader::new(std::io::stdin()))
        };
        let mut total_units = 0usize;
        let mut local_units = 0usize;
        let mut dep_units = 0usize;
        let mut fresh_units = 0usize;
        let mut rebuilt_units = 0usize;
        let mut warning_count = 0usize;
        let mut build_success: Option<bool> = None;
        let mut executable_paths = Vec::new();
        let mut library_paths = Vec::new();
        let mut error_diagnostics = Vec::new();
        let mut artifacts = Vec::new();

        for line in reader.lines() {
            let line = line.map_err(|e| format!("failed reading build stream: {e}"))?;
            let trimmed = line.trim();
            if !trimmed.starts_with('{') {
                continue;
            }
            let msg = parse_json_strict(trimmed)?;
            let Some(obj) = msg.as_object() else {
                continue;
            };
            match obj.get("reason").and_then(JsonValue::as_str).unwrap_or("") {
                "compiler-artifact" => {
                    total_units += 1;
                    let manifest = obj.get("manifest_path").and_then(JsonValue::as_str).unwrap_or("");
                    let local = if resolved_root.is_some() {
                        is_local_manifest(manifest, resolved_root.as_deref())
                    } else {
                        obj.get("package_id")
                            .and_then(JsonValue::as_str)
                            .is_some_and(|id| id.starts_with("path+file://"))
                    };
                    if local {
                        local_units += 1;
                    } else {
                        dep_units += 1;
                    }
                    let fresh = obj.get("fresh").and_then(JsonValue::as_bool).unwrap_or(false);
                    if fresh {
                        fresh_units += 1;
                    } else {
                        rebuilt_units += 1;
                    }
                    let target_obj = obj.get("target").and_then(JsonValue::as_object);
                    let target_name = target_obj
                        .and_then(|t| t.get("name"))
                        .and_then(JsonValue::as_str)
                        .unwrap_or("");
                    let target_kinds: Vec<String> = target_obj
                        .and_then(|t| t.get("kind"))
                        .and_then(JsonValue::as_array)
                        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
                        .unwrap_or_default();
                    let filenames: Vec<String> = obj
                        .get("filenames")
                        .and_then(JsonValue::as_array)
                        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
                        .unwrap_or_default();
                    let executable = obj
                        .get("executable")
                        .and_then(JsonValue::as_str)
                        .map(str::to_string);
                    if let Some(ref ex) = executable {
                        executable_paths.push(JsonValue::Str(ex.clone()));
                    }
                    let is_lib = target_kinds.iter().any(|k| {
                        matches!(k.as_str(), "lib" | "rlib" | "dylib" | "cdylib" | "staticlib" | "proc-macro")
                    });
                    if is_lib {
                        for fn_s in &filenames {
                            library_paths.push(JsonValue::Str(fn_s.clone()));
                        }
                    }
                    let mut fp_set = BTreeSet::new();
                    for fn_s in &filenames {
                        if let Some(fp) = extract_fingerprint_hex16(fn_s) {
                            fp_set.insert(fp);
                        }
                    }
                    let mut art = BTreeMap::new();
                    art.insert(
                        "package_id".to_string(),
                        JsonValue::Str(
                            obj.get("package_id")
                                .and_then(JsonValue::as_str)
                                .unwrap_or("")
                                .to_string(),
                        ),
                    );
                    art.insert("target_name".to_string(), JsonValue::Str(target_name.to_string()));
                    art.insert(
                        "target_kind".to_string(),
                        JsonValue::Array(target_kinds.into_iter().map(JsonValue::Str).collect()),
                    );
                    art.insert("local".to_string(), JsonValue::Bool(local));
                    art.insert("fresh".to_string(), JsonValue::Bool(fresh));
                    art.insert(
                        "fingerprint".to_string(),
                        if fp_set.len() == 1 {
                            JsonValue::Str(fp_set.into_iter().next().unwrap())
                        } else {
                            JsonValue::Null
                        },
                    );
                    art.insert(
                        "executable".to_string(),
                        executable.map(JsonValue::Str).unwrap_or(JsonValue::Null),
                    );
                    art.insert(
                        "filenames".to_string(),
                        JsonValue::Array(filenames.into_iter().map(JsonValue::Str).collect()),
                    );
                    if let Some(prof) = obj.get("profile").and_then(JsonValue::as_object) {
                        let mut pm = BTreeMap::new();
                        for key in ["test", "opt_level", "debuginfo", "debug_assertions", "overflow_checks"] {
                            pm.insert(key.to_string(), prof.get(key).cloned().unwrap_or(JsonValue::Null));
                        }
                        art.insert("profile".to_string(), JsonValue::Object(pm));
                    }
                    artifacts.push(JsonValue::Object(art));
                }
                "compiler-message" => {
                    if let Some(inner) = obj.get("message").and_then(JsonValue::as_object) {
                        match inner.get("level").and_then(JsonValue::as_str).unwrap_or("") {
                            "error" => {
                                let mut diag = BTreeMap::new();
                                diag.insert(
                                    "message".to_string(),
                                    inner.get("message").cloned().unwrap_or(JsonValue::Null),
                                );
                                diag.insert(
                                    "code".to_string(),
                                    inner
                                        .get("code")
                                        .and_then(JsonValue::as_object)
                                        .and_then(|c| c.get("code"))
                                        .cloned()
                                        .unwrap_or(JsonValue::Null),
                                );
                                diag.insert(
                                    "rendered".to_string(),
                                    inner.get("rendered").cloned().unwrap_or(JsonValue::Null),
                                );
                                error_diagnostics.push(JsonValue::Object(diag));
                            }
                            "warning" => warning_count += 1,
                            _ => {}
                        }
                    }
                }
                "build-finished" => {
                    build_success = obj.get("success").and_then(JsonValue::as_bool);
                }
                _ => {}
            }
        }

        out.insert("total_units".to_string(), JsonValue::Int(total_units as i64));
        out.insert("local_units".to_string(), JsonValue::Int(local_units as i64));
        out.insert("dependency_units".to_string(), JsonValue::Int(dep_units as i64));
        out.insert("fresh_units".to_string(), JsonValue::Int(fresh_units as i64));
        out.insert("rebuilt_units".to_string(), JsonValue::Int(rebuilt_units as i64));
        out.insert("warning_count".to_string(), JsonValue::Int(warning_count as i64));
        out.insert(
            "build_success".to_string(),
            build_success.map(JsonValue::Bool).unwrap_or(JsonValue::Null),
        );
        out.insert("executable_paths".to_string(), JsonValue::Array(executable_paths));
        out.insert("library_paths".to_string(), JsonValue::Array(library_paths));
        out.insert("error_diagnostics".to_string(), JsonValue::Array(error_diagnostics));
        out.insert("artifacts".to_string(), JsonValue::Array(artifacts));
    }

    println!("{}", JsonValue::Object(out).to_compact_json());
    Ok(())
}
