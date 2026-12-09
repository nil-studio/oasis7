//! Native Rust `R1` zero-business-dependency & zero-business-literal gate (`oasis7-ci r1-audit`).
//!
//! Dynamically discovers all business crates from `<repo_root>/Cargo.toml` and `<repo_root>/crates`,
//! verifies `tools/oasis7-ci` workspace isolation in root `[workspace].exclude`, audits
//! `tools/oasis7-ci/Cargo.toml` and `Cargo.lock` for zero business or outside-path dependencies,
//! and lexically scans every `.rs` and `Cargo.toml` file under `tools/oasis7-ci/`.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::{Component, Path};

use crate::sha256::json_escape;
use crate::toml_lite::{TomlTable, TomlValue, parse_toml};

const CRATES_DIR_NAME: &str = "crates";
const SELF_PACKAGE_HYPHEN: &str = "oasis7-ci";
const SELF_PACKAGE_UNDERSCORE: &str = "oasis7_ci";
const SELF_REL_PATH: &str = "tools/oasis7-ci";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct R1Violation {
    pub file: String,
    pub line: usize,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct R1AuditReport {
    pub passed: bool,
    pub discovered_business_crates: Vec<String>,
    pub scanned_files: Vec<String>,
    pub violations: Vec<R1Violation>,
}

impl R1AuditReport {
    #[must_use]
    pub fn to_json(&self) -> String {
        let mut out = String::with_capacity(512);
        out.push_str("{\n");
        let _ = writeln!(out, "  \"passed\": {},", self.passed);
        let _ = writeln!(
            out,
            "  \"discovered_business_crate_count\": {},",
            self.discovered_business_crates.len()
        );
        let _ = writeln!(
            out,
            "  \"scanned_file_count\": {},",
            self.scanned_files.len()
        );
        out.push_str("  \"violations\": [");
        if !self.violations.is_empty() {
            out.push('\n');
            for (idx, v) in self.violations.iter().enumerate() {
                let comma = if idx + 1 < self.violations.len() {
                    ","
                } else {
                    ""
                };
                let _ = writeln!(
                    out,
                    "    {{\"file\": \"{}\", \"line\": {}, \"reason\": \"{}\"}}{comma}",
                    json_escape(&v.file),
                    v.line,
                    json_escape(&v.reason)
                );
            }
            out.push_str("  ");
        }
        out.push_str("]\n}\n");
        out
    }
}

fn push_violation(
    violations: &mut Vec<R1Violation>,
    file: &str,
    line: usize,
    reason: impl Into<String>,
) {
    violations.push(R1Violation {
        file: file.to_string(),
        line,
        reason: reason.into(),
    });
}

pub fn run_r1_audit(repo_root: &Path) -> Result<R1AuditReport, String> {
    let root_meta = fs::symlink_metadata(repo_root)
        .map_err(|e| format!("cannot stat repo_root '{}': {e}", repo_root.display()))?;
    if root_meta.file_type().is_symlink() || !root_meta.file_type().is_dir() {
        return Err(format!(
            "repo_root '{}' must be a regular non-symlink directory",
            repo_root.display()
        ));
    }

    let mut violations = Vec::new();
    let mut business_crates = BTreeSet::new();

    // 1. Parse <repo_root>/Cargo.toml and check [workspace].members / [workspace].exclude
    let root_manifest_raw = read_non_symlink_text(&repo_root.join("Cargo.toml"), "Cargo.toml")?;
    let root_toml = parse_toml(&root_manifest_raw)
        .map_err(|e| format!("failed to parse root Cargo.toml: {e}"))?;
    let ws_tbl = root_toml
        .get("workspace")
        .and_then(TomlValue::as_table)
        .ok_or("root Cargo.toml missing [workspace] table")?;

    let members = extract_string_array(ws_tbl, "members", "root [workspace]")?;
    let excludes = if ws_tbl.contains_key("exclude") {
        extract_string_array(ws_tbl, "exclude", "root [workspace]")?
    } else {
        Vec::new()
    };

    if !excludes.iter().any(|item| item == SELF_REL_PATH) {
        push_violation(
            &mut violations,
            "Cargo.toml",
            find_line_containing(&root_manifest_raw, "exclude").unwrap_or(1),
            format!("root [workspace].exclude must contain \"{SELF_REL_PATH}\""),
        );
    }

    for member in &members {
        if member == SELF_REL_PATH || member.starts_with("tools/oasis7-ci/") {
            push_violation(
                &mut violations,
                "Cargo.toml",
                find_line_containing(&root_manifest_raw, member).unwrap_or(1),
                format!("root [workspace].members must not include '{member}'"),
            );
        }
        let mut comps = Path::new(member).components();
        if let Some(Component::Normal(first)) = comps.next()
            && first == CRATES_DIR_NAME
        {
            if let Some(Component::Normal(second)) = comps.next()
                && let Some(dir_name) = second.to_str()
            {
                register_business_name(&mut business_crates, dir_name);
            }
            if let Ok(Some(name)) =
                read_package_name_if_exists(&repo_root.join(member).join("Cargo.toml"))
            {
                register_business_name(&mut business_crates, &name);
            }
        }
    }

    // 2. Enumerate top-level and nested packages under the business crates directory
    let crates_dir = repo_root.join(CRATES_DIR_NAME);
    if crates_dir.exists() {
        let cmeta = fs::symlink_metadata(&crates_dir)
            .map_err(|e| format!("cannot stat '{}': {e}", crates_dir.display()))?;
        if cmeta.file_type().is_symlink() || !cmeta.file_type().is_dir() {
            return Err(format!(
                "'{}' must be a regular non-symlink directory",
                crates_dir.display()
            ));
        }
        for entry in sorted_dir_entries(&crates_dir)? {
            let fname = entry.file_name();
            let Some(name_str) = fname.to_str().filter(|s| !s.starts_with('.')) else {
                continue;
            };
            let ftype = entry.file_type().map_err(|e| e.to_string())?;
            if ftype.is_symlink() {
                return Err(format!(
                    "symlink forbidden under crates directory: '{}'",
                    entry.path().display()
                ));
            }
            if ftype.is_dir() {
                register_business_name(&mut business_crates, name_str);
                if let Some(pkg_name) =
                    read_package_name_if_exists(&entry.path().join("Cargo.toml"))?
                {
                    register_business_name(&mut business_crates, &pkg_name);
                }
                for nested in sorted_dir_entries(&entry.path())? {
                    let nname = nested.file_name();
                    let Some(nstr) = nname
                        .to_str()
                        .filter(|s| !s.starts_with('.') && !s.starts_with('_'))
                    else {
                        continue;
                    };
                    if nested.file_type().map_err(|e| e.to_string())?.is_dir()
                        && let Some(pkg_name) =
                            read_package_name_if_exists(&nested.path().join("Cargo.toml"))?
                    {
                        register_business_name(&mut business_crates, &pkg_name);
                        register_business_name(&mut business_crates, nstr);
                    }
                }
            }
        }
    }

    if business_crates.is_empty() {
        return Err("R1 audit discovered 0 business crates; refusing vacuous pass".to_string());
    }

    let mut forbidden_tokens = BTreeSet::new();
    for name in &business_crates {
        forbidden_tokens.insert(name.clone());
        forbidden_tokens.insert(name.replace('_', "-"));
        forbidden_tokens.insert(name.replace('-', "_"));
    }
    forbidden_tokens.remove(SELF_PACKAGE_HYPHEN);
    forbidden_tokens.remove(SELF_PACKAGE_UNDERSCORE);

    // 3. Audit tools/oasis7-ci/Cargo.toml and tools/oasis7-ci/Cargo.lock structurally
    let tool_dir = repo_root.join("tools").join(SELF_PACKAGE_HYPHEN);
    let tool_manifest_rel = format!("{SELF_REL_PATH}/Cargo.toml");
    let tool_lock_rel = format!("{SELF_REL_PATH}/Cargo.lock");

    let tool_manifest_raw =
        read_non_symlink_text(&tool_dir.join("Cargo.toml"), &tool_manifest_rel)?;
    let tool_toml = parse_toml(&tool_manifest_raw)
        .map_err(|e| format!("failed to parse {tool_manifest_rel}: {e}"))?;
    audit_tool_manifest(
        &tool_toml,
        &tool_manifest_raw,
        &tool_manifest_rel,
        &forbidden_tokens,
        &mut violations,
    );

    let tool_lock_raw = read_non_symlink_text(&tool_dir.join("Cargo.lock"), &tool_lock_rel)?;
    let tool_lock_toml =
        parse_toml(&tool_lock_raw).map_err(|e| format!("failed to parse {tool_lock_rel}: {e}"))?;
    audit_tool_lockfile(
        &tool_lock_toml,
        &tool_lock_raw,
        &tool_lock_rel,
        &forbidden_tokens,
        &mut violations,
    );

    // 4. Lexically scan every .rs and Cargo.toml file under tools/oasis7-ci/
    let mut scanned_files = Vec::new();
    collect_and_scan_tool_files(
        repo_root,
        &tool_dir,
        &forbidden_tokens,
        &mut scanned_files,
        &mut violations,
    )?;

    Ok(R1AuditReport {
        passed: violations.is_empty(),
        discovered_business_crates: business_crates.into_iter().collect(),
        scanned_files,
        violations,
    })
}

fn register_business_name(set: &mut BTreeSet<String>, name: &str) {
    let trimmed = name.trim();
    if !trimmed.is_empty() && trimmed != SELF_PACKAGE_HYPHEN && trimmed != SELF_PACKAGE_UNDERSCORE {
        set.insert(trimmed.to_string());
    }
}

fn audit_tool_manifest(
    tool_toml: &TomlTable,
    raw: &str,
    rel_file: &str,
    forbidden_tokens: &BTreeSet<String>,
    violations: &mut Vec<R1Violation>,
) {
    if !tool_toml.contains_key("workspace") {
        push_violation(
            violations,
            rel_file,
            1,
            "tools/oasis7-ci/Cargo.toml must declare standalone [workspace]",
        );
    }
    if tool_toml.contains_key("patch") {
        push_violation(
            violations,
            rel_file,
            find_line_containing(raw, "[patch").unwrap_or(1),
            "tools/oasis7-ci/Cargo.toml must not declare [patch] tables",
        );
    }
    let pkg_name = tool_toml
        .get("package")
        .and_then(TomlValue::as_table)
        .and_then(|t| t.get("name"))
        .and_then(TomlValue::as_str);
    if pkg_name != Some(SELF_PACKAGE_HYPHEN) {
        push_violation(
            violations,
            rel_file,
            1,
            format!("[package].name must be '{SELF_PACKAGE_HYPHEN}', got {pkg_name:?}"),
        );
    }

    for section in ["dependencies", "dev-dependencies", "build-dependencies"] {
        if let Some(tbl) = tool_toml.get(section).and_then(TomlValue::as_table) {
            audit_dep_table(tbl, section, raw, rel_file, forbidden_tokens, violations);
        }
    }
    if let Some(ws_deps) = tool_toml
        .get("workspace")
        .and_then(TomlValue::as_table)
        .and_then(|w| w.get("dependencies"))
        .and_then(TomlValue::as_table)
    {
        audit_dep_table(
            ws_deps,
            "workspace.dependencies",
            raw,
            rel_file,
            forbidden_tokens,
            violations,
        );
    }
    if let Some(targets_tbl) = tool_toml.get("target").and_then(TomlValue::as_table) {
        for (cfg_key, cfg_val) in targets_tbl {
            if let Some(cfg_tbl) = cfg_val.as_table() {
                for section in ["dependencies", "dev-dependencies", "build-dependencies"] {
                    if let Some(dep_tbl) = cfg_tbl.get(section).and_then(TomlValue::as_table) {
                        let label = format!("target.{cfg_key}.{section}");
                        audit_dep_table(
                            dep_tbl,
                            &label,
                            raw,
                            rel_file,
                            forbidden_tokens,
                            violations,
                        );
                    }
                }
            }
        }
    }
}

fn audit_dep_table(
    dep_tbl: &TomlTable,
    section: &str,
    raw: &str,
    rel_file: &str,
    forbidden_tokens: &BTreeSet<String>,
    violations: &mut Vec<R1Violation>,
) {
    for (dep_key, dep_val) in dep_tbl {
        let line = find_line_containing(raw, dep_key).unwrap_or(1);
        if is_forbidden_business_pkg(dep_key, forbidden_tokens) {
            push_violation(
                violations,
                rel_file,
                line,
                format!("forbidden business dependency '{dep_key}' in [{section}]"),
            );
        }
        if let Some(spec) = dep_val.as_table() {
            if let Some(pkg_alias) = spec.get("package").and_then(TomlValue::as_str)
                && is_forbidden_business_pkg(pkg_alias, forbidden_tokens)
            {
                push_violation(
                    violations,
                    rel_file,
                    line,
                    format!("forbidden business package alias '{pkg_alias}' in [{section}]"),
                );
            }
            if spec.get("workspace").and_then(TomlValue::as_bool) == Some(true) {
                push_violation(
                    violations,
                    rel_file,
                    line,
                    format!("dependency '{dep_key}' must not inherit workspace = true"),
                );
            }
            if let Some(dep_path) = spec.get("path").and_then(TomlValue::as_str) {
                let escapes = Path::new(dep_path).components().any(|c| {
                    matches!(c, Component::ParentDir | Component::RootDir)
                        || matches!(c, Component::Normal(s) if s == CRATES_DIR_NAME)
                });
                if escapes {
                    push_violation(
                        violations,
                        rel_file,
                        line,
                        format!("dependency '{dep_key}' uses forbidden path '{dep_path}'"),
                    );
                }
            }
        }
    }
}

fn audit_tool_lockfile(
    lock_toml: &TomlTable,
    raw: &str,
    rel_file: &str,
    forbidden_tokens: &BTreeSet<String>,
    violations: &mut Vec<R1Violation>,
) {
    let Some(packages) = lock_toml.get("package").and_then(TomlValue::as_array) else {
        push_violation(
            violations,
            rel_file,
            1,
            "Cargo.lock missing [[package]] entries",
        );
        return;
    };
    for pkg_val in packages {
        let Some(pkg_tbl) = pkg_val.as_table() else {
            continue;
        };
        if let Some(name) = pkg_tbl.get("name").and_then(TomlValue::as_str)
            && is_forbidden_business_pkg(name, forbidden_tokens)
        {
            push_violation(
                violations,
                rel_file,
                find_line_containing(raw, name).unwrap_or(1),
                format!("Cargo.lock contains forbidden business package '{name}'"),
            );
        }
        if let Some(deps) = pkg_tbl.get("dependencies").and_then(TomlValue::as_array) {
            for dep_str in deps.iter().filter_map(TomlValue::as_str) {
                let dep_name = dep_str.split_whitespace().next().unwrap_or(dep_str);
                if is_forbidden_business_pkg(dep_name, forbidden_tokens) {
                    push_violation(
                        violations,
                        rel_file,
                        find_line_containing(raw, dep_name).unwrap_or(1),
                        format!("Cargo.lock records forbidden dependency edge to '{dep_name}'"),
                    );
                }
            }
        }
    }
}

fn is_forbidden_business_pkg(name: &str, forbidden_tokens: &BTreeSet<String>) -> bool {
    name != SELF_PACKAGE_HYPHEN
        && name != SELF_PACKAGE_UNDERSCORE
        && (forbidden_tokens.contains(name)
            || name.starts_with("oasis7_")
            || name.starts_with("oasis7-"))
}

fn collect_and_scan_tool_files(
    repo_root: &Path,
    dir: &Path,
    forbidden_tokens: &BTreeSet<String>,
    scanned_files: &mut Vec<String>,
    violations: &mut Vec<R1Violation>,
) -> Result<(), String> {
    for entry in sorted_dir_entries(dir)? {
        let fname = entry.file_name();
        let Some(name_str) = fname.to_str() else {
            continue;
        };
        if name_str == "target" || name_str == ".git" {
            continue;
        }
        let path = entry.path();
        let ftype = entry
            .file_type()
            .map_err(|e| format!("cannot stat '{}': {e}", path.display()))?;
        if ftype.is_symlink() {
            return Err(format!(
                "symlink forbidden inside tools/oasis7-ci: '{}'",
                path.display()
            ));
        }
        if ftype.is_dir() {
            collect_and_scan_tool_files(
                repo_root,
                &path,
                forbidden_tokens,
                scanned_files,
                violations,
            )?;
        } else if ftype.is_file()
            && (name_str == "Cargo.toml"
                || Path::new(name_str).extension().and_then(|e| e.to_str()) == Some("rs"))
        {
            let rel = path
                .strip_prefix(repo_root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            let content = fs::read_to_string(&path)
                .map_err(|e| format!("cannot read '{}': {e}", path.display()))?;
            scanned_files.push(rel.clone());
            for (idx, line_text) in content.lines().enumerate() {
                let line_no = idx + 1;
                scan_line_for_violations(&rel, line_no, line_text, forbidden_tokens, violations);
                let decoded = decode_hex_and_unicode_escapes(line_text);
                if decoded != line_text {
                    scan_line_for_violations(&rel, line_no, &decoded, forbidden_tokens, violations);
                }
            }
        }
    }
    Ok(())
}

fn scan_line_for_violations(
    rel_file: &str,
    line_no: usize,
    line_text: &str,
    forbidden_tokens: &BTreeSet<String>,
    violations: &mut Vec<R1Violation>,
) {
    let bytes = line_text.as_bytes();
    let mut reported = BTreeSet::new();

    for pred in [is_ident_byte, is_ident_or_hyphen] {
        let mut i = 0;
        while i < bytes.len() {
            if pred(bytes[i]) {
                let start = i;
                while i < bytes.len() && pred(bytes[i]) {
                    i += 1;
                }
                let tok = &line_text[start..i];
                if forbidden_tokens.contains(tok) && reported.insert(tok.to_string()) {
                    push_violation(
                        violations,
                        rel_file,
                        line_no,
                        format!("forbidden business crate token '{tok}'"),
                    );
                }
            } else {
                i += 1;
            }
        }
    }

    let prefix_len = CRATES_DIR_NAME.len();
    let mut k = 0;
    while k + prefix_len + 1 < bytes.len() {
        let boundary_before = k == 0 || !is_ident_or_hyphen(bytes[k - 1]);
        if boundary_before
            && line_text[k..].starts_with(CRATES_DIR_NAME)
            && bytes[k + prefix_len] == b'/'
        {
            let next_b = bytes[k + prefix_len + 1];
            if next_b.is_ascii_alphanumeric() || matches!(next_b, b'_' | b'-' | b'.' | b'*') {
                let mut end = k + prefix_len + 1;
                while end < bytes.len()
                    && (bytes[end].is_ascii_alphanumeric()
                        || matches!(bytes[end], b'_' | b'-' | b'.' | b'*' | b'/'))
                {
                    end += 1;
                }
                let matched_path = &line_text[k..end];
                if reported.insert(matched_path.to_string()) {
                    push_violation(
                        violations,
                        rel_file,
                        line_no,
                        format!("forbidden business path reference '{matched_path}'"),
                    );
                }
                k = end;
                continue;
            }
        }
        k += 1;
    }
}

fn decode_hex_and_unicode_escapes(input: &str) -> String {
    if !input.contains('\\') {
        return input.to_string();
    }
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'x'
                && i + 3 < bytes.len()
                && let Ok(code) = u8::from_str_radix(&input[i + 2..i + 4], 16)
                && code.is_ascii()
            {
                out.push(code as char);
                i += 4;
                continue;
            }
            if bytes[i + 1] == b'u' && i + 2 < bytes.len() {
                if bytes[i + 2] == b'{'
                    && let Some(rel_close) = input[i + 3..].find('}')
                    && (1..=6).contains(&rel_close)
                    && let Ok(code) = u32::from_str_radix(&input[i + 3..i + 3 + rel_close], 16)
                    && let Some(ch) = char::from_u32(code)
                {
                    out.push(ch);
                    i += 4 + rel_close;
                    continue;
                } else if i + 5 < bytes.len()
                    && let Ok(code) = u32::from_str_radix(&input[i + 2..i + 6], 16)
                    && let Some(ch) = char::from_u32(code)
                {
                    out.push(ch);
                    i += 6;
                    continue;
                }
            }
        }
        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_ident_or_hyphen(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn read_non_symlink_text(path: &Path, label: &str) -> Result<String, String> {
    let meta = fs::symlink_metadata(path)
        .map_err(|e| format!("missing or unreadable {label} ('{}'): {e}", path.display()))?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(format!(
            "{label} ('{}') must be a regular non-symlink file",
            path.display()
        ));
    }
    fs::read_to_string(path).map_err(|e| format!("cannot read {label} ('{}'): {e}", path.display()))
}

fn read_package_name_if_exists(manifest_path: &Path) -> Result<Option<String>, String> {
    let Ok(meta) = fs::symlink_metadata(manifest_path) else {
        return Ok(None);
    };
    if meta.file_type().is_symlink() {
        return Err("symlink Cargo.toml forbidden".to_string());
    }
    if !meta.file_type().is_file() {
        return Ok(None);
    }
    let parsed = parse_toml(&fs::read_to_string(manifest_path).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    let name = parsed
        .get("package")
        .and_then(TomlValue::as_table)
        .and_then(|t| t.get("name"))
        .and_then(TomlValue::as_str);
    Ok(name.map(str::to_string))
}

fn sorted_dir_entries(dir: &Path) -> Result<Vec<fs::DirEntry>, String> {
    let mut entries = fs::read_dir(dir)
        .map_err(|e| format!("cannot read directory '{}': {e}", dir.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    entries.sort_by_key(fs::DirEntry::file_name);
    Ok(entries)
}

fn extract_string_array(tbl: &TomlTable, key: &str, scope: &str) -> Result<Vec<String>, String> {
    let arr = tbl
        .get(key)
        .and_then(TomlValue::as_array)
        .ok_or_else(|| format!("missing required array '{key}' in {scope}"))?;
    arr.iter()
        .enumerate()
        .map(|(idx, item)| {
            item.as_str()
                .map(str::to_string)
                .ok_or_else(|| format!("{scope}.{key}[{idx}] must be a string"))
        })
        .collect()
}

fn find_line_containing(raw: &str, needle: &str) -> Option<usize> {
    raw.lines()
        .enumerate()
        .find_map(|(idx, line)| line.contains(needle).then_some(idx + 1))
}
