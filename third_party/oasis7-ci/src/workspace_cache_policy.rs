//! Workspace cache capacity admission, trusted-writer validation, dependency reserve,
//! production decision, and save observation policies.

use std::collections::{BTreeMap, BTreeSet};

use crate::json_lite::JsonValue;
use crate::workspace_cache::{
    CachePolicyConfig, family_for_key, is_current_key, is_hex, is_supported_key,
};

pub(crate) fn evaluate_save_or_writer_policy(
    cfg: &CachePolicyConfig,
    entries_arr: &[JsonValue],
    key: &str,
    upload_bytes: i64,
    repository_limit_bytes: Option<i64>,
    reserved_repository_bytes: i64,
    writer_mode: bool,
) -> Result<JsonValue, String> {
    let Some(name) = family_for_key(key) else {
        return Err("workspace cache key is outside the current managed schema".to_string());
    };
    if !(is_current_key(key) || key.starts_with("ordinary-workspace-v1-")) {
        return Err("workspace cache key is outside the current managed schema".to_string());
    }
    if upload_bytes <= 0 {
        return Err("cache upload bound must be positive bytes".to_string());
    }
    if reserved_repository_bytes < 0 {
        return Err("repository rotation reserve must be nonnegative bytes".to_string());
    }
    let spec = cfg
        .families
        .get(name)
        .ok_or_else(|| format!("policy missing family specification for '{name}'"))?;

    let key_stem = key.rsplit_once('-').map_or(key, |(s, _)| s);
    let mut observed: i64 = 0;
    let mut family_bytes: i64 = 0;
    let mut family_has_exact_key = false;
    let mut compatible_ids: Vec<i64> = Vec::new();

    for ent_val in entries_arr {
        let ent = ent_val
            .as_object()
            .ok_or("cache inventory entry must be an object")?;
        let sz = ent
            .get("size_in_bytes")
            .and_then(JsonValue::as_int)
            .ok_or("cache entry missing integer size_in_bytes")?;
        let ekey = ent
            .get("key")
            .and_then(JsonValue::as_str)
            .ok_or("cache entry missing string key")?;
        let eref = ent
            .get("ref")
            .and_then(JsonValue::as_str)
            .ok_or("cache entry missing string ref")?;
        let eid = ent
            .get("id")
            .and_then(JsonValue::as_int)
            .ok_or("cache entry missing integer id")?;
        observed += sz;
        if eref == cfg.main_ref && family_for_key(ekey) == Some(name) {
            family_bytes += sz;
            if ekey == key {
                family_has_exact_key = true;
            }
            if ekey.rsplit_once('-').map_or(ekey, |(s, _)| s) == key_stem {
                compatible_ids.push(eid);
            }
        }
    }
    compatible_ids.sort_unstable();
    let compat_count = i64::try_from(compatible_ids.len()).unwrap_or(0);
    let migration = name == "ecs" && compatible_ids.is_empty();
    let family_limit = if migration {
        spec.migration_bytes
            .unwrap_or_else(|| spec.rotation_bytes())
    } else {
        spec.rotation_bytes()
    };
    let projected = observed + upload_bytes;
    let projected_family = family_bytes + upload_bytes;
    let valid_limit = repository_limit_bytes.filter(|&l| l > 0);

    let mut report = BTreeMap::new();
    let mut allowed = false;
    let mut reason: Option<String> = None;
    if let Some(lim) = valid_limit {
        if projected > lim {
            reason = Some("repository cache capacity gap".to_string());
        } else if projected + reserved_repository_bytes > lim {
            reason = Some("dependency rotation headroom".to_string());
        } else if family_has_exact_key {
            reason = Some("existing immutable key".to_string());
        } else if upload_bytes > spec.max_upload_bytes {
            reason = Some(format!("{name} single upload budget"));
        } else if projected_family > family_limit {
            reason = Some(format!("{name} main family rotation budget"));
        } else {
            allowed = true;
        }
    } else {
        reason = Some("repository cache quota unavailable or invalid".to_string());
    }

    if writer_mode && name != "ordinary" && allowed {
        let lim = valid_limit.unwrap();
        let ord_max = cfg
            .families
            .get("ordinary")
            .map_or(0, |s| s.max_upload_bytes);
        let slot = ord_max.min(lim / 10);
        report.insert(
            "ordinary_workspace_reserved_bytes".to_string(),
            JsonValue::Int(slot),
        );
        if projected + reserved_repository_bytes + slot > lim {
            allowed = false;
            reason = Some("ordinary workspace headroom".to_string());
        }
    }

    report.insert("capacity_allowed".to_string(), JsonValue::Bool(allowed));
    report.insert("family".to_string(), JsonValue::Str(name.to_string()));
    report.insert(
        "effective_repository_budget_bytes".to_string(),
        repository_limit_bytes.map_or(JsonValue::Null, JsonValue::Int),
    );
    report.insert(
        "observed_repository_bytes".to_string(),
        JsonValue::Int(observed),
    );
    report.insert(
        "projected_repository_bytes".to_string(),
        JsonValue::Int(projected),
    );
    report.insert(
        "reserved_repository_bytes".to_string(),
        JsonValue::Int(reserved_repository_bytes),
    );
    report.insert(
        "projected_available_repository_bytes".to_string(),
        valid_limit.map_or(JsonValue::Null, |lim| {
            JsonValue::Int((lim - projected).max(0))
        }),
    );
    report.insert(
        "projected_repository_bytes_with_reserve".to_string(),
        JsonValue::Int(projected + reserved_repository_bytes),
    );
    report.insert(
        "new_payload_upload_bound_bytes".to_string(),
        JsonValue::Int(upload_bytes),
    );
    report.insert(
        "projected_family_bytes".to_string(),
        JsonValue::Int(projected_family),
    );
    report.insert(
        "single_upload_limit_bytes".to_string(),
        JsonValue::Int(spec.max_upload_bytes),
    );
    report.insert(
        "family_resident_limit_bytes".to_string(),
        JsonValue::Int(spec.max_bytes()),
    );
    report.insert(
        "family_rotation_limit_bytes".to_string(),
        JsonValue::Int(spec.rotation_bytes()),
    );
    report.insert(
        "family_migration_limit_bytes".to_string(),
        spec.migration_bytes.map_or(JsonValue::Null, JsonValue::Int),
    );
    report.insert(
        "family_limit_bytes".to_string(),
        JsonValue::Int(family_limit),
    );
    report.insert(
        "migration_admission".to_string(),
        JsonValue::Bool(migration),
    );
    report.insert(
        "admission_basis".to_string(),
        JsonValue::Str(
            if migration {
                "new ECS compatibility migration"
            } else {
                "normal family rotation"
            }
            .to_string(),
        ),
    );
    report.insert(
        "compatible_generations".to_string(),
        JsonValue::Int(compat_count),
    );
    report.insert(
        "rotation_required".to_string(),
        JsonValue::Bool(compat_count >= spec.keep_generations),
    );
    report.insert(
        "compatible_cache_ids".to_string(),
        JsonValue::Array(compatible_ids.into_iter().map(JsonValue::Int).collect()),
    );
    if let Some(r) = reason {
        report.insert("reason".to_string(), JsonValue::Str(r));
    }
    Ok(JsonValue::Object(report))
}

