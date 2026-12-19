//! Domain-neutral cache maintenance planning engine (`oasis7-ci workspace-cache plan-maintenance`).
//!
//! All repository-specific namespaces, schema patterns, family budgets, and active-run
//! inventories are supplied via JSON input so this module stays strictly free of
//! business-crate coupling (`R1`) and external crates (`R2`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Read as _};
use std::path::PathBuf;

use crate::cache_maintenance_recovery::{plan_recovery, render_summary};
use crate::json_lite::{JsonValue, parse_json_strict};
use crate::workspace_cache::{family_for_key, is_current_key};

pub(crate) const DEFAULT_MAIN_REF: &str = "refs/heads/main";
pub(crate) const DEFAULT_KEEP_GENERATIONS: i64 = 2;
pub(crate) const DEFAULT_DEPENDENCY_ROTATION_HEADROOM_BYTES: i64 = 3_000_000_000;
pub(crate) const DEFAULT_RETIRED_IMAGE_HEADROOM_FLOOR_BYTES: i64 = 6_000_000_000;
pub(crate) const DEFAULT_DORMANT_ENV_GRACE_SECONDS: i64 = 6 * 3600;
const DEFAULT_ACTIVE_RUN_STATUSES: &[&str] =
    &["requested", "pending", "waiting", "queued", "in_progress"];
const DEFAULT_LINEAGE_SCHEMAS: &[&str] = &[
    "ordinary-workspace-v1", "ordinary-workspace-v2", "formal-workspace-v3",
    "ecs-workspace-v2", "formal-debug-workspace-v1", "formal-endpoint-workspace-v1",
];

