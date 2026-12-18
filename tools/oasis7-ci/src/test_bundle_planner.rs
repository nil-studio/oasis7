//! Deterministic partition placement (v1 and v2 cost-aware LPT), suite/shard filtering,
//! complete case-coverage verification, and runnable CLI entry projection.

use std::collections::{BTreeMap, BTreeSet};

use crate::execute_lane_partitions::validate_ordinary_harness_costs;
use crate::json_lite::JsonValue;
use crate::sha256::sha256_hex;
use crate::test_bundle_partition::{
    BinaryRecord, EntrySelector, ParsedBundle, RawExecutionItem, RunnableTestEntry,
    TestBundlePolicy, base_ordinary_items, expand_isolated_cases, item_resolved_cases,
    resolve_effective_plan, resolve_native_partitions,
};

type CostKey = (String, String, String, String, String, String);

struct HarnessCostTable {
    fallback_ms: i64,
    rows: BTreeMap<CostKey, i64>,
}

fn load_cost_table(
    plan: Option<&BTreeMap<String, JsonValue>>,
    policy: &TestBundlePolicy,
) -> Result<Option<HarnessCostTable>, String> {
    let Some(raw) = policy.harness_costs_override.as_ref().or_else(|| plan.and_then(|p| p.get("ordinary_harness_costs"))) else {
        return Ok(None);
    };
    validate_ordinary_harness_costs(raw)?;
    let obj = raw.as_object().ok_or("invalid ordinary_harness_costs")?;
    let fallback_ms = obj.get("fallback_ms").and_then(JsonValue::as_int).unwrap_or(1000);
    let mut rows = BTreeMap::new();
    if let Some(arr) = obj.get("harnesses").and_then(JsonValue::as_array) {
        for r in arr.iter().filter_map(JsonValue::as_object) {
            if let (Some(pkg), Some(kind), Some(tname), Some(var), Some(mode), Some(sel), Some(ms)) = (
                r.get("package").and_then(JsonValue::as_str),
                r.get("target_kind").and_then(JsonValue::as_str),
                r.get("target_name").and_then(JsonValue::as_str),
                r.get("variant").and_then(JsonValue::as_str),
                r.get("mode").and_then(JsonValue::as_str),
                r.get("selector").and_then(JsonValue::as_str),
                r.get("elapsed_ms").and_then(JsonValue::as_int),
            ) {
                rows.insert((pkg.to_string(), kind.to_string(), tname.to_string(), var.to_string(), mode.to_string(), sel.to_string()), ms);
            }
        }
    }
    Ok(Some(HarnessCostTable { fallback_ms, rows }))
}

fn candidate_cost_variants(variant: &str) -> Vec<&str> {
    if variant.starts_with("required-full") {
        vec![variant, "required-full", "required"]
    } else if variant.starts_with("required-fast") {
        vec![variant, "required"]
    } else {
        vec![variant]
    }
}

fn lookup_item_cost(item: &RawExecutionItem, bin: &BinaryRecord, costs: &HarnessCostTable) -> Option<i64> {
    let (mode, sel) = match &item.selector {
        EntrySelector::Batch { .. } => ("batch", ""),
        EntrySelector::Filter { pattern, .. } => ("filter", pattern.as_str()),
        EntrySelector::Exact { case_name, .. } => ("exact", case_name.as_str()),
    };
    let kind = bin.kind_joined();
    for cvar in candidate_cost_variants(&bin.variant) {
        let key = (bin.package.clone(), kind.clone(), bin.target.clone(), cvar.to_string(), mode.to_string(), sel.to_string());
        if let Some(&ms) = costs.rows.get(&key) {
            return Some(ms);
        }
    }
    None
}

pub struct PartitionAssignment {
    pub owners: Vec<String>,
    pub version: i64,
    pub buckets: BTreeMap<String, Vec<RawExecutionItem>>,
}

