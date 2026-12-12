//! Strongly-typed `[package.metadata.ci]` and `[package_capabilities]` schema, parser,
//! and trusted `policy_sha` baseline snapshot model.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use crate::policy::is_printable_ascii;
use crate::toml_lite::{TomlTable, parse_toml};

pub use crate::graph_reconcile_workspace::normalize_workspace_packages;

const SPEC_ALLOWED_KEYS: &[&str] = &[
    "schema_version",
    "ring",
    "capabilities",
    "forbidden_transitive_capabilities",
    "forbidden_capabilities",
    "required_lanes",
    "split_from",
];

const LEGACY_ENTRY_ALLOWED_KEYS: &[&str] = &[
    "schema_version",
    "ring",
    "capabilities",
    "forbidden_transitive_capabilities",
    "forbidden_capabilities",
    "required_lanes",
    "split_from",
    "migrated_to_package_metadata",
];

/// Monotonic architectural ring (`L0 < L1 < L2 < L3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ArchRing {
    L0,
    L1,
    L2,
    L3,
}

impl ArchRing {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::L0 => "L0",
            Self::L1 => "L1",
            Self::L2 => "L2",
            Self::L3 => "L3",
        }
    }

    pub fn parse(raw: &str, scope: &str) -> Result<Self, String> {
        match raw {
            "L0" => Ok(Self::L0),
            "L1" => Ok(Self::L1),
            "L2" => Ok(Self::L2),
            "L3" => Ok(Self::L3),
            other => Err(format!(
                "invalid architectural ring '{other}' in {scope} (expected 'L0', 'L1', 'L2', or 'L3')"
            )),
        }
    }
}

/// Active declaration authority for a normalized workspace package.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapabilitySource {
    PackageMetadata,
    LegacyRegistry,
}

impl CapabilitySource {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PackageMetadata => "package_metadata",
            Self::LegacyRegistry => "legacy_registry",
        }
    }
}

/// Strongly-typed capability and verification obligation contract for a single package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageCapabilitySpec {
    pub ring: ArchRing,
    pub capabilities: BTreeSet<String>,
    pub forbidden_transitive_capabilities: BTreeSet<String>,
    pub required_lanes: BTreeSet<String>,
    pub split_from: Option<String>,
}

/// Normalized package node combining single-source `package_capabilities` and Cargo edges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedPackageCapability {
    pub name: String,
    pub member_rel_path: String,
    pub source: CapabilitySource,
    pub ring: ArchRing,
    pub capabilities: BTreeSet<String>,
    pub forbidden_transitive_capabilities: BTreeSet<String>,
    pub required_lanes: BTreeSet<String>,
    pub split_from: Option<String>,
    pub normal_build_deps: BTreeSet<String>,
    pub dev_deps: BTreeSet<String>,
}

/// Canonical single-source workspace capability and dependency graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedWorkspaceGraph {
    pub packages: BTreeMap<String, NormalizedPackageCapability>,
    pub migrated_count: usize,
    pub legacy_count: usize,
    pub graph_sha256: String,
}

impl NormalizedWorkspaceGraph {
    /// Serializes this normalized graph into a deterministic `policy_sha` baseline TOML snapshot.
    #[must_use]
    pub fn to_baseline_toml(&self) -> String {
        let mut out = String::from("schema_version = 1\nretired_packages = []\n");
        for pkg in self.packages.values() {
            let caps = format_toml_str_set(&pkg.capabilities);
            let forbidden = format_toml_str_set(&pkg.forbidden_transitive_capabilities);
            let lanes = format_toml_str_set(&pkg.required_lanes);
            let _ = writeln!(out, "\n[package_capabilities.{}]", pkg.name);
            let _ = writeln!(out, "ring = \"{}\"", pkg.ring.as_str());
            let _ = writeln!(out, "capabilities = [{caps}]");
            let _ = writeln!(out, "forbidden_transitive_capabilities = [{forbidden}]");
            let _ = writeln!(out, "required_lanes = [{lanes}]");
            if let Some(parent) = &pkg.split_from {
                let _ = writeln!(out, "split_from = \"{parent}\"");
            }
        }
        out
    }
}

/// Explicit downgrade permit anchored exclusively in trusted `policy_sha` baseline TOML.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DowngradePermit {
    pub allow_ring_escalation: bool,
    pub allowed_dropped_capabilities: BTreeSet<String>,
    pub allowed_dropped_forbidden_capabilities: BTreeSet<String>,
    pub allowed_dropped_lanes: BTreeSet<String>,
}