pub(crate) fn verify_trusted_writer(
    cfg: &CachePolicyConfig,
    scope: &str,
    key: &str,
    env_map: &BTreeMap<String, JsonValue>,
    event_payload: Option<&JsonValue>,
    retry: bool,
) -> Result<(), String> {
    let get_env = |k: &str| -> &str { env_map.get(k).and_then(JsonValue::as_str).unwrap_or("") };
    let repository = get_env("GITHUB_REPOSITORY");
    let sha = get_env("GITHUB_SHA");
    let event = get_env("GITHUB_EVENT_NAME");
    let expected_job = if retry {
        cfg.ordinary_retry_job.as_str()
    } else {
        cfg.writers
            .get(scope)
            .ok_or_else(|| format!("unknown workspace cache scope '{scope}'"))?
            .as_str()
    };

    let mut allowed_refs: BTreeSet<String> = cfg
        .workflows
        .iter()
        .map(|wf| format!("{repository}/{wf}@{}", cfg.main_ref))
        .collect();
    if scope == "ordinary" && (event == "push" || event == "schedule") {
        for wf in &cfg.ordinary_extra_workflows {
            allowed_refs.insert(format!("{repository}/{wf}@{}", cfg.main_ref));
        }
    }

    let cache_mode = env_map
        .get("ACTIONS_CACHE_MODE")
        .and_then(JsonValue::as_str)
        .unwrap_or("write");
    if get_env("GITHUB_ACTIONS") != "true"
        || get_env("GITHUB_REF") != cfg.main_ref
        || get_env("GITHUB_JOB") != expected_job
        || !matches!(event, "push" | "schedule" | "workflow_dispatch")
        || get_env("GITHUB_WORKFLOW_SHA") != sha
        || !is_hex(sha, 40)
        || !allowed_refs.contains(get_env("GITHUB_WORKFLOW_REF"))
        || !is_supported_key(scope, key)
        || !key.ends_with(&format!("-{sha}"))
        || !matches!(cache_mode, "write" | "write-only")
    {
        return Err(
            "workspace staging requires the matching current trusted main Rust writer".to_string(),
        );
    }
    if event == "workflow_dispatch" {
        let is_full = event_payload
            .and_then(JsonValue::as_object)
            .and_then(|o| o.get("inputs"))
            .and_then(JsonValue::as_object)
            .and_then(|inp| inp.get("run_mode"))
            .and_then(JsonValue::as_str)
            == Some("full");
        if !is_full {
            return Err("manual workspace staging requires run_mode=full".to_string());
        }
    }
    Ok(())
}