pub fn compute_ordinary_partition_assignment(
    bundle: &ParsedBundle,
    plan_override: Option<&BTreeMap<String, JsonValue>>,
    policy: &TestBundlePolicy,
) -> Result<PartitionAssignment, String> {
    let plan = resolve_effective_plan(bundle, plan_override)?;
    let owners = resolve_native_partitions(plan, policy)?;
    let version = plan.and_then(|p| p.get("ordinary_artifact_partition_version")).and_then(JsonValue::as_int).unwrap_or(2);
    if version != 1 && version != 2 {
        return Err(format!("unsupported ordinary_artifact_partition_version: {version}"));
    }
    let base_items = base_ordinary_items(bundle, plan)?;
    if base_items.is_empty() {
        return Err("ordinary bundle has 0 runnable execution items".to_string());
    }
    let buckets = if version == 1 {
        partition_v1(bundle, &base_items, &owners, policy)?
    } else {
        partition_v2(bundle, &base_items, &owners, plan, policy)?
    };
    verify_complete_case_coverage(bundle, &base_items, &buckets)?;
    Ok(PartitionAssignment { owners, version, buckets })
}

fn partition_v1(
    bundle: &ParsedBundle,
    base_items: &[RawExecutionItem],
    owners: &[String],
    policy: &TestBundlePolicy,
) -> Result<BTreeMap<String, Vec<RawExecutionItem>>, String> {
    let mut buckets: BTreeMap<String, Vec<RawExecutionItem>> = owners.iter().map(|o| (o.clone(), Vec::new())).collect();
    let mut sorted = base_items.to_vec();
    sorted.sort_by(|a, b| {
        let af = if let EntrySelector::Filter { pattern, .. } = &a.selector { pattern.as_str() } else { "" };
        let bf = if let EntrySelector::Filter { pattern, .. } = &b.selector { pattern.as_str() } else { "" };
        (&a.binary, af).cmp(&(&b.binary, bf))
    });
    let has_std_v1 = ["runtime", "component-libs", "integrations-0", "integrations-1"].iter().all(|k| buckets.contains_key(*k));
    let mut int_idx = 0usize;
    for item in sorted {
        let bin = bundle.binaries.get(&item.binary).ok_or_else(|| format!("missing binary '{}'", item.binary))?;
        let owner = if has_std_v1 {
            if matches!(item.selector, EntrySelector::Batch { .. }) && bin.target_kind == ["lib"] {
                if policy.matches_primary_runtime(bin) { "runtime".to_string() } else { "component-libs".to_string() }
            } else {
                let name = format!("integrations-{}", int_idx % 2);
                int_idx += 1;
                name
            }
        } else {
            let name = owners[int_idx % owners.len()].clone();
            int_idx += 1;
            name
        };
        buckets.get_mut(&owner).ok_or_else(|| format!("unknown v1 partition owner '{owner}'"))?.push(item);
    }
    Ok(buckets)
}

