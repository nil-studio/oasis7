//! Plan resolution, native partition selection, deferred/exclusive case reconciliation,
//! and manifest/plan/policy bundle loaders for `test_bundle_partition.rs`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::json_lite::JsonValue;
use crate::test_bundle::{is_safe_token, read_checked_json_object, resolve_checked_existing_path};

use super::{BinaryRecord, EntrySelector, ParsedBundle, RawExecutionItem, TestBundlePolicy};

pub fn resolve_effective_plan<'a>(
    bundle: &'a ParsedBundle,
    plan_override: Option<&'a BTreeMap<String, JsonValue>>,
) -> Result<Option<&'a BTreeMap<String, JsonValue>>, String> {
    let embedded = bundle
        .raw
        .get("execution_plan")
        .and_then(JsonValue::as_object);
    if let (Some(ov), Some(emb)) = (plan_override, embedded)
        && ov != emb
    {
        return Err("bundle manifest execution_plan differs from --plan-file".to_string());
    }
    Ok(plan_override.or(embedded))
}

pub fn resolve_native_partitions(
    plan: Option<&BTreeMap<String, JsonValue>>,
    policy: &TestBundlePolicy,
) -> Result<Vec<String>, String> {
    if let Some(ref explicit) = policy.explicit_partitions {
        return Ok(explicit.clone());
    }
    let p = plan.ok_or("missing execution plan or policy partitions")?;
    let raw_arr = p
        .get("ordinary_execution_contract")
        .and_then(JsonValue::as_object)
        .and_then(|c| c.get("artifact_partitions").or_else(|| c.get("partitions")))
        .or_else(|| p.get("ordinary_artifact_partitions"))
        .or_else(|| p.get("ordinary_partitions"))
        .and_then(JsonValue::as_array)
        .ok_or("execution plan missing ordinary_artifact_partitions or ordinary_partitions")?;

    let (mut out, mut seen) = (Vec::new(), BTreeSet::new());
    for item in raw_arr {
        let s = item
            .as_str()
            .filter(|s| is_safe_token(s) && *s != "common")
            .ok_or("invalid partition identifier in plan")?;
        if !policy.excluded_partitions.contains(s) {
            if !seen.insert(s.to_string()) {
                return Err(format!("duplicate partition '{s}' in plan"));
            }
            out.push(s.to_string());
        }
    }
    if out.is_empty() {
        return Err("resolved native partition list is empty".to_string());
    }
    Ok(out)
}