fn inspect_active_ordinary_writer(
    cfg: &CachePolicyConfig,
    jobs: &[JsonValue],
) -> Result<(&'static str, bool), String> {
    let ord_writer = cfg
        .writers
        .get("ordinary")
        .map_or("oasis7-test-build-trusted", String::as_str);
    let mut writer_conclusions = BTreeSet::new();
    let mut maintenance_conclusions = BTreeSet::new();
    let mut retry_completed = false;
    let mut pending_selection = false;

    for job_val in jobs {
        let job = job_val
            .as_object()
            .ok_or("invalid active writer job entry")?;
        let name = job
            .get("name")
            .and_then(JsonValue::as_str)
            .ok_or("invalid active writer job entry")?;
        let leaf = name.rsplit(" / ").next().unwrap_or(name);
        let completed = job.get("status").and_then(JsonValue::as_str) == Some("completed");
        let conclusion = job
            .get("conclusion")
            .and_then(JsonValue::as_str)
            .unwrap_or("");
        if cfg.active_writer_pipeline_jobs.contains(leaf) {
            if !completed {
                return Ok(("active_writer", false));
            }
            if leaf == ord_writer {
                writer_conclusions.insert(conclusion.to_string());
            } else if leaf == "cache-maintenance" {
                maintenance_conclusions.insert(conclusion.to_string());
            } else if leaf == cfg.ordinary_retry_job {
                retry_completed = true;
            }
        } else if !cfg.formal_trusted_writer_jobs.contains(leaf)
            && cfg.pre_writer_jobs.contains(leaf)
            && !completed
        {
            pending_selection = true;
        }
    }

    if writer_conclusions.contains("success") {
        if retry_completed {
            return Ok(("settled_no_writer", true));
        }
        if !maintenance_conclusions.is_empty() && !maintenance_conclusions.contains("success") {
            return Ok(("settled_no_writer", true));
        }
        return Ok(("active_writer", true));
    }
    if !writer_conclusions.is_empty() {
        return Ok(("settled_no_writer", false));
    }
    if jobs.is_empty() || pending_selection {
        return Ok(("pending_selection", false));
    }
    Ok(("settled_no_writer", false))
}

