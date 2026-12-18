//! Declarative downstream scheduling projection schema (`[projection]`) for `oasis7-ci plan`.
//!
//! Keeps `tools/oasis7-ci` 100% domain-neutral (`R1` zero business crate/path literals): all
//! package metadata, harness costs, group resource maps, fleet-health subcontracts, formal
//! shard mappings, Python control contracts, and service contracts are supplied via TOML.

use std::collections::{BTreeMap, BTreeSet};

use crate::plan_schema::{
    check_keys, opt_ascii_str, opt_bool_field, opt_ident, opt_str_vec, req_ascii_str, req_ident,
    validate_rel_repo_path,
};
use crate::policy_pins::{is_printable_ascii, is_safe_identifier};
use crate::toml_lite::{TomlTable, TomlValue};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PackageProjectionMeta {
    pub name: String,
    pub support_partition: String,
    pub support_extra_features: Vec<String>,
    pub support_wasm_compile_feature_sets: Vec<Vec<String>>,
    pub logical_harness_alias: Option<String>,
    pub universal_v2_anchor: bool,
    pub compact_non_runtime_excluded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarnessCostItemSpec {
    pub package: String,
    pub target_kind: String,
    pub target_name: String,
    pub variant: String,
    pub mode: String,
    pub selector: String,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarnessCostsProjectionSpec {
    pub version: i64,
    pub fallback_ms: u64,
    pub compact_budget_ms: u64,
    pub raw_json: Option<String>,
    pub harnesses: Vec<HarnessCostItemSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FleetHealthPathRuleSpec {
    pub check: String,
    pub globs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FleetHealthProjectionSpec {
    pub group_name: String,
    pub all_checks: Vec<String>,
    pub all_oses: Vec<String>,
    pub windows_rollout_group: Option<String>,
    pub windows_rollout_os: Option<String>,
    pub check_oses: BTreeMap<String, Vec<String>>,
    pub package_checks: BTreeMap<String, Vec<String>>,
    pub path_rules: Vec<FleetHealthPathRuleSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormalRiskRuleSpec {
    pub globs: Vec<String>,
    pub suites: Vec<String>,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormalProjectionSpec {
    pub group_name: String,
    pub all_suites: Vec<String>,
    pub suite_shards: BTreeMap<String, Vec<String>>,
    pub deferred_ordinary_cases_json: Option<String>,
    pub full_fast_targets_json: Option<String>,
    pub risk_rules: Vec<FormalRiskRuleSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PythonControlContractSpec {
    pub path: String,
    pub group: String,
    pub tests: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RiskTargetProjectionSpec {
    pub package: String,
    pub target_kind: String,
    pub target_name: String,
    pub default_features: bool,
    pub features: Vec<String>,
    pub cases: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostgresProjectionSpec {
    pub version: i64,
    pub group: String,
    pub runner: String,
    pub server_version_num: i64,
    pub module: String,
    pub source: String,
    pub case: String,
    pub target_package: String,
    pub target_kind: String,
    pub target_name: String,
    pub required: bool,
    pub proof_refs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanProjectionSpec {
    pub enabled: bool,
    pub base_sha: String,
    pub source_sha: String,
    pub tested_sha: String,
    pub policy_sha: String,
    pub configured_groups: Vec<String>,
    pub group_resources: BTreeMap<String, Vec<String>>,
    pub test_policy_changed: Option<bool>,
    pub test_policy_paths: Vec<String>,
    pub policy_stays_in_required_tier: bool,
    pub fast_plan_version: i64,
    pub check_inventory_version: i64,
    pub ordinary_required_tier_lock_version: Option<i64>,
    pub ordinary_artifact_partition_version: Option<i64>,
    pub ordinary_artifact_delivery_version: Option<i64>,
    pub ordinary_dynamic_partition_version: Option<i64>,
    pub ordinary_controls_in_rust_baseline_version: Option<i64>,
    pub ordinary_universal_sharding_version: Option<i64>,
    pub ordinary_main_fast_cache_writer_version: Option<i64>,
    pub contract_job_consolidation_version: Option<i64>,
    pub command_center_offline_version: Option<i64>,
    pub native_domain_consolidation_version: Option<i64>,
    pub workspace_support_profile_version: i64,
    pub workspace_support_partition_version: Option<i64>,
    pub workspace_support_direct_gate_version: Option<i64>,
    pub fleet_health_subcontracts_version: Option<i64>,
    pub python_control_contract_version: Option<i64>,
    pub formal_full_profiles_only_version: Option<i64>,
    pub full_fast_test_inventory_version: Option<i64>,
    pub ordinary_case_prefix_contract_version: Option<i64>,
    pub risk_test_inventory_version: Option<i64>,
    pub risk_targets_exempt: bool,
    pub architecture_build_policy: Option<String>,
    pub architecture_build_policy_version: Option<i64>,
    pub command_center_group: String,
    pub command_center_fast_globs: Vec<String>,
    pub builtin_wasm_fixture_name: String,
    pub preview_wasm_fixture_name: String,
    pub signer_image_profile_sets: Vec<Vec<String>>,
    pub package_meta: BTreeMap<String, PackageProjectionMeta>,
    pub harness_costs: Option<HarnessCostsProjectionSpec>,
    pub fleet_health: Option<FleetHealthProjectionSpec>,
    pub formal: Option<FormalProjectionSpec>,
    pub python_control_contracts: Vec<PythonControlContractSpec>,
    pub postgres_contract: Option<PostgresProjectionSpec>,
    pub risk_targets: Vec<RiskTargetProjectionSpec>,
}

impl Default for PlanProjectionSpec {
    fn default() -> Self {
        let zero_sha = "0".repeat(40);
        Self {
            enabled: false,
            base_sha: zero_sha.clone(),
            source_sha: zero_sha.clone(),
            tested_sha: zero_sha.clone(),
            policy_sha: zero_sha,
            configured_groups: Vec::new(),
            group_resources: BTreeMap::new(),
            test_policy_changed: None,
            test_policy_paths: Vec::new(),
            policy_stays_in_required_tier: true,
            fast_plan_version: 1,
            check_inventory_version: 1,
            ordinary_required_tier_lock_version: Some(1),
            ordinary_artifact_partition_version: Some(2),
            ordinary_artifact_delivery_version: Some(2),
            ordinary_dynamic_partition_version: Some(1),
            ordinary_controls_in_rust_baseline_version: Some(1),
            ordinary_universal_sharding_version: Some(1),
            ordinary_main_fast_cache_writer_version: Some(1),
            contract_job_consolidation_version: Some(6),
            command_center_offline_version: Some(1),
            native_domain_consolidation_version: Some(1),
            workspace_support_profile_version: 1,
            workspace_support_partition_version: Some(1),
            workspace_support_direct_gate_version: Some(3),
            fleet_health_subcontracts_version: None,
            python_control_contract_version: None,
            formal_full_profiles_only_version: None,
            full_fast_test_inventory_version: None,
            ordinary_case_prefix_contract_version: None,
            risk_test_inventory_version: None,
            risk_targets_exempt: false,
            architecture_build_policy: None,
            architecture_build_policy_version: None,
            command_center_group: "command_center".to_string(),
            command_center_fast_globs: Vec::new(),
            builtin_wasm_fixture_name: "builtin_test_modules".to_string(),
            preview_wasm_fixture_name: "provider_preview_wasm".to_string(),
            signer_image_profile_sets: Vec::new(),
            package_meta: BTreeMap::new(),
            harness_costs: None,
            fleet_health: None,
            formal: None,
            python_control_contracts: Vec::new(),
            postgres_contract: None,
            risk_targets: Vec::new(),
        }
    }
}

pub fn parse_projection_spec(raw: Option<&TomlValue>) -> Result<PlanProjectionSpec, String> {
    let Some(val) = raw else {
        return Ok(PlanProjectionSpec::default());
    };
    let tbl = val.as_table().ok_or("[projection] must be a table")?;
    check_keys(
        tbl,
        &[
            "base_sha",
            "source_sha",
            "tested_sha",
            "policy_sha",
            "configured_groups",
            "group_resources",
            "test_policy_changed",
            "test_policy_paths",
            "policy_stays_in_required_tier",
            "fast_plan_version",
            "check_inventory_version",
            "ordinary_required_tier_lock_version",
            "ordinary_artifact_partition_version",
            "ordinary_artifact_delivery_version",
            "ordinary_dynamic_partition_version",
            "ordinary_controls_in_rust_baseline_version",
            "ordinary_universal_sharding_version",
            "ordinary_main_fast_cache_writer_version",
            "contract_job_consolidation_version",
            "command_center_offline_version",
            "native_domain_consolidation_version",
            "workspace_support_profile_version",
            "workspace_support_partition_version",
            "workspace_support_direct_gate_version",
            "fleet_health_subcontracts_version",
            "python_control_contract_version",
            "formal_full_profiles_only_version",
            "full_fast_test_inventory_version",
            "ordinary_case_prefix_contract_version",
            "risk_test_inventory_version",
            "risk_targets_exempt",
            "architecture_build_policy",
            "architecture_build_policy_version",
            "command_center_group",
            "command_center_fast_globs",
            "builtin_wasm_fixture_name",
            "preview_wasm_fixture_name",
            "signer_image_profile_sets",
            "package_meta",
            "harness_costs",
            "fleet_health",
            "formal",
            "python_control_contracts",
            "postgres_contract",
            "risk_targets",
        ],
        "[projection]",
    )?;

    let defaults = PlanProjectionSpec::default();
    let source_sha = parse_opt_sha(tbl, "source_sha", &defaults.source_sha)?;
    let tested_sha = parse_opt_sha(tbl, "tested_sha", &source_sha)?;
    let policy_sha = parse_opt_sha(tbl, "policy_sha", &source_sha)?;
    let base_sha = parse_opt_sha(tbl, "base_sha", &policy_sha)?;

    let test_policy_paths = opt_str_vec(tbl, "test_policy_paths", "[projection]")?;
    for p in &test_policy_paths {
        validate_rel_repo_path(p, "[projection].test_policy_paths")?;
    }

    Ok(PlanProjectionSpec {
        enabled: true,
        base_sha,
        source_sha,
        tested_sha,
        policy_sha,
        configured_groups: opt_str_vec(tbl, "configured_groups", "[projection]")?,
        group_resources: parse_str_vec_map(
            tbl.get("group_resources"),
            "[projection.group_resources]",
        )?,
        test_policy_changed: match tbl.get("test_policy_changed") {
            None => None,
            Some(v) => Some(
                v.as_bool()
                    .ok_or("[projection].test_policy_changed must be a boolean")?,
            ),
        },
        test_policy_paths,
        policy_stays_in_required_tier: opt_bool_field(
            tbl,
            "policy_stays_in_required_tier",
            true,
            "[projection]",
        )?,
        fast_plan_version: opt_int_default(tbl, "fast_plan_version", 1, "[projection]")?,
        check_inventory_version: opt_int_default(
            tbl,
            "check_inventory_version",
            1,
            "[projection]",
        )?,
        ordinary_required_tier_lock_version: opt_pos_int(
            tbl,
            "ordinary_required_tier_lock_version",
            "[projection]",
        )?,
        ordinary_artifact_partition_version: opt_pos_int(
            tbl,
            "ordinary_artifact_partition_version",
            "[projection]",
        )?,
        ordinary_artifact_delivery_version: opt_pos_int(
            tbl,
            "ordinary_artifact_delivery_version",
            "[projection]",
        )?,
        ordinary_dynamic_partition_version: opt_pos_int(
            tbl,
            "ordinary_dynamic_partition_version",
            "[projection]",
        )?,
        ordinary_controls_in_rust_baseline_version: opt_pos_int(
            tbl,
            "ordinary_controls_in_rust_baseline_version",
            "[projection]",
        )?,
        ordinary_universal_sharding_version: opt_pos_int(
            tbl,
            "ordinary_universal_sharding_version",
            "[projection]",
        )?,
        ordinary_main_fast_cache_writer_version: opt_pos_int(
            tbl,
            "ordinary_main_fast_cache_writer_version",
            "[projection]",
        )?,
        contract_job_consolidation_version: opt_pos_int(
            tbl,
            "contract_job_consolidation_version",
            "[projection]",
        )?,
        command_center_offline_version: opt_pos_int(
            tbl,
            "command_center_offline_version",
            "[projection]",
        )?,
        native_domain_consolidation_version: opt_pos_int(
            tbl,
            "native_domain_consolidation_version",
            "[projection]",
        )?,
        workspace_support_profile_version: opt_int_default(
            tbl,
            "workspace_support_profile_version",
            1,
            "[projection]",
        )?,
        workspace_support_partition_version: opt_pos_int(
            tbl,
            "workspace_support_partition_version",
            "[projection]",
        )?,
        workspace_support_direct_gate_version: opt_pos_int(
            tbl,
            "workspace_support_direct_gate_version",
            "[projection]",
        )?,
        fleet_health_subcontracts_version: opt_pos_int(
            tbl,
            "fleet_health_subcontracts_version",
            "[projection]",
        )?,
        python_control_contract_version: opt_pos_int(
            tbl,
            "python_control_contract_version",
            "[projection]",
        )?,
        formal_full_profiles_only_version: opt_pos_int(
            tbl,
            "formal_full_profiles_only_version",
            "[projection]",
        )?,
        full_fast_test_inventory_version: opt_pos_int(
            tbl,
            "full_fast_test_inventory_version",
            "[projection]",
        )?,
        ordinary_case_prefix_contract_version: opt_pos_int(
            tbl,
            "ordinary_case_prefix_contract_version",
            "[projection]",
        )?,
        risk_test_inventory_version: opt_pos_int(
            tbl,
            "risk_test_inventory_version",
            "[projection]",
        )?,
        risk_targets_exempt: opt_bool_field(tbl, "risk_targets_exempt", false, "[projection]")?,
        architecture_build_policy: opt_ascii_str(tbl, "architecture_build_policy", "[projection]")?,
        architecture_build_policy_version: opt_pos_int(
            tbl,
            "architecture_build_policy_version",
            "[projection]",
        )?,
        command_center_group: opt_ident(tbl, "command_center_group", "[projection]")?
            .unwrap_or(defaults.command_center_group),
        command_center_fast_globs: opt_str_vec(tbl, "command_center_fast_globs", "[projection]")?,
        builtin_wasm_fixture_name: opt_ident(tbl, "builtin_wasm_fixture_name", "[projection]")?
            .unwrap_or(defaults.builtin_wasm_fixture_name),
        preview_wasm_fixture_name: opt_ident(tbl, "preview_wasm_fixture_name", "[projection]")?
            .unwrap_or(defaults.preview_wasm_fixture_name),
        signer_image_profile_sets: parse_nested_str_vecs(
            tbl.get("signer_image_profile_sets"),
            "[projection].signer_image_profile_sets",
        )?,
        package_meta: parse_package_meta_array(tbl.get("package_meta"))?,
        harness_costs: parse_harness_costs(tbl.get("harness_costs"))?,
        fleet_health: parse_fleet_health(tbl.get("fleet_health"))?,
        formal: parse_formal_spec(tbl.get("formal"))?,
        python_control_contracts: parse_python_control_contracts(
            tbl.get("python_control_contracts"),
        )?,
        postgres_contract: parse_postgres_contract(tbl.get("postgres_contract"))?,
        risk_targets: parse_risk_targets(tbl.get("risk_targets"))?,
    })
}

fn parse_opt_sha(tbl: &TomlTable, key: &str, fallback: &str) -> Result<String, String> {
    let Some(s) = opt_ascii_str(tbl, key, "[projection]")? else {
        return Ok(fallback.to_string());
    };
    if s.len() != 40 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!(
            "[projection].{key} must be a 40-character hexadecimal commit SHA"
        ));
    }
    Ok(s.to_ascii_lowercase())
}

fn opt_int_default(tbl: &TomlTable, key: &str, default: i64, scope: &str) -> Result<i64, String> {
    match tbl.get(key) {
        None => Ok(default),
        Some(v) => v
            .as_int()
            .filter(|n| *n >= 1)
            .ok_or_else(|| format!("{scope}.{key} must be a positive integer")),
    }
}

fn opt_pos_int(tbl: &TomlTable, key: &str, scope: &str) -> Result<Option<i64>, String> {
    match tbl.get(key) {
        None => Ok(None),
        Some(v) => {
            let n = v
                .as_int()
                .ok_or_else(|| format!("{scope}.{key} must be an integer"))?;
            if n <= 0 {
                return Ok(None);
            }
            Ok(Some(n))
        }
    }
}

fn parse_str_vec_map(
    raw: Option<&TomlValue>,
    scope: &str,
) -> Result<BTreeMap<String, Vec<String>>, String> {
    let Some(val) = raw else {
        return Ok(BTreeMap::new());
    };
    let tbl = val
        .as_table()
        .ok_or_else(|| format!("{scope} must be a table"))?;
    let mut out = BTreeMap::new();
    for k in tbl.keys() {
        if !is_safe_identifier(k) {
            return Err(format!("{scope} key '{k}' is not a safe identifier"));
        }
        out.insert(k.clone(), opt_str_vec(tbl, k, scope)?);
    }
    Ok(out)
}

fn parse_nested_str_vecs(raw: Option<&TomlValue>, scope: &str) -> Result<Vec<Vec<String>>, String> {
    let Some(val) = raw else {
        return Ok(Vec::new());
    };
    let outer = val
        .as_array()
        .ok_or_else(|| format!("{scope} must be an array"))?;
    let mut out = Vec::with_capacity(outer.len());
    for (idx, item) in outer.iter().enumerate() {
        let inner = item
            .as_array()
            .ok_or_else(|| format!("{scope}[{idx}] must be an array"))?;
        let mut row = Vec::with_capacity(inner.len());
        for (j, elem) in inner.iter().enumerate() {
            let s = elem
                .as_str()
                .ok_or_else(|| format!("{scope}[{idx}][{j}] must be a string"))?;
            if s.trim().is_empty() || !is_printable_ascii(s) {
                return Err(format!(
                    "{scope}[{idx}][{j}] must be non-empty printable ASCII"
                ));
            }
            row.push(s.to_string());
        }
        out.push(row);
    }
    Ok(out)
}

fn parse_package_meta_array(
    raw: Option<&TomlValue>,
) -> Result<BTreeMap<String, PackageProjectionMeta>, String> {
    let Some(val) = raw else {
        return Ok(BTreeMap::new());
    };
    let arr = val
        .as_array()
        .ok_or("[[projection.package_meta]] must be an array of tables")?;
    let mut out = BTreeMap::new();
    for (idx, item) in arr.iter().enumerate() {
        let scope = format!("[[projection.package_meta]][{idx}]");
        let tbl = item
            .as_table()
            .ok_or_else(|| format!("{scope} must be a table"))?;
        check_keys(
            tbl,
            &[
                "name",
                "support_partition",
                "support_extra_features",
                "support_wasm_compile_feature_sets",
                "logical_harness_alias",
                "universal_v2_anchor",
                "compact_non_runtime_excluded",
            ],
            &scope,
        )?;
        let name = req_ident(tbl, "name", &scope)?;
        if out.contains_key(&name) {
            return Err(format!("duplicate package '{name}' in {scope}"));
        }
        let support_partition =
            opt_ident(tbl, "support_partition", &scope)?.unwrap_or_else(|| "other".to_string());
        if !matches!(support_partition.as_str(), "other" | "custody") {
            return Err(format!(
                "{scope}.support_partition must be 'other' or 'custody'"
            ));
        }
        let logical_harness_alias = opt_ident(tbl, "logical_harness_alias", &scope)?;
        out.insert(
            name.clone(),
            PackageProjectionMeta {
                name,
                support_partition,
                support_extra_features: opt_str_vec(tbl, "support_extra_features", &scope)?,
                support_wasm_compile_feature_sets: parse_nested_str_vecs(
                    tbl.get("support_wasm_compile_feature_sets"),
                    &format!("{scope}.support_wasm_compile_feature_sets"),
                )?,
                logical_harness_alias,
                universal_v2_anchor: opt_bool_field(tbl, "universal_v2_anchor", false, &scope)?,
                compact_non_runtime_excluded: opt_bool_field(
                    tbl,
                    "compact_non_runtime_excluded",
                    false,
                    &scope,
                )?,
            },
        );
    }
    Ok(out)
}

fn parse_harness_costs(
    raw: Option<&TomlValue>,
) -> Result<Option<HarnessCostsProjectionSpec>, String> {
    let Some(val) = raw else {
        return Ok(None);
    };
    let scope = "[projection.harness_costs]";
    let tbl = val
        .as_table()
        .ok_or_else(|| format!("{scope} must be a table"))?;
    check_keys(
        tbl,
        &[
            "version",
            "fallback_ms",
            "compact_budget_ms",
            "raw_json",
            "harnesses",
        ],
        scope,
    )?;
    let version = opt_int_default(tbl, "version", 1, scope)?;
    let fallback_ms = u64::try_from(opt_int_default(tbl, "fallback_ms", 15_000, scope)?)
        .map_err(|_| format!("{scope}.fallback_ms out of range"))?;
    let compact_budget_ms =
        u64::try_from(opt_int_default(tbl, "compact_budget_ms", 60_000, scope)?)
            .map_err(|_| format!("{scope}.compact_budget_ms out of range"))?;
    let raw_json = opt_ascii_str(tbl, "raw_json", scope)?;
    let mut harnesses = Vec::new();
    if let Some(h_val) = tbl.get("harnesses") {
        let arr = h_val
            .as_array()
            .ok_or_else(|| format!("{scope}.harnesses must be an array"))?;
        for (idx, item) in arr.iter().enumerate() {
            let h_scope = format!("{scope}.harnesses[{idx}]");
            let h_tbl = item
                .as_table()
                .ok_or_else(|| format!("{h_scope} must be a table"))?;
            check_keys(
                h_tbl,
                &[
                    "package",
                    "target_kind",
                    "target_name",
                    "variant",
                    "mode",
                    "selector",
                    "elapsed_ms",
                ],
                &h_scope,
            )?;
            let elapsed_raw = h_tbl
                .get("elapsed_ms")
                .and_then(TomlValue::as_int)
                .ok_or_else(|| format!("{h_scope}.elapsed_ms must be an integer"))?;
            let elapsed_ms = u64::try_from(elapsed_raw)
                .map_err(|_| format!("{h_scope}.elapsed_ms must be non-negative"))?;
            harnesses.push(HarnessCostItemSpec {
                package: req_ident(h_tbl, "package", &h_scope)?,
                target_kind: req_ident(h_tbl, "target_kind", &h_scope)?,
                target_name: req_ident(h_tbl, "target_name", &h_scope)?,
                variant: req_ascii_str(h_tbl, "variant", &h_scope)?,
                mode: req_ident(h_tbl, "mode", &h_scope)?,
                selector: opt_ascii_str(h_tbl, "selector", &h_scope)?.unwrap_or_default(),
                elapsed_ms,
            });
        }
    }
    Ok(Some(HarnessCostsProjectionSpec {
        version,
        fallback_ms,
        compact_budget_ms,
        raw_json,
        harnesses,
    }))
}

fn parse_fleet_health(
    raw: Option<&TomlValue>,
) -> Result<Option<FleetHealthProjectionSpec>, String> {
    let Some(val) = raw else {
        return Ok(None);
    };
    let scope = "[projection.fleet_health]";
    let tbl = val
        .as_table()
        .ok_or_else(|| format!("{scope} must be a table"))?;
    check_keys(
        tbl,
        &[
            "group_name",
            "all_checks",
            "all_oses",
            "windows_rollout_group",
            "windows_rollout_os",
            "check_oses",
            "package_checks",
            "path_rules",
        ],
        scope,
    )?;
    let mut path_rules = Vec::new();
    if let Some(pr_val) = tbl.get("path_rules") {
        let arr = pr_val
            .as_array()
            .ok_or_else(|| format!("{scope}.path_rules must be an array"))?;
        for (idx, item) in arr.iter().enumerate() {
            let r_scope = format!("{scope}.path_rules[{idx}]");
            let r_tbl = item
                .as_table()
                .ok_or_else(|| format!("{r_scope} must be a table"))?;
            check_keys(r_tbl, &["check", "globs"], &r_scope)?;
            path_rules.push(FleetHealthPathRuleSpec {
                check: req_ident(r_tbl, "check", &r_scope)?,
                globs: opt_str_vec(r_tbl, "globs", &r_scope)?,
            });
        }
    }
    Ok(Some(FleetHealthProjectionSpec {
        group_name: opt_ident(tbl, "group_name", scope)?
            .unwrap_or_else(|| "fleet_health".to_string()),
        all_checks: opt_str_vec(tbl, "all_checks", scope)?,
        all_oses: opt_str_vec(tbl, "all_oses", scope)?,
        windows_rollout_group: opt_ident(tbl, "windows_rollout_group", scope)?,
        windows_rollout_os: opt_ascii_str(tbl, "windows_rollout_os", scope)?,
        check_oses: parse_str_vec_map(
            tbl.get("check_oses"),
            "[projection.fleet_health.check_oses]",
        )?,
        package_checks: parse_str_vec_map(
            tbl.get("package_checks"),
            "[projection.fleet_health.package_checks]",
        )?,
        path_rules,
    }))
}

fn parse_formal_spec(raw: Option<&TomlValue>) -> Result<Option<FormalProjectionSpec>, String> {
    let Some(val) = raw else {
        return Ok(None);
    };
    let scope = "[projection.formal]";
    let tbl = val
        .as_table()
        .ok_or_else(|| format!("{scope} must be a table"))?;
    check_keys(
        tbl,
        &[
            "group_name",
            "all_suites",
            "suite_shards",
            "deferred_ordinary_cases_json",
            "full_fast_targets_json",
            "risk_rules",
        ],
        scope,
    )?;
    let mut risk_rules = Vec::new();
    if let Some(rr_val) = tbl.get("risk_rules") {
        let arr = rr_val
            .as_array()
            .ok_or_else(|| format!("{scope}.risk_rules must be an array"))?;
        for (idx, item) in arr.iter().enumerate() {
            let r_scope = format!("{scope}.risk_rules[{idx}]");
            let r_tbl = item
                .as_table()
                .ok_or_else(|| format!("{r_scope} must be a table"))?;
            check_keys(r_tbl, &["globs", "suites", "reason"], &r_scope)?;
            risk_rules.push(FormalRiskRuleSpec {
                globs: opt_str_vec(r_tbl, "globs", &r_scope)?,
                suites: opt_str_vec(r_tbl, "suites", &r_scope)?,
                reason: opt_ascii_str(r_tbl, "reason", &r_scope)?.unwrap_or_default(),
            });
        }
    }
    Ok(Some(FormalProjectionSpec {
        group_name: opt_ident(tbl, "group_name", scope)?
            .unwrap_or_else(|| "formal_process".to_string()),
        all_suites: opt_str_vec(tbl, "all_suites", scope)?,
        suite_shards: parse_str_vec_map(
            tbl.get("suite_shards"),
            "[projection.formal.suite_shards]",
        )?,
        deferred_ordinary_cases_json: opt_ascii_str(tbl, "deferred_ordinary_cases_json", scope)?,
        full_fast_targets_json: opt_ascii_str(tbl, "full_fast_targets_json", scope)?,
        risk_rules,
    }))
}

fn parse_python_control_contracts(
    raw: Option<&TomlValue>,
) -> Result<Vec<PythonControlContractSpec>, String> {
    let Some(val) = raw else {
        return Ok(Vec::new());
    };
    let arr = val
        .as_array()
        .ok_or("[[projection.python_control_contracts]] must be an array")?;
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let scope = format!("[[projection.python_control_contracts]][{idx}]");
        let tbl = item
            .as_table()
            .ok_or_else(|| format!("{scope} must be a table"))?;
        check_keys(tbl, &["path", "group", "tests"], &scope)?;
        let path = req_ascii_str(tbl, "path", &scope)?;
        validate_rel_repo_path(&path, &scope)?;
        if !seen.insert(path.clone()) {
            return Err(format!("duplicate Python control path '{path}' in {scope}"));
        }
        let tests = opt_str_vec(tbl, "tests", &scope)?;
        if tests.is_empty() {
            return Err(format!("{scope}.tests must not be empty"));
        }
        for t in &tests {
            validate_rel_repo_path(t, &scope)?;
        }
        out.push(PythonControlContractSpec {
            path,
            group: req_ident(tbl, "group", &scope)?,
            tests,
        });
    }
    Ok(out)
}

fn parse_postgres_contract(
    raw: Option<&TomlValue>,
) -> Result<Option<PostgresProjectionSpec>, String> {
    let Some(val) = raw else {
        return Ok(None);
    };
    let scope = "[projection.postgres_contract]";
    let tbl = val
        .as_table()
        .ok_or_else(|| format!("{scope} must be a table"))?;
    check_keys(
        tbl,
        &[
            "version",
            "group",
            "runner",
            "server_version_num",
            "module",
            "source",
            "case",
            "target_package",
            "target_kind",
            "target_name",
            "required",
            "proof_refs",
        ],
        scope,
    )?;
    let module = req_ascii_str(tbl, "module", scope)?;
    let source = req_ascii_str(tbl, "source", scope)?;
    let runner = req_ascii_str(tbl, "runner", scope)?;
    validate_rel_repo_path(&module, scope)?;
    validate_rel_repo_path(&source, scope)?;
    validate_rel_repo_path(&runner, scope)?;
    Ok(Some(PostgresProjectionSpec {
        version: opt_int_default(tbl, "version", 1, scope)?,
        group: req_ident(tbl, "group", scope)?,
        runner,
        server_version_num: opt_int_default(tbl, "server_version_num", 170_000, scope)?,
        module,
        source,
        case: req_ascii_str(tbl, "case", scope)?,
        target_package: req_ident(tbl, "target_package", scope)?,
        target_kind: opt_ident(tbl, "target_kind", scope)?.unwrap_or_else(|| "lib".to_string()),
        target_name: req_ident(tbl, "target_name", scope)?,
        required: opt_bool_field(tbl, "required", true, scope)?,
        proof_refs: opt_str_vec(tbl, "proof_refs", scope)?,
    }))
}

fn parse_risk_targets(raw: Option<&TomlValue>) -> Result<Vec<RiskTargetProjectionSpec>, String> {
    let Some(val) = raw else {
        return Ok(Vec::new());
    };
    let arr = val
        .as_array()
        .ok_or("[[projection.risk_targets]] must be an array of tables")?;
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let scope = format!("[[projection.risk_targets]][{idx}]");
        let tbl = item
            .as_table()
            .ok_or_else(|| format!("{scope} must be a table"))?;
        check_keys(
            tbl,
            &[
                "package",
                "target_kind",
                "target_name",
                "default_features",
                "features",
                "cases",
            ],
            &scope,
        )?;
        let package = req_ident(tbl, "package", &scope)?;
        let target_kind = req_ident(tbl, "target_kind", &scope)?;
        if !matches!(target_kind.as_str(), "test" | "lib") {
            return Err(format!("{scope}.target_kind must be 'test' or 'lib'"));
        }
        let target_name = req_ident(tbl, "target_name", &scope)?;
        if !seen.insert((package.clone(), target_kind.clone(), target_name.clone())) {
            return Err(format!(
                "duplicate risk target ({package}, {target_kind}, {target_name}) in {scope}"
            ));
        }
        let default_features = opt_bool_field(tbl, "default_features", true, &scope)?;
        let features = opt_str_vec(tbl, "features", &scope)?;
        for feat in &features {
            if !is_safe_identifier(feat) {
                return Err(format!(
                    "{scope}.features entry '{feat}' must be a safe identifier"
                ));
            }
        }
        if !default_features && features.iter().any(|f| f == "default") {
            return Err(format!(
                "{scope} explicitly enables 'default' while default_features = false"
            ));
        }
        let cases = opt_str_vec(tbl, "cases", &scope)?;
        if cases.is_empty() {
            return Err(format!("{scope}.cases must not be empty"));
        }
        let mut unique_cases = BTreeSet::new();
        for case in &cases {
            if !unique_cases.insert(case.as_str()) {
                return Err(format!("duplicate case '{case}' in {scope}.cases"));
            }
        }
        out.push(RiskTargetProjectionSpec {
            package,
            target_kind,
            target_name,
            default_features,
            features,
            cases,
        });
    }
    Ok(out)
}
