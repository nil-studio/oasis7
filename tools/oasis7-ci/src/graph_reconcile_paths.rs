//! Lexical path normalization, directory symlink rejection, deprecated/unsafe Cargo table guards,
//! and `[workspace].exclude` / `[patch]` local-path boundary checks.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path};

use crate::graph_reconcile_model::opt_table;
use crate::policy::is_printable_ascii;
use crate::toml_lite::TomlTable;

const FORBIDDEN_PATH_CHARS: &[char] = &['\\', '*', '?', '[', ']', '{', '}'];

const FORBIDDEN_TOP_CARGO_TABLES: &[&str] = &["build_dependencies", "dev_dependencies", "replace"];
const FORBIDDEN_TARGET_TABLES: &[&str] =
    &["build_dependencies", "dev_dependencies", "replace", "patch"];

/// Resolves and lstat-validates the workspace root directory containing `workspace_manifest`.
pub fn resolve_workspace_root_dir(workspace_manifest: &Path) -> Result<&Path, String> {
    let ws_dir = match workspace_manifest.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let meta = fs::symlink_metadata(ws_dir).map_err(|e| {
        format!(
            "cannot stat workspace directory '{}': {e}",
            ws_dir.display()
        )
    })?;
    if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
        return Err(format!(
            "workspace root '{}' must be a regular non-symlink directory",
            ws_dir.display()
        ));
    }
    Ok(ws_dir)
}

/// Validates a relative path in `[workspace].members` or `[workspace].exclude` (forbidding
/// globs `*?[]{}`, backslashes, `..`, `.`, and root prefixes) and returns canonical `a/b` form.
pub fn normalize_explicit_rel_path(rel: &str, label: &str) -> Result<String, String> {
    if rel.is_empty() || !is_printable_ascii(rel) || rel.contains(FORBIDDEN_PATH_CHARS) {
        return Err(format!(
            "invalid {label} path '{rel}' (must be explicit relative printable-ASCII path without globs or backslashes)"
        ));
    }
    let mut segs = Vec::new();
    for comp in Path::new(rel).components() {
        match comp {
            Component::Normal(os) => {
                let s = os
                    .to_str()
                    .ok_or_else(|| format!("non-UTF-8 segment in {label} path '{rel}'"))?;
                segs.push(s);
            }
            _ => {
                return Err(format!(
                    "invalid {label} path '{rel}' (must not contain '..', '.', or root prefixes)"
                ));
            }
        }
    }
    if segs.is_empty() {
        return Err(format!("{label} path '{rel}' must not be empty"));
    }
    Ok(segs.join("/"))
}

/// Walks every directory component of `rel` under `ws_dir` with `symlink_metadata`,
/// rejecting any symlink or non-directory intermediate path component.
pub fn verify_required_rel_dir_no_symlinks(
    ws_dir: &Path,
    rel: &str,
    label: &str,
) -> Result<(), String> {
    if rel == "." {
        return Ok(());
    }
    let mut cur = ws_dir.to_path_buf();
    for comp in Path::new(rel).components() {
        let Component::Normal(seg) = comp else {
            return Err(format!("invalid path component in {label} '{rel}'"));
        };
        cur.push(seg);
        let meta = fs::symlink_metadata(&cur)
            .map_err(|e| format!("cannot stat {label} directory '{}': {e}", cur.display()))?;
        if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
            return Err(format!(
                "{label} directory '{}' must be a regular non-symlink directory",
                cur.display()
            ));
        }
    }
    Ok(())
}

/// Walks every existing prefix component of `rel` under `ws_dir` with `symlink_metadata`,
/// rejecting both live and dangling symlinks while stopping cleanly at not-yet-materialized leaves.
pub fn verify_existing_rel_prefixes_no_symlinks(
    ws_dir: &Path,
    rel: &str,
    label: &str,
) -> Result<(), String> {
    if rel == "." {
        return Ok(());
    }
    let mut cur = ws_dir.to_path_buf();
    for comp in Path::new(rel).components() {
        let Component::Normal(seg) = comp else {
            return Err(format!("invalid path component in {label} '{rel}'"));
        };
        cur.push(seg);
        match fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(format!(
                        "symlink forbidden along {label} path '{}'",
                        cur.display()
                    ));
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => break,
            Err(e) => {
                return Err(format!("cannot stat {label} path '{}': {e}", cur.display()));
            }
        }
    }
    Ok(())
}