pub(crate) fn evaluate_production_decision(
    cfg: &CachePolicyConfig,
    entries: &[JsonValue],
    runs: &[JsonValue],
    prefix: &str,
    key: &str,
    is_push: bool,
) -> Result<&'static str, String> {
    let prefix_present = entries.iter().any(|e| {
        let Some(o) = e.as_object() else {
            return false;
        };
        o.get("ref").and_then(JsonValue::as_str) == Some(cfg.main_ref.as_str())
            && o.get("size_in_bytes")
                .and_then(JsonValue::as_int)
                .unwrap_or(0)
                > 0
            && o.get("key")
                .and_then(JsonValue::as_str)
                .is_some_and(|k| is_current_key(k) && k.starts_with(prefix))
    });
    if prefix_present {
        return Ok("present");
    }
    if key.len() < 40 {
        return Err("requested ordinary cache key missing 40-hex commit suffix".to_string());
    }
    let sha_tail = &key[key.len() - 40..];
    for run_val in runs {
        let run = run_val
            .as_object()
            .ok_or("active run entry must be an object")?;
        let path = run.get("path").and_then(JsonValue::as_str).unwrap_or("");
        let head_sha = run
            .get("head_sha")
            .and_then(JsonValue::as_str)
            .unwrap_or("");
        let head_branch = run
            .get("head_branch")
            .and_then(JsonValue::as_str)
            .unwrap_or("");
        let event = run.get("event").and_then(JsonValue::as_str).unwrap_or("");
        if cfg.workflows.contains(path)
            && head_sha == sha_tail
            && head_branch == "main"
            && matches!(event, "push" | "schedule" | "workflow_dispatch")
        {
            let jobs = run
                .get("jobs")
                .and_then(JsonValue::as_array)
                .ok_or("active run missing jobs array")?;
            let (state, _) = inspect_active_ordinary_writer(cfg, jobs)?;
            if state == "active_writer" || (state == "pending_selection" && is_push) {
                return Ok("deferred");
            }
        }
    }
    Ok("produce")
}

pub(crate) fn evaluate_dependency_reserve(
    cfg: &CachePolicyConfig,
    entries: &[JsonValue],
    runs: &[JsonValue],
    pending: bool,
    current_run_id: Option<&str>,
    rust_image_dep_ns: &str,
) -> Result<JsonValue, String> {
    let ceiling = cfg.dependency_rotation_headroom_bytes;
    let mut prefixes = Vec::new();
    if pending {
        prefixes.push("ci-ordinary-image-".to_string());
    }
    let ord_writer = cfg
        .writers
        .get("ordinary")
        .map_or("oasis7-test-build-trusted", String::as_str);

    for run_val in runs {
        let run = run_val
            .as_object()
            .ok_or("active run entry must be an object")?;
        if run.get("head_branch").and_then(JsonValue::as_str) != Some("main") {
            continue;
        }
        let path = run.get("path").and_then(JsonValue::as_str).unwrap_or("");
        if !cfg.dependency_reserve_workflows.contains(path) {
            continue;
        }
        let run_id_str = match run.get("id") {
            Some(JsonValue::Int(n)) => n.to_string(),
            Some(JsonValue::Str(s)) => s.clone(),
            _ => String::new(),
        };
        let jobs = run
            .get("jobs")
            .and_then(JsonValue::as_array)
            .ok_or("active run missing jobs array")?;
        for job_val in jobs {
            let job = job_val.as_object().ok_or("job entry must be an object")?;
            if job.get("status").and_then(JsonValue::as_str) == Some("completed") {
                continue;
            }
            let raw_name = job.get("name").and_then(JsonValue::as_str).unwrap_or("");
            let after_slash = raw_name.rsplit(" / ").next().unwrap_or(raw_name);
            let base_name = after_slash.split(" (").next().unwrap_or(after_slash);
            if base_name == "rust-image-component-cache" {
                let prof = raw_name
                    .split_once(" (")
                    .map_or("", |(_, tail)| tail)
                    .split(',')
                    .next()
                    .unwrap_or("")
                    .trim_end_matches(')');
                let pfx = cfg
                    .component_profile_prefixes
                    .get(prof)
                    .map_or("unknown-component", String::as_str);
                prefixes.push(pfx.to_string());
            } else if base_name == "rust-image-native-cache" {
                prefixes.push(rust_image_dep_ns.to_string());
            } else if let Some(pfx) = cfg.dependency_writer_prefixes.get(base_name) {
                prefixes.push(pfx.clone());
            } else if base_name == ord_writer && Some(run_id_str.as_str()) != current_run_id {
                prefixes.push("ci-ordinary-image-".to_string());
            }
        }
    }

    let mut newest: Vec<&BTreeMap<String, JsonValue>> = Vec::new();
    for e in entries {
        newest.push(e.as_object().ok_or("cache entry must be an object")?);
    }
    newest.sort_by(|a, b| {
        let ca = a
            .get("created_at")
            .and_then(JsonValue::as_str)
            .unwrap_or("");
        let cb = b
            .get("created_at")
            .and_then(JsonValue::as_str)
            .unwrap_or("");
        cb.cmp(ca)
    });

    let mut sum: i64 = 0;
    for pfx in &prefixes {
        let full_pfx = format!("v0-rust-{pfx}");
        let est = newest
            .iter()
            .find(|item| {
                item.get("ref").and_then(JsonValue::as_str) == Some(cfg.main_ref.as_str())
                    && item
                        .get("size_in_bytes")
                        .and_then(JsonValue::as_int)
                        .unwrap_or(0)
                        > 0
                    && item
                        .get("key")
                        .and_then(JsonValue::as_str)
                        .is_some_and(|k| k.starts_with(&full_pfx))
            })
            .and_then(|item| item.get("size_in_bytes"))
            .and_then(JsonValue::as_int)
            .unwrap_or(ceiling);
        sum = sum.saturating_add(est);
    }
    let reserved = ceiling.min(sum);

    let mut out = BTreeMap::new();
    out.insert(
        "reserved_repository_bytes".to_string(),
        JsonValue::Int(reserved),
    );
    out.insert(
        "pending_dependency_prefixes".to_string(),
        JsonValue::Array(prefixes.into_iter().map(JsonValue::Str).collect()),
    );
    Ok(JsonValue::Object(out))
}

