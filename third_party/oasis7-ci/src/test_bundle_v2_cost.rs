//! Cost-table matching, filter-prefix amortization, heavy/light LPT case splitting,
//! cumulative round-half-to-even residual sharing, and environment-placement validation
//! for v2 ordinary bundle partitioning.

use std::collections::{BTreeMap, BTreeSet};

use crate::execute_lane_partitions::validate_ordinary_harness_costs;
use crate::json_lite::JsonValue;
use crate::sha256::sha256_hex;
use crate::test_bundle_partition::{
    BinaryRecord, EntrySelector, ParsedBundle, RawExecutionItem, TestBundlePolicy,
    item_resolved_cases,
};

pub(crate) type CostKey = (String, String, String, String, String, String);

pub(crate) struct HarnessCostTable {
    pub(crate) fallback_ms: i64,
    pub(crate) rows: BTreeMap<CostKey, i64>,
}

pub(crate) fn load_cost_table(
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
                rows.insert(
                    (pkg.to_string(), kind.to_string(), tname.to_string(), var.to_string(), mode.to_string(), sel.to_string()),
                    ms,
                );
            }
        }
    }
    Ok(Some(HarnessCostTable { fallback_ms, rows }))
}

pub(crate) fn candidate_cost_variants(
    variant: &str,
    full_tier: bool,
    policy: &TestBundlePolicy,
) -> Vec<String> {
    if full_tier && variant == "required" {
        if let Some(override_list) = policy
            .cost_variant_fallbacks
            .get("required-full")
            .or_else(|| policy.cost_variant_fallbacks.get("required"))
        {
            return override_list.clone();
        }
        return vec!["required-full".to_string(), "required".to_string()];
    }
    if let Some(override_list) = policy.cost_variant_fallbacks.get(variant) {
        return override_list.clone();
    }
    if variant.starts_with("required-full") {
        vec![variant.to_string(), "required-full".to_string(), "required".to_string()]
    } else if variant.starts_with("required-fast") {
        vec![variant.to_string(), "required".to_string()]
    } else {
        vec![variant.to_string()]
    }
}

pub(crate) fn lookup_item_cost(
    item: &RawExecutionItem,
    bin: &BinaryRecord,
    costs: &HarnessCostTable,
    policy: &TestBundlePolicy,
) -> Option<i64> {
    let (mode, sel) = match &item.selector {
        EntrySelector::Batch { .. } => ("batch", ""),
        EntrySelector::Filter { pattern, .. } => ("filter", pattern.as_str()),
        EntrySelector::Exact { case_name, .. } => ("exact", case_name.as_str()),
    };
    let kind = bin.kind_joined();
    let full_tier = policy.is_full_tier_binary(bin);
    for cvar in candidate_cost_variants(&bin.variant, full_tier, policy) {
        let key = (bin.package.clone(), kind.clone(), bin.target.clone(), cvar, mode.to_string(), sel.to_string());
        if let Some(&ms) = costs.rows.get(&key) {
            return Some(ms);
        }
    }
    None
}

pub(crate) fn expand_isolated_cases_with_costs(
    items: Vec<RawExecutionItem>,
    bundle: &ParsedBundle,
    isolated_map: &BTreeMap<String, BTreeSet<String>>,
    exclusive_worker: bool,
    costs: Option<&HarnessCostTable>,
    policy: &TestBundlePolicy,
) -> Result<Vec<RawExecutionItem>, String> {
    if isolated_map.is_empty() {
        return Ok(items);
    }
    let wildcard = isolated_map.get("*");
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let bin = bundle.binaries.get(&item.binary).ok_or_else(|| format!("missing binary '{}'", item.binary))?;
        let EntrySelector::Batch { ref skip, ref skip_exact, ref batch_label } = item.selector else {
            out.push(item);
            continue;
        };
        if bin.target_kind != ["lib"] {
            out.push(item);
            continue;
        }
        let mut target_cases = BTreeSet::new();
        if let Some(pkg_cases) = isolated_map.get(&bin.package) {
            target_cases.extend(pkg_cases.iter().cloned());
        }
        if let Some(wc) = wildcard {
            target_cases.extend(wc.iter().cloned());
        }
        let active = item_resolved_cases(&item, bin)?;
        let hit: Vec<String> = active.intersection(&target_cases).cloned().collect();
        if hit.is_empty() {
            out.push(item);
            continue;
        }

        let mut estimates: BTreeMap<String, i64> = BTreeMap::new();
        let base_est = costs.and_then(|ct| item.estimated_ms.or_else(|| lookup_item_cost(&item, bin, ct, policy)));
        if let (Some(ct), Some(_)) = (costs, base_est) {
            let kind = bin.kind_joined();
            let cands = candidate_cost_variants(&bin.variant, policy.is_full_tier_binary(bin), policy);
            for cvar in cands {
                for case_name in &hit {
                    if estimates.contains_key(case_name) {
                        continue;
                    }
                    let key = (bin.package.clone(), kind.clone(), bin.target.clone(), cvar.clone(), "exact".to_string(), case_name.clone());
                    if let Some(&ms) = ct.rows.get(&key) {
                        estimates.insert(case_name.clone(), ms);
                    }
                }
            }
        }

        if active.len() > hit.len() {
            let mut new_skip: BTreeSet<String> = skip_exact.iter().cloned().collect();
            new_skip.extend(hit.iter().cloned());
            let rem_est = if !estimates.is_empty() {
                let subtracted: i64 = estimates.values().copied().sum();
                base_est.map(|e| (e - subtracted).max(0))
            } else {
                item.estimated_ms
            };
            out.push(RawExecutionItem {
                suite: item.suite.clone(),
                binary: item.binary.clone(),
                selector: EntrySelector::Batch {
                    skip: skip.clone(),
                    skip_exact: new_skip.into_iter().collect(),
                    batch_label: batch_label.clone(),
                },
                exclusive: item.exclusive,
                estimated_ms: rem_est,
            });
        }
        for case_name in hit {
            let est = estimates.get(&case_name).copied();
            out.push(RawExecutionItem {
                suite: item.suite.clone(),
                binary: item.binary.clone(),
                selector: EntrySelector::Exact { case_name, ignored: false },
                exclusive: exclusive_worker,
                estimated_ms: est,
            });
        }
    }
    Ok(out)
}

