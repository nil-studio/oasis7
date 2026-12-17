//! Phase 3b / Wave 1a `oasis7-ci plan` & `oasis7-ci cache-identity` unified module.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;

pub use crate::cache_identity::*;
pub use crate::compile_dedup::*;
use crate::plan_projection::{build_selection_projection, cleanup_rejected_projection_files};
pub use crate::plan_schema::*;
use crate::plan_schema::{
    apply_flag_overrides, emit_cli_err, json_str_slice, opt_json_str, resolve_forward_host_docker,
    try_collect_flag_override, usage_err,
};
use crate::sha256::json_escape;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanResult {
    pub sample_id: String,
    pub status: String,
    pub rejected: bool,
    pub rejection_reason: Option<String>,
    pub authority_mode: String,
    pub active_cutover: bool,
    pub scope: String,
    pub full_reason: Option<String>,
    pub ordinary_execution: String,
    pub candidate_container_eligible: bool,
    pub cold_cache_safe: bool,
    pub zero_yaml_drift: bool,
    pub test_policy_changed: bool,
    pub selected_groups: Vec<String>,
    pub selected_packages: Vec<String>,
    pub affected_packages: Vec<String>,
    pub required_wasm_packages: Vec<String>,
    pub workspace_support_profiles: Vec<String>,
    pub workspace_support_host_profiles: Vec<String>,
    pub host_docker_targets: Vec<String>,
    pub host_docker_partitions: Vec<String>,
    pub required_host_docker_wasm_fixtures: Vec<String>,
    pub linux_gui_packages: Vec<String>,
    pub windows_qualification_packages: Vec<String>,
    pub explicit_obligations: Vec<String>,
    pub lane_placements: Vec<LanePlacement>,
    pub dedup: CompileDedupResult,
    pub cache_identities: Vec<DerivedCacheIdentity>,
    pub rollout_flags: Phase3bRolloutFlags,
}

impl PlanResult {
    #[must_use]
    pub fn to_strict_replay_v1_json(&self) -> String {
        let evidence_rows = self.replay_evidence_json_rows();
        let cache_rows: Vec<String> = self
            .cache_identities
            .iter()
            .map(DerivedCacheIdentity::to_json_object)
            .collect();
        let status_v1 = if self.rejected { "error" } else { &self.status };
        let fail_field = match &self.rejection_reason {
            Some(r) if status_v1 != "ok" => {
                format!(",\n  \"failure_reason\": \"{}\"", json_escape(r))
            }
            _ => String::new(),
        };
        format!(
            "{{\n  \"schema_version\": 1,\n  \"carrier_kind\": \"rust-cli-v1\",\n  \"engine_version\": \"{}\",\n  \"sample_id\": \"{}\",\n  \"status\": \"{}\",\n  \"scope\": \"{}\",\n  \"groups\": {},\n  \"ordinary_execution\": \"{}\",\n  \"selected_packages\": {},\n  \"host_docker_targets\": {},\n  \"compile_unit_evidence\": [{}],\n  \"cache_identities\": [{}]{}\n}}\n",
            json_escape(crate::VERSION),
            json_escape(&self.sample_id),
            json_escape(status_v1),
            json_escape(&self.scope),
            json_str_slice(&self.selected_groups),
            json_escape(&self.ordinary_execution),
            json_str_slice(&self.selected_packages),
            json_str_slice(&self.host_docker_targets),
            evidence_rows.join(", "),
            cache_rows.join(", "),
            fail_field,
        )
    }