/// Lexically resolves `raw_local_path` relative to `base_rel_dir` (`"."` for root manifest or
/// normalized `member_rel_path` for a member manifest), failing closed on globs, absolute paths,
/// or `..` traversal escaping above the workspace root.
pub fn resolve_manifest_local_path(
    base_rel_dir: &str,
    raw_local_path: &str,
    scope: &str,
) -> Result<String, String> {
    if raw_local_path.is_empty()
        || !is_printable_ascii(raw_local_path)
        || raw_local_path.contains(FORBIDDEN_PATH_CHARS)
    {
        return Err(format!(
            "invalid local path '{raw_local_path}' in {scope} (must be printable ASCII without globs or backslashes)"
        ));
    }
    let mut stack: Vec<&str> = if base_rel_dir == "." {
        Vec::new()
    } else {
        base_rel_dir.split('/').filter(|s| !s.is_empty()).collect()
    };

    for comp in Path::new(raw_local_path).components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if stack.pop().is_none() {
                    return Err(format!(
                        "local path '{raw_local_path}' in {scope} escapes above workspace root"
                    ));
                }
            }
            Component::Normal(os) => {
                let s = os
                    .to_str()
                    .ok_or_else(|| format!("non-UTF-8 path segment in {scope}"))?;
                stack.push(s);
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(format!(
                    "absolute local path '{raw_local_path}' is forbidden in {scope}"
                ));
            }
        }
    }

    if stack.is_empty() {
        Ok(".".to_string())
    } else {
        Ok(stack.join("/"))
    }
}

/// Rejects deprecated underscore dependency tables (`[build_dependencies]`, `[dev_dependencies]`),
/// `[replace]` tables, and non-root member `[patch]` tables.
pub fn reject_forbidden_cargo_tables(
    manifest: &TomlTable,
    scope: &str,
    is_non_root_member: bool,
) -> Result<(), String> {
    for &bad in FORBIDDEN_TOP_CARGO_TABLES {
        if manifest.contains_key(bad) {
            return Err(format!(
                "forbidden or deprecated Cargo table '[{bad}]' in {scope} (use hyphenated Cargo tables and root [patch] only)"
            ));
        }
    }
    if is_non_root_member && manifest.contains_key("patch") {
        return Err(format!(
            "forbidden '[patch]' table in non-root member {scope} ([patch] is only valid in workspace root Cargo.toml)"
        ));
    }
    if let Some(ws_tbl) = opt_table(manifest, "workspace", scope)? {
        for &bad in FORBIDDEN_TOP_CARGO_TABLES {
            if ws_tbl.contains_key(bad) {
                return Err(format!(
                    "forbidden or deprecated Cargo table '[workspace.{bad}]' in {scope}"
                ));
            }
        }
    }
    if let Some(target_tbl) = opt_table(manifest, "target", scope)? {
        for (cfg_key, cfg_val) in target_tbl {
            let cfg_tbl = cfg_val
                .as_table()
                .ok_or_else(|| format!("[target.{cfg_key}] in {scope} must be a table"))?;
            for &bad in FORBIDDEN_TARGET_TABLES {
                if cfg_tbl.contains_key(bad) {
                    return Err(format!(
                        "forbidden or deprecated Cargo table '[target.{cfg_key}.{bad}]' in {scope}"
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Enforces workspace-relative path integrity for any dependency or `[patch]` entry specifying `path`:
/// - Workspace packages must match their exact registered `member_rel_path` (blocks path spoofing).
/// - Non-workspace packages must reside under root `vendor/<...>` or `third_party/<...>` AND,
///   when a root `[workspace]` exists, must be covered by root `[workspace].exclude`.
pub fn validate_resolved_local_path(
    ws_dir: &Path,
    norm_rel: &str,
    resolved_pkg: &str,
    member_paths_by_pkg: &BTreeMap<String, String>,
    has_root_workspace: bool,
    workspace_excludes: &[String],
    scope: &str,
) -> Result<(), String> {
    verify_existing_rel_prefixes_no_symlinks(ws_dir, norm_rel, scope)?;

    if let Some(expected_member_rel) = member_paths_by_pkg.get(resolved_pkg) {
        if norm_rel != expected_member_rel {
            return Err(format!(
                "{scope} points workspace package '{resolved_pkg}' to local path '{norm_rel}', mismatching registered [workspace].members path '{expected_member_rel}'"
            ));
        }
        return Ok(());
    }

    if !is_root_vendor_or_third_party_subpath(norm_rel) {
        return Err(format!(
            "{scope} declares local path '{norm_rel}' for package '{resolved_pkg}' outside registered [workspace].members and root vendor/ or third_party/"
        ));
    }

    if has_root_workspace && !is_covered_by_workspace_excludes(norm_rel, workspace_excludes) {
        return Err(format!(
            "{scope} local path '{norm_rel}' for package '{resolved_pkg}' is not covered by root [workspace].exclude"
        ));
    }
    Ok(())
}

fn is_root_vendor_or_third_party_subpath(norm_rel: &str) -> bool {
    let Some((first, rest)) = norm_rel.split_once('/') else {
        return false;
    };
    (first == "vendor" || first == "third_party") && !rest.is_empty()
}

fn is_covered_by_workspace_excludes(norm_rel: &str, excludes: &[String]) -> bool {
    excludes.iter().any(|excl| {
        norm_rel == excl
            || norm_rel
                .strip_prefix(excl.as_str())
                .is_some_and(|rem| rem.starts_with('/'))
    })
}
