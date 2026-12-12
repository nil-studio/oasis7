//! Cargo workspace manifest loader and single-source capability normalizer.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use crate::graph_reconcile_model::{
    CapabilitySource, LegacyRegistryEntry, NormalizedPackageCapability, NormalizedWorkspaceGraph,
    PackageCapabilitySpec, is_valid_package_name, load_legacy_capabilities_from_path, opt_bool,
    opt_str, opt_table, parse_package_metadata_ci, read_regular_non_symlink, req_table,
};
use crate::graph_reconcile_paths::{
    normalize_explicit_rel_path, reject_forbidden_cargo_tables, resolve_manifest_local_path,
    resolve_workspace_root_dir, validate_resolved_local_path,
    verify_existing_rel_prefixes_no_symlinks, verify_required_rel_dir_no_symlinks,
};
use crate::policy::is_printable_ascii;
use crate::sha256::sha256_hex;
use crate::toml_lite::{TomlTable, TomlValue, parse_toml};

#[derive(Debug, Clone)]
struct WorkspaceDepAlias {
    resolved_package: String,
    norm_local_path: Option<String>,
}

#[derive(Debug)]
struct WorkspaceDiscovery {
    has_root_workspace: bool,
    member_rel_paths: Vec<String>,
    workspace_excludes: Vec<String>,
    ws_dep_aliases: BTreeMap<String, WorkspaceDepAlias>,
}

#[derive(Debug)]
struct RawMemberManifest {
    name: String,
    member_rel_path: String,
    parsed_toml: TomlTable,
    metadata_ci: Option<PackageCapabilitySpec>,
}

struct DepValidationCtx<'a> {
    ws_dir: &'a Path,
    member_paths_by_pkg: &'a BTreeMap<String, String>,
    has_root_workspace: bool,
    workspace_excludes: &'a [String],
    ws_aliases: &'a BTreeMap<String, WorkspaceDepAlias>,
}