    #[must_use]
    pub fn to_json(&self) -> String {
        let placements: Vec<String> = self
            .lane_placements
            .iter()
            .map(LanePlacement::to_json_object)
            .collect();
        let checks: Vec<String> = self
            .dedup
            .checks
            .iter()
            .map(PlannedInvocationCheck::to_json_object)
            .collect();
        let receipts: Vec<String> = self
            .dedup
            .receipts
            .iter()
            .map(DedupReceipt::to_json_object)
            .collect();
        let evidence = self.replay_evidence_json_rows();
        let caches: Vec<String> = self
            .cache_identities
            .iter()
            .map(DerivedCacheIdentity::to_json_object)
            .collect();
        let groups_json = json_str_slice(&self.selected_groups);
        let obligations_json = format!(
            "{{\"explicit_obligations\": {}, \"linux_gui_packages\": {}, \"required_wasm_packages\": {}, \"windows_qualification_packages\": {}, \"workspace_support_profiles\": {}}}",
            json_str_slice(&self.explicit_obligations),
            json_str_slice(&self.linux_gui_packages),
            json_str_slice(&self.required_wasm_packages),
            json_str_slice(&self.windows_qualification_packages),
            json_str_slice(&self.workspace_support_profiles),
        );
        let fields = [
            "  \"schema_version\": 1".to_string(),
            "  \"carrier_kind\": \"rust-cli-v1\"".to_string(),
            format!("  \"engine_version\": \"{}\"", json_escape(crate::VERSION)),
            format!("  \"sample_id\": \"{}\"", json_escape(&self.sample_id)),
            format!("  \"status\": \"{}\"", json_escape(&self.status)),
            format!("  \"rejected\": {}", self.rejected),
            format!(
                "  \"rejection_reason\": {}",
                opt_json_str(self.rejection_reason.as_deref())
            ),
            format!(
                "  \"authority_mode\": \"{}\"",
                json_escape(&self.authority_mode)
            ),
            format!("  \"active_cutover\": {}", self.active_cutover),
            format!("  \"scope\": \"{}\"", json_escape(&self.scope)),
            format!(
                "  \"full_reason\": {}",
                opt_json_str(self.full_reason.as_deref())
            ),
            format!("  \"groups\": {groups_json}"),
            format!("  \"selected_groups\": {groups_json}"),
            format!(
                "  \"selected_packages\": {}",
                json_str_slice(&self.selected_packages)
            ),
            format!(
                "  \"affected_packages\": {}",
                json_str_slice(&self.affected_packages)
            ),
            format!(
                "  \"required_wasm_packages\": {}",
                json_str_slice(&self.required_wasm_packages)
            ),
            format!(
                "  \"workspace_support_profiles\": {}",
                json_str_slice(&self.workspace_support_profiles)
            ),
            format!(
                "  \"workspace_support_host_profiles\": {}",
                json_str_slice(&self.workspace_support_host_profiles)
            ),
            format!(
                "  \"ordinary_execution\": \"{}\"",
                json_escape(&self.ordinary_execution)
            ),
            format!(
                "  \"candidate_container_eligible\": {}",
                self.candidate_container_eligible
            ),
            format!(
                "  \"host_docker_targets\": {}",
                json_str_slice(&self.host_docker_targets)
            ),
            format!(
                "  \"host_docker_partitions\": {}",
                json_str_slice(&self.host_docker_partitions)
            ),
            format!(
                "  \"required_host_docker_wasm_fixtures\": {}",
                json_str_slice(&self.required_host_docker_wasm_fixtures)
            ),
            format!("  \"cold_cache_safe\": {}", self.cold_cache_safe),
            format!("  \"zero_yaml_drift\": {}", self.zero_yaml_drift),
            format!("  \"test_policy_changed\": {}", self.test_policy_changed),
            format!("  \"obligations\": {obligations_json}"),
            format!("  \"lane_placements\": [{}]", placements.join(", ")),
            format!("  \"compile_checks\": [{}]", checks.join(", ")),
            format!("  \"compile_unit_evidence\": [{}]", evidence.join(", ")),
            format!("  \"cache_identities\": [{}]", caches.join(", ")),
            format!("  \"deduped_count\": {}", self.dedup.deduped_count),
            format!(
                "  \"retained_compile_check_count\": {}",
                self.dedup.retained_count
            ),
            format!("  \"dedup_receipts\": [{}]", receipts.join(", ")),
            format!(
                "  \"rollout_flags\": {}",
                self.rollout_flags.to_json_object()
            ),
        ];
        format!("{{\n{}\n}}\n", fields.join(",\n"))
    }

    fn replay_evidence_json_rows(&self) -> Vec<String> {
        self.dedup
            .checks
            .iter()
            .filter_map(|chk| {
                let ev = chk.evidence.as_ref()?;
                ev.validated_identity()?;
                Some(ev.to_replay_contract_json(chk.satisfied_by.as_deref()))
            })
            .collect()
    }
}