fn partition_v2(
    bundle: &ParsedBundle,
    base_items: &[RawExecutionItem],
    owners: &[String],
    plan: Option<&BTreeMap<String, JsonValue>>,
    policy: &TestBundlePolicy,
) -> Result<BTreeMap<String, Vec<RawExecutionItem>>, String> {
    let universal = plan.and_then(|p| p.get("ordinary_universal_sharding_version")).and_then(JsonValue::as_int) == Some(1);
    let expanded = expand_isolated_cases(base_items.to_vec(), bundle, &policy.exclusive_cases, true)?;
    let costs = load_cost_table(plan, policy)?;

    let mut splittable_pkgs = policy.splittable_packages.clone();
    if universal
        && let Some(aliases) = plan
            .and_then(|p| p.get("ordinary_execution_contract"))
            .and_then(JsonValue::as_object)
            .and_then(|c| c.get("logical_harness_aliases"))
            .and_then(JsonValue::as_object)
    {
        splittable_pkgs.extend(aliases.keys().cloned());
    }

    let mut split_indices = Vec::new();
    for (idx, item) in expanded.iter().enumerate() {
        if matches!(item.selector, EntrySelector::Batch { .. }) {
            let bin = &bundle.binaries[&item.binary];
            if policy.matches_primary_runtime(bin) && item_resolved_cases(item, bin)?.len() >= owners.len() {
                split_indices.push(idx);
            }
        }
    }
    if universal {
        for (idx, item) in expanded.iter().enumerate() {
            if !split_indices.contains(&idx) && matches!(item.selector, EntrySelector::Batch { .. }) {
                let bin = &bundle.binaries[&item.binary];
                if splittable_pkgs.contains(&bin.package)
                    && bin.target_kind == ["lib"]
                    && bin.variant == "required"
                    && item_resolved_cases(item, bin)?.len() >= owners.len()
                {
                    split_indices.push(idx);
                }
            }
        }
    }
    if split_indices.is_empty() && expanded.len() < owners.len() {
        let mut best: Option<(usize, usize, String)> = None;
        for (idx, item) in expanded.iter().enumerate() {
            if matches!(item.selector, EntrySelector::Batch { .. }) {
                let count = item_resolved_cases(item, &bundle.binaries[&item.binary])?.len();
                if count >= owners.len() && best.as_ref().is_none_or(|(_, bc, bb)| (count, &item.binary) > (*bc, bb)) {
                    best = Some((idx, count, item.binary.clone()));
                }
            }
        }
        if let Some((idx, _, _)) = best {
            split_indices.push(idx);
        }
    }

    let mut host_targets = policy.host_docker_targets.clone();
    if let Some(arr) = plan.and_then(|p| p.get("ordinary_host_docker_targets")).and_then(JsonValue::as_array) {
        for o in arr.iter().filter_map(JsonValue::as_object) {
            if let (Some(p), Some(k), Some(n)) = (
                o.get("package").and_then(JsonValue::as_str),
                o.get("target_kind").and_then(JsonValue::as_str),
                o.get("target_name").and_then(JsonValue::as_str),
            ) {
                host_targets.insert((p.to_string(), k.to_string(), n.to_string()));
            }
        }
    }
    let pinned_owner = resolve_pinned_owner(plan, owners);
    let split_set: BTreeSet<usize> = split_indices.iter().copied().collect();

    let mut weighted_rem = Vec::new();
    for (idx, it) in expanded.iter().enumerate() {
        if !split_set.contains(&idx) {
            let bin = &bundle.binaries[&it.binary];
            let w = match costs {
                Some(ref ct) => lookup_item_cost(it, bin, ct).unwrap_or(ct.fallback_ms),
                None => i64::try_from(item_resolved_cases(it, bin)?.len()).unwrap_or(1),
            };
            weighted_rem.push((w, it.clone()));
        }
    }
    weighted_rem.sort_by(|(wa, a), (wb, b)| {
        let (af, an) = selector_sort_fields(&a.selector);
        let (bf, bn) = selector_sort_fields(&b.selector);
        wb.cmp(wa).then_with(|| (&a.binary, af, an).cmp(&(&b.binary, bf, bn)))
    });

    let mut buckets: BTreeMap<String, Vec<RawExecutionItem>> = owners.iter().map(|o| (o.clone(), Vec::new())).collect();
    let mut loads: BTreeMap<String, i64> = owners.iter().map(|o| (o.clone(), 0)).collect();
    let (mut pinned_items, mut lpt_items) = (Vec::new(), Vec::new());

    for (w, mut it) in weighted_rem {
        let bin = &bundle.binaries[&it.binary];
        if costs.is_some() {
            it.estimated_ms = Some(w);
        }
        if !host_targets.is_empty() && host_targets.contains(&(bin.package.clone(), bin.kind_joined(), bin.target.clone())) {
            *loads.get_mut(&pinned_owner).unwrap() += w;
            pinned_items.push(it);
        } else {
            lpt_items.push((w, it));
        }
    }

    for &s_idx in &split_indices {
        let s_item = &expanded[s_idx];
        split_batch_across_owners(s_item, &bundle.binaries[&s_item.binary], owners, universal, costs.as_ref(), &mut buckets, &mut loads)?;
    }

    let sliced_counts: BTreeMap<String, usize> = buckets.iter().map(|(k, v)| (k.clone(), v.len())).collect();
    buckets.get_mut(&pinned_owner).unwrap().extend(pinned_items);

    for (w, it) in lpt_items {
        let floor = owners.iter().map(|o| loads[o]).min().unwrap_or(0);
        let tied: Vec<&String> = if costs.is_some() {
            owners.iter().filter(|o| loads[*o] - floor < 1000).collect()
        } else {
            Vec::new()
        };
        let target_owner = if !tied.is_empty() {
            tied.into_iter().min_by_key(|o| (buckets[*o].len() - sliced_counts[*o], loads[*o], (*o).as_str())).unwrap().clone()
        } else {
            owners.iter().min_by_key(|o| (loads[*o], (*o).as_str())).unwrap().clone()
        };
        buckets.get_mut(&target_owner).unwrap().push(it);
        *loads.get_mut(&target_owner).unwrap() += w;
    }

    if !policy.allow_empty_partitions && owners.iter().any(|o| buckets[o].is_empty()) {
        return Err("targeted ordinary partitions must each execute at least one test item".to_string());
    }
    Ok(buckets)
}