pub(crate) fn json_obj(pairs: impl IntoIterator<Item = (&'static str, JsonValue)>) -> JsonValue {
    JsonValue::Object(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

pub(crate) fn json_ints(vals: impl IntoIterator<Item = i64>) -> JsonValue {
    JsonValue::Array(vals.into_iter().map(JsonValue::Int).collect())
}

pub(crate) fn json_strs(vals: impl IntoIterator<Item = String>) -> JsonValue {
    JsonValue::Array(vals.into_iter().map(JsonValue::Str).collect())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp { pub utc_seconds: i64, pub nanos: u32 }

fn is_leap_year(year: i64) -> bool { (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0) }

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => if is_leap_year(year) { 29 } else { 28 },
        _ => 0,
    }
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

fn parse_digits(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) { None } else { s.parse::<u64>().ok() }
}

/// Parse an ISO-8601 timestamp with a required timezone (`Z` or `±HH:MM` / `±HH:MM:SS`).
pub fn parse_timestamp(value: &str) -> Result<Timestamp, String> {
    let err = || "cache/run timestamp is invalid".to_string();
    let sep = value.find(['T', 't', ' ']).ok_or_else(err)?;
    let (date_part, rest) = (&value[..sep], &value[sep + 1..]);
    let ds: Vec<&str> = date_part.split('-').collect();
    if ds.len() != 3 || ds[0].len() != 4 || ds[1].len() != 2 || ds[2].len() != 2 { return Err(err()); }
    let (year, month, day) = (
        parse_digits(ds[0]).ok_or_else(err)? as i64,
        parse_digits(ds[1]).ok_or_else(err)? as u32,
        parse_digits(ds[2]).ok_or_else(err)? as u32,
    );
    if !(1..=12).contains(&month) || day == 0 || day > days_in_month(year, month) { return Err(err()); }

    let (time_part, offset_secs) = if let Some(t) = rest.strip_suffix('Z').or_else(|| rest.strip_suffix('z')) {
        (t, 0i64)
    } else if let Some(pos) = rest.rfind(['+', '-']) {
        let sign = if rest.as_bytes()[pos] == b'-' { -1i64 } else { 1i64 };
        let os: Vec<&str> = rest[pos + 1..].split(':').collect();
        let (oh, om, osec) = match os.len() {
            2 if os[0].len() == 2 && os[1].len() == 2 =>
                (parse_digits(os[0]).ok_or_else(err)?, parse_digits(os[1]).ok_or_else(err)?, 0u64),
            3 if os[0].len() == 2 && os[1].len() == 2 && os[2].len() == 2 =>
                (parse_digits(os[0]).ok_or_else(err)?, parse_digits(os[1]).ok_or_else(err)?, parse_digits(os[2]).ok_or_else(err)?),
            _ => return Err(err()),
        };
        if oh > 23 || om > 59 || osec > 59 { return Err(err()); }
        (&rest[..pos], sign * ((oh * 3600 + om * 60 + osec) as i64))
    } else {
        return Err(err());
    };

    let (hms, frac_opt) = match time_part.split_once('.') { Some((a, b)) => (a, Some(b)), None => (time_part, None) };
    let hs: Vec<&str> = hms.split(':').collect();
    if hs.len() != 3 || hs[0].len() != 2 || hs[1].len() != 2 || hs[2].len() != 2 { return Err(err()); }
    let (hour, minute, second) = (
        parse_digits(hs[0]).ok_or_else(err)?,
        parse_digits(hs[1]).ok_or_else(err)?,
        parse_digits(hs[2]).ok_or_else(err)?,
    );
    if hour > 23 || minute > 59 || second > 59 { return Err(err()); }
    let nanos = match frac_opt {
        None => 0u32,
        Some(frac) => {
            if frac.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) { return Err(err()); }
            let mut buf = [b'0'; 9];
            let take = frac.len().min(9);
            buf[..take].copy_from_slice(&frac.as_bytes()[..take]);
            std::str::from_utf8(&buf).ok().and_then(|s| s.parse::<u32>().ok()).ok_or_else(err)?
        }
    };
    let utc_seconds = days_from_civil(year, month, day)
        .checked_mul(86_400)
        .and_then(|s| s.checked_add((hour * 3600 + minute * 60 + second) as i64))
        .and_then(|s| s.checked_sub(offset_secs))
        .ok_or_else(err)?;
    Ok(Timestamp { utc_seconds, nanos })
}

#[derive(Debug, Clone)]
pub struct FamilyBudget { pub max_bytes: i64, pub keep_generations: i64 }

#[derive(Debug, Clone)]
pub struct MaintenancePolicy {
    pub main_ref: String,
    pub families: BTreeMap<String, FamilyBudget>,
    pub dependency_platforms: BTreeMap<String, BTreeSet<(String, String)>>,
    pub legacy_dependency_namespaces: BTreeSet<String>,
    pub retired_namespaces: BTreeMap<String, String>,
    pub retired_image_namespaces: BTreeSet<String>,
    pub retired_workspace_schema_prefixes: Vec<String>,
    pub lineage_workspace_schemas: BTreeSet<String>,
    pub dependency_rotation_headroom_bytes: i64,
    pub retired_image_pre_eviction_headroom_bytes: i64,
    pub dormant_dependency_env_grace_seconds: i64,
    pub active_run_statuses: BTreeSet<String>,
    pub inventory_family_prefixes: Vec<String>,
    pub strict_env_match_namespaces: BTreeMap<String, String>,
}

impl Default for MaintenancePolicy {
    fn default() -> Self {
        let families = ["formal", "formal-debug", "formal-endpoint", "ordinary", "ecs"]
            .into_iter()
            .map(|n| (n.to_string(), FamilyBudget { max_bytes: 2_000_000_000, keep_generations: DEFAULT_KEEP_GENERATIONS }))
            .collect();
        Self {
            main_ref: DEFAULT_MAIN_REF.to_string(),
            families,
            dependency_platforms: BTreeMap::new(),
            legacy_dependency_namespaces: BTreeSet::new(),
            retired_namespaces: BTreeMap::new(),
            retired_image_namespaces: BTreeSet::new(),
            retired_workspace_schema_prefixes: Vec::new(),
            lineage_workspace_schemas: DEFAULT_LINEAGE_SCHEMAS.iter().map(|s| (*s).to_string()).collect(),
            dependency_rotation_headroom_bytes: DEFAULT_DEPENDENCY_ROTATION_HEADROOM_BYTES,
            retired_image_pre_eviction_headroom_bytes: DEFAULT_RETIRED_IMAGE_HEADROOM_FLOOR_BYTES,
            dormant_dependency_env_grace_seconds: DEFAULT_DORMANT_ENV_GRACE_SECONDS,
            active_run_statuses: DEFAULT_ACTIVE_RUN_STATUSES.iter().map(|s| (*s).to_string()).collect(),
            inventory_family_prefixes: ["trunk-archive-", "wasm-bindgen-", "node-cache-", "setup-node-", "cache-trust-sentinel-"]
                .into_iter().map(str::to_string).collect(),
            strict_env_match_namespaces: BTreeMap::new(),
        }
    }
}

pub fn has_image_digest_suffix(ns: &str) -> bool {
    ns.len() > 65
        && ns.as_bytes()[ns.len() - 65] == b'-'
        && ns[ns.len() - 64..].bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn string_set_from_array(arr: &[JsonValue], field: &str) -> Result<BTreeSet<String>, String> {
    arr.iter().map(|v| v.as_str().map(str::to_string).ok_or_else(|| format!("{field} entries must be strings"))).collect()
}

fn string_vec_from_array(arr: &[JsonValue], field: &str) -> Result<Vec<String>, String> {
    arr.iter().map(|v| v.as_str().map(str::to_string).ok_or_else(|| format!("{field} entries must be strings"))).collect()
}

impl MaintenancePolicy {
    pub fn from_json(obj: &BTreeMap<String, JsonValue>) -> Result<Self, String> {
        let mut p = Self::default();
        if let Some(v) = obj.get("main_ref").and_then(JsonValue::as_str) { p.main_ref = v.to_string(); }
        if let Some(fam_obj) = obj.get("families").and_then(JsonValue::as_object) {
            let mut fams = BTreeMap::new();
            for (name, val) in fam_obj {
                let spec = val.as_object().ok_or_else(|| format!("policy.families.{name} must be an object"))?;
                let max_bytes = spec.get("max_bytes").and_then(JsonValue::as_int)
                    .ok_or_else(|| format!("policy.families.{name}.max_bytes must be an integer"))?;
                let keep_generations = spec.get("keep_generations").and_then(JsonValue::as_int).unwrap_or(DEFAULT_KEEP_GENERATIONS);
                fams.insert(name.clone(), FamilyBudget { max_bytes, keep_generations });
            }
            p.families = fams;
        }
        if let Some(dp_obj) = obj.get("dependency_platforms").and_then(JsonValue::as_object) {
            for (ns, arr_val) in dp_obj {
                let arr = arr_val.as_array().ok_or_else(|| format!("dependency_platforms.{ns} must be an array"))?;
                let mut pairs = BTreeSet::new();
                for item in arr {
                    let pair = item.as_array().ok_or("dependency_platforms entry must be [platform, arch]")?;
                    if pair.len() != 2 { return Err("dependency_platforms entry must have length 2".to_string()); }
                    pairs.insert((
                        pair[0].as_str().ok_or("dependency platform must be a string")?.to_string(),
                        pair[1].as_str().ok_or("dependency arch must be a string")?.to_string(),
                    ));
                }
                p.dependency_platforms.insert(ns.clone(), pairs);
            }
        }
        if let Some(arr) = obj.get("legacy_dependency_namespaces").and_then(JsonValue::as_array) {
            p.legacy_dependency_namespaces = string_set_from_array(arr, "legacy_dependency_namespaces")?;
        }
        if let Some(rn_obj) = obj.get("retired_namespaces").and_then(JsonValue::as_object) {
            for (old, v) in rn_obj {
                p.retired_namespaces.insert(old.clone(), v.as_str().ok_or_else(|| format!("retired_namespaces.{old} must be a string"))?.to_string());
            }
        }
        if let Some(arr) = obj.get("retired_image_namespaces").and_then(JsonValue::as_array) {
            p.retired_image_namespaces = string_set_from_array(arr, "retired_image_namespaces")?;
        } else {
            p.retired_image_namespaces = p.retired_namespaces.iter()
                .filter(|(old, new)| has_image_digest_suffix(old) && has_image_digest_suffix(new))
                .map(|(old, _)| old.clone()).collect();
        }
        if let Some(arr) = obj.get("retired_workspace_schema_prefixes").and_then(JsonValue::as_array) {
            p.retired_workspace_schema_prefixes = string_vec_from_array(arr, "retired_workspace_schema_prefixes")?;
        }
        if let Some(arr) = obj.get("lineage_workspace_schemas").and_then(JsonValue::as_array) {
            p.lineage_workspace_schemas = string_set_from_array(arr, "lineage_workspace_schemas")?;
        }
        if let Some(v) = obj.get("dependency_rotation_headroom_bytes").and_then(JsonValue::as_int) {
            p.dependency_rotation_headroom_bytes = v;
        }
        p.retired_image_pre_eviction_headroom_bytes = obj
            .get("retired_image_pre_eviction_headroom_bytes")
            .and_then(JsonValue::as_int)
            .unwrap_or_else(|| p.dependency_rotation_headroom_bytes.max(DEFAULT_RETIRED_IMAGE_HEADROOM_FLOOR_BYTES));
        if let Some(v) = obj.get("dormant_dependency_env_grace_seconds").and_then(JsonValue::as_int) {
            p.dormant_dependency_env_grace_seconds = v;
        }
        if let Some(arr) = obj.get("active_run_statuses").and_then(JsonValue::as_array) {
            p.active_run_statuses = string_set_from_array(arr, "active_run_statuses")?;
        }
        if let Some(arr) = obj.get("inventory_family_prefixes").and_then(JsonValue::as_array) {
            p.inventory_family_prefixes = string_vec_from_array(arr, "inventory_family_prefixes")?;
        }
        if let Some(m) = obj.get("strict_env_match_namespaces").and_then(JsonValue::as_object) {
            for (old, v) in m {
                p.strict_env_match_namespaces.insert(old.clone(), v.as_str().ok_or("strict_env_match_namespaces values must be strings")?.to_string());
            }
        }
        Ok(p)
    }

    pub fn is_retired_workspace_key(&self, key: &str) -> bool {
        if self.retired_workspace_schema_prefixes.iter().any(|pfx| key.starts_with(pfx)) { return true; }
        matches!(family_for_key(key), Some("formal" | "ecs")) && !is_current_key(key)
    }
}

#[derive(Debug, Clone)]
pub struct CacheEntry {
    pub id: i64,
    pub key: String,
    pub ref_name: String,
    pub version: String,
    pub created_at: String,
    pub created_ts: Timestamp,
    pub last_accessed_at: String,
    pub last_accessed_ts: Timestamp,
    pub size_in_bytes: i64,
    pub raw: BTreeMap<String, JsonValue>,
}

impl CacheEntry {
    pub fn to_json_with_extra(&self, extra: &[(&str, JsonValue)]) -> JsonValue {
        let mut map = self.raw.clone();
        for (k, v) in extra { map.insert((*k).to_string(), v.clone()); }
        JsonValue::Object(map)
    }
}

#[derive(Debug, Clone)]
pub struct ActiveRun { pub id: i64, pub created_at: String, pub created_ts: Timestamp }

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RustKeyParts { pub family: String, pub platform: String, pub arch: String, pub environment: String }

fn is_lower_hex_len(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Match `v0-rust-<family>-<Linux|Windows_NT|Darwin>-<x64|arm64>-<env8>-<dep8>`.
pub fn parse_rust_key(key: &str) -> Option<RustKeyParts> {
    let rest = key.strip_prefix("v0-rust-")?;
    if !rest.is_ascii() || rest.len() < 18 { return None; }
    let dep = &rest[rest.len() - 8..];
    if !is_lower_hex_len(dep, 8) || rest.as_bytes()[rest.len() - 9] != b'-' { return None; }
    let before_dep = &rest[..rest.len() - 9];
    if before_dep.len() < 9 { return None; }
    let env = &before_dep[before_dep.len() - 8..];
    if !is_lower_hex_len(env, 8) || before_dep.as_bytes()[before_dep.len() - 9] != b'-' { return None; }
    let (before_arch, arch) = before_dep[..before_dep.len() - 9].rsplit_once('-')?;
    if !matches!(arch, "x64" | "arm64") { return None; }
    let (family, platform) = before_arch.rsplit_once('-')?;
    if !matches!(platform, "Linux" | "Windows_NT" | "Darwin")
        || family.is_empty() || family.starts_with('-') || family.ends_with('-') || family.contains("--")
        || !family.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return None;
    }
    Some(RustKeyParts { family: family.to_string(), platform: platform.to_string(), arch: arch.to_string(), environment: env.to_string() })
}

fn validate_str_field(obj: &BTreeMap<String, JsonValue>, field: &str, err_label: &str) -> Result<String, String> {
    let s = obj.get(field).and_then(JsonValue::as_str).ok_or_else(|| err_label.to_string())?;
    if s.is_empty() || s.len() > 1024 || s.chars().any(|c| (c as u32) < 32) { return Err(err_label.to_string()); }
    Ok(s.to_string())
}

pub fn validate_inventory(raw_entries: &[JsonValue]) -> Result<Vec<CacheEntry>, String> {
    let mut ids = BTreeSet::new();
    let mut out = Vec::with_capacity(raw_entries.len());
    for item in raw_entries {
        let obj = item.as_object().ok_or("cache entry is not an object")?;
        let id = obj.get("id").and_then(JsonValue::as_int).ok_or("cache inventory has invalid or duplicate IDs")?;
        if id <= 0 || !ids.insert(id) { return Err("cache inventory has invalid or duplicate IDs".to_string()); }
        let size_in_bytes = obj.get("size_in_bytes").and_then(JsonValue::as_int).ok_or("cache size is invalid")?;
        if size_in_bytes < 0 { return Err("cache size is invalid".to_string()); }
        let key = validate_str_field(obj, "key", "cache key is invalid")?;
        let ref_name = validate_str_field(obj, "ref", "cache ref is invalid")?;
        let version = validate_str_field(obj, "version", "cache version is invalid")?;
        let created_at = obj.get("created_at").and_then(JsonValue::as_str).ok_or("cache/run timestamp is invalid")?.to_string();
        let created_ts = parse_timestamp(&created_at)?;
        let last_accessed_at = obj.get("last_accessed_at").and_then(JsonValue::as_str).ok_or("cache/run timestamp is invalid")?.to_string();
        let last_accessed_ts = parse_timestamp(&last_accessed_at)?;
        out.push(CacheEntry { id, key, ref_name, version, created_at, created_ts, last_accessed_at, last_accessed_ts, size_in_bytes, raw: obj.clone() });
    }
    Ok(out)
}

fn is_valid_repo_name(name: &str) -> bool {
    let Some((owner, repo)) = name.split_once('/') else { return false; };
    !owner.is_empty() && !repo.is_empty() && !repo.contains('/')
        && owner.as_bytes()[0].is_ascii_alphanumeric()
        && owner.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && repo.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

pub fn validate_active_runs(
    raw_runs: &[JsonValue],
    policy: &MaintenancePolicy,
    repository: Option<&str>,
) -> Result<Vec<ActiveRun>, String> {
    let mut ids = BTreeSet::new();
    let mut out = Vec::with_capacity(raw_runs.len());
    for item in raw_runs {
        let obj = item.as_object().ok_or("active run entry is not an object")?;
        let id = obj.get("id").and_then(JsonValue::as_int).ok_or("active run inventory has invalid or duplicate IDs")?;
        if id <= 0 || !ids.insert(id) { return Err("active run inventory has invalid or duplicate IDs".to_string()); }
        let status = obj.get("status").and_then(JsonValue::as_str).ok_or("active run status is unknown")?;
        if !policy.active_run_statuses.contains(status) { return Err("active run status is unknown".to_string()); }
        let created_at = obj.get("created_at").and_then(JsonValue::as_str).ok_or("cache/run timestamp is invalid")?.to_string();
        let created_ts = parse_timestamp(&created_at)?;
        let head_sha = obj.get("head_sha").and_then(JsonValue::as_str).ok_or("active run source identity is invalid")?;
        if !is_lower_hex_len(head_sha, 40) { return Err("active run source identity is invalid".to_string()); }
        let _path = validate_str_field(obj, "path", "active run workflow identity is invalid")?;
        let full_name = obj.get("repository").and_then(JsonValue::as_object).and_then(|o| o.get("full_name"))
            .and_then(JsonValue::as_str).ok_or("active run repository identity is invalid")?;
        if !is_valid_repo_name(full_name) || repository.is_some_and(|r| r != full_name) {
            return Err("active run repository identity is invalid".to_string());
        }
        out.push(ActiveRun { id, created_at, created_ts });
    }
    Ok(out)
}

pub(crate) fn managed(entry: &CacheEntry, policy: &MaintenancePolicy) -> bool {
    entry.ref_name == policy.main_ref && family_for_key(&entry.key).is_some()
}

pub(crate) fn workspace_schema(key: &str) -> String {
    let drops = if key.starts_with("ordinary-workspace-v2-") { 3 } else { 2 };
    let mut parts: Vec<&str> = key.split('-').collect();
    if parts.len() > drops { parts.truncate(parts.len() - drops); parts.join("-") } else { key.to_string() }
}

pub(crate) fn compatibility(entry: &CacheEntry) -> (String, String) {
    let prefix = entry.key.rsplit_once('-').map_or(entry.key.as_str(), |(p, _)| p);
    (prefix.to_string(), entry.version.clone())
}

pub(crate) fn protected_by_activity(entry: &CacheEntry, cutoff: Timestamp) -> bool {
    entry.size_in_bytes == 0 || entry.created_ts >= cutoff || entry.last_accessed_ts >= cutoff
}

pub(crate) fn rust_namespace(entry: &CacheEntry, policy: &MaintenancePolicy) -> Option<String> {
    if entry.ref_name != policy.main_ref { return None; }
    let parts = parse_rust_key(&entry.key)?;
    if let Some(allowed) = policy.dependency_platforms.get(&parts.family) {
        return allowed.contains(&(parts.platform, parts.arch)).then_some(parts.family);
    }
    (policy.retired_namespaces.contains_key(&parts.family) && parts.platform == "Linux" && parts.arch == "x64")
        .then_some(parts.family)
}

fn compatible_namespace_replacement(entry: &CacheEntry, replacement: &CacheEntry, policy: &MaintenancePolicy) -> bool {
    let Some(old_ns) = rust_namespace(entry, policy) else { return false; };
    let Some(expected_new) = policy.strict_env_match_namespaces.get(&old_ns) else { return true; };
    let (Some(old), Some(new)) = (parse_rust_key(&entry.key), parse_rust_key(&replacement.key)) else { return false; };
    &new.family == expected_new && old.platform == new.platform && old.arch == new.arch
        && old.environment == new.environment && entry.version == replacement.version
}

pub(crate) struct NamespaceRetirementPlan {
    pub managed_bytes: i64,
    pub managed_count: usize,
    pub protected_ids: Vec<i64>,
    pub missing_replacements: Vec<String>,
    pub replacements: BTreeMap<String, Vec<CacheEntry>>,
    pub delete: Vec<JsonValue>,
    pub projected_bytes: i64,
    pub pre_evicted_ids: Vec<i64>,
}

impl NamespaceRetirementPlan {
    pub fn to_json(&self) -> JsonValue {
        let repl_obj: BTreeMap<String, JsonValue> = self.replacements.iter()
            .map(|(ns, list)| (ns.clone(), JsonValue::Array(list.iter().map(|e| JsonValue::Object(e.raw.clone())).collect())))
            .collect();
        let mut pairs = vec![
            ("managed_bytes", JsonValue::Int(self.managed_bytes)),
            ("managed_count", JsonValue::Int(self.managed_count as i64)),
            ("protected_ids", json_ints(self.protected_ids.iter().copied())),
            ("missing_replacements", json_strs(self.missing_replacements.iter().cloned())),
            ("replacements", JsonValue::Object(repl_obj)),
            ("projected_bytes", JsonValue::Int(self.projected_bytes)),
            ("delete", JsonValue::Array(self.delete.clone())),
        ];
        if !self.pre_evicted_ids.is_empty() {
            pairs.push(("pre_evicted_ids", json_ints(self.pre_evicted_ids.iter().copied())));
        }
        json_obj(pairs)
    }
}

pub(crate) fn plan_namespace_retirement(
    entries: &[CacheEntry],
    policy: &MaintenancePolicy,
    cutoff: Timestamp,
    protected_ids: &BTreeSet<i64>,
) -> NamespaceRetirementPlan {
    let target_values: BTreeSet<&str> = policy.retired_namespaces.values().map(String::as_str).collect();
    let mut replacements: BTreeMap<String, Vec<CacheEntry>> = BTreeMap::new();
    let mut owned = Vec::new();
    for entry in entries {
        let Some(ns) = rust_namespace(entry, policy) else { continue; };
        if policy.retired_namespaces.contains_key(&ns) {
            owned.push(entry.clone());
        } else if target_values.contains(ns.as_str()) && entry.size_in_bytes > 0 {
            replacements.entry(ns).or_default().push(entry.clone());
        }
    }
    let (mut protected, mut missing, mut deletions, mut del_bytes) = (Vec::new(), BTreeSet::new(), Vec::new(), 0i64);
    for entry in &owned {
        let ns = rust_namespace(entry, policy).unwrap_or_default();
        let replacement = policy.retired_namespaces[&ns].clone();
        if protected_ids.contains(&entry.id) || protected_by_activity(entry, cutoff) {
            protected.push(entry.id);
        } else if !replacements.get(&replacement).is_some_and(|list| list.iter().any(|s| compatible_namespace_replacement(entry, s, policy))) {
            missing.insert(replacement);
        } else {
            del_bytes += entry.size_in_bytes;
            deletions.push(entry.to_json_with_extra(&[
                ("reason", JsonValue::Str("retired Rust cache namespace".to_string())),
                ("replacement_family", JsonValue::Str(replacement)),
            ]));
        }
    }
    protected.sort();
    let managed_bytes: i64 = owned.iter().map(|e| e.size_in_bytes).sum();
    NamespaceRetirementPlan {
        managed_bytes, managed_count: owned.len(), protected_ids: protected,
        missing_replacements: missing.into_iter().collect(), replacements, delete: deletions,
        projected_bytes: managed_bytes - del_bytes, pre_evicted_ids: Vec::new(),
    }
}

pub(crate) struct RedundantPlan {
    pub managed_bytes: i64,
    pub managed_count: usize,
    pub protected_ids: BTreeSet<i64>,
    pub protected_bytes: i64,
    pub recoveries: Vec<CacheEntry>,
    pub blocked_groups: Vec<JsonValue>,
    pub projected_bytes: i64,
    pub delete: Vec<JsonValue>,
    pub environment_lineage: Vec<JsonValue>,
}

impl RedundantPlan {
    pub fn to_json(&self, include_env_lineage: bool) -> JsonValue {
        let mut recovery_ids: Vec<i64> = self.recoveries.iter().map(|e| e.id).collect();
        recovery_ids.sort();
        let mut pairs = vec![
            ("managed_bytes", JsonValue::Int(self.managed_bytes)),
            ("managed_count", JsonValue::Int(self.managed_count as i64)),
            ("keep_per_compatibility", JsonValue::Int(1)),
            ("protected_ids", json_ints(self.protected_ids.iter().copied())),
            ("protected_bytes", JsonValue::Int(self.protected_bytes)),
            ("recovery_ids", json_ints(recovery_ids)),
            ("blocked_groups", JsonValue::Array(self.blocked_groups.clone())),
            ("projected_bytes", JsonValue::Int(self.projected_bytes)),
            ("delete", JsonValue::Array(self.delete.clone())),
        ];
        if include_env_lineage {
            pairs.push(("environment_lineage", JsonValue::Array(self.environment_lineage.clone())));
        }
        json_obj(pairs)
    }
}

pub(crate) fn plan_redundant_generations(owned: &[CacheEntry], cutoff: Timestamp, reason: &str) -> RedundantPlan {
    let mut groups: BTreeMap<(String, String), Vec<&CacheEntry>> = BTreeMap::new();
    let mut key_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for entry in owned {
        groups.entry(compatibility(entry)).or_default().push(entry);
        *key_counts.entry(entry.key.as_str()).or_insert(0) += 1;
    }
    let (mut protected, mut recoveries, mut blocked, mut deletions, mut del_bytes) =
        (BTreeSet::new(), Vec::new(), Vec::new(), Vec::new(), 0i64);
    for ((prefix, version), group) in groups {
        let complete: Vec<&CacheEntry> = group.iter().copied().filter(|e| e.size_in_bytes > 0).collect();
        let unique_ts: BTreeSet<Timestamp> = complete.iter().map(|e| e.created_ts).collect();
        let blocked_reason = if group.iter().any(|e| key_counts[e.key.as_str()] != 1) {
            Some("ambiguous exact cache key")
        } else if unique_ts.len() != complete.len() {
            Some("ambiguous generation timestamps")
        } else if complete.is_empty() {
            Some("no complete recovery snapshot")
        } else { None };
        if let Some(br) = blocked_reason {
            for e in group { protected.insert(e.id); }
            blocked.push(json_obj([
                ("prefix", JsonValue::Str(prefix)),
                ("version", JsonValue::Str(version)),
                ("reason", JsonValue::Str(br.to_string())),
            ]));
            continue;
        }
        let recovery = complete.iter().copied().max_by_key(|e| e.created_ts).expect("non-empty");
        recoveries.push(recovery.clone());
        for e in group {
            if e.id == recovery.id || protected_by_activity(e, cutoff) {
                protected.insert(e.id);
            } else {
                del_bytes += e.size_in_bytes;
                deletions.push(e.to_json_with_extra(&[
                    ("reason", JsonValue::Str(reason.to_string())),
                    ("recovery_id", JsonValue::Int(recovery.id)),
                ]));
            }
        }
    }
    let managed_bytes: i64 = owned.iter().map(|e| e.size_in_bytes).sum();
    let protected_bytes: i64 = owned.iter().filter(|e| protected.contains(&e.id)).map(|e| e.size_in_bytes).sum();
    RedundantPlan {
        managed_bytes, managed_count: owned.len(), protected_ids: protected, protected_bytes,
        recoveries, blocked_groups: blocked, projected_bytes: managed_bytes - del_bytes,
        delete: deletions, environment_lineage: Vec::new(),
    }
}

pub(crate) fn plan_dependency_retention(
    entries: &[CacheEntry],
    policy: &MaintenancePolicy,
    cutoff: Timestamp,
    namespaces: Option<&BTreeSet<String>>,
) -> RedundantPlan {
    let owned: Vec<CacheEntry> = entries.iter().filter(|e| {
        let Some(ns) = rust_namespace(e, policy) else { return false; };
        namespaces.map_or_else(|| policy.dependency_platforms.contains_key(&ns), |a| a.contains(&ns))
    }).cloned().collect();
    plan_redundant_generations(&owned, cutoff, "older compatible dependency snapshot")
}

pub(crate) fn sort_deletions_json(deletions: &mut [JsonValue]) {
    deletions.sort_by_key(|v| {
        let obj = v.as_object();
        let ts = obj.and_then(|o| o.get("created_at")).and_then(JsonValue::as_str)
            .and_then(|s| parse_timestamp(s).ok()).unwrap_or(Timestamp { utc_seconds: 0, nanos: 0 });
        let id = obj.and_then(|o| o.get("id")).and_then(JsonValue::as_int).unwrap_or(0);
        (ts, id)
    });
}

pub(crate) fn compute_protection_cutoff(run_started_at: &str, active_runs: &[ActiveRun]) -> Result<(String, Timestamp), String> {
    let (mut best_str, mut best_ts) = (run_started_at.to_string(), parse_timestamp(run_started_at)?);
    for run in active_runs {
        if run.created_ts < best_ts { best_ts = run.created_ts; best_str = run.created_at.clone(); }
    }
    Ok((best_str, best_ts))
}

pub(crate) fn validate_current_keys(keys: &[String]) -> Result<Vec<String>, String> {
    if keys.is_empty() { return Err("retention requires explicit current workspace keys".to_string()); }
    let mut anchors: BTreeMap<&'static str, String> = BTreeMap::new();
    for key in keys {
        let Some(name) = family_for_key(key) else { return Err("current key is outside the managed workspace schemas".to_string()); };
        if let Some(existing) = anchors.get(name) && existing != key {
            return Err("each workspace family requires one unambiguous current key".to_string());
        }
        anchors.insert(name, key.clone());
    }
    Ok(anchors.into_values().collect())
}

pub fn plan_bootstrap(
    entries: &[CacheEntry],
    policy: &MaintenancePolicy,
    run_started_at: &str,
    active_runs: &[ActiveRun],
) -> Result<JsonValue, String> {
    let (protection_started_at, cutoff) = compute_protection_cutoff(run_started_at, active_runs)?;
    let retired_owned: Vec<CacheEntry> = entries.iter()
        .filter(|e| e.ref_name == policy.main_ref && policy.is_retired_workspace_key(&e.key)).cloned().collect();
    let schemas = plan_redundant_generations(&retired_owned, cutoff, "older retired workspace schema generation");
    let dependencies = plan_dependency_retention(entries, policy, cutoff, Some(&policy.legacy_dependency_namespaces));
    let retired = plan_namespace_retirement(&[], policy, cutoff, &BTreeSet::new());
    let mut deletions: Vec<JsonValue> = schemas.delete.iter().chain(dependencies.delete.iter()).cloned().collect();
    sort_deletions_json(&mut deletions);
    let mut protected_ids = schemas.protected_ids.clone();
    protected_ids.extend(&dependencies.protected_ids);
    let mut active_run_ids: Vec<i64> = active_runs.iter().map(|r| r.id).collect();
    active_run_ids.sort();
    Ok(json_obj([
        ("managed_bytes", JsonValue::Int(schemas.managed_bytes + dependencies.managed_bytes)),
        ("managed_count", JsonValue::Int((schemas.managed_count + dependencies.managed_count) as i64)),
        ("protected_bytes", JsonValue::Int(schemas.protected_bytes + dependencies.protected_bytes)),
        ("projected_bytes", JsonValue::Int(schemas.projected_bytes + dependencies.projected_bytes)),
        ("protected_ids", json_ints(protected_ids)),
        ("max_bytes", JsonValue::Int(0)),
        ("protected_over_budget_bytes", JsonValue::Int(0)),
        ("current_key", JsonValue::Null),
        ("current_keys", JsonValue::Array(Vec::new())),
        ("families", JsonValue::Object(BTreeMap::new())),
        ("unanchored_families", json_strs(policy.families.keys().cloned())),
        ("run_created_at", JsonValue::Str(run_started_at.to_string())),
        ("protection_started_at", JsonValue::Str(protection_started_at)),
        ("active_run_ids", json_ints(active_run_ids)),
        ("retired_schemas", schemas.to_json(false)),
        ("dependencies", dependencies.to_json(false)),
        ("retired_namespaces", retired.to_json()),
        ("delete", JsonValue::Array(deletions)),
    ]))
}

struct FamilyRetentionPlan {
    managed_bytes: i64, managed_count: usize, max_bytes: i64, protected_ids: Vec<i64>,
    protected_bytes: i64, protected_over_budget_bytes: i64, projected_bytes: i64,
    delete: Vec<JsonValue>, json: JsonValue,
}

fn plan_family_retention(
    entries: &[CacheEntry], policy: &MaintenancePolicy, current_key: &str,
    cutoff: Timestamp, max_bytes: i64, keep_generations: i64,
) -> Result<FamilyRetentionPlan, String> {
    let name = family_for_key(current_key).ok_or("current key is outside the managed workspace schemas")?;
    let owned: Vec<&CacheEntry> = entries.iter().filter(|e| managed(e, policy) && family_for_key(&e.key) == Some(name)).collect();
    let current_matches: Vec<&CacheEntry> = owned.iter().copied().filter(|e| e.key == current_key).collect();
    if current_matches.len() != 1 || current_matches[0].size_in_bytes == 0 {
        return Err("confirmed current key must identify one complete main cache, including its version".to_string());
    }
    let current = current_matches[0];
    let current_compat = compatibility(current);
    let mut protected: BTreeSet<i64> = owned.iter()
        .filter(|e| e.id == current.id || protected_by_activity(e, cutoff)).map(|e| e.id).collect();
    if let Some(prev) = owned.iter().copied()
        .filter(|e| compatibility(e) == current_compat && e.created_ts < current.created_ts && e.size_in_bytes > 0)
        .max_by_key(|e| (e.created_ts, e.id))
    {
        protected.insert(prev.id);
    }
    let mut protected_bytes = 0i64;
    let mut counts: BTreeMap<(String, String), i64> = BTreeMap::new();
    for e in &owned {
        if protected.contains(&e.id) { protected_bytes += e.size_in_bytes; *counts.entry(compatibility(e)).or_insert(0) += 1; }
    }
    let mut retained_bytes = protected_bytes;
    let mut candidates: Vec<&CacheEntry> = owned.iter().copied().filter(|e| !protected.contains(&e.id)).collect();
    candidates.sort_by_key(|b| std::cmp::Reverse((b.last_accessed_ts, b.created_ts, b.id)));
    let mut deletions = Vec::new();
    for entry in candidates {
        let group = compatibility(entry);
        let reason = if group != current_compat { "superseded workspace compatibility" }
            else if counts.get(&group).copied().unwrap_or(0) >= keep_generations { "generation limit" }
            else if retained_bytes + entry.size_in_bytes > max_bytes { "workspace family compressed-byte budget" }
            else { retained_bytes += entry.size_in_bytes; *counts.entry(group).or_insert(0) += 1; continue; };
        deletions.push(entry.to_json_with_extra(&[("reason", JsonValue::Str(reason.to_string())), ("workspace_family", JsonValue::Str(name.to_string()))]));
    }
    let managed_bytes: i64 = owned.iter().map(|e| e.size_in_bytes).sum();
    let protected_ids: Vec<i64> = protected.into_iter().collect();
    let over = (protected_bytes - max_bytes).max(0);
    let json = json_obj([
        ("managed_bytes", JsonValue::Int(managed_bytes)),
        ("managed_count", JsonValue::Int(owned.len() as i64)),
        ("max_bytes", JsonValue::Int(max_bytes)),
        ("keep_generations", JsonValue::Int(keep_generations)),
        ("current_key", JsonValue::Str(current_key.to_string())),
        ("current_id", JsonValue::Int(current.id)),
        ("protected_ids", json_ints(protected_ids.iter().copied())),
        ("protected_bytes", JsonValue::Int(protected_bytes)),
        ("protected_over_budget_bytes", JsonValue::Int(over)),
        ("projected_bytes", JsonValue::Int(retained_bytes)),
        ("delete", JsonValue::Array(deletions.clone())),
    ]);
    Ok(FamilyRetentionPlan { managed_bytes, managed_count: owned.len(), max_bytes, protected_ids, protected_bytes, protected_over_budget_bytes: over, projected_bytes: retained_bytes, delete: deletions, json })
}

pub fn plan_retention(
    entries: &[CacheEntry], policy: &MaintenancePolicy, raw_keys: &[String],
    run_started_at: &str, max_bytes_override: Option<i64>, keep_generations: i64, active_runs: &[ActiveRun],
) -> Result<JsonValue, String> {
    let keys = validate_current_keys(raw_keys)?;
    if keep_generations < 2 { return Err("retention must preserve the current cache and a compatible recovery point".to_string()); }
    if max_bytes_override.is_some_and(|v| v <= 0) { return Err("workspace family byte budget is invalid".to_string()); }
    let (protection_started_at, cutoff) = compute_protection_cutoff(run_started_at, active_runs)?;
    let (mut families_map, mut anchored, mut all_deletions, mut all_prot_ids) = (BTreeMap::new(), BTreeSet::new(), Vec::new(), Vec::new());
    let (mut t_man, mut t_cnt, mut t_max, mut t_prot, mut t_over, mut t_proj) = (0i64, 0usize, 0i64, 0i64, 0i64, 0i64);
    for key in &keys {
        let name = family_for_key(key).ok_or("current key is outside the managed workspace schemas")?;
        let budget = max_bytes_override.or_else(|| policy.families.get(name).map(|b| b.max_bytes))
            .ok_or_else(|| format!("unknown workspace family budget for '{name}'"))?;
        let fp = plan_family_retention(entries, policy, key, cutoff, budget, keep_generations)?;
        t_man += fp.managed_bytes; t_cnt += fp.managed_count; t_max += fp.max_bytes;
        t_prot += fp.protected_bytes; t_over += fp.protected_over_budget_bytes; t_proj += fp.projected_bytes;
        all_prot_ids.extend(&fp.protected_ids);
        all_deletions.extend(fp.delete);
        anchored.insert(name.to_string());
        families_map.insert(name.to_string(), fp.json);
    }
    all_prot_ids.sort();
    let dependencies = plan_dependency_retention(entries, policy, cutoff, None);
    let retired = plan_namespace_retirement(entries, policy, cutoff, &dependencies.protected_ids);
    all_deletions.extend(dependencies.delete.iter().cloned());
    all_deletions.extend(retired.delete.iter().cloned());
    sort_deletions_json(&mut all_deletions);
    let unanchored = json_strs(policy.families.keys().filter(|k| !anchored.contains(*k)).cloned());
    let mut active_run_ids: Vec<i64> = active_runs.iter().map(|r| r.id).collect();
    active_run_ids.sort();
    let single_key = if keys.len() == 1 { JsonValue::Str(keys[0].clone()) } else { JsonValue::Null };
    Ok(json_obj([
        ("managed_bytes", JsonValue::Int(t_man)),
        ("managed_count", JsonValue::Int(t_cnt as i64)),
        ("max_bytes", JsonValue::Int(t_max)),
        ("keep_generations", JsonValue::Int(keep_generations)),
        ("protected_bytes", JsonValue::Int(t_prot)),
        ("protected_over_budget_bytes", JsonValue::Int(t_over)),
        ("projected_bytes", JsonValue::Int(t_proj)),
        ("current_key", single_key),
        ("current_keys", json_strs(keys)),
        ("families", JsonValue::Object(families_map)),
        ("unanchored_families", unanchored),
        ("run_created_at", JsonValue::Str(run_started_at.to_string())),
        ("protection_started_at", JsonValue::Str(protection_started_at)),
        ("active_run_ids", json_ints(active_run_ids)),
        ("protected_ids", json_ints(all_prot_ids)),
        ("dependencies", dependencies.to_json(false)),
        ("retired_namespaces", retired.to_json()),
        ("delete", JsonValue::Array(all_deletions)),
    ]))
}

pub fn inventory_family(key: &str, policy: &MaintenancePolicy) -> String {
    if let Some(ws) = family_for_key(key) { return format!("{ws}-workspace"); }
    if let Some(parts) = parse_rust_key(key) { return format!("rust/{}", parts.family); }
    if let Some(rest) = key.strip_prefix("v0-rust-") {
        for marker in ["-trusted-v2", "-trusted-v3"] {
            if let Some(pos) = rest.find(marker) {
                let end = pos + marker.len();
                if (end == rest.len() || rest.as_bytes()[end] == b'-') && pos > 0 { return format!("rust/{}", &rest[..end]); }
            }
        }
    }
    for prefix in &policy.inventory_family_prefixes {
        if key.starts_with(prefix) { return prefix.trim_end_matches('-').to_string(); }
    }
    "unknown".to_string()
}

pub fn inventory_summary(entries: &[CacheEntry], policy: &MaintenancePolicy) -> JsonValue {
    let mut groups: BTreeMap<(String, String), (i64, i64)> = BTreeMap::new();
    let mut total_bytes = 0i64;
    for e in entries {
        let g = groups.entry((inventory_family(&e.key, policy), e.ref_name.clone())).or_insert((0, 0));
        g.0 += 1; g.1 += e.size_in_bytes; total_bytes += e.size_in_bytes;
    }
    let mut items: Vec<_> = groups.into_iter().collect();
    items.sort_by(|a, b| (b.1.1, &a.0).cmp(&(a.1.1, &b.0)));
    let group_json = items.into_iter().map(|((fam, ref_name), (count, bytes))| json_obj([
        ("family", JsonValue::Str(fam)), ("ref", JsonValue::Str(ref_name)),
        ("count", JsonValue::Int(count)), ("bytes", JsonValue::Int(bytes)),
    ])).collect();
    json_obj([("total_count", JsonValue::Int(entries.len() as i64)), ("total_bytes", JsonValue::Int(total_bytes)), ("groups", JsonValue::Array(group_json))])
}

pub fn format_with_commas(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + usize::from(n < 0));
    if n < 0 { out.push('-'); }
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (digits.len() - idx).is_multiple_of(3) { out.push(','); }
        out.push(ch);
    }
    out
}

pub fn html_escape_cell(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"), '<' => out.push_str("&lt;"), '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"), '\'' => out.push_str("&#x27;"), '|' => out.push_str("&#124;"),
            '\n' => out.push(' '), _ => out.push(ch),
        }
    }
    out
}

