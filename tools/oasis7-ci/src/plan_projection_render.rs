//! Compact deterministic JSON & GitHub output renderers for `oasis7-ci plan` projection.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::plan_projection::SupportPartitionSummary;
use crate::plan_projection_model::{
    HarnessCostsProjectionSpec, PackageProjectionMeta, PostgresProjectionSpec,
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
