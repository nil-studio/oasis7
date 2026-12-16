//! Native Rust downstream scheduling projection (`selection.json` & `selection-outputs.txt`).
//!
//! Computes deterministic partition budgets, universal-v2 sharding eligibility, ordinary and
//! workspace-support execution contracts, fleet-health subcontracts, formal shard mappings,
//! Python control test closures, and GitHub Actions outputs with zero business literals (`R1`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::Path;

use crate::compile_dedup::{glob_matches, path_under_prefix};
use crate::plan_projection_model::{
    FleetHealthProjectionSpec, FormalProjectionSpec, HarnessCostItemSpec, PackageProjectionMeta,
    PythonControlContractSpec,
};
use crate::plan_projection_render::{
    compact_json_str_slice, render_architecture_json, render_compact_str_vec_map,
    render_harness_costs_json, render_ordinary_execution_contract_json,
    render_postgres_contract_json, render_support_execution_contract_json,
};
use crate::plan_schema::{PackagePlanSpec, PlanRequest, RouteRuleSpec};
use crate::planner_cache_dedup::PlanResult;
use crate::sha256::json_escape;

pub const FULL_TARGETED_ARTIFACT_PARTITIONS: &[&str] =
    &["controls", "native-0", "native-1", "native-2", "native-3"];
pub const COMPACT_TARGETED_ARTIFACT_PARTITIONS: &[&str] = &["controls", "native-0", "native-1"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionProjection {
    pub scope: String,
    pub groups: Vec<String>,
    pub ordinary_partitions: Vec<String>,
    pub workspace_support_partitions: Vec<String>,
    pub workspace_support_host: bool,
    pub formal_suites: Vec<String>,
    pub formal_shards: Vec<String>,
    pub command_center_package: bool,
    pub run_rust_architecture: bool,
    pub selection_json: String,
    pub github_outputs_txt: String,
}

impl SelectionProjection {
    pub fn write_files(
        &self,
        selection_path: Option<&Path>,
        github_output_path: Option<&Path>,
    ) -> Result<(), String> {
        if let Some(sel) = selection_path {
            ensure_safe_output_target(sel, "selection output")?;
            fs::write(sel, &self.selection_json)
                .map_err(|e| format!("cannot write selection JSON '{}': {e}", sel.display()))?;
        }
        if let Some(gh_out) = github_output_path {
            ensure_safe_output_target(gh_out, "github-output")?;
            let mut file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(gh_out)
                .map_err(|e| format!("cannot open github-output '{}': {e}", gh_out.display()))?;
            file.write_all(self.github_outputs_txt.as_bytes())
                .map_err(|e| format!("cannot append github-output '{}': {e}", gh_out.display()))?;
        }
        Ok(())
    }
}

pub fn cleanup_rejected_projection_files(
    selection_path: Option<&Path>,
    github_output_path: Option<&Path>,
) {
    if let Some(p) = selection_path {
        let _ = fs::remove_file(p);
    }
    if let Some(p) = github_output_path {
        let _ = fs::remove_file(p);
    }
}

fn ensure_safe_output_target(path: &Path, label: &str) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        if parent.exists() {
            let pmeta = fs::symlink_metadata(parent)
                .map_err(|e| format!("cannot stat {label} parent '{}': {e}", parent.display()))?;
            if pmeta.file_type().is_symlink() {
                return Err(format!(
                    "{label} parent '{}' must not be a symlink",
                    parent.display()
                ));
            }
        } else {
            fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {label} parent '{}': {e}", parent.display()))?;
        }
    }
    if let Ok(meta) = fs::symlink_metadata(path)
        && (meta.file_type().is_symlink() || !meta.file_type().is_file())
    {
        return Err(format!(
            "{label} '{}' must not be a symlink or non-regular file",
            path.display()
        ));
    }
    Ok(())
}

#[must_use]
pub fn supports_universal_v2(
    selected: &BTreeSet<String>,
    anchor_packages: &BTreeSet<String>,
    harnesses: &[HarnessCostItemSpec],
    min_harnesses: usize,
) -> bool {
    if selected.is_empty() {
        return false;
    }
    if selected.iter().any(|p| anchor_packages.contains(p)) {
        return true;
    }
    let count = harnesses
        .iter()
        .filter(|r| selected.contains(&r.package) && r.variant != "required-full")
        .count();
    count >= min_harnesses
}