pub fn execute_plan(
    req: &PlanRequest,
    override_flags: Option<Phase3bRolloutFlags>,
) -> Result<PlanResult, String> {
    let flags = override_flags.unwrap_or(req.flags);
    let authority_mode = if flags.enable_rust_planner {
        "rust-authoritative".to_string()
    } else {
        "shadow-advisory".to_string()
    };
    let ordinary_execution = if flags.enable_inline_container_cache {
        "prebuilt-container".to_string()
    } else {
        "baseline-inline".to_string()
    };

    let pkg_map: BTreeMap<&str, &PackagePlanSpec> =
        req.packages.iter().map(|p| (p.name.as_str(), p)).collect();

    if req.routing.enforce_ring_hierarchy {
        for pkg in &req.packages {
            for dep_name in &pkg.deps {
                if let Some(dep_pkg) = pkg_map.get(dep_name.as_str())
                    && dep_pkg.ring > pkg.ring
                {
                    return Ok(rejected_plan(
                        req,
                        flags,
                        authority_mode,
                        ordinary_execution,
                        format!(
                            "ring hierarchy violation: L{} package '{}' depends on higher-ring L{} package '{}'",
                            pkg.ring, pkg.name, dep_pkg.ring, dep_pkg.name
                        ),
                    ));
                }
            }
        }
    }
    if !req.policy_violations.is_empty() {
        return Ok(rejected_plan(
            req,
            flags,
            authority_mode,
            ordinary_execution,
            req.policy_violations.join("; "),
        ));
    }

    let mut escalate_full: Option<String> = None;
    let mut direct_pkgs = BTreeSet::new();
    let mut route_groups = BTreeSet::new();
    let mut saw_docs = false;
    let mut test_policy_changed = req.test_policy_changed;

    if matches!(req.profile.as_str(), "periodic-full" | "candidate-full") {
        escalate_full = Some(format!("full_profile:{}", req.profile));
    } else {
        for path in &req.changed_files {
            if req
                .routing
                .global_full_trigger_globs
                .iter()
                .any(|g| glob_matches(g, path))
            {
                if escalate_full.is_none() {
                    escalate_full = Some(format!("global_trigger:{path}"));
                }
                continue;
            }
            if req.routing.member_manifest_escalates_full && path.ends_with("/Cargo.toml") {
                test_policy_changed = true;
                if escalate_full.is_none() {
                    escalate_full = Some(format!("member_manifest_full:{path}"));
                }
                continue;
            }
            let mut matched = false;
            if let Some(best_pkg) = req
                .packages
                .iter()
                .filter(|p| path_under_prefix(path, &p.path_prefix))
                .max_by_key(|p| p.path_prefix.len())
            {
                direct_pkgs.insert(best_pkg.name.clone());
                if path.ends_with("/Cargo.toml") {
                    test_policy_changed = true;
                }
                matched = true;
            }
            for vp in &req.vendor_patches {
                if path_under_prefix(path, &vp.path_prefix) {
                    matched = true;
                    let unknown_direct = vp
                        .direct_consumers
                        .iter()
                        .any(|c| !pkg_map.contains_key(c.as_str()));
                    let mut vp_pkgs: BTreeSet<String> = vp
                        .direct_consumers
                        .iter()
                        .filter(|c| pkg_map.contains_key(c.as_str()))
                        .cloned()
                        .collect();
                    for p in &req.packages {
                        if p.deps.iter().any(|d| d == &vp.crate_name) {
                            vp_pkgs.insert(p.name.clone());
                        }
                    }
                    if unknown_direct || (vp_pkgs.is_empty() && vp.groups.is_empty()) {
                        if escalate_full.is_none() {
                            escalate_full =
                                Some(format!("vendor_patch_missing_consumer_closure:{path}"));
                        }
                    } else {
                        direct_pkgs.extend(vp_pkgs);
                        route_groups.extend(vp.groups.iter().cloned());
                    }
                }
            }
            for rule in &req.route_rules {
                if rule.globs.iter().any(|g| glob_matches(g, path)) {
                    matched = true;
                    if rule
                        .packages
                        .iter()
                        .any(|p| !pkg_map.contains_key(p.as_str()))
                    {
                        if escalate_full.is_none() {
                            escalate_full = Some(format!("route_rule_unknown_package:{path}"));
                        }
                    } else {
                        route_groups.extend(rule.groups.iter().cloned());
                        direct_pkgs.extend(rule.packages.iter().cloned());
                        test_policy_changed |= rule.test_policy;
                    }
                }
            }
            if !matched && req.routing.docs_globs.iter().any(|g| glob_matches(g, path)) {
                saw_docs = true;
                matched = true;
            }
            if !matched
                && req
                    .routing
                    .ignored_globs
                    .iter()
                    .any(|g| glob_matches(g, path))
            {
                matched = true;
            }
            if !matched && escalate_full.is_none() {
                escalate_full = Some(format!("unknown_or_unregistered_path:{path}"));
            }
        }
    }

    let (scope, full_reason, affected_set, mut group_set) = if let Some(reason) = escalate_full {
        let all_pkgs: BTreeSet<String> = req.packages.iter().map(|p| p.name.clone()).collect();
        let mut groups: BTreeSet<String> = req.routing.baseline_groups.iter().cloned().collect();
        groups.extend(req.routing.all_full_groups.iter().cloned());
        if !all_pkgs.is_empty() {
            groups.extend(req.routing.rust_selected_groups.iter().cloned());
        }
        groups.extend(route_groups);
        ("full".to_string(), Some(reason), all_pkgs, groups)
    } else if direct_pkgs.is_empty() && route_groups.is_empty() {
        let mut groups: BTreeSet<String> = req.routing.baseline_groups.iter().cloned().collect();
        if saw_docs {
            groups.extend(req.routing.docs_groups.iter().cloned());
        }
        ("targeted".to_string(), None, BTreeSet::new(), groups)
    } else {
        let affected = compute_reverse_dep_closure(&req.packages, &direct_pkgs);
        let mut groups: BTreeSet<String> = req.routing.baseline_groups.iter().cloned().collect();
        groups.extend(route_groups);
        if !affected.is_empty() {
            groups.extend(req.routing.rust_selected_groups.iter().cloned());
        }
        ("targeted".to_string(), None, affected, groups)
    };

    let mut selected_pkgs = BTreeSet::new();
    let mut wasm_pkgs = BTreeSet::new();
    let mut support_profiles = BTreeSet::new();
    let mut support_host_profiles = BTreeSet::new();
    let mut hd_targets = BTreeSet::new();
    let mut hd_partitions = BTreeSet::new();
    let mut hd_fixtures = BTreeSet::new();
    let mut gui_pkgs = BTreeSet::new();
    let mut win_pkgs = BTreeSet::new();
    let mut explicit_obs = BTreeSet::new();
    let mut placements = Vec::new();

    for pkg in affected_set
        .iter()
        .filter_map(|n| pkg_map.get(n.as_str()).copied())
    {
        group_set.extend(pkg.groups.iter().cloned());
        explicit_obs.extend(pkg.required_obligations.iter().cloned());
        if pkg.ordinary_package {
            selected_pkgs.insert(pkg.name.clone());
        }
        if let Some(sp) = &pkg.support_profile {
            support_profiles.insert(sp.clone());
            group_set.insert("workspace_support".to_string());
            if pkg.support_requires_host {
                support_host_profiles.insert(sp.clone());
            }
        }
        if pkg.required_wasm {
            wasm_pkgs.insert(pkg.name.clone());
        }
        if pkg.needs_linux_gui_libs {
            gui_pkgs.insert(pkg.name.clone());
        }
        if pkg.needs_windows_qualification {
            win_pkgs.insert(pkg.name.clone());
            placements.push(LanePlacement {
                package_name: pkg.name.clone(),
                target_kind: "lib".to_string(),
                target_name: pkg.name.clone(),
                lane: "windows-qualification".to_string(),
                execution_plane: "windows-host".to_string(),
                container_mode: "windows-native".to_string(),
                container_user: None,
                docker_socket_allowed: false,
                needs_linux_gui_libs: false,
                isolated_features: Vec::new(),
                reason: "needs_windows_qualification=true".to_string(),
            });
        }

        let (eff_needs_hd, inherited_fixtures, inherited_partitions) =
            resolve_forward_host_docker(pkg, &pkg_map);
        let (iso_plane, iso_cmode, iso_cuser, iso_sock) = if eff_needs_hd {
            let raw_targets = if pkg.host_docker_targets.is_empty() {
                vec![format!("{}:test:host_docker", pkg.name)]
            } else {
                pkg.host_docker_targets.clone()
            };
            for raw_t in raw_targets {
                let (tk, tn, canon_id) = normalize_host_docker_target(&pkg.name, &raw_t);
                hd_targets.insert(canon_id);
                placements.push(LanePlacement {
                    package_name: pkg.name.clone(),
                    target_kind: tk,
                    target_name: tn,
                    lane: "host-docker".to_string(),
                    execution_plane: "host-docker".to_string(),
                    container_mode: "host".to_string(),
                    container_user: None,
                    docker_socket_allowed: true,
                    needs_linux_gui_libs: pkg.needs_linux_gui_libs,
                    isolated_features: Vec::new(),
                    reason: "needs_host_docker=true (#8818/#8664 host-docker lane ratchet)"
                        .to_string(),
                });
            }
            if inherited_partitions.is_empty() {
                hd_partitions.insert("host-docker".to_string());
            } else {
                hd_partitions.extend(inherited_partitions);
            }
            hd_fixtures.extend(inherited_fixtures);
            ("host-docker", "host", None, true)
        } else {
            let (lane, plane, cmode, cuser) = if flags.enable_inline_container_cache {
                (
                    if pkg.needs_linux_gui_libs {
                        "linux-gui-container"
                    } else {
                        "linux-rust-container"
                    },
                    "container",
                    "prebuilt-container",
                    Some("1001:1001".to_string()),
                )
            } else {
                (
                    if pkg.needs_linux_gui_libs {
                        "linux-gui-baseline"
                    } else {
                        "linux-rust-baseline"
                    },
                    "baseline-inline",
                    "baseline",
                    None,
                )
            };
            placements.push(LanePlacement {
                package_name: pkg.name.clone(),
                target_kind: "lib".to_string(),
                target_name: pkg.name.clone(),
                lane: lane.to_string(),
                execution_plane: plane.to_string(),
                container_mode: cmode.to_string(),
                container_user: cuser.clone(),
                docker_socket_allowed: false,
                needs_linux_gui_libs: pkg.needs_linux_gui_libs,
                isolated_features: Vec::new(),
                reason: "ordinary non-host-docker Linux Rust lane".to_string(),
            });
            (plane, cmode, cuser, false)
        };

        for feat_set in &pkg.isolated_feature_sets {
            placements.push(LanePlacement {
                package_name: pkg.name.clone(),
                target_kind: "lib".to_string(),
                target_name: pkg.name.clone(),
                lane: "isolated-feature-supplement".to_string(),
                execution_plane: iso_plane.to_string(),
                container_mode: iso_cmode.to_string(),
                container_user: iso_cuser.clone(),
                docker_socket_allowed: iso_sock,
                needs_linux_gui_libs: pkg.needs_linux_gui_libs,
                isolated_features: feat_set.clone(),
                reason: "isolated_feature_sets per-unit supplement (#8812/#8833/#8663)".to_string(),
            });
        }
    }

    verify_lane_placement_invariants(&placements)?;

    if !matches!(req.profile.as_str(), "periodic-full" | "candidate-full")
        && req.projection.formal_full_profiles_only_version == Some(1)
    {
        let formal_group = req
            .projection
            .formal
            .as_ref()
            .map(|f| f.group_name.as_str())
            .unwrap_or("formal_process");
        group_set.remove(formal_group);
    }

    let dedup = deduplicate_invocations(&req.invocation_checks, flags);
    let mut cache_identities = Vec::new();
    for fam in req.cache_policy.families.values() {
        if !fam.retired {
            let derived = resolve_cache_identity(
                &req.cache_policy,
                &fam.family_name,
                CacheRole::Writer,
                &fam.writer_job,
                None,
                None,
                &req.abi_env,
                Some(flags),
            )?;
            cache_identities.push(derived);
        }
    }

    let candidate_container_eligible = hd_targets.is_empty();
    Ok(PlanResult {
        sample_id: req.sample_id.clone(),
        status: "ok".to_string(),
        rejected: false,
        rejection_reason: None,
        authority_mode,
        active_cutover: flags.enable_rust_planner,
        scope,
        full_reason,
        ordinary_execution,
        candidate_container_eligible,
        cold_cache_safe: true,
        zero_yaml_drift: true,
        test_policy_changed,
        selected_groups: group_set.into_iter().collect(),
        selected_packages: selected_pkgs.into_iter().collect(),
        affected_packages: affected_set.into_iter().collect(),
        required_wasm_packages: wasm_pkgs.into_iter().collect(),
        workspace_support_profiles: support_profiles.into_iter().collect(),
        workspace_support_host_profiles: support_host_profiles.into_iter().collect(),
        host_docker_targets: hd_targets.into_iter().collect(),
        host_docker_partitions: hd_partitions.into_iter().collect(),
        required_host_docker_wasm_fixtures: hd_fixtures.into_iter().collect(),
        linux_gui_packages: gui_pkgs.into_iter().collect(),
        windows_qualification_packages: win_pkgs.into_iter().collect(),
        explicit_obligations: explicit_obs.into_iter().collect(),
        lane_placements: placements,
        dedup,
        cache_identities,
        rollout_flags: flags,
    })
}

