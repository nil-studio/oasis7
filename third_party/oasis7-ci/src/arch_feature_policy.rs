//! Native workspace Cargo Feature inventory and `feature_policy` gate (`oasis7-ci check-graph`).
//!
//! Domain-neutral (`R1` zero business literals): projects normalized `cargo metadata --no-deps`
//! member feature/dependency facts and enforces two-step `pending -> active` policy transitions.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path};
use std::process::Command;

use crate::json_lite::{JsonValue, jput, jput_str, parse_json_strict};

pub const FEATURE_INVENTORY_REVISION: i64 = 1;
pub const FEATURE_POLICY_REVISION: i64 = 1;

fn expected_fact_len(tag: &str) -> Option<usize> {
    match tag {
        "feature" => Some(4),
        "feature-token" => Some(5),
        "internal-optional" | "internal-no-default" => Some(8),
        "internal-dependency-feature" => Some(9),
        _ => None,
    }
}

pub fn parse_feature_facts(doc: &JsonValue) -> Result<BTreeSet<Vec<String>>, String> {
    let obj = doc
        .as_object()
        .ok_or("invalid feature inventory document")?;
    if obj.len() != 2 || !obj.contains_key("revision") || !obj.contains_key("facts") {
        return Err("invalid feature inventory document".to_string());
    }
    if obj.get("revision").and_then(JsonValue::as_int) != Some(FEATURE_INVENTORY_REVISION) {
        return Err("invalid feature inventory document".to_string());
    }
    let rows = obj
        .get("facts")
        .and_then(JsonValue::as_array)
        .ok_or("invalid feature inventory document")?;
    let mut facts = BTreeSet::new();
    for row_val in rows {
        let arr = row_val
            .as_array()
            .ok_or("invalid exact feature inventory fact")?;
        if arr.is_empty() {
            return Err("invalid exact feature inventory fact".to_string());
        }
        let mut row = Vec::with_capacity(arr.len());
        for elem in arr {
            let s = elem
                .as_str()
                .ok_or("invalid exact feature inventory fact")?;
            if s.is_empty() || s == "*" {
                return Err("invalid exact feature inventory fact".to_string());
            }
            row.push(s.to_string());
        }
        if expected_fact_len(&row[0]) != Some(row.len()) {
            return Err("invalid exact feature inventory fact".to_string());
        }
        if !facts.insert(row) {
            return Err("duplicate feature inventory fact".to_string());
        }
    }
    Ok(facts)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeaturePolicyEntry {
    pub fact: Vec<String>,
    pub state: String,
    pub reason: String,
    pub owner_role: String,
    pub issue: i64,
    pub exit_condition: String,
}

fn is_valid_manifest_rel_path(raw: &str) -> bool {
    if raw.is_empty() || raw.starts_with('/') || raw.contains('\\') {
        return false;
    }
    let p = Path::new(raw);
    if p.file_name().and_then(|n| n.to_str()) != Some("Cargo.toml") {
        return false;
    }
    let mut parts = Vec::new();
    for comp in p.components() {
        match comp {
            Component::Normal(os) => {
                let Some(s) = os.to_str() else {
                    return false;
                };
                if s.is_empty() {
                    return false;
                }
                parts.push(s);
            }
            _ => return false,
        }
    }
    parts.join("/") == raw
}

pub fn parse_feature_policy_entries(
    doc: &JsonValue,
) -> Result<BTreeMap<Vec<String>, FeaturePolicyEntry>, String> {
    let obj = doc.as_object().ok_or("invalid feature policy document")?;
    if obj.len() != 2 || !obj.contains_key("revision") || !obj.contains_key("entries") {
        return Err("invalid feature policy document".to_string());
    }
    if obj.get("revision").and_then(JsonValue::as_int) != Some(FEATURE_POLICY_REVISION) {
        return Err("invalid feature policy document".to_string());
    }
    let entries_arr = obj
        .get("entries")
        .and_then(JsonValue::as_array)
        .ok_or("invalid feature policy document")?;
    let mut out = BTreeMap::new();
    let required_keys = [
        "exit_condition",
        "fact",
        "issue",
        "owner_role",
        "reason",
        "state",
    ];
    for item in entries_arr {
        let eobj = item.as_object().ok_or("invalid feature policy entry")?;
        if eobj.len() != required_keys.len() || required_keys.iter().any(|k| !eobj.contains_key(*k))
        {
            return Err("invalid feature policy entry".to_string());
        }
        let state = eobj
            .get("state")
            .and_then(JsonValue::as_str)
            .ok_or("invalid feature policy entry")?;
        if !matches!(state, "active" | "pending") {
            return Err("invalid feature policy entry".to_string());
        }
        let issue = eobj
            .get("issue")
            .and_then(JsonValue::as_int)
            .filter(|n| *n > 0)
            .ok_or("invalid feature policy entry")?;
        let reason = eobj
            .get("reason")
            .and_then(JsonValue::as_str)
            .filter(|s| !s.trim().is_empty())
            .ok_or("invalid feature policy entry")?;
        let owner_role = eobj
            .get("owner_role")
            .and_then(JsonValue::as_str)
            .filter(|s| !s.trim().is_empty())
            .ok_or("invalid feature policy entry")?;
        let exit_condition = eobj
            .get("exit_condition")
            .and_then(JsonValue::as_str)
            .filter(|s| !s.trim().is_empty())
            .ok_or("invalid feature policy entry")?;
        let fact_val = eobj.get("fact").ok_or("invalid feature policy entry")?;

        let mut single_doc = BTreeMap::new();
        jput(
            &mut single_doc,
            "revision",
            JsonValue::Int(FEATURE_INVENTORY_REVISION),
        );
        jput(
            &mut single_doc,
            "facts",
            JsonValue::Array(vec![fact_val.clone()]),
        );
        let parsed_set = parse_feature_facts(&JsonValue::Object(single_doc))?;
        let fact = parsed_set.into_iter().next().unwrap();
        if fact.iter().any(|v| v.contains('*')) {
            return Err("feature policy entries must not contain wildcards".to_string());
        }
        let manifest_indices: &[usize] = if matches!(fact[0].as_str(), "feature" | "feature-token")
        {
            &[2]
        } else {
            &[2, 4]
        };
        for &idx in manifest_indices {
            if !is_valid_manifest_rel_path(&fact[idx]) {
                return Err("invalid feature policy manifest identity".to_string());
            }
        }
        if out.contains_key(&fact) {
            return Err("duplicate feature policy entry".to_string());
        }
        out.insert(
            fact.clone(),
            FeaturePolicyEntry {
                fact,
                state: state.to_string(),
                reason: reason.to_string(),
                owner_role: owner_role.to_string(),
                issue,
                exit_condition: exit_condition.to_string(),
            },
        );
    }
    Ok(out)
}

pub fn feature_inventory_from_metadata(
    repo_root: &Path,
    metadata: &JsonValue,
) -> Result<JsonValue, String> {
    let root = repo_root
        .canonicalize()
        .map_err(|e| format!("cannot canonicalize repo_root: {e}"))?;
    let meta_obj = metadata.as_object().ok_or("invalid cargo metadata JSON")?;
    let member_arr = meta_obj
        .get("workspace_members")
        .and_then(JsonValue::as_array)
        .filter(|a| !a.is_empty())
        .ok_or("invalid workspace member inventory")?;
    let mut member_ids = BTreeSet::new();
    for m in member_arr {
        let id = m.as_str().ok_or("invalid workspace member inventory")?;
        if !member_ids.insert(id.to_string()) {
            return Err("invalid workspace member inventory".to_string());
        }
    }
    let packages = meta_obj
        .get("packages")
        .and_then(JsonValue::as_array)
        .ok_or("invalid cargo metadata packages")?;
    let members: Vec<&BTreeMap<String, JsonValue>> = packages
        .iter()
        .filter_map(JsonValue::as_object)
        .filter(|p| {
            p.get("id")
                .and_then(JsonValue::as_str)
                .is_some_and(|id| member_ids.contains(id))
        })
        .collect();
    if members.len() != member_ids.len() {
        return Err("missing or ambiguous workspace member identity".to_string());
    }

    let mut by_dir: BTreeMap<std::path::PathBuf, (String, String)> = BTreeMap::new();
    let mut identities: BTreeMap<String, (String, String)> = BTreeMap::new();
    let mut seen_identities = BTreeSet::new();

    for pkg in &members {
        let id = pkg
            .get("id")
            .and_then(JsonValue::as_str)
            .ok_or("missing package id")?;
        let name = pkg
            .get("name")
            .and_then(JsonValue::as_str)
            .ok_or("missing package name")?;
        let manifest_raw = pkg
            .get("manifest_path")
            .and_then(JsonValue::as_str)
            .ok_or("missing manifest_path")?;
        let manifest = Path::new(manifest_raw)
            .canonicalize()
            .map_err(|_| "workspace member manifest outside checkout".to_string())?;
        if manifest.file_name().and_then(|n| n.to_str()) != Some("Cargo.toml") {
            return Err("workspace member manifest outside checkout".to_string());
        }
        let rel = manifest
            .strip_prefix(&root)
            .map_err(|_| "workspace member manifest outside checkout".to_string())?;
        let rel_posix = rel
            .components()
            .filter_map(|c| match c {
                Component::Normal(os) => os.to_str(),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("/");
        let parent = manifest
            .parent()
            .ok_or("missing manifest parent")?
            .to_path_buf();
        let identity = (name.to_string(), rel_posix);
        if by_dir.contains_key(&parent) || !seen_identities.insert(identity.clone()) {
            return Err("ambiguous workspace member manifest".to_string());
        }
        by_dir.insert(parent, identity.clone());
        identities.insert(id.to_string(), identity);
    }

    let mut facts: BTreeSet<Vec<String>> = BTreeSet::new();
    for pkg in &members {
        let id = pkg.get("id").and_then(JsonValue::as_str).unwrap();
        let owner = identities.get(id).unwrap();
        let features = pkg
            .get("features")
            .and_then(JsonValue::as_object)
            .ok_or("invalid Cargo feature declaration")?;
        for (fname, fval) in features {
            let tokens = fval.as_array().ok_or("invalid Cargo feature declaration")?;
            facts.insert(vec![
                "feature".to_string(),
                owner.0.clone(),
                owner.1.clone(),
                fname.clone(),
            ]);
            for tok_val in tokens {
                let tok = tok_val
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or("invalid Cargo feature declaration")?;
                facts.insert(vec![
                    "feature-token".to_string(),
                    owner.0.clone(),
                    owner.1.clone(),
                    fname.clone(),
                    tok.to_string(),
                ]);
            }
        }
        let deps = pkg
            .get("dependencies")
            .and_then(JsonValue::as_array)
            .ok_or("invalid package dependencies")?;
        for dep_val in deps {
            let dep = dep_val
                .as_object()
                .ok_or("invalid normalized internal dependency")?;
            let Some(dep_path_str) = dep.get("path").and_then(JsonValue::as_str) else {
                continue;
            };
            let Ok(dep_dir) = Path::new(dep_path_str).canonicalize() else {
                continue;
            };
            let Some(dep_identity) = by_dir.get(&dep_dir) else {
                continue;
            };
            let dep_name = dep
                .get("name")
                .and_then(JsonValue::as_str)
                .ok_or("invalid normalized internal dependency")?;
            if dep_name != dep_identity.0 {
                return Err("internal dependency path/name mismatch".to_string());
            }
            let kind = match dep.get("kind") {
                None | Some(JsonValue::Null) => "normal",
                Some(JsonValue::Str(k)) if k == "build" => "build",
                Some(JsonValue::Str(k)) if k == "dev" => "dev",
                _ => return Err("invalid normalized internal dependency".to_string()),
            };
            let optional = dep
                .get("optional")
                .and_then(JsonValue::as_bool)
                .ok_or("invalid normalized internal dependency")?;
            let uses_default = dep
                .get("uses_default_features")
                .and_then(JsonValue::as_bool)
                .ok_or("invalid normalized internal dependency")?;
            let dep_feats = dep
                .get("features")
                .and_then(JsonValue::as_array)
                .ok_or("invalid normalized internal dependency")?;
            let target = match dep.get("target") {
                None | Some(JsonValue::Null) => "<unconditional>",
                Some(JsonValue::Str(t)) => t.as_str(),
                _ => return Err("invalid normalized internal dependency".to_string()),
            };
            let alias = match dep.get("rename") {
                Some(JsonValue::Str(r)) if !r.is_empty() => r.as_str(),
                _ => dep_name,
            };
            let base_edge = [
                owner.0.clone(),
                owner.1.clone(),
                dep_identity.0.clone(),
                dep_identity.1.clone(),
                kind.to_string(),
                target.to_string(),
                alias.to_string(),
            ];
            if optional {
                let mut f = vec!["internal-optional".to_string()];
                f.extend(base_edge.iter().cloned());
                facts.insert(f);
            }
            if !uses_default {
                let mut f = vec!["internal-no-default".to_string()];
                f.extend(base_edge.iter().cloned());
                facts.insert(f);
            }
            for ft_val in dep_feats {
                let ft = ft_val
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or("invalid normalized internal dependency")?;
                let mut f = vec!["internal-dependency-feature".to_string()];
                f.extend(base_edge.iter().cloned());
                f.push(ft.to_string());
                facts.insert(f);
            }
        }
    }

    let doc = facts_to_inventory_json(&facts);
    let _ = parse_feature_facts(&doc)?;
    Ok(doc)
}

pub fn inspect_feature_inventory(repo_root: &Path) -> Result<JsonValue, String> {
    let raw = run_clean_cmd(
        repo_root,
        &[
            "cargo",
            "metadata",
            "--offline",
            "--locked",
            "--no-deps",
            "--format-version",
            "1",
        ],
    )?;
    let meta = parse_json_strict(&raw)?;
    feature_inventory_from_metadata(repo_root, &meta)
}

pub fn compare_feature_inventories(
    baseline: &JsonValue,
    candidate: &JsonValue,
) -> Result<(JsonValue, bool), String> {
    let old = parse_feature_facts(baseline)?;
    let new = parse_feature_facts(candidate)?;
    let added: BTreeSet<Vec<String>> = new.difference(&old).cloned().collect();
    let removed: BTreeSet<Vec<String>> = old.difference(&new).cloned().collect();
    let has_added = !added.is_empty();
    let mut map = BTreeMap::new();
    jput(
        &mut map,
        "revision",
        JsonValue::Int(FEATURE_INVENTORY_REVISION),
    );
    jput(&mut map, "added", fact_set_to_json(&added));
    jput(&mut map, "removed", fact_set_to_json(&removed));
    Ok((JsonValue::Object(map), has_added))
}

pub fn evaluate_feature_policy(
    baseline: &JsonValue,
    candidate: &JsonValue,
    trusted_policy: &JsonValue,
    candidate_policy: &JsonValue,
) -> Result<(BTreeMap<String, JsonValue>, bool), String> {
    let old = parse_feature_facts(baseline)?;
    let new = parse_feature_facts(candidate)?;
    let trusted = parse_feature_policy_entries(trusted_policy)?;
    let proposed = parse_feature_policy_entries(candidate_policy)?;

    let (active, pending) = split_policy_sets(&trusted);
    let (new_active, new_pending) = split_policy_sets(&proposed);
    if active != old {
        return Err(
            "trusted feature policy active entries differ from trusted inventory".to_string(),
        );
    }

    let added: BTreeSet<Vec<String>> = new.difference(&old).cloned().collect();
    let removed: BTreeSet<Vec<String>> = old.difference(&new).cloned().collect();
    let unauthorized: BTreeSet<Vec<String>> = added.difference(&pending).cloned().collect();
    let introduced_pending: BTreeSet<Vec<String>> =
        new_pending.difference(&pending).cloned().collect();
    let rearmed: BTreeSet<Vec<String>> =
        introduced_pending.intersection(&active).cloned().collect();
    let mixed_approval = if !added.is_empty() || !removed.is_empty() {
        introduced_pending.clone()
    } else {
        BTreeSet::new()
    };
    let consumed_pending: BTreeSet<Vec<String>> = added
        .intersection(&pending)
        .filter(|f| new_active.contains(*f))
        .cloned()
        .collect();
    let changed_approval: BTreeSet<Vec<String>> = consumed_pending
        .iter()
        .filter(|f| {
            let t = &trusted[*f];
            let p = &proposed[*f];
            t.reason != p.reason
                || t.owner_role != p.owner_role
                || t.issue != p.issue
                || t.exit_condition != p.exit_condition
        })
        .cloned()
        .collect();
    let missing_active: BTreeSet<Vec<String>> = new.difference(&new_active).cloned().collect();
    let stale_active: BTreeSet<Vec<String>> = new_active.difference(&new).cloned().collect();
    let pending_in_inv: BTreeSet<Vec<String>> = new_pending.intersection(&new).cloned().collect();

    let accepted = unauthorized.is_empty()
        && missing_active.is_empty()
        && stale_active.is_empty()
        && pending_in_inv.is_empty()
        && rearmed.is_empty()
        && mixed_approval.is_empty()
        && changed_approval.is_empty();

    let mut violations = BTreeMap::new();
    jput(
        &mut violations,
        "unauthorized_additions",
        fact_set_to_json(&unauthorized),
    );
    jput(
        &mut violations,
        "missing_active_entries",
        fact_set_to_json(&missing_active),
    );
    jput(
        &mut violations,
        "stale_active_entries",
        fact_set_to_json(&stale_active),
    );
    jput(
        &mut violations,
        "pending_present_in_inventory",
        fact_set_to_json(&pending_in_inv),
    );
    jput(
        &mut violations,
        "rearmed_retired_entries",
        fact_set_to_json(&rearmed),
    );
    jput(
        &mut violations,
        "approval_and_manifest_change",
        fact_set_to_json(&mixed_approval),
    );
    jput(
        &mut violations,
        "changed_approval_on_consumption",
        fact_set_to_json(&changed_approval),
    );

    let mut out = BTreeMap::new();
    jput(
        &mut out,
        "revision",
        JsonValue::Int(FEATURE_POLICY_REVISION),
    );
    jput(&mut out, "added", fact_set_to_json(&added));
    jput(&mut out, "removed", fact_set_to_json(&removed));
    jput(
        &mut out,
        "consumed_pending",
        fact_set_to_json(&consumed_pending),
    );
    jput(
        &mut out,
        "introduced_pending",
        fact_set_to_json(&introduced_pending),
    );
    jput(&mut out, "violations", JsonValue::Object(violations));
    jput(&mut out, "accepted", JsonValue::Bool(accepted));
    Ok((out, accepted))
}

pub fn check_feature_policy_gate(
    repo_root: &Path,
    rules_rel_path: &str,
    plan: &JsonValue,
    expected_policy: &str,
    expected_tested: &str,
) -> Result<(JsonValue, bool), String> {
    if !is_hex40(expected_policy) || !is_hex40(expected_tested) {
        return Err("feature policy selection or checkout identity mismatch".to_string());
    }
    let plan_obj = plan
        .as_object()
        .ok_or("feature policy selection or checkout identity mismatch")?;
    if plan_obj.get("policy_sha").and_then(JsonValue::as_str) != Some(expected_policy)
        || plan_obj.get("tested_sha").and_then(JsonValue::as_str) != Some(expected_tested)
    {
        return Err("feature policy selection or checkout identity mismatch".to_string());
    }
    let head = run_clean_cmd(repo_root, &["git", "rev-parse", "HEAD"])?;
    let dirty = run_clean_cmd(
        repo_root,
        &["git", "status", "--porcelain", "--untracked-files=no"],
    )?;
    if head.trim() != expected_tested || !dirty.trim().is_empty() {
        return Err("feature policy selection or checkout identity mismatch".to_string());
    }

    let trusted_opt = read_committed_feature_policy(repo_root, expected_policy, rules_rel_path)?;
    let proposed = read_committed_feature_policy(repo_root, expected_tested, rules_rel_path)?
        .ok_or("candidate lacks feature policy registry")?;
    let actual = inspect_feature_inventory(repo_root)?;
    let proposed_entries = parse_feature_policy_entries(&proposed)?;

    let Some(trusted) = trusted_opt else {
        let diff_raw = run_clean_cmd(
            repo_root,
            &[
                "git",
                "diff",
                "--name-only",
                "-z",
                "--no-renames",
                expected_policy,
                expected_tested,
            ],
        )?;
        for p in diff_raw.split('\0').filter(|s| !s.is_empty()) {
            let path = Path::new(p);
            let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if matches!(
                fname,
                "Cargo.toml" | "Cargo.lock" | "rust-toolchain" | "rust-toolchain.toml"
            ) || path.components().any(|c| c.as_os_str() == ".cargo")
            {
                return Err("feature policy bootstrap must not change Cargo inputs".to_string());
            }
        }
        let (active, pending) = split_policy_sets(&proposed_entries);
        let actual_facts = parse_feature_facts(&actual)?;
        if !pending.is_empty() || active != actual_facts {
            return Err(
                "feature policy bootstrap must exactly describe observed legacy facts".to_string(),
            );
        }
        let mut res = BTreeMap::new();
        jput(
            &mut res,
            "revision",
            JsonValue::Int(FEATURE_POLICY_REVISION),
        );
        jput(&mut res, "accepted", JsonValue::Bool(true));
        jput(&mut res, "bootstrap", JsonValue::Bool(true));
        jput(
            &mut res,
            "active_entries",
            JsonValue::Int(i64::try_from(active.len()).unwrap_or(0)),
        );
        jput_str(&mut res, "policy_sha", expected_policy.to_string());
        jput_str(&mut res, "tested_sha", expected_tested.to_string());
        return Ok((JsonValue::Object(res), true));
    };

    let trusted_entries = parse_feature_policy_entries(&trusted)?;
    let (active, _) = split_policy_sets(&trusted_entries);
    let baseline = facts_to_inventory_json(&active);
    let (mut result_map, accepted) =
        evaluate_feature_policy(&baseline, &actual, &trusted, &proposed)?;
    jput_str(&mut result_map, "policy_sha", expected_policy.to_string());
    jput_str(&mut result_map, "tested_sha", expected_tested.to_string());
    jput(&mut result_map, "bootstrap", JsonValue::Bool(false));
    Ok((JsonValue::Object(result_map), accepted))
}

fn read_committed_feature_policy(
    repo_root: &Path,
    rev: &str,
    rel_path: &str,
) -> Result<Option<JsonValue>, String> {
    let ls = run_clean_cmd(repo_root, &["git", "ls-tree", rev, "--", rel_path])?;
    let trimmed = ls.trim();
    let Some((meta, entry_path)) = trimmed.split_once('\t') else {
        return Err("feature policy is not a regular committed file".to_string());
    };
    let parts: Vec<&str> = meta.split(' ').collect();
    if entry_path != rel_path
        || parts.len() != 3
        || parts[0] != "100644"
        || parts[1] != "blob"
        || !is_hex40(parts[2])
    {
        return Err("feature policy is not a regular committed file".to_string());
    }
    let blob = run_clean_cmd(repo_root, &["git", "show", &format!("{rev}:{rel_path}")])?;
    let doc = parse_json_strict(&blob)?;
    let obj = doc.as_object().ok_or("invalid rule document")?;
    Ok(obj.get("feature_policy").cloned())
}

fn split_policy_sets(
    entries: &BTreeMap<Vec<String>, FeaturePolicyEntry>,
) -> (BTreeSet<Vec<String>>, BTreeSet<Vec<String>>) {
    let mut active = BTreeSet::new();
    let mut pending = BTreeSet::new();
    for (fact, entry) in entries {
        if entry.state == "active" {
            active.insert(fact.clone());
        } else {
            pending.insert(fact.clone());
        }
    }
    (active, pending)
}

fn facts_to_inventory_json(facts: &BTreeSet<Vec<String>>) -> JsonValue {
    let mut map = BTreeMap::new();
    jput(
        &mut map,
        "revision",
        JsonValue::Int(FEATURE_INVENTORY_REVISION),
    );
    jput(&mut map, "facts", fact_set_to_json(facts));
    JsonValue::Object(map)
}

fn fact_set_to_json(facts: &BTreeSet<Vec<String>>) -> JsonValue {
    JsonValue::Array(
        facts
            .iter()
            .map(|row| JsonValue::Array(row.iter().cloned().map(JsonValue::Str).collect()))
            .collect(),
    )
}

pub(crate) fn is_hex40(s: &str) -> bool {
    s.len() == 40
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn run_clean_cmd(cwd: &Path, argv: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new(argv[0]);
    cmd.args(&argv[1..])
        .current_dir(cwd)
        .env("CARGO_TERM_COLOR", "never")
        .env_remove("RUSTC_WRAPPER");
    let out = cmd
        .output()
        .map_err(|e| format!("cannot execute {:?}: {e}", argv))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let tail: String = stderr
            .chars()
            .rev()
            .take(8000)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        return Err(format!("{:?}: {}", argv, tail.trim()));
    }
    String::from_utf8(out.stdout).map_err(|e| format!("non-UTF-8 stdout from {:?}: {e}", argv))
}