#[must_use]
pub fn compute_artifact_partitions(
    selected: &BTreeSet<String>,
    compact_excluded_packages: &BTreeSet<String>,
    anchor_packages: &BTreeSet<String>,
    harnesses: &[HarnessCostItemSpec],
    dynamic_enabled: bool,
    strip_controls: bool,
    compact_budget_ms: u64,
) -> Vec<String> {
    if selected.is_empty() {
        return Vec::new();
    }
    let mut base = FULL_TARGETED_ARTIFACT_PARTITIONS;
    if dynamic_enabled
        && !selected
            .iter()
            .any(|p| compact_excluded_packages.contains(p))
    {
        let mut batch_targets: BTreeSet<(&str, &str, &str, &str)> = BTreeSet::new();
        for row in harnesses {
            if row.variant != "required-full" && row.mode == "batch" {
                batch_targets.insert((
                    row.package.as_str(),
                    row.target_kind.as_str(),
                    row.target_name.as_str(),
                    row.variant.as_str(),
                ));
            }
        }
        let non_anchor_ms: u64 = harnesses
            .iter()
            .filter(|row| {
                selected.contains(&row.package)
                    && row.variant != "required-full"
                    && !(anchor_packages.contains(&row.package) && row.target_kind == "lib")
                    && !(row.mode != "batch"
                        && batch_targets.contains(&(
                            row.package.as_str(),
                            row.target_kind.as_str(),
                            row.target_name.as_str(),
                            row.variant.as_str(),
                        )))
            })
            .map(|row| row.elapsed_ms)
            .sum();
        if non_anchor_ms <= compact_budget_ms {
            base = COMPACT_TARGETED_ARTIFACT_PARTITIONS;
        }
    }
    base.iter()
        .filter(|&&p| !strip_controls || p != "controls")
        .map(|s| (*s).to_string())
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupportPartitionSummary {
    pub custody_profiles: Vec<String>,
    pub other_profiles: Vec<String>,
    pub host_profiles: Vec<String>,
    pub image_profiles: Vec<String>,
    pub complete_features: BTreeMap<String, Vec<String>>,
    pub wasm_compile_checks: BTreeMap<String, Vec<Vec<String>>>,
}

#[must_use]
pub fn compute_support_partitions(
    selected_profiles: &[String],
    packages: &[PackagePlanSpec],
    package_meta: &BTreeMap<String, PackageProjectionMeta>,
) -> SupportPartitionSummary {
    let mut profile_to_pkg: BTreeMap<&str, &PackagePlanSpec> = BTreeMap::new();
    for pkg in packages {
        if let Some(sp) = &pkg.support_profile {
            profile_to_pkg.insert(sp.as_str(), pkg);
        }
    }
    let unique: BTreeSet<String> = selected_profiles.iter().cloned().collect();
    let mut custody_profiles = Vec::new();
    let mut other_profiles = Vec::new();
    let mut host_profiles = Vec::new();
    let mut image_profiles = Vec::new();
    let mut complete_features = BTreeMap::new();
    let mut wasm_compile_checks = BTreeMap::new();

    for pid in unique {
        let pkg = profile_to_pkg.get(pid.as_str()).copied();
        let meta = pkg
            .and_then(|p| package_meta.get(&p.name))
            .or_else(|| package_meta.get(&pid));
        let part = meta
            .map(|m| m.support_partition.as_str())
            .unwrap_or("other");
        if part == "custody" {
            custody_profiles.push(pid.clone());
        } else {
            other_profiles.push(pid.clone());
        }
        let requires_host = pkg.is_some_and(|p| p.support_requires_host);
        if requires_host {
            host_profiles.push(pid.clone());
        } else {
            image_profiles.push(pid.clone());
        }
        let extra = meta
            .map(|m| m.support_extra_features.clone())
            .unwrap_or_default();
        complete_features.insert(pid.clone(), extra);
        if let Some(m) = meta
            && !m.support_wasm_compile_feature_sets.is_empty()
        {
            wasm_compile_checks.insert(pid, m.support_wasm_compile_feature_sets.clone());
        }
    }

    SupportPartitionSummary {
        custody_profiles,
        other_profiles,
        host_profiles,
        image_profiles,
        complete_features,
        wasm_compile_checks,
    }
}

pub fn build_selection_projection(
    req: &PlanRequest,
    res: &PlanResult,
) -> Result<SelectionProjection, String> {
    if res.rejected {
        return Err(format!(
            "CI scope planning failed: {}",
            res.rejection_reason
                .as_deref()
                .unwrap_or("policy violation")
        ));
    }

    let proj = &req.projection;
    let is_full_profile = matches!(req.profile.as_str(), "periodic-full" | "candidate-full");
    let effective_scope = if is_full_profile {
        "explicit-full".to_string()
    } else {
        res.scope.clone()
    };

    let formal_group_name = proj
        .formal
        .as_ref()
        .map(|f| f.group_name.as_str())
        .unwrap_or("formal_process");
    let defer_formal_in_fast =
        !is_full_profile && proj.formal_full_profiles_only_version == Some(1);

    let mut chosen_groups: BTreeSet<String> =
        if is_full_profile && !proj.configured_groups.is_empty() {
            proj.configured_groups.iter().cloned().collect()
        } else {
            res.selected_groups.iter().cloned().collect()
        };
    if defer_formal_in_fast {
        chosen_groups.remove(formal_group_name);
    }

    let (formal_suites, formal_shards) = compute_formal_suites_and_shards(
        proj.formal.as_ref(),
        &mut chosen_groups,
        &req.packages,
        &req.route_rules,
        &req.changed_files,
        is_full_profile,
        effective_scope != "targeted",
        defer_formal_in_fast,
    );

    let groups: Vec<String> = chosen_groups.iter().cloned().collect();
    let resources: Vec<String> = {
        let mut set = BTreeSet::new();
        for g in &groups {
            if let Some(r_list) = proj.group_resources.get(g) {
                set.extend(r_list.iter().cloned());
            }
        }
        set.into_iter().collect()
    };

    let selected_ord_set: BTreeSet<String> = if is_full_profile {
        req.packages
            .iter()
            .filter(|p| p.ordinary_package)
            .map(|p| p.name.clone())
            .collect()
    } else {
        res.selected_packages.iter().cloned().collect()
    };
    let selected_ord: Vec<String> = selected_ord_set.iter().cloned().collect();

    let required_wasm: Vec<String> = if is_full_profile {
        req.packages
            .iter()
            .filter(|p| p.required_wasm)
            .map(|p| p.name.clone())
            .collect()
    } else {
        res.required_wasm_packages.clone()
    };

    let selected_support: Vec<String> = if is_full_profile {
        req.packages
            .iter()
            .filter_map(|p| p.support_profile.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    } else {
        res.workspace_support_profiles.clone()
    };

    let anchor_pkgs: BTreeSet<String> = proj
        .package_meta
        .values()
        .filter(|m| m.universal_v2_anchor)
        .map(|m| m.name.clone())
        .collect();
    let compact_excluded: BTreeSet<String> = proj
        .package_meta
        .values()
        .filter(|m| m.compact_non_runtime_excluded)
        .map(|m| m.name.clone())
        .collect();
    let harnesses: &[HarnessCostItemSpec] = proj
        .harness_costs
        .as_ref()
        .map_or(&[], |hc| hc.harnesses.as_slice());
    let compact_budget_ms = proj
        .harness_costs
        .as_ref()
        .map_or(60_000, |hc| hc.compact_budget_ms);

    let test_policy_paths: Vec<String> = if is_full_profile {
        Vec::new()
    } else if !proj.test_policy_paths.is_empty() {
        proj.test_policy_paths.clone()
    } else if res.test_policy_changed {
        req.changed_files.clone()
    } else {
        Vec::new()
    };
    let eff_test_policy_changed = if is_full_profile {
        false
    } else {
        res.test_policy_changed || !test_policy_paths.is_empty()
    };
    let policy_stays_req = proj.policy_stays_in_required_tier;

    let ord_selected_in_groups = chosen_groups.contains("oasis7_required");
    let has_controls_in_rb = proj.ordinary_controls_in_rust_baseline_version == Some(1)
        && chosen_groups.contains("rust_baseline")
        && ord_selected_in_groups;

    let universal_v2 = !is_full_profile
        && proj.ordinary_universal_sharding_version == Some(1)
        && proj.ordinary_artifact_delivery_version == Some(2)
        && proj.harness_costs.is_some()
        && matches!(effective_scope.as_str(), "targeted" | "full")
        && supports_universal_v2(&selected_ord_set, &anchor_pkgs, harnesses, 4);

    let use_art_v2 = ord_selected_in_groups
        && proj.ordinary_artifact_partition_version == Some(2)
        && !is_full_profile
        && (((effective_scope == "targeted"
            || (effective_scope == "full" && proj.ordinary_artifact_delivery_version == Some(2)))
            && !eff_test_policy_changed
            && selected_ord_set.iter().any(|p| anchor_pkgs.contains(p)))
            || universal_v2);

    let mut eff_art_part_ver: Option<i64> = None;
    let mut eff_art_deliv_ver: Option<i64> = None;
    let mut eff_dyn_part_ver: Option<i64> = None;
    let mut eff_univ_v2_ver: Option<i64> = None;
    let mut ordinary_partitions: Vec<String> = Vec::new();

    if ord_selected_in_groups {
        if use_art_v2 {
            eff_art_part_ver = Some(2);
            eff_art_deliv_ver = Some(2);
            if universal_v2 {
                eff_univ_v2_ver = Some(1);
            }
            let full_parts = compute_artifact_partitions(
                &selected_ord_set,
                &compact_excluded,
                &anchor_pkgs,
                harnesses,
                false,
                has_controls_in_rb,
                compact_budget_ms,
            );
            let dyn_allowed = proj.ordinary_dynamic_partition_version == Some(1)
                && effective_scope == "targeted"
                && (!eff_test_policy_changed || policy_stays_req)
                && proj.harness_costs.is_some();
            if dyn_allowed {
                let candidate_parts = compute_artifact_partitions(
                    &selected_ord_set,
                    &compact_excluded,
                    &anchor_pkgs,
                    harnesses,
                    true,
                    has_controls_in_rb,
                    compact_budget_ms,
                );
                if candidate_parts != full_parts {
                    eff_dyn_part_ver = Some(1);
                }
                ordinary_partitions = candidate_parts;
            } else {
                ordinary_partitions = full_parts;
            }
        } else {
            eff_art_part_ver = Some(1);
            if proj.ordinary_artifact_delivery_version.is_some() {
                eff_art_deliv_ver = Some(1);
            }
            ordinary_partitions = FULL_TARGETED_ARTIFACT_PARTITIONS
                .iter()
                .filter(|&&p| !has_controls_in_rb || p != "controls")
                .map(|s| (*s).to_string())
                .collect();
        }
    }

    let builtin_fx = &proj.builtin_wasm_fixture_name;
    let preview_fx = &proj.preview_wasm_fixture_name;
    let policy_needs_builtin = eff_test_policy_changed
        && !policy_stays_req
        && req.packages.iter().any(|p| {
            selected_ord_set.contains(&p.name)
                && p.host_docker_wasm_fixtures.iter().any(|f| f == builtin_fx)
        });
    let policy_needs_preview = eff_test_policy_changed
        && !policy_stays_req
        && req.packages.iter().any(|p| {
            selected_ord_set.contains(&p.name)
                && p.host_docker_wasm_fixtures.iter().any(|f| f == preview_fx)
        });
    let policy_needs_docker_fx = policy_needs_builtin || policy_needs_preview;

    let base_fast_eligible = !is_full_profile
        && proj.fast_plan_version == 1
        && matches!(req.profile.as_str(), "pr-fast" | "main-fast")
        && effective_scope != "explicit-full";
    let inline_build_eligible = base_fast_eligible && !policy_needs_docker_fx;
    let can_defer_docker_fx = base_fast_eligible && matches!(eff_art_deliv_ver, Some(1 | 2));
    let build_container_eligible = inline_build_eligible || can_defer_docker_fx;
    let has_hd_target = !res.host_docker_targets.is_empty();
    let candidate_container_eligible = inline_build_eligible && !has_hd_target;

    let eff_main_fast_writer_ver = if proj.ordinary_main_fast_cache_writer_version == Some(1)
        && req.profile == "main-fast"
        && effective_scope == "full"
        && !eff_test_policy_changed
        && !policy_needs_docker_fx
        && ord_selected_in_groups
        && matches!(eff_art_part_ver, Some(1 | 2))
    {
        Some(1)
    } else {
        None
    };

    let native_art_partitions: Vec<String> = ordinary_partitions
        .iter()
        .filter(|p| p.starts_with("native-"))
        .cloned()
        .collect();
    let hd_partitions: Vec<String> = if !inline_build_eligible {
        native_art_partitions.clone()
    } else if has_hd_target && !native_art_partitions.is_empty() {
        if native_art_partitions.iter().any(|p| p == "native-0") {
            vec!["native-0".to_string()]
        } else {
            vec![native_art_partitions[0].clone()]
        }
    } else {
        Vec::new()
    };

    let req_hd_fixtures: Vec<String> = if !candidate_container_eligible
        || matches!(effective_scope.as_str(), "full" | "explicit-full")
        || (eff_test_policy_changed && !policy_stays_req)
    {
        let mut fx_set = BTreeSet::new();
        for pkg in &req.packages {
            if selected_ord_set.contains(&pkg.name) {
                fx_set.extend(pkg.host_docker_wasm_fixtures.iter().cloned());
            }
        }
        fx_set.into_iter().collect()
    } else {
        Vec::new()
    };

    let deferred_hd_fixtures: Vec<String> = if build_container_eligible && !inline_build_eligible {
        let mut def_set = BTreeSet::new();
        if policy_needs_builtin && req_hd_fixtures.contains(builtin_fx) {
            def_set.insert(builtin_fx.clone());
        }
        if policy_needs_preview && req_hd_fixtures.contains(preview_fx) {
            def_set.insert(preview_fx.clone());
        }
        def_set.into_iter().collect()
    } else {
        Vec::new()
    };

    let support_summary =
        compute_support_partitions(&selected_support, &req.packages, &proj.package_meta);
    let support_group_selected = chosen_groups.contains("workspace_support");
    let workspace_support_partitions: Vec<String> =
        if support_group_selected && !selected_support.is_empty() {
            let mut parts = Vec::new();
            if !support_summary.custody_profiles.is_empty() {
                parts.push("custody".to_string());
            }
            if !support_summary.other_profiles.is_empty() {
                parts.push("other".to_string());
            }
            parts
        } else {
            Vec::new()
        };
    let workspace_support_host = if effective_scope == "full" {
        true
    } else {
        !support_summary.host_profiles.is_empty()
    };
    let selects_signer_image = effective_scope == "targeted"
        && !eff_test_policy_changed
        && proj.workspace_support_profile_version == 1
        && proj
            .signer_image_profile_sets
            .iter()
            .any(|set| set == &selected_support);

    let eff_ws_part_ver =
        if proj.workspace_support_partition_version == Some(1) && support_group_selected {
            Some(1)
        } else {
            None
        };
    let eff_ws_direct_ver = if eff_ws_part_ver == Some(1)
        && workspace_support_partitions == ["other"]
        && let Some(dver) = proj.workspace_support_direct_gate_version
    {
        if dver == 3 {
            Some(3)
        } else if matches!(req.profile.as_str(), "pr-fast" | "main-fast")
            && (!workspace_support_host || selects_signer_image)
        {
            Some(dver)
        } else {
            None
        }
    } else {
        None
    };

    let command_center_package = compute_command_center_package(
        &chosen_groups,
        &proj.command_center_group,
        &proj.command_center_fast_globs,
        &req.packages,
        &req.route_rules,
        &req.changed_files,
        is_full_profile || effective_scope != "targeted" || eff_test_policy_changed,
    );

    let arch_targeted = effective_scope == "targeted";
    let arch_pkgs: Vec<String> = if arch_targeted {
        res.affected_packages.clone()
    } else {
        Vec::new()
    };

    let reasons = build_reasons(
        &effective_scope,
        &res.affected_packages,
        defer_formal_in_fast,
    );

    let mut kv: Vec<(&str, String)> = Vec::with_capacity(48);
    if !is_full_profile {
        kv.push((
            "affected_packages",
            compact_json_str_slice(&res.affected_packages),
        ));
    }
    kv.push((
        "architecture",
        render_architecture_json(
            arch_targeted,
            &arch_pkgs,
            &proj.base_sha,
            &proj.source_sha,
            &proj.tested_sha,
            proj.architecture_build_policy.as_deref(),
            proj.architecture_build_policy_version,
        ),
    ));
    kv.push((
        "check_inventory_version",
        proj.check_inventory_version.to_string(),
    ));
    if let Some(v) = proj.command_center_offline_version
        && proj.contract_job_consolidation_version.is_some()
    {
        kv.push(("command_center_offline_version", v.to_string()));
    }
    kv.push(("command_center_package", command_center_package.to_string()));
    if let Some(v) = proj.contract_job_consolidation_version {
        kv.push(("contract_job_consolidation_version", v.to_string()));
    }
    kv.push((
        "execution_profile",
        format!("\"{}\"", json_escape(&req.profile)),
    ));
    kv.push(("fast_plan_exceptions", "[]".to_string()));
    kv.push(("fast_plan_version", proj.fast_plan_version.to_string()));

    if let Some(fh_ver) = proj.fleet_health_subcontracts_version {
        let (fh_checks, fh_oses) = compute_fleet_health_subcontracts(
            proj.fleet_health.as_ref(),
            &chosen_groups,
            &res.affected_packages,
            &req.packages,
            &req.route_rules,
            &req.changed_files,
            is_full_profile || effective_scope != "targeted",
            proj.contract_job_consolidation_version.is_some(),
        );
        kv.push(("fleet_health_checks", compact_json_str_slice(&fh_checks)));
        kv.push(("fleet_health_oses", compact_json_str_slice(&fh_oses)));
        kv.push(("fleet_health_subcontracts_version", fh_ver.to_string()));
    }

    let deferred_cases_raw = if is_full_profile {
        "{}".to_string()
    } else {
        proj.formal
            .as_ref()
            .and_then(|f| f.deferred_ordinary_cases_json.clone())
            .unwrap_or_else(|| "{}".to_string())
    };
    if let Some(f_ver) = proj.formal_full_profiles_only_version {
        kv.push(("formal_deferred_ordinary_cases", deferred_cases_raw.clone()));
        kv.push(("formal_full_profiles_only_version", f_ver.to_string()));
    }
    kv.push(("formal_shards", compact_json_str_slice(&formal_shards)));
    kv.push(("formal_suites", compact_json_str_slice(&formal_suites)));
    if is_full_profile
        && let Some(fft_ver) = proj.full_fast_test_inventory_version
        && let Some(fft_json) = proj
            .formal
            .as_ref()
            .and_then(|f| f.full_fast_targets_json.as_ref())
    {
        kv.push(("full_fast_test_inventory_version", fft_ver.to_string()));
        kv.push(("ordinary_full_fast_targets", fft_json.clone()));
        if let Some(cp_ver) = proj.ordinary_case_prefix_contract_version {
            kv.push(("ordinary_case_prefix_contract_version", cp_ver.to_string()));
        }
    }
    kv.push(("groups", compact_json_str_slice(&groups)));
    if let Some(v) = proj.native_domain_consolidation_version {
        kv.push(("native_domain_consolidation_version", v.to_string()));
    }
    kv.push((
        "oasis7_required_packages",
        compact_json_str_slice(&selected_ord),
    ));
    kv.push((
        "oasis7_required_wasm_packages",
        compact_json_str_slice(&required_wasm),
    ));
    if let Some(v) = eff_art_deliv_ver {
        kv.push(("ordinary_artifact_delivery_version", v.to_string()));
    }
    if let Some(v) = eff_art_part_ver {
        kv.push(("ordinary_artifact_partition_version", v.to_string()));
    }
    if has_controls_in_rb && eff_art_part_ver.is_some() {
        kv.push(("ordinary_clippy_group", "\"rust_baseline\"".to_string()));
        kv.push((
            "ordinary_controls_in_rust_baseline_version",
            "1".to_string(),
        ));
    }
    if let Some(v) = eff_dyn_part_ver {
        kv.push(("ordinary_dynamic_partition_version", v.to_string()));
    }

    let mode_str = if eff_art_part_ver == Some(2) {
        "artifact-v2"
    } else {
        "artifact-v1"
    };
    let art_partitions = if eff_art_part_ver.is_some() {
        ordinary_partitions.clone()
    } else {
        Vec::new()
    };
    let contract_partitions = if eff_art_part_ver.is_some() {
        ordinary_partitions.clone()
    } else {
        vec!["all".to_string()]
    };
    kv.push((
        "ordinary_execution_contract",
        render_ordinary_execution_contract_json(
            mode_str,
            eff_univ_v2_ver == Some(1) && eff_art_part_ver == Some(2),
            candidate_container_eligible,
            build_container_eligible,
            &hd_partitions,
            &selected_ord,
            &art_partitions,
            &contract_partitions,
            &proj.package_meta,
            &required_wasm,
            &req_hd_fixtures,
            &deferred_hd_fixtures,
            &deferred_cases_raw,
        ),
    ));
    if eff_art_part_ver == Some(2)
        && let Some(hc) = &proj.harness_costs
    {
        kv.push(("ordinary_harness_costs", render_harness_costs_json(hc)));
    }
    if let Some(v) = eff_main_fast_writer_ver {
        kv.push(("ordinary_main_fast_cache_writer_version", v.to_string()));
    }
    if eff_art_part_ver.is_some() {
        kv.push((
            "ordinary_partitions",
            compact_json_str_slice(&ordinary_partitions),
        ));
    }
    if !is_full_profile && let Some(v) = proj.ordinary_required_tier_lock_version {
        kv.push(("ordinary_required_tier_lock_version", v.to_string()));
    }
    if let Some(v) = eff_univ_v2_ver {
        kv.push(("ordinary_universal_sharding_version", v.to_string()));
    }
    if has_controls_in_rb && eff_art_part_ver.is_some() {
        kv.push(("ordinary_wasm_group", "\"rust_baseline\"".to_string()));
    }
    kv.push((
        "policy_sha",
        format!("\"{}\"", json_escape(&proj.policy_sha)),
    ));
    if let Some(pg) = &proj.postgres_contract {
        kv.push(("postgres_test_contract", render_postgres_contract_json(pg)));
    }
    if let Some(py_ver) = proj.python_control_contract_version {
        let (py_paths, py_tests) = compute_python_control_plan(
            &proj.python_control_contracts,
            &req.changed_files,
            is_full_profile,
        );
        kv.push(("python_control_contract_version", py_ver.to_string()));
        kv.push(("python_control_paths", compact_json_str_slice(&py_paths)));
        kv.push((
            "python_control_tests",
            render_compact_str_vec_map(&py_tests),
        ));
    }
    kv.push(("reasons", compact_json_str_slice(&reasons)));
    kv.push(("resources", compact_json_str_slice(&resources)));
    kv.push(("scope", format!("\"{}\"", json_escape(&effective_scope))));
    kv.push((
        "source_sha",
        format!("\"{}\"", json_escape(&proj.source_sha)),
    ));
    kv.push(("test_policy_changed", eff_test_policy_changed.to_string()));
    kv.push((
        "test_policy_paths",
        compact_json_str_slice(&test_policy_paths),
    ));
    kv.push((
        "tested_sha",
        format!("\"{}\"", json_escape(&proj.tested_sha)),
    ));
    kv.push((
        "windows_qualification",
        format!(
            "{{\"mode\":\"{}\",\"packages\":{},\"version\":1}}",
            if arch_targeted { "targeted" } else { "full" },
            compact_json_str_slice(&arch_pkgs)
        ),
    ));
    if let Some(v) = eff_ws_direct_ver {
        kv.push(("workspace_support_direct_gate_version", v.to_string()));
    }
    kv.push((
        "workspace_support_execution_contract",
        render_support_execution_contract_json(&selected_support, &support_summary),
    ));
    if let Some(v) = eff_ws_part_ver {
        kv.push(("workspace_support_partition_version", v.to_string()));
        kv.push((
            "workspace_support_partitions",
            compact_json_str_slice(&workspace_support_partitions),
        ));
    }
    kv.push((
        "workspace_support_profile_version",
        proj.workspace_support_profile_version.to_string(),
    ));
    kv.push((
        "workspace_support_profiles",
        compact_json_str_slice(&selected_support),
    ));

    kv.sort_by_key(|(k, _)| *k);
    let mut compact_json = String::with_capacity(2048);
    compact_json.push('{');
    for (idx, (k, v)) in kv.iter().enumerate() {
        if idx > 0 {
            compact_json.push(',');
        }
        let _ = write!(compact_json, "\"{}\":{}", json_escape(k), v);
    }
    compact_json.push('}');
    let selection_json = format!("{compact_json}\n");

    let run_rust_architecture = matches!(effective_scope.as_str(), "full" | "explicit-full")
        || chosen_groups.contains("rust_baseline");
    let ordered_groups: Vec<String> = if proj.configured_groups.is_empty() {
        let mut union: BTreeSet<String> = req.routing.all_full_groups.iter().cloned().collect();
        union.extend(chosen_groups.iter().cloned());
        union.into_iter().collect()
    } else {
        proj.configured_groups.clone()
    };

    let gh_ord_parts = if eff_art_part_ver.is_some() {
        ordinary_partitions.clone()
    } else {
        vec!["all".to_string()]
    };
    let gh_ws_parts = if eff_ws_part_ver.is_some() {
        workspace_support_partitions.clone()
    } else {
        vec!["all".to_string()]
    };

    let mut gh_out = String::with_capacity(compact_json.len() + 1024);
    let _ = writeln!(gh_out, "plan={compact_json}");
    for grp in &ordered_groups {
        let _ = writeln!(gh_out, "run_{grp}={}", chosen_groups.contains(grp));
    }
    let _ = writeln!(gh_out, "run_rust_architecture={run_rust_architecture}");
    let _ = writeln!(
        gh_out,
        "ordinary_partitions={}",
        compact_json_str_slice(&gh_ord_parts)
    );
    let _ = writeln!(
        gh_out,
        "workspace_support_partitions={}",
        compact_json_str_slice(&gh_ws_parts)
    );
    let _ = writeln!(gh_out, "workspace_support_host={workspace_support_host}");
    let _ = writeln!(
        gh_out,
        "formal_shards={}",
        compact_json_str_slice(&formal_shards)
    );
    let _ = writeln!(gh_out, "command_center_package={command_center_package}");

    Ok(SelectionProjection {
        scope: effective_scope,
        groups,
        ordinary_partitions,
        workspace_support_partitions,
        workspace_support_host,
        formal_suites,
        formal_shards,
        command_center_package,
        run_rust_architecture,
        selection_json,
        github_outputs_txt: gh_out,
    })
}

#[allow(clippy::too_many_arguments)]
fn compute_formal_suites_and_shards(
    formal: Option<&FormalProjectionSpec>,
    chosen_groups: &mut BTreeSet<String>,
    packages: &[PackagePlanSpec],
    route_rules: &[RouteRuleSpec],
    changed_files: &[String],
    is_full_profile: bool,
    is_conservative: bool,
    defer_formal_in_fast: bool,
) -> (Vec<String>, Vec<String>) {
    if defer_formal_in_fast {
        return (Vec::new(), Vec::new());
    }
    let Some(spec) = formal else {
        return (Vec::new(), Vec::new());
    };
    if !chosen_groups.contains(&spec.group_name) {
        return (Vec::new(), Vec::new());
    }
    let mut suites = BTreeSet::new();
    if is_full_profile || is_conservative || changed_files.is_empty() {
        suites.extend(spec.all_suites.iter().cloned());
    } else {
        for path in changed_files {
            let touches_formal = route_rules.iter().any(|r| {
                r.groups.contains(&spec.group_name) && r.globs.iter().any(|g| glob_matches(g, path))
            }) || packages.iter().any(|p| {
                p.groups.contains(&spec.group_name) && path_under_prefix(path, &p.path_prefix)
            });
            if !touches_formal {
                continue;
            }
            let matched: Vec<_> = spec
                .risk_rules
                .iter()
                .filter(|rr| rr.globs.iter().any(|g| glob_matches(g, path)))
                .collect();
            if matched.is_empty() {
                suites.extend(spec.all_suites.iter().cloned());
            } else {
                for rr in matched {
                    suites.extend(rr.suites.iter().cloned());
                }
            }
        }
    }
    if suites.is_empty() {
        chosen_groups.remove(&spec.group_name);
        return (Vec::new(), Vec::new());
    }
    let mut shards = suites.clone();
    for s in &suites {
        if let Some(dests) = spec.suite_shards.get(s) {
            shards.extend(dests.iter().cloned());
        }
    }
    (suites.into_iter().collect(), shards.into_iter().collect())
}

#[allow(clippy::too_many_arguments)]
fn compute_fleet_health_subcontracts(
    spec_opt: Option<&FleetHealthProjectionSpec>,
    chosen_groups: &BTreeSet<String>,
    affected_packages: &[String],
    packages: &[PackagePlanSpec],
    route_rules: &[RouteRuleSpec],
    changed_files: &[String],
    is_full: bool,
    consolidated_enabled: bool,
) -> (Vec<String>, Vec<String>) {
    let Some(spec) = spec_opt else {
        return (Vec::new(), Vec::new());
    };
    let affected_set: BTreeSet<&str> = affected_packages.iter().map(String::as_str).collect();
    let mut checks = BTreeSet::new();
    let mut unmapped = false;

    if chosen_groups.contains(&spec.group_name) {
        let mut mapped_pkgs = BTreeSet::new();
        for (chk, pkgs) in &spec.package_checks {
            for p in pkgs {
                if chk == "hosted_access" {
                    mapped_pkgs.insert(p.as_str());
                }
                if affected_set.contains(p.as_str()) {
                    checks.insert(chk.clone());
                }
            }
        }
        for pkg in packages {
            if affected_set.contains(pkg.name.as_str())
                && pkg.groups.contains(&spec.group_name)
                && !mapped_pkgs.contains(pkg.name.as_str())
            {
                unmapped = true;
            }
        }
        for path in changed_files {
            let path_routes_fh = route_rules.iter().any(|r| {
                r.groups.contains(&spec.group_name) && r.globs.iter().any(|g| glob_matches(g, path))
            });
            if !path_routes_fh {
                continue;
            }
            let mut matched_any = false;
            for pr in &spec.path_rules {
                if pr.globs.iter().any(|g| glob_matches(g, path)) {
                    checks.insert(pr.check.clone());
                    matched_any = true;
                }
            }
            if !matched_any {
                unmapped = true;
            }
        }
        if is_full || unmapped || checks.is_empty() {
            checks.extend(spec.all_checks.iter().cloned());
        }
    }

    let mut os_set = BTreeSet::new();
    for chk in &checks {
        if let Some(oses) = spec.check_oses.get(chk) {
            os_set.extend(oses.iter().cloned());
        }
    }
    if consolidated_enabled
        && let (Some(wg), Some(wos)) = (&spec.windows_rollout_group, &spec.windows_rollout_os)
        && chosen_groups.contains(wg)
    {
        os_set.insert(wos.clone());
    }

    let ordered_checks: Vec<String> = spec
        .all_checks
        .iter()
        .filter(|c| checks.contains(*c))
        .cloned()
        .collect();
    let ordered_oses: Vec<String> = spec
        .all_oses
        .iter()
        .filter(|o| os_set.contains(*o))
        .cloned()
        .collect();
    (ordered_checks, ordered_oses)
}

fn compute_python_control_plan(
    contracts: &[PythonControlContractSpec],
    changed_files: &[String],
    is_full: bool,
) -> (Vec<String>, BTreeMap<String, Vec<String>>) {
    if contracts.is_empty() {
        return (Vec::new(), BTreeMap::new());
    }
    let mut input_map: BTreeMap<&str, BTreeMap<&str, BTreeSet<&str>>> = BTreeMap::new();
    for c in contracts {
        for entry in std::iter::once(&c.path).chain(c.tests.iter()) {
            let grp_set = input_map
                .entry(entry.as_str())
                .or_default()
                .entry(c.group.as_str())
                .or_default();
            for t in &c.tests {
                grp_set.insert(t.as_str());
            }
        }
    }

    let selected: Vec<String> = if is_full {
        contracts
            .iter()
            .map(|c| c.path.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    } else {
        changed_files
            .iter()
            .filter(|p| input_map.contains_key(p.as_str()))
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    };

    let mut tests_by_group: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for path in &selected {
        if let Some(groups) = input_map.get(path.as_str()) {
            for (grp, t_set) in groups {
                let dest = tests_by_group.entry((*grp).to_string()).or_default();
                for t in t_set {
                    dest.insert((*t).to_string());
                }
            }
        }
    }
    let tests_out = tests_by_group
        .into_iter()
        .map(|(g, set)| (g, set.into_iter().collect()))
        .collect();
    (selected, tests_out)
}

fn compute_command_center_package(
    chosen_groups: &BTreeSet<String>,
    cc_group: &str,
    fast_globs: &[String],
    packages: &[PackagePlanSpec],
    route_rules: &[RouteRuleSpec],
    changed_files: &[String],
    force_true_when_selected: bool,
) -> bool {
    if !chosen_groups.contains(cc_group) {
        return false;
    }
    if force_true_when_selected || fast_globs.is_empty() {
        return true;
    }
    let cc_paths: Vec<&String> = changed_files
        .iter()
        .filter(|path| {
            route_rules.iter().any(|r| {
                r.groups.iter().any(|g| g == cc_group)
                    && r.globs.iter().any(|gl| glob_matches(gl, path))
            }) || packages.iter().any(|p| {
                p.groups.iter().any(|g| g == cc_group) && path_under_prefix(path, &p.path_prefix)
            })
        })
        .collect();
    if cc_paths.is_empty() {
        return true;
    }
    cc_paths
        .iter()
        .any(|path| !fast_globs.iter().any(|gl| glob_matches(gl, path)))
}

fn build_reasons(scope: &str, affected: &[String], defer_formal: bool) -> Vec<String> {
    if scope == "explicit-full" {
        return vec!["complete trusted inventory; no changed-files filter".to_string()];
    }
    let mut reasons = vec!["baseline always runs".to_string()];
    if !affected.is_empty() {
        reasons.push(format!(
            "changed packages and reverse consumers: {}",
            affected.join(", ")
        ));
    }
    if defer_formal {
        reasons.push(
            "heavy Formal process tests run only in complete profiles: periodic-full and candidate-full"
                .to_string(),
        );
    }
    reasons
}
