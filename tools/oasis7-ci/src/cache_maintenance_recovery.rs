//! Recovery planning and Markdown summary rendering for `oasis7-ci workspace-cache plan-maintenance`.

use crate::cache_maintenance::{
    ActiveRun, CacheEntry, MaintenancePolicy, compatibility, compute_protection_cutoff, managed,
    plan_dependency_retention, plan_namespace_retirement, protected_by_activity, rust_namespace,
    sort_deletions_json, validate_current_keys, workspace_schema,
};
use crate::json_lite::JsonValue;
use crate::workspace_cache::{family_for_key, is_current_key, is_hex};
use std::collections::{BTreeMap, BTreeSet};

struct WorkspaceRecoveryPlan {
    managed_bytes: i64,
    managed_count: usize,
    protected_ids: BTreeSet<i64>,
    protected_bytes: i64,
    recoveries: BTreeMap<i64, CacheEntry>,
    blocked_groups: Vec<JsonValue>,
    delete: Vec<JsonValue>,
    pressure_candidates: Vec<(CacheEntry, JsonValue)>,
    source_lineage: Vec<JsonValue>,
    projected_bytes: i64,
}

impl WorkspaceRecoveryPlan {
    fn to_json(&self) -> JsonValue {
        let mut recovery_ids: Vec<i64> = self.recoveries.keys().copied().collect();
        recovery_ids.sort();
        let mut m = BTreeMap::new();
        m.insert(
            "managed_bytes".to_string(),
            JsonValue::Int(self.managed_bytes),
        );
        m.insert(
            "managed_count".to_string(),
            JsonValue::Int(self.managed_count as i64),
        );
        m.insert(
            "protected_ids".to_string(),
            JsonValue::Array(
                self.protected_ids
                    .iter()
                    .map(|&id| JsonValue::Int(id))
                    .collect(),
            ),
        );
        m.insert(
            "protected_bytes".to_string(),
            JsonValue::Int(self.protected_bytes),
        );
        m.insert(
            "recovery_ids".to_string(),
            JsonValue::Array(recovery_ids.into_iter().map(JsonValue::Int).collect()),
        );
        m.insert(
            "blocked_groups".to_string(),
            JsonValue::Array(self.blocked_groups.clone()),
        );
        m.insert("delete".to_string(), JsonValue::Array(self.delete.clone()));
        m.insert(
            "pressure_candidates".to_string(),
            JsonValue::Array(
                self.pressure_candidates
                    .iter()
                    .map(|(_, v)| v.clone())
                    .collect(),
            ),
        );
        m.insert(
            "source_lineage".to_string(),
            JsonValue::Array(self.source_lineage.clone()),
        );
        m.insert(
            "projected_bytes".to_string(),
            JsonValue::Int(self.projected_bytes),
        );
        JsonValue::Object(m)
    }
}