fn resolve_pinned_owner(plan: Option<&BTreeMap<String, JsonValue>>, owners: &[String]) -> String {
    if let Some(arr) = plan
        .and_then(|p| p.get("ordinary_execution_contract"))
        .and_then(JsonValue::as_object)
        .and_then(|c| c.get("host_docker_partitions"))
        .and_then(JsonValue::as_array)
    {
        for s in arr.iter().filter_map(JsonValue::as_str) {
            if owners.iter().any(|o| o == s) {
                return s.to_string();
            }
        }
    }
    if owners.iter().any(|o| o == "native-0") { "native-0".to_string() } else { owners[0].clone() }
}

fn split_batch_across_owners(
    split_item: &RawExecutionItem,
    bin: &BinaryRecord,
    eligible: &[String],
    universal: bool,
    costs: Option<&HarnessCostTable>,
    buckets: &mut BTreeMap<String, Vec<RawExecutionItem>>,
    loads: &mut BTreeMap<String, i64>,
) -> Result<(), String> {
    let EntrySelector::Batch { ref skip, ref skip_exact, .. } = split_item.selector else {
        return Err("split target must be a batch item".to_string());
    };
    let entry_cases = item_resolved_cases(split_item, bin)?;
    if entry_cases.len() < eligible.len() {
        return Err(format!("cannot split '{}' ({} cases) across {} partitions", bin.logical_name, entry_cases.len(), eligible.len()));
    }
    let mut ordered: Vec<String> = entry_cases.iter().cloned().collect();
    ordered.sort_by(|a, b| (sha256_hex(a.as_bytes()), a).cmp(&(sha256_hex(b.as_bytes()), b)));

    let mut owner_lists: BTreeMap<String, Vec<String>> = eligible.iter().map(|o| (o.clone(), Vec::new())).collect();
    for (idx, case_name) in ordered.iter().enumerate() {
        owner_lists.get_mut(&eligible[idx % eligible.len()]).unwrap().push(case_name.clone());
    }

    let total_batch_ms = costs.and_then(|ct| lookup_item_cost(split_item, bin, ct)).unwrap_or(0);
    let sub_batch = universal && entry_cases.len() >= 2 * eligible.len();

    for owner in eligible {
        let names = &owner_lists[owner];
        let shard_est = if costs.is_some() {
            (total_batch_ms * i64::try_from(names.len()).unwrap_or(1)) / i64::try_from(entry_cases.len()).unwrap_or(1).max(1)
        } else {
            i64::try_from(names.len()).unwrap_or(1)
        };
        *loads.get_mut(owner).unwrap() += shard_est;

        let slices: Vec<(Option<String>, Vec<String>, Option<i64>)> = if sub_batch && names.len() >= 2 {
            let (mut h0, mut h1) = (Vec::new(), Vec::new());
            for (i, c) in names.iter().enumerate() {
                if i % 2 == 0 { h0.push(c.clone()); } else { h1.push(c.clone()); }
            }
            vec![
                (Some(format!("{}[0/2]", split_item.binary)), h0, costs.map(|_| shard_est / 2)),
                (Some(format!("{}[1/2]", split_item.binary)), h1, costs.map(|_| shard_est - shard_est / 2)),
            ]
        } else {
            vec![(None, names.clone(), costs.map(|_| shard_est))]
        };

        for (label, keep, est) in slices {
            let keep_set: BTreeSet<&str> = keep.iter().map(String::as_str).collect();
            let mut merged_skip: BTreeSet<String> = skip_exact.iter().cloned().collect();
            merged_skip.extend(entry_cases.iter().filter(|c| !keep_set.contains(c.as_str())).cloned());
            buckets.get_mut(owner).unwrap().push(RawExecutionItem {
                suite: split_item.suite.clone(),
                binary: split_item.binary.clone(),
                selector: EntrySelector::Batch { skip: skip.clone(), skip_exact: merged_skip.into_iter().collect(), batch_label: label },
                exclusive: false,
                estimated_ms: est,
            });
        }
    }
    Ok(())
}