/// Trusted `policy_sha` baseline graph snapshot consumed by `oasis7-ci reconcile`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaselineGraphSnapshot {
    pub policy_sha: Option<String>,
    pub packages: BTreeMap<String, PackageCapabilitySpec>,
    pub retired_packages: BTreeSet<String>,
    pub allowed_new_lanes: BTreeSet<String>,
    pub downgrade_permits: BTreeMap<String, DowngradePermit>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LegacyRegistryEntry {
    Active(PackageCapabilitySpec),
    Tombstoned,
}

#[must_use]
pub fn is_valid_package_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 128
        && (bytes[0].is_ascii_alphanumeric() || bytes[0] == b'_')
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(*b, b'_' | b'-'))
}

#[must_use]
pub fn is_valid_capability_tag(tag: &str) -> bool {
    let bytes = tag.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 128
        && bytes[0].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(*b, b'_' | b'-' | b':'))
}

pub fn read_regular_non_symlink(path: &Path, label: &str) -> Result<String, String> {
    let meta = fs::symlink_metadata(path)
        .map_err(|e| format!("cannot stat {label} '{}': {e}", path.display()))?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(format!(
            "{label} '{}' must be a regular non-symlink file",
            path.display()
        ));
    }
    fs::read_to_string(path).map_err(|e| format!("cannot read {label} '{}': {e}", path.display()))
}

pub fn parse_package_metadata_ci(
    pkg_name: &str,
    ci_tbl: &TomlTable,
    scope: &str,
) -> Result<PackageCapabilitySpec, String> {
    check_allowed_keys(ci_tbl, SPEC_ALLOWED_KEYS, scope)?;
    parse_capability_spec_fields(pkg_name, ci_tbl, scope)
}

fn parse_capability_spec_fields(
    pkg_name: &str,
    tbl: &TomlTable,
    scope: &str,
) -> Result<PackageCapabilitySpec, String> {
    check_schema_version_one(tbl, scope)?;
    let ring_raw = opt_str(tbl, "ring", scope)?
        .ok_or_else(|| format!("missing required key 'ring' in {scope}"))?;
    let ring = ArchRing::parse(ring_raw, scope)?;
    let capabilities = parse_optional_tag_set(tbl, "capabilities", scope)?;

    if tbl.contains_key("forbidden_transitive_capabilities")
        && tbl.contains_key("forbidden_capabilities")
    {
        return Err(format!(
            "{scope} must not specify both 'forbidden_transitive_capabilities' and 'forbidden_capabilities'"
        ));
    }
    let fkey = if tbl.contains_key("forbidden_capabilities") {
        "forbidden_capabilities"
    } else {
        "forbidden_transitive_capabilities"
    };
    let forbidden_transitive_capabilities = parse_optional_tag_set(tbl, fkey, scope)?;

    if !tbl.contains_key("required_lanes") {
        return Err(format!("missing required key 'required_lanes' in {scope}"));
    }
    let required_lanes = parse_optional_tag_set(tbl, "required_lanes", scope)?;
    if required_lanes.is_empty() {
        return Err(format!(
            "'required_lanes' in {scope} must be non-empty so package '{pkg_name}' cannot silently escape CI"
        ));
    }

    let split_from = match opt_str(tbl, "split_from", scope)? {
        None => None,
        Some(parent) => {
            if !is_valid_package_name(parent) || parent == pkg_name {
                return Err(format!(
                    "invalid or self-referential split_from '{parent}' in {scope}"
                ));
            }
            Some(parent.to_string())
        }
    };

    Ok(PackageCapabilitySpec {
        ring,
        capabilities,
        forbidden_transitive_capabilities,
        required_lanes,
        split_from,
    })
}

pub fn load_legacy_capabilities_from_path(
    path: &Path,
) -> Result<BTreeMap<String, LegacyRegistryEntry>, String> {
    let raw = read_regular_non_symlink(path, "legacy capabilities registry")?;
    parse_legacy_capabilities_toml(&raw, &path.display().to_string())
}