/// Normalizes per-package `[package.metadata.ci]` and optional legacy `[package_capabilities]`
/// into a single `NormalizedWorkspaceGraph`, failing closed on dual-source conflicts, unknown keys,
/// symlinks, spoofed/unexcluded local paths, or undeclared workspace packages.
pub fn normalize_workspace_packages(
    workspace_manifest: &Path,
    legacy_capabilities_path: Option<&Path>,
) -> Result<NormalizedWorkspaceGraph, String> {
    let ws_dir = resolve_workspace_root_dir(workspace_manifest)?;
    let ws_raw = read_regular_non_symlink(workspace_manifest, "workspace Cargo.toml")?;
    let ws_toml = parse_toml(&ws_raw)
        .map_err(|e| format!("failed to parse '{}': {e}", workspace_manifest.display()))?;
    reject_forbidden_cargo_tables(&ws_toml, "root Cargo.toml", false)?;

    let legacy_map = match legacy_capabilities_path {
        Some(p) => load_legacy_capabilities_from_path(p)?,
        None => BTreeMap::new(),
    };

    let discovery = discover_workspace_layout(&ws_toml, workspace_manifest, ws_dir)?;
    let mut raw_members = Vec::with_capacity(discovery.member_rel_paths.len());
    let mut member_paths_by_pkg: BTreeMap<String, String> = BTreeMap::new();

    for rel in discovery.member_rel_paths {
        verify_required_rel_dir_no_symlinks(ws_dir, &rel, "workspace member")?;
        let (manifest_path, parsed) = if rel == "." {
            (workspace_manifest.to_path_buf(), ws_toml.clone())
        } else {
            let p = ws_dir.join(&rel).join("Cargo.toml");
            let text = read_regular_non_symlink(&p, &format!("{rel}/Cargo.toml"))?;
            let tbl =
                parse_toml(&text).map_err(|e| format!("failed to parse '{}': {e}", p.display()))?;
            reject_forbidden_cargo_tables(&tbl, &format!("{rel}/Cargo.toml"), true)?;
            (p, tbl)
        };
        let disp = manifest_path.display().to_string();
        let pkg_tbl = req_table(&parsed, "package", &disp)?;
        let pkg_name = opt_str(pkg_tbl, "name", &format!("{disp} [package]"))?
            .ok_or_else(|| format!("'{disp}' missing [package].name"))?;
        if !is_valid_package_name(pkg_name) {
            return Err(format!("invalid [package].name '{pkg_name}' in '{disp}'"));
        }
        if member_paths_by_pkg
            .insert(pkg_name.to_string(), rel.clone())
            .is_some()
        {
            return Err(format!(
                "duplicate workspace package name '{pkg_name}' in '{disp}'"
            ));
        }

        let metadata_ci = match opt_table(pkg_tbl, "metadata", &format!("{disp} [package]"))? {
            None => None,
            Some(meta_tbl) => {
                let ci_scope = format!("{rel}/Cargo.toml [package.metadata.ci]");
                match opt_table(meta_tbl, "ci", &format!("{disp} [package.metadata]"))? {
                    None => None,
                    Some(ci_tbl) => Some(parse_package_metadata_ci(pkg_name, ci_tbl, &ci_scope)?),
                }
            }
        };
        raw_members.push(RawMemberManifest {
            name: pkg_name.to_string(),
            member_rel_path: rel,
            parsed_toml: parsed,
            metadata_ci,
        });
    }

    for legacy_pkg in legacy_map.keys() {
        if !member_paths_by_pkg.contains_key(legacy_pkg) {
            return Err(format!(
                "legacy [package_capabilities.{legacy_pkg}] references unknown non-workspace package '{legacy_pkg}'"
            ));
        }
    }

    let dep_ctx = DepValidationCtx {
        ws_dir,
        member_paths_by_pkg: &member_paths_by_pkg,
        has_root_workspace: discovery.has_root_workspace,
        workspace_excludes: &discovery.workspace_excludes,
        ws_aliases: &discovery.ws_dep_aliases,
    };

    validate_workspace_dep_paths(&dep_ctx)?;
    validate_root_patch_tables(&ws_toml, &dep_ctx)?;

    let mut packages = BTreeMap::new();
    let mut migrated_count = 0usize;
    let mut legacy_count = 0usize;

    for member in raw_members {
        let (spec, source) = resolve_single_capability_source(
            &member.name,
            &member.member_rel_path,
            member.metadata_ci,
            legacy_map.get(&member.name),
            &mut migrated_count,
            &mut legacy_count,
        )?;
        let (normal_build_deps, dev_deps) = extract_member_workspace_deps(
            &member.name,
            &member.member_rel_path,
            &member.parsed_toml,
            &dep_ctx,
        )?;
        packages.insert(
            member.name.clone(),
            NormalizedPackageCapability {
                name: member.name,
                member_rel_path: member.member_rel_path,
                source,
                ring: spec.ring,
                capabilities: spec.capabilities,
                forbidden_transitive_capabilities: spec.forbidden_transitive_capabilities,
                required_lanes: spec.required_lanes,
                split_from: spec.split_from,
                normal_build_deps,
                dev_deps,
            },
        );
    }

    let graph_sha256 = compute_normalized_graph_sha256(&packages);
    Ok(NormalizedWorkspaceGraph {
        packages,
        migrated_count,
        legacy_count,
        graph_sha256,
    })
}

fn resolve_single_capability_source(
    pkg_name: &str,
    rel_path: &str,
    metadata_ci: Option<PackageCapabilitySpec>,
    legacy_entry: Option<&LegacyRegistryEntry>,
    migrated_count: &mut usize,
    legacy_count: &mut usize,
) -> Result<(PackageCapabilitySpec, CapabilitySource), String> {
    match (metadata_ci, legacy_entry) {
        (Some(_), Some(LegacyRegistryEntry::Active(_))) => Err(format!(
            "dual-source conflict for package '{pkg_name}': declared in both '{rel_path}/Cargo.toml' [package.metadata.ci] and active legacy [package_capabilities.{pkg_name}] (remove legacy entry or set migrated_to_package_metadata = true)"
        )),
        (Some(meta_spec), None | Some(LegacyRegistryEntry::Tombstoned)) => {
            *migrated_count += 1;
            Ok((meta_spec, CapabilitySource::PackageMetadata))
        }
        (None, Some(LegacyRegistryEntry::Active(legacy_spec))) => {
            *legacy_count += 1;
            Ok((legacy_spec.clone(), CapabilitySource::LegacyRegistry))
        }
        (None, Some(LegacyRegistryEntry::Tombstoned)) => Err(format!(
            "missing active capability declaration for package '{pkg_name}': legacy [package_capabilities.{pkg_name}] is tombstoned with migrated_to_package_metadata = true, but '{rel_path}/Cargo.toml' has no [package.metadata.ci]"
        )),
        (None, None) => Err(format!(
            "undeclared workspace package '{pkg_name}' ('{rel_path}/Cargo.toml'): missing from both [package.metadata.ci] and [package_capabilities] (fail-closed conservative guard)"
        )),
    }
}

