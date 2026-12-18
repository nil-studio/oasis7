//! Compact deterministic JSON & GitHub output renderers for `oasis7-ci plan` projection.

use crate::compile_dedup::{glob_matches, path_under_prefix};
use crate::plan_projection_model::{
    FleetHealthProjectionSpec, FormalProjectionSpec, PythonControlContractSpec,
};
use crate::plan_schema::{PackagePlanSpec, RouteRuleSpec};
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fmt::Write as _;

use crate::plan_projection::SupportPartitionSummary;
use crate::plan_projection_model::{
    HarnessCostsProjectionSpec, PackageProjectionMeta, PostgresProjectionSpec,
    RiskTargetProjectionSpec,
};
use crate::sha256::json_escape;

#[must_use]
pub(crate) fn compact_json_str_slice(items: &[String]) -> String {
    let mut out = String::from("[");
    for (idx, item) in items.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(out, "\"{}\"", json_escape(item));
    }
    out.push(']');
    out
}

#[must_use]
pub(crate) fn render_compact_str_vec_map(map: &BTreeMap<String, Vec<String>>) -> String {
    let mut out = String::from("{");
    for (idx, (k, vals)) in map.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "\"{}\":{}",
            json_escape(k),
            compact_json_str_slice(vals)
        );
    }
    out.push('}');
    out
}

#[must_use]
pub(crate) fn render_architecture_json(
    targeted: bool,
    packages: &[String],
    base_sha: &str,
    source_sha: &str,
    tested_sha: &str,
    build_policy: Option<&str>,
    build_policy_version: Option<i64>,
) -> String {
    let mode = if targeted { "targeted" } else { "full" };
    if targeted && let (Some(bp), Some(bpv)) = (build_policy, build_policy_version) {
        format!(
            "{{\"base\":\"{}\",\"build_policy\":\"{}\",\"build_policy_version\":{},\"mode\":\"{}\",\"packages\":{},\"source\":\"{}\",\"tested\":\"{}\",\"version\":1}}",
            json_escape(base_sha),
            json_escape(bp),
            bpv,
            mode,
            compact_json_str_slice(packages),
            json_escape(source_sha),
            json_escape(tested_sha),
        )
    } else {
        format!(
            "{{\"base\":\"{}\",\"mode\":\"{}\",\"packages\":{},\"source\":\"{}\",\"tested\":\"{}\",\"version\":1}}",
            json_escape(base_sha),
            mode,
            compact_json_str_slice(packages),
            json_escape(source_sha),
            json_escape(tested_sha),
        )
    }
}

#[must_use]
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_ordinary_execution_contract_json(
    mode: &str,
    supports_v2: bool,
    candidate_container_eligible: bool,
    build_container_eligible: bool,
    hd_partitions: &[String],
    selected_packages: &[String],
    artifact_partitions: &[String],
    partitions: &[String],
    package_meta: &BTreeMap<String, PackageProjectionMeta>,
    required_wasm: &[String],
    req_hd_fixtures: &[String],
    deferred_hd_fixtures: &[String],
    deferred_cases_raw: &str,
) -> String {
    let mut aliases = String::from("{");
    let mut first = true;
    for (pkg, meta) in package_meta {
        if let Some(alias) = &meta.logical_harness_alias {
            if !first {
                aliases.push(',');
            }
            first = false;
            let _ = write!(
                aliases,
                "\"{}\":\"{}\"",
                json_escape(pkg),
                json_escape(alias)
            );
        }
    }
    aliases.push('}');

    format!(
        "{{\"artifact_partitions\":{},\"build_container_eligible\":{},\"candidate_container_eligible\":{},\"deferred_cases\":{},\"deferred_host_docker_wasm_fixtures\":{},\"delegated_clippy\":[],\"host_docker_partitions\":{},\"logical_harness_aliases\":{},\"mode\":\"{}\",\"partitions\":{},\"required_host_docker_wasm_fixtures\":{},\"required_wasm_packages\":{},\"selected_packages\":{},\"supports_universal_v2\":{},\"version\":1}}",
        compact_json_str_slice(artifact_partitions),
        build_container_eligible,
        candidate_container_eligible,
        deferred_cases_raw,
        compact_json_str_slice(deferred_hd_fixtures),
        compact_json_str_slice(hd_partitions),
        aliases,
        json_escape(mode),
        compact_json_str_slice(partitions),
        compact_json_str_slice(req_hd_fixtures),
        compact_json_str_slice(required_wasm),
        compact_json_str_slice(selected_packages),
        supports_v2,
    )
}