pub fn parse_legacy_capabilities_toml(
    raw_toml: &str,
    source_label: &str,
) -> Result<BTreeMap<String, LegacyRegistryEntry>, String> {
    let root = parse_toml(raw_toml).map_err(|e| format!("{source_label}: {e}"))?;
    check_allowed_keys(
        &root,
        &["schema_version", "package_capabilities"],
        source_label,
    )?;
    check_schema_version_one(&root, source_label)?;
    let pkg_caps_tbl = req_table(&root, "package_capabilities", source_label)?;

    let mut out = BTreeMap::new();
    for (pkg_name, val) in pkg_caps_tbl {
        if !is_valid_package_name(pkg_name) {
            return Err(format!(
                "invalid package name '{pkg_name}' in {source_label} [package_capabilities]"
            ));
        }
        let scope = format!("{source_label} [package_capabilities.{pkg_name}]");
        let entry_tbl = val
            .as_table()
            .ok_or_else(|| format!("{scope} must be a table"))?;
        if opt_bool(entry_tbl, "migrated_to_package_metadata", &scope)?.unwrap_or(false) {
            check_allowed_keys(
                entry_tbl,
                &["schema_version", "migrated_to_package_metadata"],
                &scope,
            )?;
            check_schema_version_one(entry_tbl, &scope)?;
            out.insert(pkg_name.clone(), LegacyRegistryEntry::Tombstoned);
        } else {
            check_allowed_keys(entry_tbl, LEGACY_ENTRY_ALLOWED_KEYS, &scope)?;
            let spec = parse_capability_spec_fields(pkg_name, entry_tbl, &scope)?;
            out.insert(pkg_name.clone(), LegacyRegistryEntry::Active(spec));
        }
    }
    Ok(out)
}

pub fn load_baseline_graph_from_path(path: &Path) -> Result<BaselineGraphSnapshot, String> {
    let raw = read_regular_non_symlink(path, "baseline graph snapshot")?;
    parse_baseline_graph_toml(&raw, &path.display().to_string())
}

pub fn parse_baseline_graph_toml(
    raw_toml: &str,
    source_label: &str,
) -> Result<BaselineGraphSnapshot, String> {
    let root = parse_toml(raw_toml).map_err(|e| format!("{source_label}: {e}"))?;
    check_allowed_keys(
        &root,
        &[
            "schema_version",
            "policy_sha",
            "retired_packages",
            "allowed_new_lanes",
            "downgrade_permits",
            "package_capabilities",
        ],
        source_label,
    )?;
    check_schema_version_one(&root, source_label)?;

    let policy_sha = match opt_str(&root, "policy_sha", source_label)? {
        None => None,
        Some(s) if !s.trim().is_empty() && is_printable_ascii(s) => Some(s.to_string()),
        Some(_) => {
            return Err(format!(
                "'policy_sha' in {source_label} must be non-empty printable ASCII"
            ));
        }
    };
    let retired_packages = parse_validated_str_set(
        &root,
        "retired_packages",
        source_label,
        is_valid_package_name,
        "package name",
    )?;
    let allowed_new_lanes = parse_optional_tag_set(&root, "allowed_new_lanes", source_label)?;
    let pkg_caps_tbl = req_table(&root, "package_capabilities", source_label)?;

    let mut packages = BTreeMap::new();
    for (pkg_name, val) in pkg_caps_tbl {
        if !is_valid_package_name(pkg_name) {
            return Err(format!(
                "invalid package name '{pkg_name}' in {source_label} [package_capabilities]"
            ));
        }
        let scope = format!("{source_label} [package_capabilities.{pkg_name}]");
        let entry_tbl = val
            .as_table()
            .ok_or_else(|| format!("{scope} must be a table"))?;
        check_allowed_keys(entry_tbl, SPEC_ALLOWED_KEYS, &scope)?;
        packages.insert(
            pkg_name.clone(),
            parse_capability_spec_fields(pkg_name, entry_tbl, &scope)?,
        );
    }

    let mut downgrade_permits = BTreeMap::new();
    if let Some(dp_tbl) = opt_table(&root, "downgrade_permits", source_label)? {
        for (pkg_name, p_val) in dp_tbl {
            if !packages.contains_key(pkg_name) {
                return Err(format!(
                    "[downgrade_permits.{pkg_name}] in {source_label} references unknown baseline package '{pkg_name}'"
                ));
            }
            let scope = format!("{source_label} [downgrade_permits.{pkg_name}]");
            let p_tbl = p_val
                .as_table()
                .ok_or_else(|| format!("{scope} must be a table"))?;
            check_allowed_keys(
                p_tbl,
                &[
                    "allow_ring_escalation",
                    "allowed_dropped_capabilities",
                    "allowed_dropped_forbidden_capabilities",
                    "allowed_dropped_lanes",
                ],
                &scope,
            )?;
            downgrade_permits.insert(
                pkg_name.clone(),
                DowngradePermit {
                    allow_ring_escalation: opt_bool(p_tbl, "allow_ring_escalation", &scope)?
                        .unwrap_or(false),
                    allowed_dropped_capabilities: parse_optional_tag_set(
                        p_tbl,
                        "allowed_dropped_capabilities",
                        &scope,
                    )?,
                    allowed_dropped_forbidden_capabilities: parse_optional_tag_set(
                        p_tbl,
                        "allowed_dropped_forbidden_capabilities",
                        &scope,
                    )?,
                    allowed_dropped_lanes: parse_optional_tag_set(
                        p_tbl,
                        "allowed_dropped_lanes",
                        &scope,
                    )?,
                },
            );
        }
    }

    Ok(BaselineGraphSnapshot {
        policy_sha,
        packages,
        retired_packages,
        allowed_new_lanes,
        downgrade_permits,
    })
}

