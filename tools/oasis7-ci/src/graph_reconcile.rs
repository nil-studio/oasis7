//! Monotonic architectural ring (`L0..L3`), DAG acyclicity, capability-forbidden closure
//! verifier (`oasis7-ci check-graph`), and `policy_sha`-anchored anti-self-downgrade obligation
//! reconciler (`oasis7-ci reconcile`).

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::graph_reconcile_model::{
    BaselineGraphSnapshot, NormalizedWorkspaceGraph, PackageCapabilitySpec,
};

pub use crate::graph_reconcile_cli::{cmd_check_graph, cmd_reconcile};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViolationKind {
    DependencyCycle,
    RingInversion,
    ForbiddenTransitiveCapability,
    UnretiredPackageDeleted,
    SelfDowngradeRingEscalation,
    SelfDowngradeCapability,
    SelfDowngradeForbiddenCapability,
    SelfDowngradeRequiredLane,
    BaselineSplitFromMutated,
    InvalidSplitParent,
    SplitLineageRingEscalation,
    SplitLineageMissingForbiddenCapability,
    SplitLineageMissingRequiredLane,
    UnlabeledSplitObligationShedding,
    UnrecognizedNewPackageLane,
    NewPackageEmptyObligations,
}

impl ViolationKind {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DependencyCycle => "dependency_cycle",
            Self::RingInversion => "ring_inversion",
            Self::ForbiddenTransitiveCapability => "forbidden_transitive_capability",
            Self::UnretiredPackageDeleted => "unretired_package_deleted",
            Self::SelfDowngradeRingEscalation => "self_downgrade_ring_escalation",
            Self::SelfDowngradeCapability => "self_downgrade_capability",
            Self::SelfDowngradeForbiddenCapability => "self_downgrade_forbidden_capability",
            Self::SelfDowngradeRequiredLane => "self_downgrade_required_lane",
            Self::BaselineSplitFromMutated => "baseline_split_from_mutated",
            Self::InvalidSplitParent => "invalid_split_parent",
            Self::SplitLineageRingEscalation => "split_lineage_ring_escalation",
            Self::SplitLineageMissingForbiddenCapability => {
                "split_lineage_missing_forbidden_capability"
            }
            Self::SplitLineageMissingRequiredLane => "split_lineage_missing_required_lane",
            Self::UnlabeledSplitObligationShedding => "unlabeled_split_obligation_shedding",
            Self::UnrecognizedNewPackageLane => "unrecognized_new_package_lane",
            Self::NewPackageEmptyObligations => "new_package_empty_obligations",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphReconcileViolation {
    pub kind: ViolationKind,
    pub package: String,
    pub witness_chain: Vec<String>,
    pub detail: String,
}

fn push_violation(
    violations: &mut Vec<GraphReconcileViolation>,
    kind: ViolationKind,
    package: &str,
    witness_chain: Vec<String>,
    detail: String,
) {
    violations.push(GraphReconcileViolation {
        kind,
        package: package.to_string(),
        witness_chain,
        detail,
    });
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckGraphReport {
    pub passed: bool,
    pub package_count: usize,
    pub migrated_count: usize,
    pub legacy_count: usize,
    pub graph_sha256: String,
    pub violations: Vec<GraphReconcileViolation>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReconcileReport {
    pub passed: bool,
    pub package_count: usize,
    pub migrated_count: usize,
    pub legacy_count: usize,
    pub split_packages: Vec<String>,
    pub violations: Vec<GraphReconcileViolation>,
    pub graph_sha256: String,
}

/// Validates workspace DAG acyclicity, `L0..L3` ring monotonicity, and transitive capability
/// prohibition closures across all normalized workspace packages.
#[must_use]
pub fn verify_workspace_graph(graph: &NormalizedWorkspaceGraph) -> CheckGraphReport {
    let mut violations = Vec::new();
    detect_dependency_cycles(graph, &mut violations);
    verify_ring_monotonicity(graph, &mut violations);
    verify_forbidden_capability_closures(graph, &mut violations);

    CheckGraphReport {
        passed: violations.is_empty(),
        package_count: graph.packages.len(),
        migrated_count: graph.migrated_count,
        legacy_count: graph.legacy_count,
        graph_sha256: graph.graph_sha256.clone(),
        violations,
    }
}

fn detect_dependency_cycles(
    graph: &NormalizedWorkspaceGraph,
    violations: &mut Vec<GraphReconcileViolation>,
) {
    let mut colors: BTreeMap<&str, u8> = BTreeMap::new();
    let mut stack: Vec<&str> = Vec::new();
    let mut seen_cycles: BTreeSet<Vec<String>> = BTreeSet::new();

    for start_pkg in graph.packages.keys() {
        if !colors.contains_key(start_pkg.as_str()) {
            dfs_cycle_walk(
                start_pkg.as_str(),
                graph,
                &mut colors,
                &mut stack,
                &mut seen_cycles,
                violations,
            );
        }
    }
}

fn dfs_cycle_walk<'a>(
    node: &'a str,
    graph: &'a NormalizedWorkspaceGraph,
    colors: &mut BTreeMap<&'a str, u8>,
    stack: &mut Vec<&'a str>,
    seen_cycles: &mut BTreeSet<Vec<String>>,
    violations: &mut Vec<GraphReconcileViolation>,
) {
    colors.insert(node, 1);
    stack.push(node);

    if let Some(pkg) = graph.packages.get(node) {
        for dep in &pkg.normal_build_deps {
            let dep_str = dep.as_str();
            match colors.get(dep_str).copied() {
                None => dfs_cycle_walk(dep_str, graph, colors, stack, seen_cycles, violations),
                Some(1) => {
                    if let Some(pos) = stack.iter().position(|&item| item == dep_str) {
                        let cycle_chain = canonicalize_cycle_path(&stack[pos..]);
                        if seen_cycles.insert(cycle_chain.clone()) {
                            let anchor = cycle_chain[0].clone();
                            let formatted = cycle_chain.join(" -> ");
                            push_violation(
                                violations,
                                ViolationKind::DependencyCycle,
                                &anchor,
                                cycle_chain,
                                format!("dependency cycle detected: {formatted}"),
                            );
                        }
                    }
                }
                _ => {}
            }
        }
    }

    stack.pop();
    colors.insert(node, 2);
}

fn canonicalize_cycle_path(ring_slice: &[&str]) -> Vec<String> {
    let mut min_idx = 0usize;
    for (idx, item) in ring_slice.iter().enumerate().skip(1) {
        if *item < ring_slice[min_idx] {
            min_idx = idx;
        }
    }
    let mut rotated = Vec::with_capacity(ring_slice.len() + 1);
    for offset in 0..ring_slice.len() {
        rotated.push(ring_slice[(min_idx + offset) % ring_slice.len()].to_string());
    }
    rotated.push(rotated[0].clone());
    rotated
}

fn verify_ring_monotonicity(
    graph: &NormalizedWorkspaceGraph,
    violations: &mut Vec<GraphReconcileViolation>,
) {
    for pkg_a in graph.packages.values() {
        for dep_b_name in &pkg_a.normal_build_deps {
            let Some(pkg_b) = graph.packages.get(dep_b_name) else {
                continue;
            };
            if pkg_a.ring < pkg_b.ring {
                push_violation(
                    violations,
                    ViolationKind::RingInversion,
                    &pkg_a.name,
                    vec![pkg_a.name.clone(), pkg_b.name.clone()],
                    format!(
                        "L0-L3 ring monotonicity violation on edge {}({}) -> {}({}): lower ring {} must not depend on higher ring {}",
                        pkg_a.name,
                        pkg_a.ring.as_str(),
                        pkg_b.name,
                        pkg_b.ring.as_str(),
                        pkg_a.ring.as_str(),
                        pkg_b.ring.as_str()
                    ),
                );
            }
        }
    }
}

fn verify_forbidden_capability_closures(
    graph: &NormalizedWorkspaceGraph,
    violations: &mut Vec<GraphReconcileViolation>,
) {
    for origin in graph.packages.values() {
        if origin.forbidden_transitive_capabilities.is_empty() {
            continue;
        }

        let mut parent_map: BTreeMap<&str, Option<&str>> = BTreeMap::new();
        let mut queue: VecDeque<&str> = VecDeque::new();
        parent_map.insert(origin.name.as_str(), None);
        queue.push_back(origin.name.as_str());

        while let Some(curr_name) = queue.pop_front() {
            let Some(curr_pkg) = graph.packages.get(curr_name) else {
                continue;
            };

            for forbidden_cap in &origin.forbidden_transitive_capabilities {
                if curr_pkg.capabilities.contains(forbidden_cap) {
                    let witness_chain = reconstruct_bfs_witness(curr_name, &parent_map);
                    let chain_text = witness_chain.join(" -> ");
                    push_violation(
                        violations,
                        ViolationKind::ForbiddenTransitiveCapability,
                        &origin.name,
                        witness_chain,
                        format!(
                            "forbidden transitive capability '{forbidden_cap}' reachable from {}({}) via witness chain {chain_text}",
                            origin.name,
                            origin.ring.as_str()
                        ),
                    );
                }
            }

            for next_dep in &curr_pkg.normal_build_deps {
                if !parent_map.contains_key(next_dep.as_str()) {
                    parent_map.insert(next_dep.as_str(), Some(curr_name));
                    queue.push_back(next_dep.as_str());
                }
            }
        }
    }
}

fn reconstruct_bfs_witness(target: &str, parent_map: &BTreeMap<&str, Option<&str>>) -> Vec<String> {
    let mut rev_path = vec![target.to_string()];
    let mut cursor = target;
    while let Some(Some(prev)) = parent_map.get(cursor) {
        rev_path.push((*prev).to_string());
        cursor = prev;
    }
    rev_path.reverse();
    rev_path
}

/// Reconciles a candidate normalized workspace graph against a trusted `policy_sha` baseline
/// snapshot, enforcing `check-graph` invariants, anti-self-downgrade of existing obligations
/// (including declared capabilities), and 1-PR compliant package split lineage inheritance.
#[must_use]
pub fn reconcile_against_baseline(
    baseline: &BaselineGraphSnapshot,
    candidate: &NormalizedWorkspaceGraph,
) -> ReconcileReport {
    let mut violations = verify_workspace_graph(candidate).violations;

    for (base_pkg_name, base_spec) in &baseline.packages {
        let Some(cand_pkg) = candidate.packages.get(base_pkg_name) else {
            if !baseline.retired_packages.contains(base_pkg_name) {
                push_violation(
                    &mut violations,
                    ViolationKind::UnretiredPackageDeleted,
                    base_pkg_name,
                    Vec::new(),
                    format!(
                        "unretired baseline package '{base_pkg_name}' was deleted without an explicit retirement permit in trusted policy_sha baseline (retired_packages)"
                    ),
                );
            }
            continue;
        };

        let permit = baseline.downgrade_permits.get(base_pkg_name);

        if cand_pkg.ring > base_spec.ring && !permit.is_some_and(|p| p.allow_ring_escalation) {
            push_violation(
                &mut violations,
                ViolationKind::SelfDowngradeRingEscalation,
                base_pkg_name,
                Vec::new(),
                format!(
                    "self-downgrade of architectural ring for package '{base_pkg_name}': candidate weakened ring from {} to {} without trusted policy_sha permit",
                    base_spec.ring.as_str(),
                    cand_pkg.ring.as_str()
                ),
            );
        }

        for cap in &base_spec.capabilities {
            let permitted = permit.is_some_and(|p| p.allowed_dropped_capabilities.contains(cap));
            if !cand_pkg.capabilities.contains(cap) && !permitted {
                push_violation(
                    &mut violations,
                    ViolationKind::SelfDowngradeCapability,
                    base_pkg_name,
                    Vec::new(),
                    format!(
                        "self-downgrade of declared capabilities for package '{base_pkg_name}': candidate erased capability '{cap}' anchored in trusted policy_sha baseline"
                    ),
                );
            }
        }

        for cap in &base_spec.forbidden_transitive_capabilities {
            let permitted =
                permit.is_some_and(|p| p.allowed_dropped_forbidden_capabilities.contains(cap));
            if !cand_pkg.forbidden_transitive_capabilities.contains(cap) && !permitted {
                push_violation(
                    &mut violations,
                    ViolationKind::SelfDowngradeForbiddenCapability,
                    base_pkg_name,
                    Vec::new(),
                    format!(
                        "self-downgrade of forbidden_transitive_capabilities for package '{base_pkg_name}': candidate dropped '{cap}' anchored in trusted policy_sha baseline"
                    ),
                );
            }
        }

        for lane in &base_spec.required_lanes {
            let permitted = permit.is_some_and(|p| p.allowed_dropped_lanes.contains(lane));
            if !cand_pkg.required_lanes.contains(lane) && !permitted {
                push_violation(
                    &mut violations,
                    ViolationKind::SelfDowngradeRequiredLane,
                    base_pkg_name,
                    Vec::new(),
                    format!(
                        "self-downgrade of required obligation for package '{base_pkg_name}': candidate dropped required verification lane '{lane}' anchored in trusted policy_sha baseline"
                    ),
                );
            }
        }

        if cand_pkg.split_from != base_spec.split_from && cand_pkg.split_from.is_some() {
            push_violation(
                &mut violations,
                ViolationKind::BaselineSplitFromMutated,
                base_pkg_name,
                Vec::new(),
                format!(
                    "already-baselined package '{base_pkg_name}' cannot add or mutate split_from (baseline={:?}, candidate={:?})",
                    base_spec.split_from, cand_pkg.split_from
                ),
            );
        }

        check_unlabeled_new_child_shedding(
            base_pkg_name,
            base_spec,
            baseline,
            candidate,
            &mut violations,
        );
    }

    let recognized_lanes = collect_recognized_baseline_lanes(baseline);
    let mut split_packages = Vec::new();

    for (cand_name, cand_pkg) in &candidate.packages {
        if baseline.packages.contains_key(cand_name) {
            continue;
        }
        if cand_pkg.required_lanes.is_empty() {
            push_violation(
                &mut violations,
                ViolationKind::NewPackageEmptyObligations,
                cand_name,
                Vec::new(),
                format!("new package '{cand_name}' must declare at least one required lane"),
            );
        }
        if !baseline.packages.is_empty() {
            for lane in &cand_pkg.required_lanes {
                if !recognized_lanes.contains(lane.as_str()) {
                    push_violation(
                        &mut violations,
                        ViolationKind::UnrecognizedNewPackageLane,
                        cand_name,
                        Vec::new(),
                        format!(
                            "new package '{cand_name}' declares unrecognized required lane '{lane}' not anchored in trusted policy_sha baseline"
                        ),
                    );
                }
            }
        }

        let Some(parent_name) = &cand_pkg.split_from else {
            continue;
        };
        split_packages.push(cand_name.clone());
        let Some(parent_base) = baseline.packages.get(parent_name) else {
            push_violation(
                &mut violations,
                ViolationKind::InvalidSplitParent,
                cand_name,
                vec![parent_name.clone(), cand_name.clone()],
                format!(
                    "split package '{cand_name}' declares split_from = '{parent_name}', which does not exist in trusted policy_sha baseline"
                ),
            );
            continue;
        };

        if cand_pkg.ring > parent_base.ring {
            push_violation(
                &mut violations,
                ViolationKind::SplitLineageRingEscalation,
                cand_name,
                vec![parent_name.clone(), cand_name.clone()],
                format!(
                    "split package '{cand_name}' (split_from = '{parent_name}') declared ring {} weaker than baseline parent ring {}",
                    cand_pkg.ring.as_str(),
                    parent_base.ring.as_str()
                ),
            );
        }
        for cap in &parent_base.forbidden_transitive_capabilities {
            if !cand_pkg.forbidden_transitive_capabilities.contains(cap) {
                push_violation(
                    &mut violations,
                    ViolationKind::SplitLineageMissingForbiddenCapability,
                    cand_name,
                    vec![parent_name.clone(), cand_name.clone()],
                    format!(
                        "split package '{cand_name}' (split_from = '{parent_name}') shed parent forbidden_transitive_capabilities entry '{cap}'"
                    ),
                );
            }
        }
        for lane in &parent_base.required_lanes {
            if !cand_pkg.required_lanes.contains(lane) {
                push_violation(
                    &mut violations,
                    ViolationKind::SplitLineageMissingRequiredLane,
                    cand_name,
                    vec![parent_name.clone(), cand_name.clone()],
                    format!(
                        "split package '{cand_name}' (split_from = '{parent_name}') shed parent required verification lane '{lane}'"
                    ),
                );
            }
        }
    }

    ReconcileReport {
        passed: violations.is_empty(),
        package_count: candidate.packages.len(),
        migrated_count: candidate.migrated_count,
        legacy_count: candidate.legacy_count,
        split_packages,
        violations,
        graph_sha256: candidate.graph_sha256.clone(),
    }
}

fn collect_recognized_baseline_lanes(baseline: &BaselineGraphSnapshot) -> BTreeSet<&str> {
    let mut set: BTreeSet<&str> = baseline
        .allowed_new_lanes
        .iter()
        .map(String::as_str)
        .collect();
    for spec in baseline.packages.values() {
        for lane in &spec.required_lanes {
            set.insert(lane.as_str());
        }
    }
    set
}

fn check_unlabeled_new_child_shedding(
    base_pkg_name: &str,
    base_spec: &PackageCapabilitySpec,
    baseline: &BaselineGraphSnapshot,
    candidate: &NormalizedWorkspaceGraph,
    violations: &mut Vec<GraphReconcileViolation>,
) {
    let Some(cand_parent) = candidate.packages.get(base_pkg_name) else {
        return;
    };
    let mut parent_map: BTreeMap<&str, Option<&str>> = BTreeMap::new();
    let mut queue: VecDeque<&str> = VecDeque::new();
    parent_map.insert(base_pkg_name, None);

    for dep in &cand_parent.normal_build_deps {
        if !baseline.packages.contains_key(dep)
            && candidate
                .packages
                .get(dep)
                .is_some_and(|p| p.split_from.is_none())
        {
            parent_map.insert(dep.as_str(), Some(base_pkg_name));
            queue.push_back(dep.as_str());
        }
    }

    while let Some(new_dep_name) = queue.pop_front() {
        let Some(new_pkg) = candidate.packages.get(new_dep_name) else {
            continue;
        };
        let witness = reconstruct_bfs_witness(new_dep_name, &parent_map);
        for cap in &base_spec.forbidden_transitive_capabilities {
            if !new_pkg.forbidden_transitive_capabilities.contains(cap) {
                push_violation(
                    violations,
                    ViolationKind::UnlabeledSplitObligationShedding,
                    new_dep_name,
                    witness.clone(),
                    format!(
                        "existing baseline package '{base_pkg_name}' depends on unlabeled new package '{new_dep_name}' (omitted split_from) which omits parent forbidden capability '{cap}'"
                    ),
                );
            }
        }
        for lane in &base_spec.required_lanes {
            if !new_pkg.required_lanes.contains(lane) {
                push_violation(
                    violations,
                    ViolationKind::UnlabeledSplitObligationShedding,
                    new_dep_name,
                    witness.clone(),
                    format!(
                        "existing baseline package '{base_pkg_name}' depends on unlabeled new package '{new_dep_name}' (omitted split_from) which omits parent required lane '{lane}'"
                    ),
                );
            }
        }
        for next_dep in &new_pkg.normal_build_deps {
            if !parent_map.contains_key(next_dep.as_str())
                && !baseline.packages.contains_key(next_dep)
                && candidate
                    .packages
                    .get(next_dep)
                    .is_some_and(|p| p.split_from.is_none())
            {
                parent_map.insert(next_dep.as_str(), Some(new_dep_name));
                queue.push_back(next_dep.as_str());
            }
        }
    }
}