fn plan_workspace_recovery(
    entries: &[CacheEntry],
    policy: &MaintenancePolicy,
    keys: &[String],
    cutoff: crate::cache_maintenance::Timestamp,
) -> Result<WorkspaceRecoveryPlan, String> {
    let owned: Vec<&CacheEntry> = entries.iter().filter(|e| managed(e, policy)).collect();
    let mut current: BTreeMap<&'static str, &CacheEntry> = BTreeMap::new();
    for key in keys {
        let matches: Vec<&CacheEntry> = owned.iter().copied().filter(|e| e.key == *key).collect();
        if matches.len() != 1 || matches[0].size_in_bytes == 0 {
            return Err(
                "confirmed current key must identify one complete main cache, including its version"
                    .to_string(),
            );
        }
        if let Some(fam) = family_for_key(key) {
            current.insert(fam, matches[0]);
        }
    }

    let mut groups: BTreeMap<(String, String), Vec<&CacheEntry>> = BTreeMap::new();
    let mut key_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for entry in &owned {
        groups.entry(compatibility(entry)).or_default().push(entry);
        *key_counts.entry(entry.key.as_str()).or_insert(0) += 1;
    }

    let mut protected = BTreeSet::new();
    let mut recoveries: BTreeMap<i64, CacheEntry> = BTreeMap::new();
    let mut blocked = Vec::new();
    let mut deletions = Vec::new();
    let mut pressure_candidates = Vec::new();

    for ((prefix, version), mut group) in groups {
        let complete: Vec<&CacheEntry> = group
            .iter()
            .copied()
            .filter(|e| e.size_in_bytes > 0)
            .collect();
        let unique_ts: BTreeSet<_> = complete.iter().map(|e| e.created_ts).collect();
        let reason = if group.iter().any(|e| key_counts[e.key.as_str()] != 1) {
            Some("ambiguous exact cache key")
        } else if unique_ts.len() != complete.len() {
            Some("ambiguous generation timestamps")
        } else if complete.is_empty() {
            Some("no complete recovery snapshot")
        } else {
            None
        };
        if let Some(br) = reason {
            for e in group {
                protected.insert(e.id);
            }
            let mut bm = BTreeMap::new();
            bm.insert("prefix".to_string(), JsonValue::Str(prefix));
            bm.insert("version".to_string(), JsonValue::Str(version));
            bm.insert("reason".to_string(), JsonValue::Str(br.to_string()));
            blocked.push(JsonValue::Object(bm));
            continue;
        }
        let name = family_for_key(&group[0].key).unwrap_or("unknown");
        let explicit = current.get(name).copied();
        let superseded =
            explicit.is_some_and(|exp| compatibility(exp) != (prefix.clone(), version.clone()));
        let recovery = if superseded {
            explicit.expect("superseded implies explicit is Some")
        } else {
            complete
                .iter()
                .copied()
                .max_by_key(|e| e.created_ts)
                .expect("complete non-empty")
        };
        recoveries.insert(recovery.id, recovery.clone());
        let mut anchors = BTreeSet::new();
        anchors.insert(recovery.id);
        if let Some(exp) = explicit {
            anchors.insert(exp.id);
            recoveries.insert(exp.id, exp.clone());
        }
        for e in &group {
            if anchors.contains(&e.id) || protected_by_activity(e, cutoff) {
                protected.insert(e.id);
            }
        }
        let mut retained = group
            .iter()
            .filter(|e| e.size_in_bytes > 0 && protected.contains(&e.id))
            .count() as i64;
        let keep = if is_current_key(&group[0].key) {
            policy.families.get(name).map_or(2, |b| b.keep_generations)
        } else {
            1
        };
        group.sort_by_key(|b| std::cmp::Reverse((b.created_ts, b.id)));
        for entry in group {
            if protected.contains(&entry.id) {
                continue;
            }
            if superseded {
                deletions.push(entry.to_json_with_extra(&[
                    ("workspace_family", JsonValue::Str(name.to_string())),
                    ("recovery_id", JsonValue::Int(recovery.id)),
                    (
                        "reason",
                        JsonValue::Str("superseded workspace compatibility".to_string()),
                    ),
                ]));
            } else if retained >= keep {
                deletions.push(entry.to_json_with_extra(&[
                    ("workspace_family", JsonValue::Str(name.to_string())),
                    ("recovery_id", JsonValue::Int(recovery.id)),
                    (
                        "reason",
                        JsonValue::Str("workspace recovery generation limit".to_string()),
                    ),
                ]));
            } else {
                retained += 1;
                let cand = entry.to_json_with_extra(&[
                    ("workspace_family", JsonValue::Str(name.to_string())),
                    ("recovery_id", JsonValue::Int(recovery.id)),
                    (
                        "reason",
                        JsonValue::Str("dependency rotation headroom".to_string()),
                    ),
                ]);
                pressure_candidates.push((entry.clone(), cand));
            }
        }
    }

    let managed_bytes: i64 = owned.iter().map(|e| e.size_in_bytes).sum();
    let protected_bytes: i64 = owned
        .iter()
        .filter(|e| protected.contains(&e.id))
        .map(|e| e.size_in_bytes)
        .sum();
    Ok(WorkspaceRecoveryPlan {
        managed_bytes,
        managed_count: owned.len(),
        protected_ids: protected,
        protected_bytes,
        recoveries,
        blocked_groups: blocked,
        delete: deletions,
        pressure_candidates,
        source_lineage: Vec::new(),
        projected_bytes: managed_bytes,
    })
}

fn source_sha_of(key: &str) -> &str {
    key.rsplit_once('-').map_or(key, |(_, s)| s)
}