fn rejected_plan(
    req: &PlanRequest,
    flags: Phase3bRolloutFlags,
    authority_mode: String,
    ordinary_execution: String,
    reason: String,
) -> PlanResult {
    PlanResult {
        sample_id: req.sample_id.clone(),
        status: "rejected".to_string(),
        rejected: true,
        rejection_reason: Some(reason),
        authority_mode,
        active_cutover: flags.enable_rust_planner,
        scope: "full".to_string(),
        full_reason: None,
        ordinary_execution,
        candidate_container_eligible: false,
        cold_cache_safe: true,
        zero_yaml_drift: true,
        test_policy_changed: req.test_policy_changed,
        selected_groups: Vec::new(),
        selected_packages: Vec::new(),
        affected_packages: Vec::new(),
        required_wasm_packages: Vec::new(),
        workspace_support_profiles: Vec::new(),
        workspace_support_host_profiles: Vec::new(),
        host_docker_targets: Vec::new(),
        host_docker_partitions: Vec::new(),
        required_host_docker_wasm_fixtures: Vec::new(),
        linux_gui_packages: Vec::new(),
        windows_qualification_packages: Vec::new(),
        explicit_obligations: Vec::new(),
        lane_placements: Vec::new(),
        dedup: CompileDedupResult {
            original_count: 0,
            retained_count: 0,
            deduped_count: 0,
            checks: Vec::new(),
            receipts: Vec::new(),
        },
        cache_identities: Vec::new(),
        rollout_flags: flags,
    }
}