#[must_use]
pub(crate) fn render_harness_costs_json(hc: &HarnessCostsProjectionSpec) -> String {
    if let Some(raw) = &hc.raw_json {
        return raw.clone();
    }
    let mut rows = String::from("[");
    for (idx, h) in hc.harnesses.iter().enumerate() {
        if idx > 0 {
            rows.push(',');
        }
        let _ = write!(
            rows,
            "{{\"elapsed_ms\":{},\"mode\":\"{}\",\"package\":\"{}\",\"selector\":\"{}\",\"target_kind\":\"{}\",\"target_name\":\"{}\",\"variant\":\"{}\"}}",
            h.elapsed_ms,
            json_escape(&h.mode),
            json_escape(&h.package),
            json_escape(&h.selector),
            json_escape(&h.target_kind),
            json_escape(&h.target_name),
            json_escape(&h.variant),
        );
    }
    rows.push(']');
    format!(
        "{{\"evidence\":{{}},\"fallback_ms\":{},\"harnesses\":{},\"version\":{}}}",
        hc.fallback_ms, rows, hc.version
    )
}

#[must_use]
pub(crate) fn render_support_execution_contract_json(
    selected_support: &[String],
    summary: &SupportPartitionSummary,
) -> String {
    let mut expanded = String::from("{");
    for (idx, p) in selected_support.iter().enumerate() {
        if idx > 0 {
            expanded.push(',');
        }
        let _ = write!(expanded, "\"{}\":[]", json_escape(p));
    }
    expanded.push('}');

    let mut wasm_checks = String::from("{");
    let mut first = true;
    for p in selected_support {
        if let Some(sets) = summary.wasm_compile_checks.get(p) {
            if !first {
                wasm_checks.push(',');
            }
            first = false;
            let mut outer = String::from("[");
            for (i, inner) in sets.iter().enumerate() {
                if i > 0 {
                    outer.push(',');
                }
                outer.push_str(&compact_json_str_slice(inner));
            }
            outer.push(']');
            let _ = write!(wasm_checks, "\"{}\":{}", json_escape(p), outer);
        }
    }
    wasm_checks.push('}');

    let mut complete_feats = BTreeMap::new();
    for p in selected_support {
        complete_feats.insert(
            p.clone(),
            summary
                .complete_features
                .get(p)
                .cloned()
                .unwrap_or_default(),
        );
    }

    format!(
        "{{\"complete_features_by_profile\":{},\"expanded_targets_by_profile\":{},\"host_profiles\":{},\"image_profiles\":{},\"partitions\":{{\"custody\":{},\"other\":{}}},\"selected_profiles\":{},\"version\":1,\"wasm_compile_checks\":{}}}",
        render_compact_str_vec_map(&complete_feats),
        expanded,
        compact_json_str_slice(&summary.host_profiles),
        compact_json_str_slice(&summary.image_profiles),
        compact_json_str_slice(&summary.custody_profiles),
        compact_json_str_slice(&summary.other_profiles),
        compact_json_str_slice(selected_support),
        wasm_checks,
    )
}

#[must_use]
pub(crate) fn render_risk_targets_json(targets: &[&RiskTargetProjectionSpec]) -> String {
    let mut out = String::from("[");
    for (idx, t) in targets.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"cases\":{},\"default_features\":{},\"features\":{},\"package\":\"{}\",\"target_kind\":\"{}\",\"target_name\":\"{}\"}}",
            compact_json_str_slice(&t.cases),
            t.default_features,
            compact_json_str_slice(&t.features),
            json_escape(&t.package),
            json_escape(&t.target_kind),
            json_escape(&t.target_name),
        );
    }
    out.push(']');
    out
}

#[must_use]
pub(crate) fn render_postgres_contract_json(pg: &PostgresProjectionSpec) -> String {
    format!(
        "{{\"case\":\"{}\",\"group\":\"{}\",\"module\":\"{}\",\"proof_refs\":{},\"required\":{},\"runner\":\"{}\",\"server_version_num\":{},\"source\":\"{}\",\"target\":{{\"default_features\":true,\"features\":[],\"package\":\"{}\",\"target_kind\":\"{}\",\"target_name\":\"{}\"}},\"version\":{}}}",
        json_escape(&pg.case),
        json_escape(&pg.group),
        json_escape(&pg.module),
        compact_json_str_slice(&pg.proof_refs),
        pg.required,
        json_escape(&pg.runner),
        pg.server_version_num,
        json_escape(&pg.source),
        json_escape(&pg.target_package),
        json_escape(&pg.target_kind),
        json_escape(&pg.target_name),
        pg.version,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_formal_suites_and_shards(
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
pub(crate) fn compute_fleet_health_subcontracts(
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

pub(crate) fn compute_python_control_plan(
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

pub(crate) fn compute_command_center_package(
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

pub(crate) fn build_reasons(scope: &str, affected: &[String], defer_formal: bool) -> Vec<String> {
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