fn workspace_lineage_successors(
    entries: &[CacheEntry],
    policy: &MaintenancePolicy,
    workspaces: &WorkspaceRecoveryPlan,
    keys: &[String],
    head_sha: Option<&str>,
    ancestry: Option<&BTreeSet<(String, String)>>,
) -> Result<BTreeMap<i64, CacheEntry>, String> {
    let (Some(head), Some(pairs)) = (head_sha, ancestry) else {
        return Ok(BTreeMap::new());
    };
    if head.is_empty() {
        return Ok(BTreeMap::new());
    }
    if !is_hex(head, 40) {
        return Err("workspace lineage requires the verified immutable main source".to_string());
    }
    let is_ancestor = |prior: &str, succ: &str| -> bool {
        pairs.contains(&(prior.to_string(), succ.to_string()))
    };
    let explicit_families: BTreeSet<&str> = keys.iter().filter_map(|k| family_for_key(k)).collect();
    let mut groups: BTreeMap<(String, String), Vec<&CacheEntry>> = BTreeMap::new();
    for entry in entries {
        if managed(entry, policy) {
            groups.entry(compatibility(entry)).or_default().push(entry);
        }
    }
    let mut eligible: BTreeMap<i64, &CacheEntry> = BTreeMap::new();
    for rec in workspaces.recoveries.values() {
        let schema = workspace_schema(&rec.key);
        let source = source_sha_of(&rec.key);
        let fam = family_for_key(&rec.key).unwrap_or("");
        if policy.lineage_workspace_schemas.contains(&schema)
            && !explicit_families.contains(fam)
            && (source == head || is_ancestor(source, head))
        {
            eligible.insert(rec.id, rec);
        }
    }
    let mut edges: BTreeMap<i64, BTreeSet<i64>> = BTreeMap::new();
    for old in eligible.values() {
        let old_group = compatibility(old);
        let old_sources: BTreeSet<&str> = groups
            .get(&old_group)
            .into_iter()
            .flatten()
            .filter(|e| e.size_in_bytes > 0)
            .map(|e| source_sha_of(&e.key))
            .collect();
        let old_schema = workspace_schema(&old.key);
        for new in eligible.values() {
            if old_group == compatibility(new)
                || old.version != new.version
                || old_schema != workspace_schema(&new.key)
            {
                continue;
            }
            let new_source = source_sha_of(&new.key);
            if old_sources
                .iter()
                .all(|&prior| prior != new_source && is_ancestor(prior, new_source))
            {
                edges.entry(old.id).or_default().insert(new.id);
            }
        }
    }
    let has_outgoing: BTreeSet<i64> = edges
        .iter()
        .filter(|(_, s)| !s.is_empty())
        .map(|(&k, _)| k)
        .collect();
    let terminal: BTreeSet<i64> = eligible
        .keys()
        .copied()
        .filter(|id| !has_outgoing.contains(id))
        .collect();
    let mut result = BTreeMap::new();
    for (id, succs) in edges {
        if let Some(&choice) = succs.intersection(&terminal).min() {
            result.insert(id, eligible[&choice].clone());
        }
    }
    Ok(result)
}

use crate::cache_maintenance_summary::dormant_dependency_env_successors;
pub use crate::cache_maintenance_summary::render_summary;

fn entry_id_of(v: &JsonValue) -> Option<i64> {
    v.as_object()?.get("id")?.as_int()
}

fn entry_size_of(v: &JsonValue) -> i64 {
    v.as_object()
        .and_then(|o| o.get("size_in_bytes"))
        .and_then(JsonValue::as_int)
        .unwrap_or(0)
}