fn discover_workspace_layout(
    ws_toml: &TomlTable,
    manifest_path: &Path,
    ws_dir: &Path,
) -> Result<WorkspaceDiscovery, String> {
    let mut ws_dep_aliases = BTreeMap::new();
    let mut member_rel_paths = Vec::new();
    let mut workspace_excludes = Vec::new();
    let mut seen_members = BTreeSet::new();
    let mut has_root_workspace = false;

    if let Some(ws_tbl) = opt_table(ws_toml, "workspace", "root Cargo.toml")? {
        has_root_workspace = true;
        if let Some(ws_deps) = opt_table(ws_tbl, "dependencies", "[workspace]")? {
            ws_dep_aliases = parse_workspace_dep_aliases(ws_deps)?;
        }
        if let Some(excl_val) = ws_tbl.get("exclude") {
            let arr = excl_val
                .as_array()
                .ok_or("[workspace].exclude must be an array of strings")?;
            for (idx, item) in arr.iter().enumerate() {
                let raw = item
                    .as_str()
                    .ok_or_else(|| format!("[workspace].exclude[{idx}] must be a string"))?;
                let norm = normalize_explicit_rel_path(raw, "[workspace].exclude")?;
                verify_existing_rel_prefixes_no_symlinks(ws_dir, &norm, "[workspace].exclude")?;
                workspace_excludes.push(norm);
            }
        }
        if let Some(members_val) = ws_tbl.get("members") {
            let arr = members_val
                .as_array()
                .ok_or("[workspace].members must be an array of strings")?;
            for (idx, item) in arr.iter().enumerate() {
                let raw = item
                    .as_str()
                    .ok_or_else(|| format!("[workspace].members[{idx}] must be a string"))?;
                let norm = normalize_explicit_rel_path(raw, "[workspace].members")?;
                if !seen_members.insert(norm.clone()) {
                    return Err(format!(
                        "duplicate member path '{norm}' in [workspace].members"
                    ));
                }
                member_rel_paths.push(norm);
            }
        }
        if ws_toml.contains_key("package") && seen_members.insert(".".to_string()) {
            member_rel_paths.push(".".to_string());
        }
    } else if ws_toml.contains_key("package") {
        member_rel_paths.push(".".to_string());
    } else {
        return Err(format!(
            "manifest '{}' must declare [workspace].members or [package]",
            manifest_path.display()
        ));
    }
    if member_rel_paths.is_empty() {
        return Err(format!(
            "workspace manifest '{}' declares 0 member packages",
            manifest_path.display()
        ));
    }
    Ok(WorkspaceDiscovery {
        has_root_workspace,
        member_rel_paths,
        workspace_excludes,
        ws_dep_aliases,
    })
}

fn parse_workspace_dep_aliases(
    ws_deps_tbl: &TomlTable,
) -> Result<BTreeMap<String, WorkspaceDepAlias>, String> {
    let mut out = BTreeMap::new();
    for (dep_key, dep_val) in ws_deps_tbl {
        if dep_key.is_empty() || !is_printable_ascii(dep_key) {
            return Err(format!(
                "invalid dependency key '{dep_key}' in [workspace.dependencies]"
            ));
        }
        let scope = format!("[workspace.dependencies.{dep_key}]");
        let alias = match dep_val {
            TomlValue::Str(_) => WorkspaceDepAlias {
                resolved_package: dep_key.clone(),
                norm_local_path: None,
            },
            TomlValue::Table(spec) => {
                let norm_local_path = match opt_str(spec, "path", &scope)? {
                    Some(raw_p) => Some(resolve_manifest_local_path(".", raw_p, &scope)?),
                    None => None,
                };
                WorkspaceDepAlias {
                    resolved_package: opt_str(spec, "package", &scope)?
                        .unwrap_or(dep_key)
                        .to_string(),
                    norm_local_path,
                }
            }
            other => {
                return Err(format!(
                    "{scope} must be string or table, got {}",
                    other.kind_name()
                ));
            }
        };
        out.insert(dep_key.clone(), alias);
    }
    Ok(out)
}