pub fn json_int_list_repr(arr: &[JsonValue]) -> String {
    let mut out = String::from("[");
    for (i, v) in arr.iter().enumerate() {
        if i > 0 { out.push_str(", "); }
        match v {
            JsonValue::Int(n) => { let _ = write!(out, "{n}"); }
            JsonValue::Str(s) => { let _ = write!(out, "'{s}'"); }
            _ => out.push_str(&v.to_compact_json()),
        }
    }
    out.push(']');
    out
}

fn read_input_text(path_arg: &str) -> Result<String, String> {
    if path_arg == "-" {
        let mut buf = String::new();
        io::stdin().read_to_string(&mut buf).map_err(|e| format!("failed to read stdin: {e}"))?;
        return Ok(buf);
    }
    let path = PathBuf::from(path_arg);
    let meta = fs::symlink_metadata(&path).map_err(|e| format!("cannot stat input '{}': {e}", path.display()))?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(format!("input must be a regular non-symlink file: {}", path.display()));
    }
    fs::read_to_string(&path).map_err(|e| format!("cannot read input '{}': {e}", path.display()))
}

fn parse_ancestry_pairs(doc: &BTreeMap<String, JsonValue>) -> BTreeSet<(String, String)> {
    let mut pairs = BTreeSet::new();
    if let Some(arr) = doc.get("ancestry_pairs").and_then(JsonValue::as_array) {
        for item in arr {
            if let Some(pair) = item.as_array() && pair.len() == 2
                && let (Some(a), Some(b)) = (pair[0].as_str(), pair[1].as_str())
            {
                pairs.insert((a.to_string(), b.to_string()));
            }
        }
    }
    if let Some(map) = doc.get("ancestors").and_then(JsonValue::as_object) {
        for (a, val) in map {
            if let Some(list) = val.as_array() {
                for b in list.iter().filter_map(JsonValue::as_str) { pairs.insert((a.clone(), b.to_string())); }
            }
        }
    }
    pairs
}

