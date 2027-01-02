//! Support, DistFS clippy, and private unit-test handoff validators for `execute-lane`.
use super::*;

pub(crate) fn validate_support_handoff(
    plan: &BTreeMap<String, JsonValue>,
    g_seen: &BTreeSet<&str>,
    policy: &ExecuteLanePolicy,
) -> Result<(), String> {
    if plan
        .get("ordinary_support_contract_version")
        .and_then(JsonValue::as_int)
        != Some(1)
        || plan
            .get("fast_execution_version")
            .and_then(JsonValue::as_int)
            != Some(1)
        || plan.get("ordinary_execution").and_then(JsonValue::as_str) != Some("inline")
        || plan
            .get("ordinary_clippy_group")
            .and_then(JsonValue::as_str)
            != Some(policy.baseline_group.as_str())
    {
        return Err("invalid ordinary support handoff capability or Clippy owner".to_string());
    }
    let mut sets: Vec<BTreeSet<String>> = Vec::with_capacity(3);
    for field in [
        "ordinary_support_handoffs",
        "ordinary_support_deferred",
        "workspace_support_profiles",
    ] {
        let arr = plan
            .get(field)
            .and_then(JsonValue::as_array)
            .ok_or_else(|| format!("invalid ordinary support profile inventory: {field}"))?;
        if field == "ordinary_support_handoffs" && arr.is_empty() {
            return Err(format!(
                "invalid ordinary support profile inventory: {field}"
            ));
        }
        let mut s = BTreeSet::new();
        for item in arr {
            let Some(name) = item.as_str() else {
                return Err(format!(
                    "invalid ordinary support profile inventory: {field}"
                ));
            };
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                || !s.insert(name.to_string())
            {
                return Err(format!(
                    "invalid ordinary support profile inventory: {field}"
                ));
            }
        }
        sets.push(s);
    }
    let (handoffs, deferred, remaining) = (&sets[0], &sets[1], &sets[2]);
    let has_ws_grp = g_seen.contains(policy.workspace_support_group.as_str());
    if !handoffs.is_disjoint(deferred)
        || !handoffs.is_disjoint(remaining)
        || !deferred.is_disjoint(remaining)
        || remaining.is_empty() == has_ws_grp
    {
        return Err("ordinary support profiles have overlapping or missing owners".to_string());
    }
    let targets = plan
        .get("ordinary_fast_targets")
        .and_then(JsonValue::as_array)
        .ok_or("support handoff is missing ordinary targets")?;
    let mut t_objs = Vec::with_capacity(targets.len());
    for t in targets {
        t_objs.push(
            t.as_object()
                .ok_or("support handoff is missing ordinary targets")?,
        );
    }
    for owner in handoffs {
        let selected: Vec<&&BTreeMap<String, JsonValue>> = t_objs
            .iter()
            .filter(|t| t.get("package").and_then(JsonValue::as_str) == Some(owner.as_str()))
            .collect();
        let has_lib = selected
            .iter()
            .any(|t| t.get("target_kind").and_then(JsonValue::as_str) == Some("lib"));
        let all_default_unfeatured = selected.iter().all(|t| {
            t.get("default_features").and_then(JsonValue::as_bool) == Some(true)
                && t.get("features")
                    .and_then(JsonValue::as_array)
                    .is_some_and(<[JsonValue]>::is_empty)
        });
        if !has_lib || !all_default_unfeatured {
            return Err("support handoff requires the same complete default library".to_string());
        }
    }
    Ok(())
}

type TargetTriple = (String, String, String);