pub fn base_ordinary_items(
    bundle: &ParsedBundle,
    plan: Option<&BTreeMap<String, JsonValue>>,
    policy: &TestBundlePolicy,
) -> Result<Vec<RawExecutionItem>, String> {
    let deferred_map = extract_deferred_cases(plan);
    let prefix_filters = extract_case_prefix_filters(plan);
    let has_fast_targets = plan.is_some_and(|p| {
        p.get("ordinary_fast_targets")
            .and_then(JsonValue::as_array)
            .is_some()
    });
    let has_required_primary_runtime = bundle
        .binaries
        .values()
        .any(|b| b.ordinary && policy.matches_primary_runtime(b));
    let mut items = Vec::new();
    for (bin_name, bin) in &bundle.binaries {
        if !bin.ordinary {
            continue;
        }
        let active = bin.active_tests();
        let is_primary_rt_lib = policy.primary_runtime_target.as_ref().is_some_and(|r| {
            bin.package == r.package
                && bin.target == r.target
                && bin.target_kind == [r.target_kind.as_str()]
        });
        let mut deferred = deferred_map.get(bin_name).cloned().unwrap_or_default();
        if has_fast_targets && is_primary_rt_lib {
            if let Some(alias) = plan
                .and_then(|p| p.get("ordinary_execution_contract"))
                .and_then(JsonValue::as_object)
                .and_then(|c| c.get("logical_harness_aliases"))
                .and_then(JsonValue::as_object)
                .and_then(|m| m.get(&bin.package))
                .and_then(JsonValue::as_str)
                && let Some(alias_def) = deferred_map.get(alias)
            {
                deferred.extend(alias_def.iter().cloned());
            }
            if let Some(rt_def) = deferred_map.get("runtime-tests") {
                deferred.extend(rt_def.iter().cloned());
            }
        }
        let excluded: BTreeSet<String> = active.intersection(&deferred).cloned().collect();
        let remaining: BTreeSet<String> = active.difference(&excluded).cloned().collect();
        if remaining.is_empty() {
            continue;
        }
        let kind0 = bin.target_kind.first().map_or("", String::as_str);
        let key = (
            bin.package.clone(),
            kind0.to_string(),
            bin.target.clone(),
            bin.variant.clone(),
        );
        let mut selected: BTreeSet<String> = match prefix_filters.get(&key) {
            Some(pfxs) => remaining
                .iter()
                .filter(|c| pfxs.iter().any(|pfx| c.starts_with(pfx.as_str())))
                .cloned()
                .collect(),
            None => remaining.clone(),
        };
        if has_required_primary_runtime
            && is_primary_rt_lib
            && bin.variant.starts_with("required-full-fast-")
        {
            let mut excl_cases = BTreeSet::new();
            if let Some(pkg_excl) = policy.exclusive_cases.get(&bin.package) {
                excl_cases.extend(pkg_excl.iter().cloned());
            }
            if let Some(wc_excl) = policy.exclusive_cases.get("*") {
                excl_cases.extend(wc_excl.iter().cloned());
            }
            if !excl_cases.is_empty() && !selected.is_subset(&excl_cases) {
                selected = selected.difference(&excl_cases).cloned().collect();
            }
        }
        if selected.is_empty() {
            return Err(format!(
                "ordinary binary '{bin_name}' has empty selected case inventory"
            ));
        }
        items.push(RawExecutionItem {
            suite: "ordinary".to_string(),
            binary: bin_name.clone(),
            selector: EntrySelector::Batch {
                skip: excluded.into_iter().collect(),
                skip_exact: remaining.difference(&selected).cloned().collect(),
                batch_label: None,
            },
            exclusive: false,
            estimated_ms: None,
        });
    }

    if let Some(snaps) = bundle
        .raw
        .get("snapshot_regressions")
        .and_then(JsonValue::as_array)
    {
        for s_item in snaps {
            let pair = s_item
                .as_array()
                .filter(|a| a.len() == 2)
                .ok_or("invalid snapshot_regressions entry")?;
            let (Some(owner), Some(pattern)) = (pair[0].as_str(), pair[1].as_str()) else {
                return Err("invalid snapshot_regressions entry".to_string());
            };
            let bin = bundle
                .binaries
                .get(owner)
                .ok_or_else(|| format!("missing snapshot harness '{owner}'"))?;
            let count = bin
                .active_tests()
                .iter()
                .filter(|n| n.contains(pattern))
                .count();
            if count == 0 {
                return Err(format!(
                    "snapshot regression '{pattern}' matched 0 cases in '{owner}'"
                ));
            }
            items.push(RawExecutionItem {
                suite: "ordinary".to_string(),
                binary: owner.to_string(),
                selector: EntrySelector::Filter {
                    pattern: pattern.to_string(),
                    count,
                },
                exclusive: false,
                estimated_ms: None,
            });
        }
    }
    Ok(items)
}

fn extract_deferred_cases(
    plan: Option<&BTreeMap<String, JsonValue>>,
) -> BTreeMap<String, BTreeSet<String>> {
    let mut out = BTreeMap::new();
    if let Some(obj) = plan.and_then(|p| {
        p.get("ordinary_execution_contract")
            .and_then(JsonValue::as_object)
            .and_then(|c| c.get("deferred_cases"))
            .or_else(|| p.get("formal_deferred_ordinary_cases"))
            .and_then(JsonValue::as_object)
    }) {
        for (k, v) in obj {
            if let Some(arr) = v.as_array() {
                out.insert(
                    k.clone(),
                    arr.iter()
                        .filter_map(JsonValue::as_str)
                        .map(str::to_string)
                        .collect(),
                );
            }
        }
    }
    out
}

fn extract_case_prefix_filters(
    plan: Option<&BTreeMap<String, JsonValue>>,
) -> BTreeMap<(String, String, String, String), Vec<String>> {
    let mut out = BTreeMap::new();
    let Some(p) = plan else {
        return out;
    };
    for (prefix, key) in [
        ("required-fast-", "ordinary_fast_targets"),
        ("required-full-fast-", "ordinary_full_fast_targets"),
    ] {
        let Some(arr) = p.get(key).and_then(JsonValue::as_array) else {
            continue;
        };
        for (idx, o) in arr
            .iter()
            .enumerate()
            .filter_map(|(i, v)| v.as_object().map(|o| (i, o)))
        {
            if let (Some(cp_arr), Some(pkg), Some(kind), Some(tname)) = (
                o.get("case_prefixes").and_then(JsonValue::as_array),
                o.get("package").and_then(JsonValue::as_str),
                o.get("target_kind").and_then(JsonValue::as_str),
                o.get("target_name").and_then(JsonValue::as_str),
            ) {
                let pfxs: Vec<String> = cp_arr
                    .iter()
                    .filter_map(JsonValue::as_str)
                    .map(str::to_string)
                    .collect();
                if !pfxs.is_empty() {
                    out.insert(
                        (
                            pkg.to_string(),
                            kind.to_string(),
                            tname.to_string(),
                            format!("{prefix}{idx}"),
                        ),
                        pfxs,
                    );
                }
            }
        }
    }
    out
}