pub(crate) fn evaluate_observe_save(
    cfg: &CachePolicyConfig,
    scope: &str,
    key: &str,
    entries: &[JsonValue],
) -> Result<JsonValue, String> {
    if !is_current_key(key) || family_for_key(key) != Some(scope) {
        return Err("workspace key is outside the current family schema".to_string());
    }
    let mut matches = Vec::new();
    for e in entries {
        let o = e.as_object().ok_or("cache entry must be an object")?;
        if o.get("key").and_then(JsonValue::as_str) == Some(key)
            && o.get("ref").and_then(JsonValue::as_str) == Some(cfg.main_ref.as_str())
        {
            matches.push(o);
        }
    }
    let mut out = BTreeMap::new();
    out.insert("requested_key".to_string(), JsonValue::Str(key.to_string()));
    out.insert("inventory_complete".to_string(), JsonValue::Bool(true));
    out.insert(
        "matching_entries".to_string(),
        JsonValue::Int(i64::try_from(matches.len()).unwrap_or(0)),
    );
    if matches.len() != 1
        || matches[0]
            .get("size_in_bytes")
            .and_then(JsonValue::as_int)
            .unwrap_or(0)
            <= 0
    {
        out.insert("saved_confirmed".to_string(), JsonValue::Bool(false));
        out.insert(
            "reason".to_string(),
            JsonValue::Str("saved cache is missing, empty or has ambiguous versions".to_string()),
        );
        return Ok(JsonValue::Object(out));
    }
    let m = matches[0];
    out.insert("saved_confirmed".to_string(), JsonValue::Bool(true));
    out.insert(
        "cache_id".to_string(),
        m.get("id").cloned().unwrap_or(JsonValue::Null),
    );
    out.insert(
        "cache_version".to_string(),
        m.get("version").cloned().unwrap_or(JsonValue::Null),
    );
    out.insert(
        "remote_compressed_bytes".to_string(),
        m.get("size_in_bytes").cloned().unwrap_or(JsonValue::Null),
    );
    out.insert(
        "created_at".to_string(),
        m.get("created_at").cloned().unwrap_or(JsonValue::Null),
    );
    Ok(JsonValue::Object(out))
}