fn rewrite_recovery_id_for_compat(
    deletions: &mut [JsonValue],
    entries_by_id: &BTreeMap<i64, &CacheEntry>,
    target_compat: &(String, String),
    new_recovery_id: i64,
    filter_fn: impl Fn(&CacheEntry) -> bool,
) {
    for item in deletions.iter_mut() {
        let Some(id) = entry_id_of(item) else {
            continue;
        };
        let Some(&entry) = entries_by_id.get(&id) else {
            continue;
        };
        if filter_fn(entry)
            && &compatibility(entry) == target_compat
            && let JsonValue::Object(ref mut obj) = *item
        {
            obj.insert("recovery_id".to_string(), JsonValue::Int(new_recovery_id));
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn plan_recovery(
    entries: &[CacheEntry],
    policy: &MaintenancePolicy,
    run_started_at: &str,
    repository_limit_bytes: i64,
    raw_keys: &[String],
    active_runs: &[ActiveRun],
    verified_head_sha: Option<&str>,
    ancestry: Option<&BTreeSet<(String, String)>>,
) -> Result<JsonValue, String> {
    if repository_limit_bytes <= 0 {
        return Err("recovery requires a verified positive repository budget".to_string());
    }
    let keys = if raw_keys.is_empty() {
        Vec::new()
    } else {
        validate_current_keys(raw_keys)?
    };
    let (protection_started_at, cutoff) = compute_protection_cutoff(run_started_at, active_runs)?;
    let mut workspaces = plan_workspace_recovery(entries, policy, &keys, cutoff)?;
    let mut dependencies = plan_dependency_retention(entries, policy, cutoff, None);
    let mut retired =
        plan_namespace_retirement(entries, policy, cutoff, &dependencies.protected_ids);

    let mut deletions = Vec::new();
    deletions.extend(workspaces.delete.iter().cloned());
    deletions.extend(dependencies.delete.iter().cloned());
    deletions.extend(retired.delete.iter().cloned());

    let observed: i64 = entries.iter().map(|e| e.size_in_bytes).sum();
    let initial_del_bytes: i64 = deletions.iter().map(entry_size_of).sum();
    let mut projected = observed - initial_del_bytes;
    let headroom = policy.dependency_rotation_headroom_bytes;
    let resident_target = (repository_limit_bytes - headroom).max(0);
    let normal_deletions: BTreeSet<i64> = deletions.iter().filter_map(entry_id_of).collect();
    let mut family_bytes: BTreeMap<String, i64> = BTreeMap::new();
    for entry in entries {
        if managed(entry, policy)
            && !normal_deletions.contains(&entry.id)
            && let Some(fam) = family_for_key(&entry.key)
        {
            *family_bytes.entry(fam.to_string()).or_insert(0) += entry.size_in_bytes;
        }
    }

    let mut pressure_sorted = workspaces.pressure_candidates.clone();
    pressure_sorted.sort_by_key(|(e, _)| (e.created_ts, e.id));
    for (entry, mut cand) in pressure_sorted {
        let name = family_for_key(&entry.key).unwrap_or("unknown");
        let max_b = policy.families.get(name).map_or(i64::MAX, |b| b.max_bytes);
        let family_pressure = family_bytes.get(name).copied().unwrap_or(0) > max_b;
        if projected <= resident_target && !family_pressure {
            continue;
        }
        let reason = if family_pressure {
            "workspace family compressed-byte budget"
        } else {
            "dependency rotation headroom"
        };
        if let JsonValue::Object(ref mut obj) = cand {
            obj.insert("reason".to_string(), JsonValue::Str(reason.to_string()));
        }
        deletions.push(cand);
        projected -= entry.size_in_bytes;
        *family_bytes.entry(name.to_string()).or_insert(0) -= entry.size_in_bytes;
    }

    let entries_by_id: BTreeMap<i64, &CacheEntry> = entries.iter().map(|e| (e.id, e)).collect();

    let any_family_over = policy
        .families
        .iter()
        .any(|(name, spec)| family_bytes.get(name).copied().unwrap_or(0) > spec.max_bytes);
    if projected > resident_target || any_family_over {
        let successors = workspace_lineage_successors(
            entries,
            policy,
            &workspaces,
            &keys,
            verified_head_sha,
            ancestry,
        )?;
        let mut order: Vec<i64> = successors.keys().copied().collect();
        order.sort_by_key(|id| workspaces.recoveries.get(id).map(|e| (e.created_ts, *id)));
        for id in order {
            let old = &workspaces.recoveries[&id];
            let successor = &successors[&id];
            let name = family_for_key(&old.key).unwrap_or("unknown");
            let max_b = policy.families.get(name).map_or(i64::MAX, |b| b.max_bytes);
            if protected_by_activity(old, cutoff)
                || (projected <= resident_target
                    && family_bytes.get(name).copied().unwrap_or(0) <= max_b)
            {
                continue;
            }
            deletions.push(old.to_json_with_extra(&[
                ("workspace_family", JsonValue::Str(name.to_string())),
                ("recovery_id", JsonValue::Int(successor.id)),
                (
                    "reason",
                    JsonValue::Str("verified ancestor workspace compatibility".to_string()),
                ),
            ]));
            let old_compat = compatibility(old);
            rewrite_recovery_id_for_compat(
                &mut deletions,
                &entries_by_id,
                &old_compat,
                successor.id,
                |e| managed(e, policy),
            );
            projected -= old.size_in_bytes;
            *family_bytes.entry(name.to_string()).or_insert(0) -= old.size_in_bytes;
            let mut lin = BTreeMap::new();
            lin.insert("retired_id".to_string(), JsonValue::Int(id));
            lin.insert("recovery_id".to_string(), JsonValue::Int(successor.id));
            lin.insert(
                "source".to_string(),
                JsonValue::Str(source_sha_of(&old.key).to_string()),
            );
            lin.insert(
                "successor_source".to_string(),
                JsonValue::Str(source_sha_of(&successor.key).to_string()),
            );
            lin.insert(
                "verified_head_sha".to_string(),
                verified_head_sha
                    .map(|s| JsonValue::Str(s.to_string()))
                    .unwrap_or(JsonValue::Null),
            );
            workspaces.source_lineage.push(JsonValue::Object(lin));
        }
    }

    if projected > resident_target {
        let dep_successors = dormant_dependency_env_successors(&dependencies.recoveries, policy);
        let dep_anchors: BTreeMap<i64, CacheEntry> = dependencies
            .recoveries
            .iter()
            .map(|e| (e.id, e.clone()))
            .collect();
        let mut order: Vec<i64> = dep_successors.keys().copied().collect();
        order.sort_by_key(|id| dep_anchors.get(id).map(|e| (e.created_ts, *id)));
        for id in order {
            let old = &dep_anchors[&id];
            let successor = &dep_successors[&id];
            if protected_by_activity(old, cutoff) || projected <= resident_target {
                continue;
            }
            deletions.push(old.to_json_with_extra(&[
                ("recovery_id", JsonValue::Int(successor.id)),
                (
                    "reason",
                    JsonValue::Str("dormant superseded dependency environment".to_string()),
                ),
            ]));
            let old_compat = compatibility(old);
            rewrite_recovery_id_for_compat(
                &mut deletions,
                &entries_by_id,
                &old_compat,
                successor.id,
                |e| {
                    rust_namespace(e, policy)
                        .is_some_and(|ns| policy.dependency_platforms.contains_key(&ns))
                },
            );
            projected -= old.size_in_bytes;
            let mut lin = BTreeMap::new();
            lin.insert("retired_id".to_string(), JsonValue::Int(id));
            lin.insert("recovery_id".to_string(), JsonValue::Int(successor.id));
            lin.insert(
                "namespace".to_string(),
                rust_namespace(old, policy)
                    .map(JsonValue::Str)
                    .unwrap_or(JsonValue::Null),
            );
            dependencies
                .environment_lineage
                .push(JsonValue::Object(lin));
        }
    }

    let img_headroom = policy.retired_image_pre_eviction_headroom_bytes;
    let image_rotation_target = (repository_limit_bytes - img_headroom).max(0);
    let already_deleting: BTreeSet<i64> = deletions.iter().filter_map(entry_id_of).collect();
    if projected > image_rotation_target {
        let mut candidates: Vec<&CacheEntry> = entries
            .iter()
            .filter(|e| {
                rust_namespace(e, policy)
                    .is_some_and(|ns| policy.retired_image_namespaces.contains(&ns))
                    && !already_deleting.contains(&e.id)
                    && !dependencies.protected_ids.contains(&e.id)
                    && e.size_in_bytes > 0
                    && !protected_by_activity(e, cutoff)
            })
            .collect();
        candidates.sort_by_key(|e| (e.last_accessed_ts, e.created_ts, e.id));
        for old in candidates {
            if projected <= image_rotation_target {
                break;
            }
            let ns = rust_namespace(old, policy).unwrap_or_default();
            let repl = policy
                .retired_namespaces
                .get(&ns)
                .cloned()
                .unwrap_or_default();
            deletions.push(old.to_json_with_extra(&[
                (
                    "reason",
                    JsonValue::Str("high-watermark retired image pre-eviction".to_string()),
                ),
                ("superseded_by_family", JsonValue::Str(repl)),
            ]));
            projected -= old.size_in_bytes;
            retired.pre_evicted_ids.push(old.id);
        }
    }

    sort_deletions_json(&mut deletions);
    let deleted_ids: BTreeSet<i64> = deletions.iter().filter_map(entry_id_of).collect();

    workspaces
        .protected_ids
        .retain(|id| !deleted_ids.contains(id));
    workspaces.protected_bytes = entries
        .iter()
        .filter(|e| workspaces.protected_ids.contains(&e.id))
        .map(|e| e.size_in_bytes)
        .sum();
    workspaces
        .recoveries
        .retain(|id, _| !deleted_ids.contains(id));
    workspaces.delete = deletions
        .iter()
        .filter(|v| {
            entry_id_of(v)
                .and_then(|id| entries_by_id.get(&id))
                .is_some_and(|e| managed(e, policy))
        })
        .cloned()
        .collect();
    workspaces.projected_bytes = entries
        .iter()
        .filter(|e| managed(e, policy) && !deleted_ids.contains(&e.id))
        .map(|e| e.size_in_bytes)
        .sum();

    dependencies
        .protected_ids
        .retain(|id| !deleted_ids.contains(id));
    dependencies.protected_bytes = entries
        .iter()
        .filter(|e| dependencies.protected_ids.contains(&e.id))
        .map(|e| e.size_in_bytes)
        .sum();
    dependencies
        .recoveries
        .retain(|e| !deleted_ids.contains(&e.id));
    dependencies.delete = deletions
        .iter()
        .filter(|v| {
            entry_id_of(v)
                .and_then(|id| entries_by_id.get(&id))
                .and_then(|e| rust_namespace(e, policy))
                .is_some_and(|ns| policy.dependency_platforms.contains_key(&ns))
        })
        .cloned()
        .collect();
    dependencies.projected_bytes = entries
        .iter()
        .filter(|e| {
            rust_namespace(e, policy)
                .is_some_and(|ns| policy.dependency_platforms.contains_key(&ns))
                && !deleted_ids.contains(&e.id)
        })
        .map(|e| e.size_in_bytes)
        .sum();

    retired.delete = deletions
        .iter()
        .filter(|v| {
            entry_id_of(v)
                .and_then(|id| entries_by_id.get(&id))
                .and_then(|e| rust_namespace(e, policy))
                .is_some_and(|ns| policy.retired_namespaces.contains_key(&ns))
        })
        .cloned()
        .collect();
    retired.projected_bytes = entries
        .iter()
        .filter(|e| {
            rust_namespace(e, policy).is_some_and(|ns| policy.retired_namespaces.contains_key(&ns))
                && !deleted_ids.contains(&e.id)
        })
        .map(|e| e.size_in_bytes)
        .sum();

    let mut families_map = BTreeMap::new();
    let (mut max_total, mut over_total) = (0i64, 0i64);
    for (name, spec) in &policy.families {
        let owned_fam: Vec<&CacheEntry> = entries
            .iter()
            .filter(|e| managed(e, policy) && family_for_key(&e.key) == Some(name.as_str()))
            .collect();
        let p_bytes: i64 = owned_fam
            .iter()
            .filter(|e| workspaces.protected_ids.contains(&e.id))
            .map(|e| e.size_in_bytes)
            .sum();
        let over = (p_bytes - spec.max_bytes).max(0);
        max_total += spec.max_bytes;
        over_total += over;
        let mut fm = BTreeMap::new();
        fm.insert(
            "managed_bytes".to_string(),
            JsonValue::Int(owned_fam.iter().map(|e| e.size_in_bytes).sum()),
        );
        fm.insert(
            "managed_count".to_string(),
            JsonValue::Int(owned_fam.len() as i64),
        );
        fm.insert("max_bytes".to_string(), JsonValue::Int(spec.max_bytes));
        fm.insert("protected_bytes".to_string(), JsonValue::Int(p_bytes));
        fm.insert(
            "protected_over_budget_bytes".to_string(),
            JsonValue::Int(over),
        );
        fm.insert(
            "projected_bytes".to_string(),
            JsonValue::Int(
                owned_fam
                    .iter()
                    .filter(|e| !deleted_ids.contains(&e.id))
                    .map(|e| e.size_in_bytes)
                    .sum(),
            ),
        );
        families_map.insert(name.clone(), JsonValue::Object(fm));
    }

    let anchored: BTreeSet<&str> = keys.iter().filter_map(|k| family_for_key(k)).collect();
    let unanchored: Vec<JsonValue> = policy
        .families
        .keys()
        .filter(|k| !anchored.contains(k.as_str()))
        .map(|k| JsonValue::Str(k.clone()))
        .collect();
    let mut active_run_ids: Vec<i64> = active_runs.iter().map(|r| r.id).collect();
    active_run_ids.sort();
    let single_key = if keys.len() == 1 {
        JsonValue::Str(keys[0].clone())
    } else {
        JsonValue::Null
    };

    let mut rot = BTreeMap::new();
    rot.insert(
        "effective_repository_budget_bytes".to_string(),
        JsonValue::Int(repository_limit_bytes),
    );
    rot.insert(
        "dependency_headroom_target_bytes".to_string(),
        JsonValue::Int(headroom),
    );
    rot.insert(
        "resident_target_bytes".to_string(),
        JsonValue::Int(resident_target),
    );
    rot.insert(
        "retired_image_pre_eviction_headroom_bytes".to_string(),
        JsonValue::Int(img_headroom),
    );
    rot.insert(
        "retired_image_target_bytes".to_string(),
        JsonValue::Int(image_rotation_target),
    );
    rot.insert(
        "observed_repository_bytes".to_string(),
        JsonValue::Int(observed),
    );
    rot.insert(
        "projected_repository_bytes".to_string(),
        JsonValue::Int(projected),
    );
    rot.insert(
        "projected_available_repository_bytes".to_string(),
        JsonValue::Int((repository_limit_bytes - projected).max(0)),
    );
    rot.insert(
        "projected_headroom_deficit_bytes".to_string(),
        JsonValue::Int((projected + headroom - repository_limit_bytes).max(0)),
    );

    let mut out = BTreeMap::new();
    out.insert(
        "managed_bytes".to_string(),
        JsonValue::Int(workspaces.managed_bytes),
    );
    out.insert(
        "managed_count".to_string(),
        JsonValue::Int(workspaces.managed_count as i64),
    );
    out.insert("max_bytes".to_string(), JsonValue::Int(max_total));
    out.insert(
        "protected_ids".to_string(),
        JsonValue::Array(
            workspaces
                .protected_ids
                .iter()
                .map(|&id| JsonValue::Int(id))
                .collect(),
        ),
    );
    out.insert(
        "protected_bytes".to_string(),
        JsonValue::Int(workspaces.protected_bytes),
    );
    out.insert(
        "protected_over_budget_bytes".to_string(),
        JsonValue::Int(over_total),
    );
    out.insert(
        "projected_bytes".to_string(),
        JsonValue::Int(workspaces.projected_bytes),
    );
    out.insert(
        "current_keys".to_string(),
        JsonValue::Array(keys.into_iter().map(JsonValue::Str).collect()),
    );
    out.insert("current_key".to_string(), single_key);
    out.insert("families".to_string(), JsonValue::Object(families_map));
    out.insert(
        "unanchored_families".to_string(),
        JsonValue::Array(unanchored),
    );
    out.insert(
        "run_created_at".to_string(),
        JsonValue::Str(run_started_at.to_string()),
    );
    out.insert(
        "protection_started_at".to_string(),
        JsonValue::Str(protection_started_at),
    );
    out.insert(
        "active_run_ids".to_string(),
        JsonValue::Array(active_run_ids.into_iter().map(JsonValue::Int).collect()),
    );
    out.insert("workspace_recovery".to_string(), workspaces.to_json());
    out.insert("dependencies".to_string(), dependencies.to_json(true));
    out.insert("retired_namespaces".to_string(), retired.to_json());
    out.insert("delete".to_string(), JsonValue::Array(deletions));
    out.insert("rotation".to_string(), JsonValue::Object(rot));
    Ok(JsonValue::Object(out))
}