fn compute_reverse_dep_closure(
    packages: &[PackagePlanSpec],
    seeds: &BTreeSet<String>,
) -> BTreeSet<String> {
    let mut rev: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for pkg in packages {
        for dep in &pkg.deps {
            rev.entry(dep.as_str()).or_default().push(pkg.name.as_str());
        }
    }
    let mut visited = seeds.clone();
    let mut queue: VecDeque<String> = seeds.iter().cloned().collect();
    while let Some(cur) = queue.pop_front() {
        if let Some(consumers) = rev.get(cur.as_str()) {
            for &consumer in consumers {
                if visited.insert(consumer.to_string()) {
                    queue.push_back(consumer.to_string());
                }
            }
        }
    }
    visited
}

pub fn cmd_plan(args: &[String]) -> i32 {
    let mut input_path: Option<PathBuf> = None;
    let mut selection_out_path: Option<PathBuf> = None;
    let mut github_out_path: Option<PathBuf> = None;
    let mut json_out = false;
    let mut projection_json_out = false;
    let mut strict_replay_v1 = false;
    let mut cli_flag_overrides: Vec<(String, bool)> = Vec::new();
    let mut i = 0;

    while i < args.len() {
        if let Some(code) = try_collect_flag_override(args, &mut i, &mut cli_flag_overrides) {
            if code != 0 {
                return code;
            }
            continue;
        }
        match args[i].as_str() {
            "--input" => match args.get(i + 1) {
                Some(v) => {
                    input_path = Some(PathBuf::from(v));
                    i += 2;
                }
                None => return usage_err("--input requires <plan_request.toml>"),
            },
            "--output-selection" => match args.get(i + 1) {
                Some(v) => {
                    selection_out_path = Some(PathBuf::from(v));
                    i += 2;
                }
                None => return usage_err("--output-selection requires <selection.json>"),
            },
            "--github-output" => match args.get(i + 1) {
                Some(v) => {
                    github_out_path = Some(PathBuf::from(v));
                    i += 2;
                }
                None => return usage_err("--github-output requires <selection-outputs.txt>"),
            },
            "--projection-json" => {
                projection_json_out = true;
                i += 1;
            }
            "--json" => {
                json_out = true;
                i += 1;
            }
            "--strict-replay-v1" => {
                strict_replay_v1 = true;
                json_out = true;
                i += 1;
            }
            "--help" | "-h" => {
                println!(
                    "Usage: oasis7-ci plan --input <plan_request.toml> [--output-selection <path>] [--github-output <path>] [--projection-json] [--json]"
                );
                return 0;
            }
            other => return usage_err(&format!("unknown argument '{other}' for plan")),
        }
    }

    let Some(path) = input_path else {
        return usage_err("plan requires --input <plan_request.toml>");
    };
    let req = match load_plan_request_from_path(&path) {
        Ok(r) => r,
        Err(e) => {
            cleanup_rejected_projection_files(
                selection_out_path.as_deref(),
                github_out_path.as_deref(),
            );
            emit_cli_err(&e, json_out);
            return 1;
        }
    };
    let mut eff_flags = req.flags;
    apply_flag_overrides(&mut eff_flags, &cli_flag_overrides);

    match execute_plan(&req, Some(eff_flags)) {
        Ok(res) => {
            let wants_projection =
                selection_out_path.is_some() || github_out_path.is_some() || projection_json_out;
            let mut rendered_projection: Option<String> = None;
            if wants_projection {
                match build_selection_projection(&req, &res) {
                    Ok(proj) => {
                        if let Err(e) = proj
                            .write_files(selection_out_path.as_deref(), github_out_path.as_deref())
                        {
                            cleanup_rejected_projection_files(
                                selection_out_path.as_deref(),
                                github_out_path.as_deref(),
                            );
                            emit_cli_err(&e, json_out);
                            return 1;
                        }
                        rendered_projection = Some(proj.selection_json);
                    }
                    Err(e) => {
                        cleanup_rejected_projection_files(
                            selection_out_path.as_deref(),
                            github_out_path.as_deref(),
                        );
                        if !json_out && !strict_replay_v1 {
                            eprintln!("{e}");
                            return 2;
                        }
                    }
                }
            }

            if strict_replay_v1 {
                print!("{}", res.to_strict_replay_v1_json());
            } else if projection_json_out {
                if let Some(p_json) = rendered_projection {
                    print!("{p_json}");
                }
            } else if json_out {
                print!("{}", res.to_json());
            } else if res.rejected {
                eprintln!(
                    "rejected: {}",
                    res.rejection_reason
                        .as_deref()
                        .unwrap_or("policy violation")
                );
            } else {
                println!(
                    "ok: scope={} groups={} packages={} deduped={}/{}",
                    res.scope,
                    res.selected_groups.len(),
                    res.selected_packages.len(),
                    res.dedup.deduped_count,
                    res.dedup.original_count
                );
            }
            if res.rejected { 1 } else { 0 }
        }
        Err(e) => {
            cleanup_rejected_projection_files(
                selection_out_path.as_deref(),
                github_out_path.as_deref(),
            );
            emit_cli_err(&e, json_out);
            1
        }
    }
}