fn load_distfs_clippy_targets(
    scope_cfg: &BTreeMap<String, JsonValue>,
) -> Result<(BTreeSet<TargetTriple>, BTreeSet<TargetTriple>), String> {
    if scope_cfg
        .get("distfs_clippy_contract_version")
        .and_then(JsonValue::as_int)
        != Some(1)
    {
        return Err("invalid DistFS Clippy capability".to_string());
    }
    let keys_arr = scope_cfg
        .get("distfs_clippy_target_keys")
        .and_then(JsonValue::as_array)
        .filter(|a| !a.is_empty())
        .ok_or("invalid DistFS Clippy target keys")?;
    let mut keys: Vec<&str> = Vec::with_capacity(keys_arr.len());
    for k in keys_arr {
        let s = k
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("invalid DistFS Clippy target keys")?;
        keys.push(s);
    }
    let mut sorted_keys = keys.clone();
    sorted_keys.sort_unstable();
    sorted_keys.dedup();
    if keys != sorted_keys {
        return Err("invalid DistFS Clippy target keys".to_string());
    }
    let inventory = scope_cfg
        .get("ordinary_fast_targets")
        .and_then(JsonValue::as_object)
        .ok_or("invalid DistFS Clippy target keys")?;

    let mut fl_set = BTreeSet::new();
    if let Some(fl_val) = scope_cfg.get("distfs_clippy_featureless_target_keys") {
        let fl_arr = fl_val
            .as_array()
            .ok_or("invalid DistFS Clippy featureless target keys")?;
        let mut fl_vec: Vec<&str> = Vec::with_capacity(fl_arr.len());
        for fk in fl_arr {
            let s = fk
                .as_str()
                .ok_or("invalid DistFS Clippy featureless target keys")?;
            if !keys.contains(&s) {
                return Err("invalid DistFS Clippy featureless target keys".to_string());
            }
            fl_vec.push(s);
            fl_set.insert(s);
        }
        let mut fl_sorted = fl_vec.clone();
        fl_sorted.sort_unstable();
        fl_sorted.dedup();
        if fl_vec != fl_sorted {
            return Err("invalid DistFS Clippy featureless target keys".to_string());
        }
    }

    let mut identities = BTreeSet::new();
    let mut featureless = BTreeSet::new();
    for key in &keys {
        let t = inventory
            .get(*key)
            .and_then(JsonValue::as_object)
            .ok_or_else(|| format!("invalid DistFS Clippy target: {key}"))?;
        let pkg = t
            .get("package")
            .and_then(JsonValue::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("invalid DistFS Clippy target: {key}"))?;
        let kind = t
            .get("target_kind")
            .and_then(JsonValue::as_str)
            .filter(|s| matches!(*s, "lib" | "test"))
            .ok_or_else(|| format!("invalid DistFS Clippy target: {key}"))?;
        let name = t
            .get("target_name")
            .and_then(JsonValue::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("invalid DistFS Clippy target: {key}"))?;
        let feats: Option<Vec<&str>> = t
            .get("features")
            .and_then(JsonValue::as_array)
            .and_then(|a| a.iter().map(JsonValue::as_str).collect());
        let feats_ok = match feats.as_deref() {
            Some(["test_tier_required"]) => true,
            Some([]) if fl_set.contains(key) => true,
            _ => false,
        };
        if t.get("default_features").and_then(JsonValue::as_bool) != Some(false) || !feats_ok {
            return Err(format!("invalid DistFS Clippy target: {key}"));
        }
        let id = (pkg.to_string(), kind.to_string(), name.to_string());
        if !identities.insert(id.clone()) {
            return Err("duplicate DistFS Clippy target identity".to_string());
        }
        if fl_set.contains(key) {
            featureless.insert(id);
        }
    }
    Ok((identities, featureless))
}