pub(crate) fn round_half_to_even_mul_div(a: i64, b: i64, denom: i64) -> i64 {
    if denom <= 0 || a <= 0 || b <= 0 {
        return 0;
    }
    let num = i128::from(a) * i128::from(b);
    let d = i128::from(denom);
    let q = num / d;
    let r = num % d;
    let two_r = r * 2;
    let rounded = if two_r > d || (two_r == d && (q & 1) == 1) { q + 1 } else { q };
    i64::try_from(rounded).unwrap_or(i64::MAX)
}

pub(crate) fn parse_environment_requirements(
    bundle: &ParsedBundle,
    plan: Option<&BTreeMap<String, JsonValue>>,
    expanded: &[RawExecutionItem],
    owners: &[String],
    policy: &TestBundlePolicy,
) -> Result<Option<BTreeMap<String, bool>>, String> {
    let Some(plan_obj) = plan else {
        return Ok(None);
    };
    let Some(raw_val) = plan_obj.get("ordinary_environment_placement") else {
        return Ok(None);
    };
    let raw = raw_val.as_object().ok_or("invalid ordinary_environment_placement contract")?;
    if raw.get("version").and_then(JsonValue::as_int) != Some(1) {
        return Err("ordinary_environment_placement.version must be 1".to_string());
    }
    let targets = raw
        .get("targets")
        .and_then(JsonValue::as_array)
        .filter(|a| !a.is_empty())
        .ok_or("ordinary_environment_placement.targets must be a non-empty array")?;

    let owners_set: BTreeSet<&str> = owners.iter().map(String::as_str).collect();
    let host_parts: BTreeSet<String> = plan_obj
        .get("ordinary_execution_contract")
        .and_then(JsonValue::as_object)
        .and_then(|c| c.get("host_docker_partitions"))
        .and_then(JsonValue::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(JsonValue::as_str)
                .filter(|s| owners_set.contains(s))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    let mut known_host = policy.host_docker_targets.clone();
    if let Some(arr) = plan_obj.get("ordinary_host_docker_targets").and_then(JsonValue::as_array) {
        for o in arr.iter().filter_map(JsonValue::as_object) {
            if let (Some(p), Some(k), Some(n)) = (
                o.get("package").and_then(JsonValue::as_str),
                o.get("target_kind").and_then(JsonValue::as_str),
                o.get("target_name").and_then(JsonValue::as_str),
            ) {
                known_host.insert((p.to_string(), k.to_string(), n.to_string()));
            }
        }
    }

    type EnvTargetKey = (String, String, String, String);
    let mut expected: BTreeMap<EnvTargetKey, (Vec<String>, bool)> = BTreeMap::new();
    for row_val in targets {
        let row = row_val.as_object().ok_or("invalid environment target classification")?;
        let (Some(pkg), Some(kind), Some(tname), Some(var), Some(req_host)) = (
            row.get("package").and_then(JsonValue::as_str).filter(|s| !s.is_empty()),
            row.get("target_kind").and_then(JsonValue::as_str).filter(|s| !s.is_empty()),
            row.get("target_name").and_then(JsonValue::as_str).filter(|s| !s.is_empty()),
            row.get("variant").and_then(JsonValue::as_str).filter(|s| !s.is_empty()),
            row.get("requires_host").and_then(JsonValue::as_bool),
        ) else {
            return Err("invalid environment target classification".to_string());
        };
        let feats_arr = row
            .get("features")
            .and_then(JsonValue::as_array)
            .ok_or("environment target classification missing features array")?;
        let mut feats = Vec::with_capacity(feats_arr.len());
        for f in feats_arr {
            let s = f.as_str().filter(|s| !s.is_empty()).ok_or("invalid feature in environment target classification")?;
            feats.push(s.to_string());
        }
        let mut sorted_unique = feats.clone();
        sorted_unique.sort();
        sorted_unique.dedup();
        if feats != sorted_unique {
            return Err("environment target classification features must be sorted and unique".to_string());
        }
        let ident = (pkg.to_string(), kind.to_string(), tname.to_string(), var.to_string());
        if expected.contains_key(&ident) {
            return Err("duplicate environment target classification".to_string());
        }
        expected.insert(ident, (feats, req_host));
    }

    let active_bins: BTreeSet<&str> = expanded.iter().map(|it| it.binary.as_str()).collect();
    let mut observed = BTreeSet::new();
    let mut requirements = BTreeMap::new();
    for bname in active_bins {
        let bin = bundle.binaries.get(bname).ok_or_else(|| format!("missing binary '{bname}'"))?;
        if bin.target_kind.len() != 1 || !bin.features_present {
            return Err("unproven Cargo environment identity".to_string());
        }
        let ident = (bin.package.clone(), bin.target_kind[0].clone(), bin.target.clone(), bin.variant.clone());
        let Some((exp_feats, req_host)) = expected.get(&ident) else {
            return Err(format!("environment classification missing target for '{bname}'"));
        };
        if observed.contains(&ident) {
            return Err(format!("duplicate active binary for environment target '{bname}'"));
        }
        let mut actual_feats = bin.features.clone();
        actual_feats.sort();
        if &actual_feats != exp_feats {
            return Err(format!("environment classification features mismatch for '{bname}'"));
        }
        if known_host.contains(&(ident.0.clone(), ident.1.clone(), ident.2.clone())) && !req_host {
            return Err(format!("environment classification contradicts registered host requirement for '{bname}'"));
        }
        observed.insert(ident);
        requirements.insert(bname.to_string(), *req_host);
    }

    let expected_keys: BTreeSet<_> = expected.keys().cloned().collect();
    if observed != expected_keys {
        return Err("incomplete environment placement inventory".to_string());
    }
    if requirements.values().any(|&v| v) && host_parts.is_empty() {
        return Err("environment placement requires host_docker_partitions".to_string());
    }
    Ok(Some(requirements))
}

pub(crate) fn environment_lanes(
    plan: Option<&BTreeMap<String, JsonValue>>,
    owners: &[String],
    requirements: Option<&BTreeMap<String, bool>>,
    bin_name: &str,
) -> Vec<String> {
    let Some(req) = requirements else {
        return owners.to_vec();
    };
    let host_parts: BTreeSet<&str> = plan
        .and_then(|p| p.get("ordinary_execution_contract"))
        .and_then(JsonValue::as_object)
        .and_then(|c| c.get("host_docker_partitions"))
        .and_then(JsonValue::as_array)
        .map(|arr| arr.iter().filter_map(JsonValue::as_str).collect())
        .unwrap_or_default();
    if req.get(bin_name).copied().unwrap_or(false) {
        owners.iter().filter(|o| host_parts.contains(o.as_str())).cloned().collect()
    } else {
        let non_host: Vec<String> = owners.iter().filter(|o| !host_parts.contains(o.as_str())).cloned().collect();
        if non_host.is_empty() { owners.to_vec() } else { non_host }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn split_batch_across_owners_v2(
    split_item: &RawExecutionItem,
    bin: &BinaryRecord,
    eligible: &[String],
    universal: bool,
    is_parent_split: bool,
    costs: Option<&HarnessCostTable>,
    policy: &TestBundlePolicy,
    buckets: &mut BTreeMap<String, Vec<RawExecutionItem>>,
    loads: &mut BTreeMap<String, i64>,
) -> Result<(), String> {
    let EntrySelector::Batch { ref skip, ref skip_exact, .. } = split_item.selector else {
        return Err("split target must be a batch item".to_string());
    };
    if eligible.is_empty() {
        return Err(format!("split target '{}' has no eligible environment lane", bin.logical_name));
    }
    let entry_cases = item_resolved_cases(split_item, bin)?;
    if entry_cases.len() < eligible.len() {
        return Err(format!(
            "cannot split '{}' ({} cases) across {} partitions",
            bin.logical_name,
            entry_cases.len(),
            eligible.len()
        ));
    }

    let mut ordered: Vec<String> = entry_cases.iter().cloned().collect();
    ordered.sort_by(|a, b| (sha256_hex(a.as_bytes()), a).cmp(&(sha256_hex(b.as_bytes()), b)));

    let full_tier = policy.is_full_tier_binary(bin);
    let cand_variants = candidate_cost_variants(&bin.variant, full_tier, policy);
    let kind = bin.kind_joined();

    let mut batch_ms = split_item.estimated_ms.unwrap_or(0);
    let mut exact_case_costs: BTreeMap<String, i64> = BTreeMap::new();
    let mut filter_map: BTreeMap<String, i64> = BTreeMap::new();

    if let Some(ct) = costs {
        if split_item.estimated_ms.is_none() {
            for cvar in &cand_variants {
                let key = (bin.package.clone(), kind.clone(), bin.target.clone(), cvar.clone(), "batch".to_string(), String::new());
                if let Some(&ms) = ct.rows.get(&key) {
                    batch_ms = ms;
                    break;
                }
            }
        }
        for cvar in cand_variants.iter().rev() {
            for ((pkg, k, tgt, var, mode, sel), &ms) in &ct.rows {
                if pkg != &bin.package || k != &kind || tgt != &bin.target || var != cvar {
                    continue;
                }
                if mode == "exact" {
                    exact_case_costs.insert(sel.clone(), ms);
                } else if mode == "filter" {
                    filter_map.insert(sel.clone(), ms);
                }
            }
        }
    }

    let mut filter_case_costs: Vec<(String, i64)> = filter_map.into_iter().collect();
    filter_case_costs.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));

    let mut matched_filters: BTreeMap<String, (String, i64)> = BTreeMap::new();
    let mut filter_counts: BTreeMap<String, i64> = BTreeMap::new();
    for case_name in &ordered {
        if exact_case_costs.contains_key(case_name) {
            continue;
        }
        for (prefix, ms) in &filter_case_costs {
            if case_name.starts_with(prefix.as_str()) {
                matched_filters.insert(case_name.clone(), (prefix.clone(), *ms));
                *filter_counts.entry(prefix.clone()).or_insert(0) += 1;
                break;
            }
        }
    }

    let mut case_weights: BTreeMap<String, i64> = BTreeMap::new();
    let mut measured_total = 0i64;
    for case_name in &ordered {
        let w = if let Some(&ms) = exact_case_costs.get(case_name) {
            ms
        } else if let Some((prefix, ms)) = matched_filters.get(case_name) {
            let cnt = filter_counts.get(prefix).copied().unwrap_or(1).max(1);
            (ms / cnt).max(1)
        } else {
            0
        };
        measured_total += w;
        case_weights.insert(case_name.clone(), w);
    }

    if !full_tier
        && let Some(slow_set) = policy.slow_cases.get(&bin.package)
    {
        for c in entry_cases.intersection(slow_set) {
            batch_ms += case_weights.get(c).copied().unwrap_or(0);
        }
    }

    let residual_total = if costs.is_some() { (batch_ms - measured_total).max(0) } else { 0 };
    let has_case_costs = case_weights.values().any(|&w| w > 0);

    let mut owner_lists: BTreeMap<String, Vec<String>> = eligible.iter().map(|o| (o.clone(), Vec::new())).collect();
    let mut owner_loads: BTreeMap<String, i64> = eligible.iter().map(|o| (o.clone(), 0)).collect();

    if has_case_costs {
        let mut heavy: Vec<&String> = ordered.iter().filter(|n| case_weights[*n] > 0).collect();
        heavy.sort_by(|a, b| {
            case_weights[*b]
                .cmp(&case_weights[*a])
                .then_with(|| sha256_hex(a.as_bytes()).cmp(&sha256_hex(b.as_bytes())))
                .then_with(|| a.cmp(b))
        });
        let light: Vec<&String> = ordered.iter().filter(|n| case_weights[*n] == 0).collect();

        for name in heavy {
            let target_owner = eligible
                .iter()
                .enumerate()
                .min_by_key(|(idx, o)| (loads[*o] + owner_loads[*o], owner_lists[*o].len(), *idx))
                .map(|(_, o)| o.clone())
                .unwrap();
            owner_lists.get_mut(&target_owner).unwrap().push(name.clone());
            *owner_loads.get_mut(&target_owner).unwrap() += case_weights[name];
        }

        let light_len = i128::try_from(light.len()).unwrap_or(0);
        let res_total_128 = i128::from(residual_total);
        let mut light_counts: BTreeMap<String, i128> = eligible.iter().map(|o| (o.clone(), 0)).collect();
        for name in light {
            let target_owner = eligible
                .iter()
                .enumerate()
                .min_by_key(|(idx, o)| {
                    let proj = i128::from(loads[*o] + owner_loads[*o]) * light_len + light_counts[*o] * res_total_128;
                    (proj, owner_lists[*o].len(), *idx)
                })
                .map(|(_, o)| o.clone())
                .unwrap();
            owner_lists.get_mut(&target_owner).unwrap().push(name.clone());
            *light_counts.get_mut(&target_owner).unwrap() += 1;
        }

        while let Some(empty_owner) = eligible.iter().find(|o| owner_lists[*o].is_empty()).cloned() {
            let donor = eligible
                .iter()
                .enumerate()
                .filter(|(_, o)| owner_lists[*o].len() > 1)
                .max_by_key(|(idx, o)| (owner_lists[*o].len(), -(loads[*o] + owner_loads[*o]), -(i64::try_from(*idx).unwrap_or(0))))
                .map(|(_, o)| o.clone())
                .ok_or_else(|| format!("cannot rebalance empty shard for '{}'", bin.logical_name))?;
            let moved = owner_lists.get_mut(&donor).unwrap().pop().unwrap();
            let mw = case_weights[&moved];
            *owner_loads.get_mut(&donor).unwrap() -= mw;
            *owner_loads.get_mut(&empty_owner).unwrap() += mw;
            owner_lists.get_mut(&empty_owner).unwrap().push(moved);
        }
    } else {
        for (idx, case_name) in ordered.iter().enumerate() {
            owner_lists.get_mut(&eligible[idx % eligible.len()]).unwrap().push(case_name.clone());
        }
    }

    let light_set: BTreeSet<&str> = ordered.iter().filter(|n| case_weights[*n] == 0).map(String::as_str).collect();
    let mut owner_residuals: BTreeMap<String, i64> = eligible.iter().map(|o| (o.clone(), 0)).collect();
    if residual_total > 0 {
        let denom = i64::try_from(if light_set.is_empty() { entry_cases.len() } else { light_set.len() }).unwrap_or(1).max(1);
        let mut cum_count = 0i64;
        let mut prev_share = 0i64;
        for owner in eligible {
            let cnt = if light_set.is_empty() {
                owner_lists[owner].len()
            } else {
                owner_lists[owner].iter().filter(|c| light_set.contains(c.as_str())).count()
            };
            cum_count += i64::try_from(cnt).unwrap_or(0);
            let next_share = round_half_to_even_mul_div(residual_total, cum_count, denom);
            owner_residuals.insert(owner.clone(), next_share - prev_share);
            prev_share = next_share;
        }
    }

    let sub_batch = universal && entry_cases.len() >= 2 * eligible.len();
    for owner in eligible {
        let names = &owner_lists[owner];
        let shard_res = owner_residuals[owner];
        let shard_est = owner_loads[owner] + shard_res;

        let slices: Vec<(Option<String>, Vec<String>, Option<i64>)> = if sub_batch && names.len() >= 2 {
            let (sub_lists, sub_loads) = if has_case_costs {
                let mut sub_heavy: Vec<&String> = names.iter().filter(|n| case_weights[*n] > 0).collect();
                sub_heavy.sort_by(|a, b| {
                    case_weights[*b]
                        .cmp(&case_weights[*a])
                        .then_with(|| sha256_hex(a.as_bytes()).cmp(&sha256_hex(b.as_bytes())))
                        .then_with(|| a.cmp(b))
                });
                let sub_light: Vec<&String> = names.iter().filter(|n| case_weights[*n] == 0).collect();
                let mut sl: [Vec<String>; 2] = [Vec::new(), Vec::new()];
                let mut ld: [i64; 2] = [0, 0];
                for name in sub_heavy {
                    let i = if (ld[0], sl[0].len(), 0usize) <= (ld[1], sl[1].len(), 1usize) { 0 } else { 1 };
                    sl[i].push(name.clone());
                    ld[i] += case_weights[name];
                }
                for name in sub_light {
                    let i = if (sl[0].len(), ld[0], 0usize) <= (sl[1].len(), ld[1], 1usize) { 0 } else { 1 };
                    sl[i].push(name.clone());
                }
                (sl, ld)
            } else {
                let mut sl: [Vec<String>; 2] = [Vec::new(), Vec::new()];
                for (i, c) in names.iter().enumerate() {
                    sl[i % 2].push(c.clone());
                }
                (sl, [0, 0])
            };
            let res0 = shard_res / 2;
            let est0 = sub_loads[0] + res0;
            let est1 = sub_loads[1] + (shard_res - res0);
            let [h0, h1] = sub_lists;
            vec![
                (Some(format!("{}[0/2]", split_item.binary)), h0, Some(est0)),
                (Some(format!("{}[1/2]", split_item.binary)), h1, Some(est1)),
            ]
        } else {
            vec![(None, names.clone(), Some(shard_est))]
        };

        for (label, keep, est) in slices {
            let keep_set: BTreeSet<&str> = keep.iter().map(String::as_str).collect();
            let mut merged_skip: BTreeSet<String> = skip_exact.iter().cloned().collect();
            merged_skip.extend(entry_cases.iter().filter(|c| !keep_set.contains(c.as_str())).cloned());
            buckets.get_mut(owner).unwrap().push(RawExecutionItem {
                suite: split_item.suite.clone(),
                binary: split_item.binary.clone(),
                selector: EntrySelector::Batch {
                    skip: skip.clone(),
                    skip_exact: merged_skip.into_iter().collect(),
                    batch_label: label,
                },
                exclusive: false,
                estimated_ms: est,
            });
        }

        if costs.is_some() {
            *loads.get_mut(owner).unwrap() += shard_est;
        } else if is_parent_split {
            *loads.get_mut(owner).unwrap() += i64::try_from(names.len()).unwrap_or(0);
        }
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default)]
mod tests {
    use super::*;
    use crate::json_lite::parse_json_strict;
    use crate::test_bundle_delivery::compute_delivery_layout;
    use crate::test_bundle_planner::{compute_ordinary_partition_assignment, filter_bundle_entries};

    fn make_bin_json(
        pkg: &str,
        tgt: &str,
        kind: &str,
        var: &str,
        ordinary: bool,
        tests: &[&str],
        features: Option<&[&str]>,
    ) -> String {
        let sha = "a".repeat(64);
        let mut sorted_tests: Vec<&str> = tests.to_vec();
        sorted_tests.sort_unstable();
        let tlist: Vec<String> = sorted_tests.iter().map(|t| format!("\"{t}\"")).collect();
        let feat_part = match features {
            Some(fs) => {
                let flist: Vec<String> = fs.iter().map(|f| format!("\"{f}\"")).collect();
                format!(", \"features\": [{}]", flist.join(", "))
            }
            None => String::new(),
        };
        format!(
            "{{\"path\": \"bin/{pkg}-{kind}-{tgt}-{var}\", \"sha256\": \"{sha}\", \"bytes\": 1024, \
             \"package\": \"{pkg}\", \"target\": \"{tgt}\", \"target_kind\": [\"{kind}\"], \
             \"variant\": \"{var}\", \"test\": true, \"ordinary\": {ordinary}, \"cwd\": \".\", \
             \"tests\": [{}], \"ignored_tests\": []{feat_part}}}",
            tlist.join(", ")
        )
    }

    fn parse_obj(s: &str) -> BTreeMap<String, JsonValue> {
        parse_json_strict(s).unwrap().as_object().unwrap().clone()
    }

    #[test]
    fn round_half_to_even_matches_python_semantics() {
        assert_eq!(round_half_to_even_mul_div(1, 1, 2), 0); // 0.5 -> 0
        assert_eq!(round_half_to_even_mul_div(3, 1, 2), 2); // 1.5 -> 2
        assert_eq!(round_half_to_even_mul_div(5, 1, 2), 2); // 2.5 -> 2
        assert_eq!(round_half_to_even_mul_div(7, 1, 2), 4); // 3.5 -> 4
        assert_eq!(round_half_to_even_mul_div(100, 1, 3), 33);
        assert_eq!(round_half_to_even_mul_div(100, 2, 3), 67);
        assert_eq!(round_half_to_even_mul_div(100, 3, 3), 100);
        // Cumulative sum always equals residual_total.
        let total = 1001i64;
        let denom = 7i64;
        let mut prev = 0i64;
        let mut sum = 0i64;
        for cum in 1..=denom {
            let next = round_half_to_even_mul_div(total, cum, denom);
            sum += next - prev;
            prev = next;
        }
        assert_eq!(sum, total);
    }

    #[test]
    fn full_tier_variant_matching_and_plan_fallback() {
        let mut policy = TestBundlePolicy::default();
        policy.full_tier_feature = Some("test_tier_full".to_string());
        policy.primary_runtime_target = Some(crate::test_bundle_partition::TargetMatchRule {
            package: "pkg_rt".to_string(),
            target: "pkg_rt".to_string(),
            target_kind: "lib".to_string(),
            variant: "required".to_string(),
        });

        let it_bins: Vec<String> = (0..6)
            .map(|i| {
                format!(
                    "\"it-{i}\": {}",
                    make_bin_json("pkg_rt", &format!("it_{i}"), "test", "required", true, &["t0"], Some(&["test_tier_required", "test_tier_full"]))
                )
            })
            .collect();
        let cost_rows: Vec<String> = (0..6)
            .flat_map(|i| {
                vec![
                    format!(
                        "{{\"package\": \"pkg_rt\", \"target_kind\": \"test\", \"target_name\": \"it_{i}\", \
                         \"variant\": \"required\", \"mode\": \"batch\", \"selector\": \"\", \"elapsed_ms\": 10000}}"
                    ),
                    format!(
                        "{{\"package\": \"pkg_rt\", \"target_kind\": \"test\", \"target_name\": \"it_{i}\", \
                         \"variant\": \"required-full\", \"mode\": \"batch\", \"selector\": \"\", \"elapsed_ms\": 250000}}"
                    ),
                ]
            })
            .collect();

        let manifest_json = format!(
            "{{\"scope\": \"ordinary\", \"binaries\": {{\"rt\": {}, {}}}}}",
            make_bin_json("pkg_rt", "pkg_rt", "lib", "required", true, &["c0", "c1", "c2", "c3"], Some(&["test_tier_required", "test_tier_full"])),
            it_bins.join(", ")
        );
        let plan_json = format!(
            "{{\"ordinary_artifact_partition_version\": 2, \"ordinary_partitions\": [\"n-0\", \"n-1\"], \
             \"ordinary_harness_costs\": {{\"version\": 1, \"fallback_ms\": 1000, \
             \"evidence\": {{\"run_id\": 1, \"run_attempt\": 1, \"source_sha\": \"{}\", \"tested_sha\": \"{}\", \"policy_sha\": \"{}\"}}, \
             \"harnesses\": [{}]}}}}",
            "a".repeat(40),
            "b".repeat(40),
            "c".repeat(40),
            cost_rows.join(", ")
        );
        let bundle = ParsedBundle::from_manifest(parse_obj(&manifest_json)).unwrap();
        let plan = parse_obj(&plan_json);

        let full_entries = filter_bundle_entries(&bundle, Some(&plan), &policy, Some("n-0"), None, None).unwrap();
        let it_ests: Vec<i64> = full_entries.iter().filter(|e| e.binary.starts_with("it-")).filter_map(|e| e.estimated_ms).collect();
        assert!(!it_ests.is_empty());
        assert!(it_ests.iter().all(|&ms| ms == 250_000));

        // Without full_tier_feature configured, binaries fall back to "required" (10_000 ms).
        let mut req_policy = policy.clone();
        req_policy.full_tier_feature = None;
        let req_entries = filter_bundle_entries(&bundle, Some(&plan), &req_policy, Some("n-0"), None, None).unwrap();
        let req_ests: Vec<i64> = req_entries.iter().filter(|e| e.binary.starts_with("it-")).filter_map(|e| e.estimated_ms).collect();
        assert!(req_ests.iter().all(|&ms| ms == 10_000));

        // Explicit cost_variant_fallbacks override takes precedence.
        let mut ov_policy = req_policy.clone();
        ov_policy.cost_variant_fallbacks.insert("required".to_string(), vec!["required-full".to_string()]);
        let ov_entries = filter_bundle_entries(&bundle, Some(&plan), &ov_policy, Some("n-0"), None, None).unwrap();
        let ov_ests: Vec<i64> = ov_entries.iter().filter(|e| e.binary.starts_with("it-")).filter_map(|e| e.estimated_ms).collect();
        assert!(ov_ests.iter().all(|&ms| ms == 250_000));

        // Binary with empty features uses policy.plan_full_tier.
        let empty_feat_bin = ParsedBundle::from_manifest(parse_obj(&format!(
            "{{\"scope\": \"ordinary\", \"binaries\": {{\"b\": {}}}}}",
            make_bin_json("p", "p", "lib", "required", true, &["x"], None)
        )))
        .unwrap();
        let mut pf_policy = TestBundlePolicy::default();
        assert!(!pf_policy.is_full_tier_binary(&empty_feat_bin.binaries["b"]));
        pf_policy.plan_full_tier = true;
        assert!(pf_policy.is_full_tier_binary(&empty_feat_bin.binaries["b"]));
    }

    #[test]
    fn filter_prefix_amortization_exclusive_subtraction_and_donor_rebalance() {
        let mut policy = TestBundlePolicy::default();
        policy.primary_runtime_target = Some(crate::test_bundle_partition::TargetMatchRule {
            package: "pkg_core".to_string(),
            target: "pkg_core".to_string(),
            target_kind: "lib".to_string(),
            variant: "required".to_string(),
        });
        policy.exclusive_cases.insert("pkg_core".to_string(), BTreeSet::from(["excl_case".to_string()]));

        let build_total = |mod_count: usize| -> i64 {
            let mut tests: Vec<String> = (0..mod_count).map(|i| format!("mod_a::fast_{i}")).collect();
            tests.extend((0..8).map(|i| format!("other_{i}")));
            tests.push("excl_case".to_string());
            tests.push("heavy_case".to_string());
            let tref: Vec<&str> = tests.iter().map(String::as_str).collect();
            let manifest_json = format!(
                "{{\"scope\": \"ordinary\", \"binaries\": {{\"core\": {}}}}}",
                make_bin_json("pkg_core", "pkg_core", "lib", "required", true, &tref, Some(&["f_req"]))
            );
            let plan_json = format!(
                "{{\"ordinary_artifact_partition_version\": 2, \"ordinary_universal_sharding_version\": 1, \
                 \"ordinary_partitions\": [\"n-0\", \"n-1\", \"n-2\", \"n-3\"], \
                 \"ordinary_harness_costs\": {{\"version\": 1, \"fallback_ms\": 1000, \
                 \"evidence\": {{\"run_id\": 1, \"run_attempt\": 1, \"source_sha\": \"{}\", \"tested_sha\": \"{}\", \"policy_sha\": \"{}\"}}, \
                 \"harnesses\": [\
                   {{\"package\": \"pkg_core\", \"target_kind\": \"lib\", \"target_name\": \"pkg_core\", \"variant\": \"required\", \"mode\": \"batch\", \"selector\": \"\", \"elapsed_ms\": 150000}},\
                   {{\"package\": \"pkg_core\", \"target_kind\": \"lib\", \"target_name\": \"pkg_core\", \"variant\": \"required\", \"mode\": \"filter\", \"selector\": \"mod_a::\", \"elapsed_ms\": 60000}},\
                   {{\"package\": \"pkg_core\", \"target_kind\": \"lib\", \"target_name\": \"pkg_core\", \"variant\": \"required\", \"mode\": \"exact\", \"selector\": \"excl_case\", \"elapsed_ms\": 20000}},\
                   {{\"package\": \"pkg_core\", \"target_kind\": \"lib\", \"target_name\": \"pkg_core\", \"variant\": \"required\", \"mode\": \"exact\", \"selector\": \"heavy_case\", \"elapsed_ms\": 40000}}\
                 ]}}}}",
                "a".repeat(40),
                "b".repeat(40),
                "c".repeat(40)
            );
            let bundle = ParsedBundle::from_manifest(parse_obj(&manifest_json)).unwrap();
            let plan = parse_obj(&plan_json);
            let assignment = compute_ordinary_partition_assignment(&bundle, Some(&plan), &policy).unwrap();
            let mut sum = 0i64;
            let mut found_excl = false;
            for o in &assignment.owners {
                assert!(!assignment.buckets[o].is_empty());
                for it in &assignment.buckets[o] {
                    sum += it.estimated_ms.unwrap_or(0);
                    if let EntrySelector::Exact { ref case_name, .. } = it.selector
                        && case_name == "excl_case"
                    {
                        assert_eq!(it.estimated_ms, Some(20_000));
                        found_excl = true;
                    }
                }
            }
            assert!(found_excl);
            sum
        };

        let total_4 = build_total(4);
        let total_30 = build_total(30);
        // Adding 26 fast tests under mod_a:: must NOT multiply 60s by 30!
        assert!((total_30 - total_4).abs() <= 100, "total_4={total_4}, total_30={total_30}");
        // Exclusive case (20s) was subtracted from batch (150s -> 130s) and re-added as exact (20s) => total ~150s.
        assert!((total_4 - 150_000).abs() <= 100, "expected ~150000, got {total_4}");
    }

    #[test]
    fn environment_placement_worker_binaries_and_non_universal_invariant() {
        let mut policy = TestBundlePolicy::default();
        policy.primary_runtime_target = Some(crate::test_bundle_partition::TargetMatchRule {
            package: "pkg_rt".to_string(),
            target: "pkg_rt".to_string(),
            target_kind: "lib".to_string(),
            variant: "required".to_string(),
        });
        policy.worker_companion_binary = Some("worker-bin".to_string());
        policy.worker_consumer_binaries = Some(BTreeSet::from(["host-it".to_string()]));

        let manifest_json = format!(
            "{{\"scope\": \"ordinary\", \"binaries\": {{\"rt\": {}, \"host-it\": {}, \"guest-it\": {}, \"worker-bin\": {}}}}}",
            make_bin_json("pkg_rt", "pkg_rt", "lib", "required", true, &["r0", "r1", "r2", "r3"], Some(&["f_a"])),
            make_bin_json("pkg_it", "host_it", "test", "required", true, &["h0"], Some(&["f_b"])),
            make_bin_json("pkg_it", "guest_it", "test", "required", true, &["g0"], Some(&["f_a"])),
            make_bin_json("pkg_worker", "worker_bin", "bin", "required", false, &[], Some(&[]))
        );
        let plan_json = r#"{
            "ordinary_artifact_partition_version": 2,
            "ordinary_universal_sharding_version": 1,
            "ordinary_partitions": ["n-0", "n-1"],
            "ordinary_execution_contract": {
                "host_docker_partitions": ["n-0"]
            },
            "ordinary_environment_placement": {
                "version": 1,
                "targets": [
                    {"package": "pkg_rt", "target_kind": "lib", "target_name": "pkg_rt", "variant": "required", "features": ["f_a"], "requires_host": false},
                    {"package": "pkg_it", "target_kind": "test", "target_name": "host_it", "variant": "required", "features": ["f_b"], "requires_host": true},
                    {"package": "pkg_it", "target_kind": "test", "target_name": "guest_it", "variant": "required", "features": ["f_a"], "requires_host": false}
                ]
            }
        }"#;
        let bundle = ParsedBundle::from_manifest(parse_obj(&manifest_json)).unwrap();
        let plan = parse_obj(plan_json);
        let deliv = compute_delivery_layout(&bundle, Some(&plan), &policy, false).unwrap();

        // host-it and its explicit worker-bin companion route exclusively to host lane n-0.
        assert!(deliv.layout["n-0"].contains(&"host-it".to_string()));
        assert!(deliv.layout["n-0"].contains(&"worker-bin".to_string()));
        assert!(!deliv.layout["common"].contains(&"worker-bin".to_string()));
        // Non-host rt and guest-it route exclusively to non-host lane n-1.
        assert!(deliv.layout["n-1"].contains(&"rt".to_string()));
        assert!(deliv.layout["n-1"].contains(&"guest-it".to_string()));

        // Non-universal v2 rejects missing primary_runtime_target match.
        let bad_manifest = format!(
            "{{\"scope\": \"ordinary\", \"binaries\": {{\"guest-it\": {}}}}}",
            make_bin_json("pkg_it", "guest_it", "test", "required", true, &["g0"], Some(&["f_a"]))
        );
        let bad_plan = r#"{"ordinary_artifact_partition_version": 2, "ordinary_partitions": ["n-0", "n-1"]}"#;
        let bad_bundle = ParsedBundle::from_manifest(parse_obj(&bad_manifest)).unwrap();
        let err = compute_ordinary_partition_assignment(&bad_bundle, Some(&parse_obj(bad_plan)), &policy)
            .err()
            .unwrap();
        assert!(err.contains("primary runtime"), "unexpected error: {err}");
    }

    #[test]
    fn multi_lib_no_costs_parent_only_load_and_donor_rebalance() {
        let mut policy = TestBundlePolicy::default();
        policy.primary_runtime_target = Some(crate::test_bundle_partition::TargetMatchRule {
            package: "pkg_a".to_string(),
            target: "pkg_a".to_string(),
            target_kind: "lib".to_string(),
            variant: "required".to_string(),
        });
        policy.splittable_packages.insert("pkg_b".to_string());

        let manifest_json = format!(
            "{{\"scope\": \"ordinary\", \"binaries\": {{\"lib-a\": {}, \"lib-b\": {}, \"it-0\": {}}}}}",
            make_bin_json("pkg_a", "pkg_a", "lib", "required", true, &["a0", "a1", "a2", "a3"], None),
            make_bin_json("pkg_b", "pkg_b", "lib", "required", true, &["b0", "b1", "b2", "b3", "b4", "b5"], None),
            make_bin_json("pkg_c", "it_0", "test", "required", true, &["t0"], None)
        );
        let plan_json = r#"{
            "ordinary_artifact_partition_version": 2,
            "ordinary_universal_sharding_version": 1,
            "ordinary_partitions": ["n-0", "n-1"]
        }"#;
        let bundle = ParsedBundle::from_manifest(parse_obj(&manifest_json)).unwrap();
        let plan = parse_obj(plan_json);
        let assignment = compute_ordinary_partition_assignment(&bundle, Some(&plan), &policy).unwrap();
        // Both libs are split across n-0 and n-1; load tie-breaker puts it-0 on n-0 (parent-only loads are equal: 2 vs 2).
        assert!(assignment.split_lanes.contains_key("lib-a"));
        assert!(assignment.split_lanes.contains_key("lib-b"));
        assert!(assignment.buckets["n-0"].iter().any(|it| it.binary == "it-0"));

        // Donor rebalancing: 1 dominant heavy case + 3 light cases across 4 owners => every owner gets >= 1 case.
        let mut r_policy = TestBundlePolicy::default();
        r_policy.primary_runtime_target = Some(crate::test_bundle_partition::TargetMatchRule {
            package: "pkg_r".to_string(),
            target: "pkg_r".to_string(),
            target_kind: "lib".to_string(),
            variant: "required".to_string(),
        });
        let r_manifest = format!(
            "{{\"scope\": \"ordinary\", \"binaries\": {{\"rt\": {}}}}}",
            make_bin_json("pkg_r", "pkg_r", "lib", "required", true, &["huge", "l0", "l1", "l2"], None)
        );
        let r_plan = format!(
            "{{\"ordinary_artifact_partition_version\": 2, \"ordinary_partitions\": [\"n-0\", \"n-1\", \"n-2\", \"n-3\"], \
             \"ordinary_harness_costs\": {{\"version\": 1, \"fallback_ms\": 1000, \
             \"evidence\": {{\"run_id\": 1, \"run_attempt\": 1, \"source_sha\": \"{}\", \"tested_sha\": \"{}\", \"policy_sha\": \"{}\"}}, \
             \"harnesses\": [\
               {{\"package\": \"pkg_r\", \"target_kind\": \"lib\", \"target_name\": \"pkg_r\", \"variant\": \"required\", \"mode\": \"exact\", \"selector\": \"huge\", \"elapsed_ms\": 500000}}\
             ]}}}}",
            "a".repeat(40),
            "b".repeat(40),
            "c".repeat(40)
        );
        let r_bundle = ParsedBundle::from_manifest(parse_obj(&r_manifest)).unwrap();
        let r_assignment = compute_ordinary_partition_assignment(&r_bundle, Some(&parse_obj(&r_plan)), &r_policy).unwrap();
        for o in &r_assignment.owners {
            assert_eq!(r_assignment.buckets[o].len(), 1);
        }
    }

    #[test]
    fn split_harness_shared_binary_dependency_allowed_in_common() {
        let mut policy = TestBundlePolicy::default();
        policy.primary_runtime_target = Some(crate::test_bundle_partition::TargetMatchRule {
            package: "pkg_rt".to_string(),
            target: "pkg_rt".to_string(),
            target_kind: "lib".to_string(),
            variant: "required".to_string(),
        });
        policy.binary_dependencies.insert("rt".to_string(), vec!["worker-dep".to_string()]);

        let manifest_json = format!(
            "{{\"scope\": \"ordinary\", \"binaries\": {{\"rt\": {}, \"worker-dep\": {}}}}}",
            make_bin_json("pkg_rt", "pkg_rt", "lib", "required", true, &["c0", "c1", "c2", "c3"], None),
            make_bin_json("pkg_worker", "worker_dep", "bin", "required", false, &[], None)
        );
        let plan_json = r#"{"ordinary_artifact_partition_version": 2, "ordinary_partitions": ["n-0", "n-1"]}"#;
        let bundle = ParsedBundle::from_manifest(parse_obj(&manifest_json)).unwrap();
        let deliv = compute_delivery_layout(&bundle, Some(&parse_obj(plan_json)), &policy, false).unwrap();
        assert!(deliv.layout["common"].contains(&"rt".to_string()));
        assert!(deliv.layout["common"].contains(&"worker-dep".to_string()));
    }

    #[test]
    fn explicit_empty_features_not_full_tier_and_host_contradiction_rejected() {
        let mut pf_policy = TestBundlePolicy::default();
        pf_policy.plan_full_tier = true;
        pf_policy.full_tier_feature = Some("test_tier_full".to_string());

        let bins = ParsedBundle::from_manifest(parse_obj(&format!(
            "{{\"scope\": \"ordinary\", \"binaries\": {{\"absent\": {}, \"empty\": {}}}}}",
            make_bin_json("p", "p1", "lib", "required", true, &["x"], None),
            make_bin_json("p", "p2", "lib", "required", true, &["x"], Some(&[]))
        )))
        .unwrap();
        assert!(pf_policy.is_full_tier_binary(&bins.binaries["absent"]));
        assert!(!pf_policy.is_full_tier_binary(&bins.binaries["empty"]));

        // Registered host_docker_targets row with requires_host=false must be rejected.
        let mut env_policy = TestBundlePolicy::default();
        env_policy.host_docker_targets.insert(("pkg_h".to_string(), "test".to_string(), "docker_it".to_string()));
        let env_manifest = ParsedBundle::from_manifest(parse_obj(&format!(
            "{{\"scope\": \"ordinary\", \"binaries\": {{\"docker-it\": {}}}}}",
            make_bin_json("pkg_h", "docker_it", "test", "required", true, &["t0"], Some(&["f_a"]))
        )))
        .unwrap();
        let env_plan = parse_obj(
            r#"{
                "ordinary_artifact_partition_version": 2,
                "ordinary_universal_sharding_version": 1,
                "ordinary_partitions": ["n-0", "n-1"],
                "ordinary_execution_contract": {"host_docker_partitions": ["n-0"]},
                "ordinary_environment_placement": {
                    "version": 1,
                    "targets": [
                        {"package": "pkg_h", "target_kind": "test", "target_name": "docker_it", "variant": "required", "features": ["f_a"], "requires_host": false}
                    ]
                }
            }"#,
        );
        let err = compute_ordinary_partition_assignment(&env_manifest, Some(&env_plan), &env_policy)
            .err()
            .unwrap();
        assert!(err.contains("host requirement"), "unexpected error: {err}");
    }
}