fn validate_workspace_dep_paths(ctx: &DepValidationCtx<'_>) -> Result<(), String> {
    for (dep_key, alias) in ctx.ws_aliases {
        if let Some(norm_rel) = &alias.norm_local_path {
            let scope = format!("root [workspace.dependencies.{dep_key}]");
            validate_resolved_local_path(
                ctx.ws_dir,
                norm_rel,
                &alias.resolved_package,
                ctx.member_paths_by_pkg,
                ctx.has_root_workspace,
                ctx.workspace_excludes,
                &scope,
            )?;
        }
    }
    Ok(())
}

fn validate_root_patch_tables(
    ws_toml: &TomlTable,
    ctx: &DepValidationCtx<'_>,
) -> Result<(), String> {
    let Some(patch_tbl) = opt_table(ws_toml, "patch", "root Cargo.toml")? else {
        return Ok(());
    };
    for (source_name, source_val) in patch_tbl {
        if source_name.is_empty() || !is_printable_ascii(source_name) {
            return Err(format!("invalid [patch] source key '{source_name}'"));
        }
        let sscope = format!("root [patch.\"{source_name}\"]");
        let source_tbl = source_val
            .as_table()
            .ok_or_else(|| format!("{sscope} must be a table"))?;
        for (dep_key, spec_val) in source_tbl {
            if dep_key.is_empty() || !is_printable_ascii(dep_key) {
                return Err(format!("invalid dependency key '{dep_key}' in {sscope}"));
            }
            let pscope = format!("{sscope}.{dep_key}");
            let spec_tbl = spec_val
                .as_table()
                .ok_or_else(|| format!("{pscope} must be a table"))?;
            let resolved_pkg = opt_str(spec_tbl, "package", &pscope)?.unwrap_or(dep_key);
            if let Some(raw_p) = opt_str(spec_tbl, "path", &pscope)? {
                let norm_rel = resolve_manifest_local_path(".", raw_p, &pscope)?;
                validate_resolved_local_path(
                    ctx.ws_dir,
                    &norm_rel,
                    resolved_pkg,
                    ctx.member_paths_by_pkg,
                    ctx.has_root_workspace,
                    ctx.workspace_excludes,
                    &pscope,
                )?;
            } else if ctx.member_paths_by_pkg.contains_key(resolved_pkg) {
                return Err(format!(
                    "{pscope} must not override workspace member '{resolved_pkg}' without matching local member path"
                ));
            }
        }
    }
    Ok(())
}

fn extract_member_workspace_deps(
    pkg_name: &str,
    member_rel_path: &str,
    manifest: &TomlTable,
    ctx: &DepValidationCtx<'_>,
) -> Result<(BTreeSet<String>, BTreeSet<String>), String> {
    let mut normal_build = BTreeSet::new();
    let mut dev = BTreeSet::new();
    collect_dep_sections(
        pkg_name,
        member_rel_path,
        "",
        manifest,
        ctx,
        &mut normal_build,
        &mut dev,
    )?;
    if let Some(target_tbl) = opt_table(manifest, "target", pkg_name)? {
        for (cfg_key, cfg_val) in target_tbl {
            let cfg_tbl = cfg_val
                .as_table()
                .ok_or_else(|| format!("[target.{cfg_key}] in '{pkg_name}' must be a table"))?;
            collect_dep_sections(
                pkg_name,
                member_rel_path,
                &format!("target.{cfg_key}."),
                cfg_tbl,
                ctx,
                &mut normal_build,
                &mut dev,
            )?;
        }
    }
    Ok((normal_build, dev))
}

fn collect_dep_sections(
    pkg_name: &str,
    member_rel_path: &str,
    prefix: &str,
    container: &TomlTable,
    ctx: &DepValidationCtx<'_>,
    normal_build: &mut BTreeSet<String>,
    dev: &mut BTreeSet<String>,
) -> Result<(), String> {
    for (section, is_dev) in [
        ("dependencies", false),
        ("build-dependencies", false),
        ("dev-dependencies", true),
    ] {
        let label = format!("{prefix}{section}");
        if let Some(tbl) = opt_table(container, section, &format!("'{pkg_name}' [{label}]"))? {
            let dest = if is_dev {
                &mut *dev
            } else {
                &mut *normal_build
            };
            collect_deps_table(pkg_name, member_rel_path, &label, tbl, ctx, dest)?;
        }
    }
    Ok(())
}