pub(crate) fn check_allowed_keys(
    tbl: &TomlTable,
    allowed: &[&str],
    scope: &str,
) -> Result<(), String> {
    for key in tbl.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("unknown key '{key}' in {scope}"));
        }
    }
    Ok(())
}

pub(crate) fn check_schema_version_one(tbl: &TomlTable, scope: &str) -> Result<(), String> {
    if let Some(sv) = tbl.get("schema_version")
        && sv.as_int() != Some(1)
    {
        return Err(format!(
            "unsupported or non-integer schema_version in {scope} (expected 1)"
        ));
    }
    Ok(())
}

pub(crate) fn opt_str<'a>(
    tbl: &'a TomlTable,
    key: &str,
    scope: &str,
) -> Result<Option<&'a str>, String> {
    match tbl.get(key) {
        None => Ok(None),
        Some(v) => v
            .as_str()
            .map(Some)
            .ok_or_else(|| format!("'{key}' in {scope} must be a string")),
    }
}

pub(crate) fn opt_bool(tbl: &TomlTable, key: &str, scope: &str) -> Result<Option<bool>, String> {
    match tbl.get(key) {
        None => Ok(None),
        Some(v) => v
            .as_bool()
            .map(Some)
            .ok_or_else(|| format!("'{key}' in {scope} must be a boolean")),
    }
}

pub(crate) fn opt_table<'a>(
    tbl: &'a TomlTable,
    key: &str,
    scope: &str,
) -> Result<Option<&'a TomlTable>, String> {
    match tbl.get(key) {
        None => Ok(None),
        Some(v) => v
            .as_table()
            .map(Some)
            .ok_or_else(|| format!("'{key}' in {scope} must be a table")),
    }
}

pub(crate) fn req_table<'a>(
    tbl: &'a TomlTable,
    key: &str,
    scope: &str,
) -> Result<&'a TomlTable, String> {
    opt_table(tbl, key, scope)?.ok_or_else(|| format!("missing required table '{key}' in {scope}"))
}

fn parse_optional_tag_set(
    tbl: &TomlTable,
    key: &str,
    scope: &str,
) -> Result<BTreeSet<String>, String> {
    parse_validated_str_set(
        tbl,
        key,
        scope,
        is_valid_capability_tag,
        "printable ASCII [A-Za-z0-9_:-]+",
    )
}

fn parse_validated_str_set(
    tbl: &TomlTable,
    key: &str,
    scope: &str,
    pred: fn(&str) -> bool,
    desc: &str,
) -> Result<BTreeSet<String>, String> {
    let Some(val) = tbl.get(key) else {
        return Ok(BTreeSet::new());
    };
    let arr = val
        .as_array()
        .ok_or_else(|| format!("'{key}' in {scope} must be an array of strings"))?;
    let mut set = BTreeSet::new();
    for (idx, item) in arr.iter().enumerate() {
        let tok = item
            .as_str()
            .ok_or_else(|| format!("'{key}[{idx}]' in {scope} must be a string"))?;
        if !pred(tok) {
            return Err(format!(
                "invalid token '{tok}' in {scope} '{key}[{idx}]' (expected {desc})"
            ));
        }
        set.insert(tok.to_string());
    }
    Ok(set)
}

fn format_toml_str_set(set: &BTreeSet<String>) -> String {
    set.iter()
        .map(|s| format!("\"{s}\""))
        .collect::<Vec<_>>()
        .join(", ")
}
