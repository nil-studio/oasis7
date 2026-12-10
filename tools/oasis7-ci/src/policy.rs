//! Strongly-typed `CiPolicy` schema, validator, and static-vs-dynamic separation for `ci/policy.toml`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use crate::toml_lite::{TomlTable, TomlValue, parse_toml};

pub const MAX_ACTIVE_TRANSITION_FLAGS: usize = 3;
pub const REQUIRED_PR_GATE_JOB: &str = "required-gate";
pub const EXPLICIT_FULL_GATE_JOB: &str = "explicit-full-gate";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CarrierKind {
    RustCliV1,
    PythonV0,
}

impl CarrierKind {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RustCliV1 => "rust-cli-v1",
            Self::PythonV0 => "python-v0",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw {
            "rust-cli-v1" => Ok(Self::RustCliV1),
            "python-v0" => Ok(Self::PythonV0),
            other => Err(format!(
                "unsupported carrier_kind '{other}' (expected 'rust-cli-v1' or 'python-v0')"
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheMode {
    ReadOnly,
}

impl CacheMode {
    #[must_use]
    pub fn as_policy_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
        }
    }

    #[must_use]
    pub fn as_workflow_yaml_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectStageSpec {
    pub runner: String,
    pub image_role: String,
    pub timeout_pr_minutes: u32,
    pub timeout_full_minutes: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageLaneSpec {
    pub job_id: String,
    pub runner: String,
    pub image_role: String,
    pub timeout_pr_minutes: u32,
    pub timeout_full_minutes: u32,
    pub uses_rust_cache: bool,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedCacheMaintenanceSpec {
    pub enabled: bool,
    pub job_id: String,
    pub runner: String,
    pub image_role: String,
    pub timeout_full_minutes: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalGatesSpec {
    pub pr_gate_job: String,
    pub full_gate_job: String,
    pub runner: String,
    pub image_role: String,
    pub timeout_pr_minutes: u32,
    pub timeout_full_minutes: u32,
}

/// Optional SHA-256-pinned repository workflow templates under `ci/workflows/*.yml.tmpl`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedWorkflowTemplates {
    pub rust_template_path: String,
    pub rust_template_sha256: String,
    pub rust_full_template_path: String,
    pub rust_full_template_sha256: String,
}

/// Declarative 5-stage static topology projection consumed by `workflow_compiler`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaticTopologyProjection {
    pub checkout_action: String,
    pub rust_cache_action: String,
    pub default_runner: String,
    pub candidate_cache_mode: CacheMode,
    pub full_schedule_cron: String,
    pub workflow_templates: Option<PinnedWorkflowTemplates>,
    pub select: SelectStageSpec,
    pub preflight: StageLaneSpec,
    pub targeted_lanes: Vec<StageLaneSpec>,
    pub heavy_full_lanes: Vec<StageLaneSpec>,
    pub cache_maintenance: Option<TrustedCacheMaintenanceSpec>,
    pub terminal_gates: TerminalGatesSpec,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransitionFlag {
    pub flag: String,
    pub target_version: String,
    pub retire_by_version: String,
    pub introduced_pr: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiPolicy {
    pub ci_version: String,
    pub carrier_kind: CarrierKind,
    pub images: BTreeMap<String, String>,
    pub static_topology_projection: StaticTopologyProjection,
    pub routing: TomlTable,
    pub feature_flags: BTreeMap<String, bool>,
    pub transition_flags: Vec<TransitionFlag>,
    pub package_overrides: BTreeMap<String, TomlTable>,
}

pub fn load_policy_from_path(path: &Path) -> Result<CiPolicy, String> {
    let meta = fs::symlink_metadata(path)
        .map_err(|e| format!("cannot stat policy file '{}': {e}", path.display()))?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(format!(
            "policy path '{}' must be a regular non-symlink file",
            path.display()
        ));
    }
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("cannot read policy file '{}': {e}", path.display()))?;
    parse_and_validate_policy(&raw)
}

pub fn parse_and_validate_policy(raw_toml: &str) -> Result<CiPolicy, String> {
    let root = parse_toml(raw_toml).map_err(|e| e.to_string())?;
    check_allowed_keys(
        &root,
        &[
            "ci_version",
            "carrier_kind",
            "images",
            "static_topology_projection",
            "routing",
            "feature_flags",
            "transition_flags",
            "package_overrides",
        ],
        "ci/policy.toml top-level",
    )?;

    let ci_version = require_str(&root, "ci_version", "ci/policy.toml")?;
    if !is_valid_version_token(&ci_version) {
        return Err(format!("invalid ci_version '{ci_version}'"));
    }
    let carrier_kind = CarrierKind::parse(&require_str(&root, "carrier_kind", "ci/policy.toml")?)?;

    let images_tbl = require_table(&root, "images", "ci/policy.toml")?;
    if images_tbl.is_empty() {
        return Err("[images] table must not be empty".to_string());
    }
    let mut images = BTreeMap::new();
    for (role, val) in images_tbl {
        if !is_safe_identifier(role) {
            return Err(format!("invalid image role key '{role}' in [images]"));
        }
        let image_ref = val
            .as_str()
            .ok_or_else(|| format!("image '{role}' must be a string, got {}", val.kind_name()))?;
        validate_pinned_image_ref(role, image_ref)?;
        images.insert(role.clone(), image_ref.to_string());
    }

    let proj_tbl = require_table(&root, "static_topology_projection", "ci/policy.toml")?;
    let static_topology_projection = parse_static_topology_projection(proj_tbl, &images)?;

    let routing = match root.get("routing") {
        None => TomlTable::new(),
        Some(v) => {
            let tbl = v.as_table().ok_or("[routing] must be a table")?;
            validate_printable_ascii_table(tbl, "[routing]")?;
            tbl.clone()
        }
    };

    let mut feature_flags = BTreeMap::new();
    if let Some(ff_val) = root.get("feature_flags") {
        let ff_tbl = ff_val.as_table().ok_or("[feature_flags] must be a table")?;
        for (flag_name, val) in ff_tbl {
            if !is_safe_flag_token(flag_name) {
                return Err(format!("invalid feature flag name '{flag_name}'"));
            }
            let b = val
                .as_bool()
                .ok_or_else(|| format!("[feature_flags].{flag_name} must be a boolean"))?;
            feature_flags.insert(flag_name.clone(), b);
        }
    }

    let transition_flags = parse_transition_flags(root.get("transition_flags"))?;

    let mut package_overrides = BTreeMap::new();
    if let Some(po_val) = root.get("package_overrides") {
        let po_tbl = po_val
            .as_table()
            .ok_or("[package_overrides] must be a table")?;
        for (pkg, sub_val) in po_tbl {
            if !is_safe_identifier(pkg) {
                return Err(format!(
                    "invalid package key '{pkg}' in [package_overrides]"
                ));
            }
            let sub_tbl = sub_val
                .as_table()
                .ok_or_else(|| format!("[package_overrides].{pkg} must be a table"))?;
            validate_printable_ascii_table(sub_tbl, &format!("[package_overrides].{pkg}"))?;
            package_overrides.insert(pkg.clone(), sub_tbl.clone());
        }
    }

    Ok(CiPolicy {
        ci_version,
        carrier_kind,
        images,
        static_topology_projection,
        routing,
        feature_flags,
        transition_flags,
        package_overrides,
    })
}

fn parse_transition_flags(raw: Option<&TomlValue>) -> Result<Vec<TransitionFlag>, String> {
    let Some(tf_val) = raw else {
        return Ok(Vec::new());
    };
    let arr = tf_val
        .as_array()
        .ok_or("[[transition_flags]] must be an array of tables")?;
    if arr.len() > MAX_ACTIVE_TRANSITION_FLAGS {
        return Err(format!(
            "active [[transition_flags]] count {} exceeds hard TTL cap of {MAX_ACTIVE_TRANSITION_FLAGS}",
            arr.len()
        ));
    }
    let mut seen_flags = BTreeSet::new();
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let scope = format!("[[transition_flags]][{idx}]");
        let tbl = item
            .as_table()
            .ok_or_else(|| format!("{scope} must be a table"))?;
        check_allowed_keys(
            tbl,
            &[
                "flag",
                "target_version",
                "retire_by_version",
                "introduced_pr",
            ],
            &scope,
        )?;
        let flag = require_str(tbl, "flag", &scope)?;
        if !is_safe_flag_token(&flag) || !seen_flags.insert(flag.clone()) {
            return Err(format!(
                "invalid or duplicate transition flag '{flag}' in {scope}"
            ));
        }
        let target_version = require_str(tbl, "target_version", &scope)?;
        let retire_by_version = require_str(tbl, "retire_by_version", &scope)?;
        if !is_valid_version_token(&target_version) || !is_valid_version_token(&retire_by_version) {
            return Err(format!(
                "{scope} contains invalid target_version or retire_by_version"
            ));
        }
        if target_version == retire_by_version {
            return Err(format!(
                "{scope} target_version ('{target_version}') must differ from retire_by_version"
            ));
        }
        let pr_raw = require_int(tbl, "introduced_pr", &scope)?;
        if pr_raw <= 0 {
            return Err(format!("{scope}.introduced_pr must be > 0, got {pr_raw}"));
        }
        #[allow(clippy::cast_sign_loss)]
        out.push(TransitionFlag {
            flag,
            target_version,
            retire_by_version,
            introduced_pr: pr_raw as u64,
        });
    }
    Ok(out)
}

fn parse_static_topology_projection(
    tbl: &TomlTable,
    images: &BTreeMap<String, String>,
) -> Result<StaticTopologyProjection, String> {
    let scope = "[static_topology_projection]";
    check_allowed_keys(
        tbl,
        &[
            "checkout_action",
            "rust_cache_action",
            "default_runner",
            "candidate_cache_mode",
            "full_schedule_cron",
            "rust_template_path",
            "rust_template_sha256",
            "rust_full_template_path",
            "rust_full_template_sha256",
            "select",
            "preflight",
            "targeted_lanes",
            "heavy_full_lanes",
            "cache_maintenance",
            "terminal_gates",
        ],
        scope,
    )?;

    let checkout_action = require_str(tbl, "checkout_action", scope)?;
    validate_pinned_action_ref(
        "checkout_action",
        &checkout_action,
        Some("actions/checkout"),
    )?;
    let rust_cache_action = require_str(tbl, "rust_cache_action", scope)?;
    validate_pinned_action_ref(
        "rust_cache_action",
        &rust_cache_action,
        Some("Swatinem/rust-cache"),
    )?;
    let default_runner = require_str(tbl, "default_runner", scope)?;
    validate_runner_label("default_runner", &default_runner)?;

    let cache_mode_raw = require_str(tbl, "candidate_cache_mode", scope)?;
    if cache_mode_raw != "read-only" {
        return Err(format!(
            "{scope}.candidate_cache_mode must be 'read-only', got '{cache_mode_raw}'"
        ));
    }
    let candidate_cache_mode = CacheMode::ReadOnly;

    let full_schedule_cron = require_str(tbl, "full_schedule_cron", scope)?;
    validate_cron_expr(&full_schedule_cron)?;
    let workflow_templates = parse_optional_workflow_templates(tbl, scope)?;

    let sel_scope = "[static_topology_projection.select]";
    let select_tbl = require_table(tbl, "select", scope)?;
    check_allowed_keys(
        select_tbl,
        &[
            "runner",
            "image_role",
            "timeout_pr_minutes",
            "timeout_full_minutes",
        ],
        sel_scope,
    )?;
    let (select_pr_to, select_full_to) = require_monotonic_timeouts(select_tbl, sel_scope)?;
    let select = SelectStageSpec {
        runner: optional_runner(select_tbl, &default_runner, sel_scope)?,
        image_role: require_image_role(select_tbl, images, sel_scope)?,
        timeout_pr_minutes: select_pr_to,
        timeout_full_minutes: select_full_to,
    };

    let mut used_job_ids = BTreeSet::from([
        "select".to_string(),
        REQUIRED_PR_GATE_JOB.to_string(),
        EXPLICIT_FULL_GATE_JOB.to_string(),
    ]);

    let preflight = parse_stage_lane(
        require_table(tbl, "preflight", scope)?,
        &default_runner,
        images,
        &mut used_job_ids,
        "[static_topology_projection.preflight]",
    )?;
    let targeted_lanes = parse_lane_array(
        tbl,
        "targeted_lanes",
        &default_runner,
        images,
        &mut used_job_ids,
    )?;
    if !preflight.uses_rust_cache && !targeted_lanes.iter().any(|l| l.uses_rust_cache) {
        return Err(
            "at least one preflight or targeted lane must enable uses_rust_cache = true"
                .to_string(),
        );
    }
    let heavy_full_lanes = parse_lane_array(
        tbl,
        "heavy_full_lanes",
        &default_runner,
        images,
        &mut used_job_ids,
    )?;

    let cache_maintenance = if let Some(cm_val) = tbl.get("cache_maintenance") {
        let cm_scope = "[static_topology_projection.cache_maintenance]";
        let cm_tbl = cm_val
            .as_table()
            .ok_or_else(|| format!("{cm_scope} must be a table"))?;
        check_allowed_keys(
            cm_tbl,
            &[
                "enabled",
                "job_id",
                "runner",
                "image_role",
                "timeout_full_minutes",
            ],
            cm_scope,
        )?;
        let enabled = cm_tbl
            .get("enabled")
            .and_then(TomlValue::as_bool)
            .ok_or("cache_maintenance.enabled must be bool")?;
        let job_id = match cm_tbl.get("job_id") {
            Some(v) => v
                .as_str()
                .ok_or("cache_maintenance.job_id must be string")?
                .to_string(),
            None => "cache-maintenance".to_string(),
        };
        if job_id != "cache-maintenance" && job_id != "cache-bootstrap-maintenance" {
            return Err(format!(
                "{cm_scope}.job_id must be 'cache-maintenance' or 'cache-bootstrap-maintenance'"
            ));
        }
        if !used_job_ids.insert(job_id.clone()) {
            return Err(format!("duplicate job_id '{job_id}' in static topology"));
        }
        Some(TrustedCacheMaintenanceSpec {
            enabled,
            job_id,
            runner: optional_runner(cm_tbl, &default_runner, cm_scope)?,
            image_role: require_image_role(cm_tbl, images, cm_scope)?,
            timeout_full_minutes: require_positive_u32(cm_tbl, "timeout_full_minutes", cm_scope)?,
        })
    } else {
        None
    };

    let gates_scope = "[static_topology_projection.terminal_gates]";
    let gates_tbl = require_table(tbl, "terminal_gates", scope)?;
    check_allowed_keys(
        gates_tbl,
        &[
            "pr_gate_job",
            "full_gate_job",
            "runner",
            "image_role",
            "timeout_pr_minutes",
            "timeout_full_minutes",
        ],
        gates_scope,
    )?;
    let pr_gate_job = require_str(gates_tbl, "pr_gate_job", gates_scope)?;
    if pr_gate_job != REQUIRED_PR_GATE_JOB {
        return Err(format!(
            "{gates_scope}.pr_gate_job must be '{REQUIRED_PR_GATE_JOB}', got '{pr_gate_job}'"
        ));
    }
    let full_gate_job = require_str(gates_tbl, "full_gate_job", gates_scope)?;
    if full_gate_job != EXPLICIT_FULL_GATE_JOB {
        return Err(format!(
            "{gates_scope}.full_gate_job must be '{EXPLICIT_FULL_GATE_JOB}', got '{full_gate_job}'"
        ));
    }
    let (gate_pr_to, gate_full_to) = require_monotonic_timeouts(gates_tbl, gates_scope)?;
    let terminal_gates = TerminalGatesSpec {
        pr_gate_job,
        full_gate_job,
        runner: optional_runner(gates_tbl, &default_runner, gates_scope)?,
        image_role: require_image_role(gates_tbl, images, gates_scope)?,
        timeout_pr_minutes: gate_pr_to,
        timeout_full_minutes: gate_full_to,
    };

    Ok(StaticTopologyProjection {
        checkout_action,
        rust_cache_action,
        default_runner,
        candidate_cache_mode,
        full_schedule_cron,
        workflow_templates,
        select,
        preflight,
        targeted_lanes,
        heavy_full_lanes,
        cache_maintenance,
        terminal_gates,
    })
}

fn parse_optional_workflow_templates(
    tbl: &TomlTable,
    scope: &str,
) -> Result<Option<PinnedWorkflowTemplates>, String> {
    let keys = [
        "rust_template_path",
        "rust_template_sha256",
        "rust_full_template_path",
        "rust_full_template_sha256",
    ];
    let present_count = keys.iter().filter(|k| tbl.contains_key(**k)).count();
    if present_count == 0 {
        return Ok(None);
    }
    if present_count != keys.len() {
        return Err(format!(
            "{scope} must declare all four workflow template keys (rust_template_path, rust_template_sha256, rust_full_template_path, rust_full_template_sha256) or none"
        ));
    }
    let rust_template_path = require_str(tbl, "rust_template_path", scope)?;
    let rust_template_sha256 = require_str(tbl, "rust_template_sha256", scope)?;
    let rust_full_template_path = require_str(tbl, "rust_full_template_path", scope)?;
    let rust_full_template_sha256 = require_str(tbl, "rust_full_template_sha256", scope)?;

    validate_workflow_template_rel_path(
        &format!("{scope}.rust_template_path"),
        &rust_template_path,
    )?;
    validate_workflow_template_rel_path(
        &format!("{scope}.rust_full_template_path"),
        &rust_full_template_path,
    )?;
    if rust_template_path == rust_full_template_path {
        return Err(format!(
            "{scope}.rust_template_path and rust_full_template_path must be distinct files"
        ));
    }
    if !is_lower_hex_n(&rust_template_sha256, 64) {
        return Err(format!(
            "{scope}.rust_template_sha256 must be 64 lowercase hex characters, got '{rust_template_sha256}'"
        ));
    }
    if !is_lower_hex_n(&rust_full_template_sha256, 64) {
        return Err(format!(
            "{scope}.rust_full_template_sha256 must be 64 lowercase hex characters, got '{rust_full_template_sha256}'"
        ));
    }

    Ok(Some(PinnedWorkflowTemplates {
        rust_template_path,
        rust_template_sha256,
        rust_full_template_path,
        rust_full_template_sha256,
    }))
}

fn parse_lane_array(
    tbl: &TomlTable,
    key: &str,
    default_runner: &str,
    images: &BTreeMap<String, String>,
    used_job_ids: &mut BTreeSet<String>,
) -> Result<Vec<StageLaneSpec>, String> {
    let arr = tbl
        .get(key)
        .and_then(TomlValue::as_array)
        .ok_or_else(|| format!("missing non-empty [[static_topology_projection.{key}]]"))?;
    if arr.is_empty() {
        return Err(format!(
            "[[static_topology_projection.{key}]] must contain at least 1 lane"
        ));
    }
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let lscope = format!("[[static_topology_projection.{key}]][{idx}]");
        let ltbl = item
            .as_table()
            .ok_or_else(|| format!("{lscope} must be a table"))?;
        out.push(parse_stage_lane(
            ltbl,
            default_runner,
            images,
            used_job_ids,
            &lscope,
        )?);
    }
    Ok(out)
}

fn parse_stage_lane(
    tbl: &TomlTable,
    default_runner: &str,
    images: &BTreeMap<String, String>,
    used_job_ids: &mut BTreeSet<String>,
    scope: &str,
) -> Result<StageLaneSpec, String> {
    check_allowed_keys(
        tbl,
        &[
            "job_id",
            "runner",
            "image_role",
            "timeout_pr_minutes",
            "timeout_full_minutes",
            "uses_rust_cache",
            "command",
        ],
        scope,
    )?;
    let job_id = require_str(tbl, "job_id", scope)?;
    if !is_safe_identifier(&job_id)
        || job_id == "cache-maintenance"
        || job_id == "cache-bootstrap-maintenance"
    {
        return Err(format!("{scope}.job_id '{job_id}' is invalid or reserved"));
    }
    if !used_job_ids.insert(job_id.clone()) {
        return Err(format!("duplicate job_id '{job_id}' in static topology"));
    }
    let (timeout_pr_minutes, timeout_full_minutes) = require_monotonic_timeouts(tbl, scope)?;
    let uses_rust_cache = match tbl.get("uses_rust_cache") {
        Some(v) => v
            .as_bool()
            .ok_or_else(|| format!("{scope}.uses_rust_cache must be a boolean"))?,
        None => false,
    };
    let command = require_str(tbl, "command", scope)?;
    validate_lane_command(scope, &command)?;

    Ok(StageLaneSpec {
        job_id,
        runner: optional_runner(tbl, default_runner, scope)?,
        image_role: require_image_role(tbl, images, scope)?,
        timeout_pr_minutes,
        timeout_full_minutes,
        uses_rust_cache,
        command,
    })
}

fn check_allowed_keys(tbl: &TomlTable, allowed: &[&str], scope: &str) -> Result<(), String> {
    for key in tbl.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("unknown key '{key}' in {scope}"));
        }
    }
    Ok(())
}