fn collect_deps_table(
    pkg_name: &str,
    member_rel_path: &str,
    section: &str,
    dep_tbl: &TomlTable,
    ctx: &DepValidationCtx<'_>,
    dest: &mut BTreeSet<String>,
) -> Result<(), String> {
    for (dep_key, dep_val) in dep_tbl {
        if dep_key.is_empty() || !is_printable_ascii(dep_key) {
            return Err(format!(
                "non-ASCII or empty dependency key '{dep_key}' in package '{pkg_name}' [{section}]"
            ));
        }
        let dscope = format!("'{pkg_name}' [{section}].{dep_key}");
        let (resolved_pkg, norm_local_path) = match dep_val {
            TomlValue::Str(_) => (dep_key.clone(), None),
            TomlValue::Table(spec) => {
                let pkg_override = opt_str(spec, "package", &dscope)?;
                let uses_ws = opt_bool(spec, "workspace", &dscope)?.unwrap_or(false);
                let direct_path = opt_str(spec, "path", &dscope)?;
                if uses_ws {
                    if direct_path.is_some() {
                        return Err(format!(
                            "dependency '{dep_key}' in {dscope} sets workspace = true and must not specify a local 'path' override"
                        ));
                    }
                    let ws_key = pkg_override.unwrap_or(dep_key);
                    let ws_entry = ctx.ws_aliases.get(ws_key).ok_or_else(|| {
                        format!(
                            "dependency '{dep_key}' in {dscope} sets workspace = true (lookup key '{ws_key}') which is missing from [workspace.dependencies]"
                        )
                    })?;
                    (
                        ws_entry.resolved_package.clone(),
                        ws_entry.norm_local_path.clone(),
                    )
                } else {
                    let norm_p = match direct_path {
                        Some(raw_p) => Some(resolve_manifest_local_path(
                            member_rel_path,
                            raw_p,
                            &dscope,
                        )?),
                        None => None,
                    };
                    (pkg_override.unwrap_or(dep_key).to_string(), norm_p)
                }
            }
            other => {
                return Err(format!(
                    "dependency '{dep_key}' in {dscope} must be string or table, got {}",
                    other.kind_name()
                ));
            }
        };

        if let Some(norm_rel) = &norm_local_path {
            validate_resolved_local_path(
                ctx.ws_dir,
                norm_rel,
                &resolved_pkg,
                ctx.member_paths_by_pkg,
                ctx.has_root_workspace,
                ctx.workspace_excludes,
                &dscope,
            )?;
        }

        if ctx.member_paths_by_pkg.contains_key(&resolved_pkg) {
            dest.insert(resolved_pkg);
        }
    }
    Ok(())
}

fn compute_normalized_graph_sha256(
    packages: &BTreeMap<String, NormalizedPackageCapability>,
) -> String {
    let mut canonical = String::from("oasis7-ci-package-capabilities-graph-v1\n");
    for pkg in packages.values() {
        let _ = writeln!(canonical, "pkg={}|ring={}", pkg.name, pkg.ring.as_str());
        let _ = writeln!(canonical, "  caps={}", join_set(&pkg.capabilities));
        let _ = writeln!(
            canonical,
            "  forbidden={}",
            join_set(&pkg.forbidden_transitive_capabilities)
        );
        let _ = writeln!(canonical, "  lanes={}", join_set(&pkg.required_lanes));
        let _ = writeln!(
            canonical,
            "  split_from={}",
            pkg.split_from.as_deref().unwrap_or("")
        );
        let _ = writeln!(canonical, "  deps={}", join_set(&pkg.normal_build_deps));
        let _ = writeln!(canonical, "  dev_deps={}", join_set(&pkg.dev_deps));
    }
    sha256_hex(canonical.as_bytes())
}

fn join_set(set: &BTreeSet<String>) -> String {
    set.iter().cloned().collect::<Vec<_>>().join(",")
}