fn selector_sort_fields(sel: &EntrySelector) -> (&str, &str) {
    match sel {
        EntrySelector::Batch { .. } => ("", ""),
        EntrySelector::Filter { pattern, .. } => (pattern.as_str(), ""),
        EntrySelector::Exact { case_name, .. } => ("", case_name.as_str()),
    }
}

pub fn verify_complete_case_coverage(
    bundle: &ParsedBundle,
    parent_items: &[RawExecutionItem],
    buckets: &BTreeMap<String, Vec<RawExecutionItem>>,
) -> Result<(), String> {
    let mut expected = BTreeSet::new();
    for item in parent_items {
        let bin = bundle.binaries.get(&item.binary).ok_or_else(|| format!("missing binary '{}'", item.binary))?;
        for c in item_resolved_cases(item, bin)? {
            expected.insert((item.binary.clone(), c));
        }
    }
    let mut actual = BTreeSet::new();
    for items in buckets.values() {
        for item in items {
            let bin = bundle.binaries.get(&item.binary).ok_or_else(|| format!("missing binary '{}'", item.binary))?;
            for c in item_resolved_cases(item, bin)? {
                let pair = (item.binary.clone(), c);
                if !actual.insert(pair.clone()) {
                    return Err(format!("duplicate case ownership across partitions: '{}::{}'", pair.0, pair.1));
                }
            }
        }
    }
    if actual != expected {
        return Err("partitioned items do not cover the complete runnable case inventory".to_string());
    }
    Ok(())
}

pub fn filter_bundle_entries(
    bundle: &ParsedBundle,
    plan_override: Option<&BTreeMap<String, JsonValue>>,
    policy: &TestBundlePolicy,
    partition: Option<&str>,
    shard: Option<&str>,
    suite: Option<&str>,
) -> Result<Vec<RunnableTestEntry>, String> {
    if partition.is_some() && shard.is_some() {
        return Err("cannot combine --partition and --shard".to_string());
    }
    let plan = resolve_effective_plan(bundle, plan_override)?;
    let raw_items = if let Some(part_name) = partition {
        let assignment = compute_ordinary_partition_assignment(bundle, plan_override, policy)?;
        let mut items = assignment.buckets.get(part_name).cloned().ok_or_else(|| format!("unknown partition '{part_name}'"))?;
        if assignment.version == 1 {
            items = expand_isolated_cases(items, bundle, &policy.exclusive_cases, true)?;
        }
        if part_name.starts_with("native-") && !policy.slow_cases.is_empty() {
            items = expand_isolated_cases(items, bundle, &policy.slow_cases, false)?;
        }
        items
    } else if let Some(shard_name) = shard {
        resolve_shard_items(bundle, plan, policy, shard_name)?
    } else {
        let target_suite = suite.unwrap_or(if bundle.scope == "ordinary" { "ordinary" } else { bundle.scope.as_str() });
        let has_explicit = bundle.raw.get("suites").and_then(JsonValue::as_object).is_some_and(|s| s.contains_key(target_suite));
        if target_suite == "ordinary" && !has_explicit {
            expand_isolated_cases(base_ordinary_items(bundle, plan)?, bundle, &policy.exclusive_cases, true)?
        } else {
            resolve_named_suite_items(bundle, target_suite)?
        }
    };

    if raw_items.is_empty() {
        return Err("selected filter-entries slice resolved to 0 runnable test entries".to_string());
    }
    project_to_runnable_entries(bundle, plan, policy, raw_items, partition, shard)
}