pub fn run_plan_maintenance(args: &[String]) -> Result<(), String> {
    let mut input_arg: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--input" => { i += 1; input_arg = Some(args.get(i).cloned().ok_or("missing value for --input")?); }
            "--help" | "-h" => { println!("Usage: oasis7-ci workspace-cache plan-maintenance --input <path|->"); return Ok(()); }
            other => return Err(format!("unknown argument '{other}' for workspace-cache plan-maintenance")),
        }
        i += 1;
    }
    let doc = parse_json_strict(&read_input_text(input_arg.as_deref().ok_or("--input <path|-> is required")?)?)?;
    let obj = doc.as_object().ok_or("plan-maintenance input must be a JSON object")?;
    let policy = match obj.get("policy").and_then(JsonValue::as_object) { Some(p) => MaintenancePolicy::from_json(p)?, None => MaintenancePolicy::default() };
    let mode = obj.get("mode").and_then(JsonValue::as_str).unwrap_or("retention");
    let entries = validate_inventory(obj.get("entries").and_then(JsonValue::as_array).ok_or("plan-maintenance input missing 'entries' array")?)?;
    let active_runs = match obj.get("active_runs") {
        None | Some(JsonValue::Null) => Vec::new(),
        Some(JsonValue::Array(arr)) => {
            validate_active_runs(arr, &policy, obj.get("repository").and_then(JsonValue::as_str))?
        }
        Some(_) => return Err("active run inventory is not a list".to_string()),
    };
    let run_started_at = obj.get("run_started_at").and_then(JsonValue::as_str).ok_or("plan-maintenance input missing 'run_started_at'")?;
    let current_keys = match obj.get("current_keys") {
        None | Some(JsonValue::Null) => match obj.get("current_key") {
            None | Some(JsonValue::Null) => Vec::new(),
            Some(JsonValue::Str(k)) => vec![k.clone()],
            Some(_) => return Err("current_key must be a string".to_string()),
        },
        Some(JsonValue::Array(arr)) => string_vec_from_array(arr, "current_keys")?,
        Some(_) => return Err("current_keys must be an array of strings".to_string()),
    };
    let plan = match mode {
        "bootstrap" => plan_bootstrap(&entries, &policy, run_started_at, &active_runs)?,
        "retention" => plan_retention(
            &entries, &policy, &current_keys, run_started_at,
            obj.get("max_bytes").and_then(JsonValue::as_int),
            obj.get("keep_generations").and_then(JsonValue::as_int).unwrap_or(DEFAULT_KEEP_GENERATIONS),
            &active_runs,
        )?,
        "recovery" | "recover" => {
            let repo_limit = obj.get("repository_limit_bytes").and_then(JsonValue::as_int).ok_or("recovery requires a verified positive repository budget")?;
            let ancestry = parse_ancestry_pairs(obj);
            let has_anc = obj.contains_key("ancestry_pairs") || obj.contains_key("ancestors");
            plan_recovery(&entries, &policy, run_started_at, repo_limit, &current_keys, &active_runs, obj.get("verified_head_sha").and_then(JsonValue::as_str), has_anc.then_some(&ancestry))?
        }
        other => return Err(format!("unknown plan-maintenance mode '{other}'")),
    };
    let summary_obj = inventory_summary(&entries, &policy);
    let mut out = BTreeMap::new();
    out.insert("mode".to_string(), JsonValue::Str(mode.to_string()));
    out.insert("before".to_string(), summary_obj.clone());
    out.insert("plan".to_string(), plan.clone());
    if obj.get("render_summary").and_then(JsonValue::as_bool).unwrap_or(false) {
        let mut rep = BTreeMap::new();
        rep.insert("mode".to_string(), JsonValue::Str(obj.get("report_mode").and_then(JsonValue::as_str).unwrap_or("dry-run").to_string()));
        rep.insert("status".to_string(), JsonValue::Str(obj.get("report_status").and_then(JsonValue::as_str).unwrap_or("planned").to_string()));
        rep.insert("recover".to_string(), JsonValue::Bool(matches!(mode, "recovery" | "recover")));
        rep.insert("bootstrap".to_string(), JsonValue::Bool(mode == "bootstrap"));
        rep.insert("before".to_string(), summary_obj);
        rep.insert("after".to_string(), obj.get("after").cloned().unwrap_or(JsonValue::Null));
        rep.insert("plan".to_string(), plan);
        for key in ["stable_workspace_recovery_ids", "stable_recovery_ids", "stable_dependency_recovery_ids",
            "stable_replacement_ids", "delete_candidates", "deleted_ids", "already_absent_ids",
            "deleted_dependency_ids", "deleted_workspace_ids", "deleted_namespace_ids", "warnings"] {
            rep.insert(key.to_string(), obj.get(key).cloned().unwrap_or_else(|| JsonValue::Array(Vec::new())));
        }
        rep.insert("ancestry_requests".to_string(), obj.get("ancestry_requests").cloned().unwrap_or(JsonValue::Int(0)));
        rep.insert("ancestry_deferred".to_string(), obj.get("ancestry_deferred").cloned().unwrap_or(JsonValue::Bool(false)));
        rep.insert("active_run_inventory_retries".to_string(), obj.get("active_run_inventory_retries").cloned().unwrap_or(JsonValue::Int(0)));
        rep.insert("rotation_after".to_string(), obj.get("rotation_after").cloned().unwrap_or(JsonValue::Null));
        out.insert("summary".to_string(), JsonValue::Str(render_summary(&rep)));
    }
    println!("{}", JsonValue::Object(out).to_compact_json());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_entry(id: i64, key: &str, ts: &str, size: i64) -> JsonValue {
        parse_json_strict(&format!(
            r#"{{"id":{id},"key":"{key}","ref":"refs/heads/main","version":"v1","created_at":"{ts}","last_accessed_at":"{ts}","size_in_bytes":{size}}}"#
        ))
        .unwrap()
    }

    #[test]
    fn parse_rust_key_handles_unicode_without_panicking() {
        assert!(parse_rust_key("v0-rust-héllo-Linux-x64-12345678-éééé").is_none());
        assert!(parse_rust_key("v0-rust-dep-Linux-x64-12345678-éaaaaaaa").is_none());
        let p = MaintenancePolicy::default();
        assert_eq!(inventory_family("v0-rust-dep-Linux-x64-12345678-éaaaaaaa", &p), "unknown");
    }

    #[test]
    fn plan_maintenance_rejects_non_array_active_runs() {
        let dir = std::env::temp_dir().join(format!("ci_maint_unit_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let p = dir.join("bad_runs.json");
        fs::write(&p, r#"{"mode":"bootstrap","run_started_at":"2026-05-02T12:00:00Z","entries":[],"active_runs":{}}"#).unwrap();
        let err = run_plan_maintenance(&["--input".into(), p.to_string_lossy().into_owned()]).unwrap_err();
        assert!(err.contains("active run inventory is not a list"), "got: {err}");
        let _ = fs::remove_file(&p);
    }

    #[test]
    fn retention_and_bootstrap_preserve_active_cutoffs_and_block_ambiguous() {
        let k1 = format!("formal-workspace-v3-{}-{}", "a".repeat(64), "1".repeat(40));
        let k2 = format!("formal-workspace-v3-{}-{}", "a".repeat(64), "2".repeat(40));
        let entries = validate_inventory(&[
            mk_entry(1, &k1, "2026-05-01T00:00:00Z", 100),
            mk_entry(2, &k2, "2026-05-02T00:00:00Z", 100),
            mk_entry(3, "v0-rust-dep-Linux-x64-12345678-aaaaaaaa", "2026-05-01T00:00:00Z", 50),
            mk_entry(4, "v0-rust-dep-Linux-x64-12345678-bbbbbbbb", "2026-05-01T00:00:00Z", 50),
        ]).unwrap();
        let mut policy = MaintenancePolicy::default();
        policy.dependency_platforms.insert("dep".into(), [("Linux".into(), "x64".into())].into());
        policy.legacy_dependency_namespaces.insert("dep".into());
        let boot = plan_bootstrap(&entries, &policy, "2026-05-03T00:00:00Z", &[]).unwrap();
        let deps = boot.as_object().unwrap()["dependencies"].as_object().unwrap();
        assert_eq!(deps["blocked_groups"].as_array().unwrap().len(), 1);
        let ret = plan_retention(&entries, &policy, &[k2], "2026-05-03T00:00:00Z", None, 2, &[]).unwrap();
        assert_eq!(ret.as_object().unwrap()["delete"].as_array().unwrap().len(), 0);
    }
}