fn require_str(tbl: &TomlTable, key: &str, scope: &str) -> Result<String, String> {
    let val = tbl
        .get(key)
        .ok_or_else(|| format!("missing required key '{key}' in {scope}"))?;
    let s = val
        .as_str()
        .ok_or_else(|| format!("'{key}' in {scope} must be a string"))?;
    if s.trim().is_empty() || !is_printable_ascii(s) {
        return Err(format!(
            "'{key}' in {scope} must be non-empty printable ASCII"
        ));
    }
    Ok(s.to_string())
}

fn require_int(tbl: &TomlTable, key: &str, scope: &str) -> Result<i64, String> {
    tbl.get(key)
        .ok_or_else(|| format!("missing required key '{key}' in {scope}"))?
        .as_int()
        .ok_or_else(|| format!("'{key}' in {scope} must be an integer"))
}

fn require_positive_u32(tbl: &TomlTable, key: &str, scope: &str) -> Result<u32, String> {
    let raw = require_int(tbl, key, scope)?;
    u32::try_from(raw)
        .ok()
        .filter(|v| *v > 0)
        .ok_or_else(|| format!("'{key}' in {scope} must be > 0, got {raw}"))
}

fn require_monotonic_timeouts(tbl: &TomlTable, scope: &str) -> Result<(u32, u32), String> {
    let pr = require_positive_u32(tbl, "timeout_pr_minutes", scope)?;
    let full = require_positive_u32(tbl, "timeout_full_minutes", scope)?;
    if full < pr {
        return Err(format!(
            "{scope} violates timeout monotonicity: timeout_full_minutes ({full}) < timeout_pr_minutes ({pr})"
        ));
    }
    Ok((pr, full))
}

fn require_table<'a>(tbl: &'a TomlTable, key: &str, scope: &str) -> Result<&'a TomlTable, String> {
    tbl.get(key)
        .ok_or_else(|| format!("missing required table '{key}' in {scope}"))?
        .as_table()
        .ok_or_else(|| format!("'{key}' in {scope} must be a table"))
}

fn optional_runner(tbl: &TomlTable, default_runner: &str, scope: &str) -> Result<String, String> {
    let Some(v) = tbl.get("runner") else {
        return Ok(default_runner.to_string());
    };
    let s = v
        .as_str()
        .ok_or_else(|| format!("{scope}.runner must be a string"))?;
    validate_runner_label(&format!("{scope}.runner"), s)?;
    Ok(s.to_string())
}

fn require_image_role(
    tbl: &TomlTable,
    images: &BTreeMap<String, String>,
    scope: &str,
) -> Result<String, String> {
    let role = require_str(tbl, "image_role", scope)?;
    if !images.contains_key(&role) {
        return Err(format!(
            "{scope}.image_role '{role}' is not declared in [images]"
        ));
    }
    Ok(role)
}

pub use crate::policy_pins::*;