fn resolve_named_suite_items(bundle: &ParsedBundle, suite_name: &str) -> Result<Vec<RawExecutionItem>, String> {
    let suites = bundle.raw.get("suites").and_then(JsonValue::as_object).ok_or("bundle manifest missing suites object")?;
    let arr = suites.get(suite_name).and_then(JsonValue::as_array).ok_or_else(|| format!("unknown suite '{suite_name}'"))?;
    parse_manifest_suite_array(arr, suite_name, bundle)
}

fn resolve_shard_items(
    bundle: &ParsedBundle,
    plan: Option<&BTreeMap<String, JsonValue>>,
    policy: &TestBundlePolicy,
    shard_name: &str,
) -> Result<Vec<RawExecutionItem>, String> {
    let selected_suites: Option<BTreeSet<String>> = plan
        .and_then(|p| p.get("formal_suites"))
        .and_then(JsonValue::as_array)
        .map(|arr| arr.iter().filter_map(JsonValue::as_str).map(str::to_string).collect());
    let suites = bundle.raw.get("suites").and_then(JsonValue::as_object).ok_or("bundle manifest missing suites object")?;

    let mut items = Vec::new();
    if let Some(mapped) = policy.shard_suites.get(shard_name) {
        for sname in mapped {
            if selected_suites.as_ref().is_none_or(|sel| sel.contains(sname))
                && let Some(arr) = suites.get(sname).and_then(JsonValue::as_array)
            {
                items.extend(parse_manifest_suite_array(arr, sname, bundle)?);
            }
        }
    } else {
        for (sname, sval) in suites {
            if selected_suites.as_ref().is_none_or(|sel| sel.contains(sname))
                && let Some(arr) = sval.as_array()
            {
                let filtered: Vec<JsonValue> = arr
                    .iter()
                    .filter(|v| v.as_object().and_then(|o| o.get("shard")).and_then(JsonValue::as_str) == Some(shard_name))
                    .cloned()
                    .collect();
                if !filtered.is_empty() {
                    items.extend(parse_manifest_suite_array(&filtered, sname, bundle)?);
                }
            }
        }
    }
    Ok(items)
}

fn parse_manifest_suite_array(arr: &[JsonValue], suite_name: &str, bundle: &ParsedBundle) -> Result<Vec<RawExecutionItem>, String> {
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let o = item.as_object().ok_or_else(|| format!("suite '{suite_name}' entry must be an object"))?;
        let bin_name = o.get("binary").and_then(JsonValue::as_str).ok_or_else(|| format!("suite '{suite_name}' entry missing binary"))?;
        let bin = bundle.binaries.get(bin_name).ok_or_else(|| format!("suite '{suite_name}' references missing binary '{bin_name}'"))?;
        let selector = if o.get("batch").and_then(JsonValue::as_bool) == Some(true) {
            EntrySelector::Batch {
                skip: extract_str_vec(o.get("skip")),
                skip_exact: extract_str_vec(o.get("skip_exact")),
                batch_label: None,
            }
        } else if let Some(flt) = o.get("filter").and_then(JsonValue::as_str) {
            let cnt = o
                .get("count")
                .and_then(JsonValue::as_int)
                .and_then(|n| usize::try_from(n).ok())
                .unwrap_or_else(|| bin.active_tests().iter().filter(|c| c.contains(flt)).count());
            EntrySelector::Filter { pattern: flt.to_string(), count: cnt }
        } else {
            let cname = o.get("name").and_then(JsonValue::as_str).ok_or_else(|| format!("suite '{suite_name}' entry missing case name"))?;
            EntrySelector::Exact {
                case_name: cname.to_string(),
                ignored: o.get("ignored").and_then(JsonValue::as_bool).unwrap_or(false),
            }
        };
        out.push(RawExecutionItem {
            suite: suite_name.to_string(),
            binary: bin_name.to_string(),
            selector,
            exclusive: o.get("exclusive").and_then(JsonValue::as_bool).unwrap_or(false),
            estimated_ms: o.get("estimated_ms").and_then(JsonValue::as_int),
        });
    }
    Ok(out)
}