pub(crate) fn validate_distfs_clippy_handoff(
    plan: &BTreeMap<String, JsonValue>,
    contract: Option<&BTreeMap<String, JsonValue>>,
    g_seen: &BTreeSet<&str>,
    scope_cfg: &BTreeMap<String, JsonValue>,
    policy: &ExecuteLanePolicy,
) -> Result<(), String> {
    let (distfs_targets, featureless_ids) = load_distfs_clippy_targets(scope_cfg)?;
    let mut expected_delegated: Vec<String> = distfs_targets
        .iter()
        .map(|(p, k, n)| format!("{p}:{k}:{n}"))
        .collect();
    expected_delegated.sort();
    let expected_pkgs: Vec<String> = distfs_targets
        .iter()
        .map(|(p, _, _)| p.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    let actual_parts: Vec<String> = if let Some(c) = contract {
        c["partitions"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(JsonValue::as_str)
            .map(ToString::to_string)
            .collect()
    } else {
        plan.get("ordinary_partitions")
            .and_then(JsonValue::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(JsonValue::as_str)
                    .map(ToString::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };

    if let Some(c) = contract {
        let deleg: Vec<String> = c["delegated_clippy"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(JsonValue::as_str)
            .map(ToString::to_string)
            .collect();
        if deleg != expected_delegated {
            return Err("invalid complete native DistFS Clippy handoff".to_string());
        }
    }

    let arch = plan.get("architecture").and_then(JsonValue::as_object);
    let arch_ok = arch.is_some_and(|a| {
        a.get("build_policy_version").and_then(JsonValue::as_int) == Some(1)
            && a.get("build_policy").and_then(JsonValue::as_str) == Some("ordinary-targets")
            && a.get("mode").and_then(JsonValue::as_str) == Some("targeted")
            && a.get("consumer_groups")
                .and_then(JsonValue::as_object)
                .and_then(|cg| cg.get(&policy.distfs_group))
                .is_some_and(|v| match v {
                    JsonValue::Bool(b) => *b,
                    JsonValue::Array(arr) => !arr.is_empty(),
                    _ => false,
                })
    });
    let prof = plan
        .get("execution_profile")
        .and_then(JsonValue::as_str)
        .unwrap_or("");
    let is_empty_arr = |k: &str| {
        plan.get(k)
            .and_then(JsonValue::as_array)
            .is_some_and(<[JsonValue]>::is_empty)
    };
    let targets = plan
        .get("ordinary_fast_targets")
        .and_then(JsonValue::as_array);

    if plan
        .get("distfs_clippy_contract_version")
        .and_then(JsonValue::as_int)
        != Some(1)
        || plan.get("distfs_clippy_group").and_then(JsonValue::as_str)
            != Some(policy.baseline_group.as_str())
        || plan
            .get("fast_execution_version")
            .and_then(JsonValue::as_int)
            != Some(1)
        || plan.get("ordinary_execution").and_then(JsonValue::as_str) != Some("inline")
        || plan
            .get("ordinary_clippy_group")
            .and_then(JsonValue::as_str)
            != Some(policy.baseline_group.as_str())
        || plan
            .get("ordinary_partition_version")
            .and_then(JsonValue::as_int)
            != Some(1)
        || actual_parts != expected_pkgs
        || plan.get("scope").and_then(JsonValue::as_str) != Some("targeted")
        || !matches!(prof, "pr-fast" | "main-fast")
        || plan.get("test_policy_changed").and_then(JsonValue::as_bool) != Some(false)
        || !is_empty_arr("fast_plan_exceptions")
        || !is_empty_arr("formal_suites")
        || !is_empty_arr(&policy.required_wasm_packages_key)
        || !g_seen.contains(policy.distfs_group.as_str())
        || !g_seen.contains(policy.baseline_group.as_str())
        || !g_seen.contains(policy.required_group.as_str())
        || !arch_ok
        || targets.is_none_or(|a| a.len() != distfs_targets.len())
    {
        return Err("invalid complete native DistFS Clippy handoff".to_string());
    }

    let mut actual_ids = BTreeSet::new();
    for item in targets.unwrap() {
        let t = item
            .as_object()
            .ok_or("invalid complete native DistFS Clippy handoff")?;
        let pkg = t
            .get("package")
            .and_then(JsonValue::as_str)
            .ok_or("invalid complete native DistFS Clippy handoff")?;
        let kind = t
            .get("target_kind")
            .and_then(JsonValue::as_str)
            .ok_or("invalid complete native DistFS Clippy handoff")?;
        let name = t
            .get("target_name")
            .and_then(JsonValue::as_str)
            .ok_or("invalid complete native DistFS Clippy handoff")?;
        let id = (pkg.to_string(), kind.to_string(), name.to_string());
        let feats: Option<Vec<&str>> = t
            .get("features")
            .and_then(JsonValue::as_array)
            .and_then(|a| a.iter().map(JsonValue::as_str).collect());
        let feats_ok = match feats.as_deref() {
            Some(["test_tier_required"]) => true,
            Some([]) if featureless_ids.contains(&id) => true,
            _ => false,
        };
        if t.get("default_features").and_then(JsonValue::as_bool) != Some(false) || !feats_ok {
            return Err("invalid complete native DistFS Clippy handoff".to_string());
        }
        actual_ids.insert(id);
    }
    if actual_ids != distfs_targets {
        return Err("invalid complete native DistFS Clippy handoff".to_string());
    }
    Ok(())
}

pub(crate) fn validate_private_unit_test_contract(
    plan: &BTreeMap<String, JsonValue>,
    g_seen: &BTreeSet<&str>,
    policy: &ExecuteLanePolicy,
) -> Result<(), String> {
    let required_fields = [
        "ordinary_unit_test_contract_version",
        "ordinary_unit_test_sources",
        "ordinary_unit_test_proof_refs",
        "ordinary_unit_test_excluded_groups",
        "ordinary_unit_test_excluded_targets",
    ];
    let prof = plan
        .get("execution_profile")
        .and_then(JsonValue::as_str)
        .unwrap_or("");
    let is_empty_arr = |k: &str| {
        plan.get(k)
            .and_then(JsonValue::as_array)
            .is_some_and(<[JsonValue]>::is_empty)
    };
    let expected_groups: BTreeSet<&str> = [
        policy.top_baseline_group.as_str(),
        policy.baseline_group.as_str(),
        policy.required_group.as_str(),
    ]
    .into_iter()
    .collect();
    let targets = plan
        .get("ordinary_fast_targets")
        .and_then(JsonValue::as_array);
    let single_lib_target = targets.and_then(|a| {
        if a.len() == 1 {
            a[0].as_object()
                .filter(|t| t.get("target_kind").and_then(JsonValue::as_str) == Some("lib"))
        } else {
            None
        }
    });

    if required_fields.iter().any(|k| !plan.contains_key(*k))
        || plan
            .get("ordinary_unit_test_contract_version")
            .and_then(JsonValue::as_int)
            != Some(1)
        || plan.get("scope").and_then(JsonValue::as_str) != Some("targeted")
        || !matches!(prof, "pr-fast" | "main-fast")
        || plan.get("test_policy_changed").and_then(JsonValue::as_bool) != Some(false)
        || !is_empty_arr("fast_plan_exceptions")
        || plan
            .get("fast_execution_version")
            .and_then(JsonValue::as_int)
            != Some(1)
        || plan.get("ordinary_execution").and_then(JsonValue::as_str) != Some("inline")
        || plan
            .get("ordinary_clippy_group")
            .and_then(JsonValue::as_str)
            != Some(policy.baseline_group.as_str())
        || *g_seen != expected_groups
        || !is_empty_arr("formal_suites")
        || !is_empty_arr(&policy.required_wasm_packages_key)
        || single_lib_target.is_none()
    {
        return Err("invalid private unit-test execution contract".to_string());
    }

    let t0 = single_lib_target.unwrap();
    let owner = t0
        .get("package")
        .and_then(JsonValue::as_str)
        .filter(|s| !s.is_empty())
        .ok_or("incomplete private unit-test source evidence")?;
    let t0_name = t0
        .get("target_name")
        .and_then(JsonValue::as_str)
        .filter(|s| !s.is_empty())
        .ok_or("incomplete private unit-test source evidence")?;

    let req_pkgs_ok = plan
        .get(&policy.required_packages_key)
        .and_then(JsonValue::as_array)
        .is_some_and(|a| a.len() == 1 && a[0].as_str() == Some(owner));
    let inputs = plan
        .get("ordinary_unit_test_sources")
        .and_then(JsonValue::as_object)
        .filter(|m| !m.is_empty())
        .ok_or("incomplete private unit-test source evidence")?;
    let inputs_ok = inputs.iter().all(|(path, pkg_val)| {
        pkg_val.as_str() == Some(owner)
            && path.ends_with(".rs")
            && !path.starts_with('/')
            && !path.contains('\\')
            && !path.split('/').any(|p| matches!(p, "" | "." | ".."))
            && path.chars().all(|c| (c as u32) >= 32)
    });

    let refs_arr = plan
        .get("ordinary_unit_test_proof_refs")
        .and_then(JsonValue::as_array)
        .filter(|a| !a.is_empty())
        .ok_or("incomplete private unit-test source evidence")?;
    let mut ref_set = BTreeSet::new();
    for r in refs_arr {
        let Some(rs) = r.as_str() else {
            return Err("incomplete private unit-test source evidence".to_string());
        };
        if !is_hex40(rs) || !ref_set.insert(rs) {
            return Err("incomplete private unit-test source evidence".to_string());
        }
    }
    let arch = plan
        .get("architecture")
        .and_then(JsonValue::as_object)
        .ok_or("incomplete private unit-test source evidence")?;
    let must_refs = [
        plan.get("source_sha").and_then(JsonValue::as_str),
        plan.get("tested_sha").and_then(JsonValue::as_str),
        arch.get("base").and_then(JsonValue::as_str),
    ];
    let refs_cover = must_refs
        .iter()
        .all(|opt| opt.is_some_and(|s| ref_set.contains(s)));

    let excluded_arr = plan
        .get("ordinary_unit_test_excluded_groups")
        .and_then(JsonValue::as_array)
        .ok_or("incomplete private unit-test source evidence")?;
    let mut excl_seen = BTreeSet::new();
    for eg in excluded_arr {
        let Some(gs) = eg.as_str() else {
            return Err("incomplete private unit-test source evidence".to_string());
        };
        if gs == policy.baseline_group
            || gs == policy.required_group
            || !policy.formal_core_groups.contains(gs)
            || !excl_seen.insert(gs)
        {
            return Err("incomplete private unit-test source evidence".to_string());
        }
    }

    let omitted_arr = plan
        .get("ordinary_unit_test_excluded_targets")
        .and_then(JsonValue::as_array)
        .ok_or("incomplete private unit-test source evidence")?;
    let omitted_ok = omitted_arr.iter().all(|item| {
        let Some(obj) = item.as_object() else {
            return false;
        };
        if obj.len() != 3 {
            return false;
        }
        let (Some(op), Some(okind), Some(oname)) = (
            obj.get("package").and_then(JsonValue::as_str),
            obj.get("target_kind").and_then(JsonValue::as_str),
            obj.get("target_name").and_then(JsonValue::as_str),
        ) else {
            return false;
        };
        !op.is_empty()
            && !oname.is_empty()
            && matches!(okind, "lib" | "test")
            && (op, okind, oname) != (owner, "lib", t0_name)
    });

    if !req_pkgs_ok || !inputs_ok || !refs_cover || !omitted_ok {
        return Err("incomplete private unit-test source evidence".to_string());
    }
    Ok(())
}