pub fn item_resolved_cases(
    item: &RawExecutionItem,
    bin: &BinaryRecord,
) -> Result<BTreeSet<String>, String> {
    let active = bin.active_tests();
    let cases: BTreeSet<String> = match &item.selector {
        EntrySelector::Batch {
            skip, skip_exact, ..
        } => {
            let mut rem = active;
            for s in skip.iter().chain(skip_exact.iter()) {
                rem.remove(s);
            }
            rem
        }
        EntrySelector::Filter { pattern, count } => {
            let matched: BTreeSet<String> = active
                .into_iter()
                .filter(|n| n.contains(pattern.as_str()))
                .collect();
            if matched.len() != *count {
                return Err(format!(
                    "filter '{pattern}' on '{}' count mismatch",
                    bin.logical_name
                ));
            }
            matched
        }
        EntrySelector::Exact { case_name, ignored } => {
            let present = if *ignored {
                bin.ignored_tests.contains(case_name)
            } else {
                active.contains(case_name)
            };
            if !present {
                return Err(format!(
                    "case '{case_name}' missing or mismatched in '{}'",
                    bin.logical_name
                ));
            }
            BTreeSet::from([case_name.clone()])
        }
    };
    if cases.is_empty() {
        return Err(format!(
            "execution item for '{}' resolved to 0 runnable cases",
            bin.logical_name
        ));
    }
    Ok(cases)
}

pub fn expand_isolated_cases(
    items: Vec<RawExecutionItem>,
    bundle: &ParsedBundle,
    isolated_map: &BTreeMap<String, BTreeSet<String>>,
    exclusive_worker: bool,
) -> Result<Vec<RawExecutionItem>, String> {
    if isolated_map.is_empty() {
        return Ok(items);
    }
    let wildcard = isolated_map.get("*");
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let bin = bundle
            .binaries
            .get(&item.binary)
            .ok_or_else(|| format!("missing binary '{}'", item.binary))?;
        let EntrySelector::Batch {
            ref skip,
            ref skip_exact,
            ref batch_label,
        } = item.selector
        else {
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
        if active.len() > hit.len() {
            let mut new_skip: BTreeSet<String> = skip_exact.iter().cloned().collect();
            new_skip.extend(hit.iter().cloned());
            out.push(RawExecutionItem {
                suite: item.suite.clone(),
                binary: item.binary.clone(),
                selector: EntrySelector::Batch {
                    skip: skip.clone(),
                    skip_exact: new_skip.into_iter().collect(),
                    batch_label: batch_label.clone(),
                },
                exclusive: item.exclusive,
                estimated_ms: item.estimated_ms,
            });
        }
        for case_name in hit {
            out.push(RawExecutionItem {
                suite: item.suite.clone(),
                binary: item.binary.clone(),
                selector: EntrySelector::Exact {
                    case_name,
                    ignored: false,
                },
                exclusive: exclusive_worker,
                estimated_ms: None,
            });
        }
    }
    Ok(out)
}

pub(crate) struct LoadedBundleContext {
    pub bundle: ParsedBundle,
    pub plan: Option<BTreeMap<String, JsonValue>>,
    pub policy: TestBundlePolicy,
}

pub(crate) fn load_plan_and_policy(
    plan_file: Option<&Path>,
    policy_file: Option<&Path>,
) -> Result<(Option<BTreeMap<String, JsonValue>>, TestBundlePolicy), String> {
    let plan_obj = match plan_file {
        Some(p) => Some(read_checked_json_object(p, "plan file")?.1),
        None => None,
    };
    let policy = match policy_file {
        Some(p) => TestBundlePolicy::from_json(&read_checked_json_object(p, "policy file")?.1)?,
        None => TestBundlePolicy::default(),
    };
    Ok((plan_obj, policy))
}

pub(crate) fn load_manifest_plan_policy(
    manifest_p: Option<&Path>,
    bundle_dir: Option<&Path>,
    plan_file: Option<&Path>,
    policy_file: Option<&Path>,
    cmd_name: &str,
) -> Result<LoadedBundleContext, String> {
    let mf_file = match (manifest_p, bundle_dir) {
        (Some(_), Some(_)) => {
            return Err("specify either --manifest or --bundle, not both".to_string());
        }
        (Some(m), None) => m.to_path_buf(),
        (None, Some(b)) => resolve_checked_existing_path(b, "manifest.json")?,
        (None, None) => return Err(format!("{cmd_name} requires --manifest or --bundle")),
    };
    let bundle =
        ParsedBundle::from_manifest(read_checked_json_object(&mf_file, "manifest.json")?.1)?;
    let (plan, policy) = load_plan_and_policy(plan_file, policy_file)?;
    Ok(LoadedBundleContext {
        bundle,
        plan,
        policy,
    })
}