fn extract_str_vec(val: Option<&JsonValue>) -> Vec<String> {
    val.and_then(JsonValue::as_array)
        .map(|a| a.iter().filter_map(JsonValue::as_str).map(str::to_string).collect())
        .unwrap_or_default()
}

fn project_to_runnable_entries(
    bundle: &ParsedBundle,
    plan: Option<&BTreeMap<String, JsonValue>>,
    policy: &TestBundlePolicy,
    raw_items: Vec<RawExecutionItem>,
    partition: Option<&str>,
    shard: Option<&str>,
) -> Result<Vec<RunnableTestEntry>, String> {
    let profile_env = plan.and_then(|p| p.get("execution_profile")).and_then(JsonValue::as_str).filter(|s| !s.is_empty());
    let universal = plan.and_then(|p| p.get("ordinary_universal_sharding_version")).and_then(JsonValue::as_int) == Some(1);

    let mut entries = Vec::with_capacity(raw_items.len());
    for item in raw_items {
        let bin = bundle.binaries.get(&item.binary).ok_or_else(|| format!("missing binary '{}'", item.binary))?;
        let expected_count = Some(item_resolved_cases(&item, bin)?.len());

        let (name, mode, mut args, is_slow) = match &item.selector {
            EntrySelector::Batch { skip, skip_exact, batch_label } => {
                let excluded: BTreeSet<&str> = skip.iter().chain(skip_exact.iter()).map(String::as_str).collect();
                let mut a = Vec::new();
                if !excluded.is_empty() {
                    a.push("--exact".to_string());
                    for ex in excluded {
                        a.push("--skip".to_string());
                        a.push(ex.to_string());
                    }
                }
                (batch_label.clone().unwrap_or_else(|| item.binary.clone()), "batch".to_string(), a, false)
            }
            EntrySelector::Filter { pattern, .. } => (pattern.clone(), "filter".to_string(), vec![pattern.clone()], false),
            EntrySelector::Exact { case_name, ignored } => {
                let mut a = vec!["--exact".to_string(), case_name.clone()];
                if *ignored {
                    a.push("--ignored".to_string());
                }
                let slow = !*ignored && bin.target_kind == ["lib"] && policy.slow_cases.get(&bin.package).is_some_and(|s| s.contains(case_name));
                (case_name.clone(), "exact".to_string(), a, slow)
            }
        };

        if item.suite != "ordinary" {
            args.push("--test-threads=1".to_string());
            args.push("--nocapture".to_string());
        } else if item.exclusive {
            args.push("--test-threads=1".to_string());
        }

        let timeout_seconds = if is_slow {
            policy.slow_timeout_seconds
        } else if item.suite != "ordinary" || shard.is_some() {
            policy.formal_timeout_seconds
        } else {
            policy.default_timeout_seconds
        };

        let mut env = BTreeMap::new();
        if item.suite == "ordinary"
            && shard.is_none()
            && let Some(prof) = profile_env
        {
            env.insert("OASIS7_CI_PROFILE".to_string(), prof.to_string());
        }
        let sort_est = if is_slow {
            Some(item.estimated_ms.unwrap_or(0).max(policy.slow_scheduling_floor_ms))
        } else {
            item.estimated_ms
        };

        entries.push(RunnableTestEntry {
            suite: item.suite,
            name,
            binary: item.binary,
            binary_path: bin.path.clone(),
            args,
            cwd: bin.cwd.clone(),
            expected_count,
            exclusive: item.exclusive,
            timeout_seconds,
            estimated_ms: sort_est,
            mode,
            partition: partition.map(str::to_string),
            shard: shard.map(str::to_string),
            env,
        });
    }

    if partition.is_some() && universal {
        entries.sort_by(|a, b| {
            a.exclusive
                .cmp(&b.exclusive)
                .then_with(|| b.estimated_ms.unwrap_or(0).cmp(&a.estimated_ms.unwrap_or(0)))
                .then_with(|| b.expected_count.unwrap_or(0).cmp(&a.expected_count.unwrap_or(0)))
                .then_with(|| a.name.cmp(&b.name))
        });
    }
    Ok(entries)
}
