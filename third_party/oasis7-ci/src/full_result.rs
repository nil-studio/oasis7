//! Domain-neutral `oasis7-ci full-result` subcommand (`R1` zero business crate/path literals).
//!
//! Computes immutable full-CI `definition_digest`, produces and verifies `oasis7.ci-full-result/v1`
//! receipts against GitHub Actions attempt records, evaluates `periodic-decision` / `periodic-health`,
//! and classifies `main-fast` cache-rotation files from declarative `--definition-policy <json>`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::arch_feature_policy::is_hex40;
use crate::full_result_decision::{
    PeriodicDecisionParams, PeriodicHealthParams, SAME_SHA_FRESHNESS_SECONDS,
    evaluate_periodic_decision, evaluate_periodic_health,
};
use crate::json_lite::{JsonValue, jput, jput_str, parse_json_strict};
use crate::sha256::Sha256;
use crate::verify_gate::{
    GatePolicy, configured_group_jobs, retired_group_jobs, validate_full_gate,
};

#[derive(Debug, Clone)]
pub struct FullResultDefinitionPolicy {
    pub receipt_schema: String,
    pub periodic_admission_schema: String,
    pub main_fast_admission_schema: String,
    pub explicit_full_gate_job: String,
    pub scope_config_path: String,
    pub command_center_group: String,
    pub command_center_target_job: String,
    pub policy_files: Vec<String>,
    pub custody_platform_file: String,
    pub custody_compile_proof_file: String,
    pub allowed_governance_test_prefixes: Vec<String>,
    pub worker_build_contract_key: String,
    pub custody_capture_contract_key: String,
    pub custody_capture_files: Vec<String>,
    pub trailing_optional_files_before_tree: Vec<String>,
    pub trailing_optional_trees: Vec<String>,
    pub trailing_optional_files_after_tree: Vec<String>,
    pub main_fast_cache_rotation_files: BTreeSet<String>,
    pub main_fast_cache_rotation_prefixes: Vec<String>,
}

fn req_str(obj: &BTreeMap<String, JsonValue>, key: &str) -> Result<String, String> {
    obj.get(key)
        .and_then(JsonValue::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(ToString::to_string)
        .ok_or_else(|| format!("missing or invalid definition policy string '{key}'"))
}

fn req_str_vec(obj: &BTreeMap<String, JsonValue>, key: &str) -> Result<Vec<String>, String> {
    let arr = obj
        .get(key)
        .and_then(JsonValue::as_array)
        .ok_or_else(|| format!("missing or invalid definition policy list '{key}'"))?;
    arr.iter()
        .map(|v| {
            v.as_str()
                .filter(|s| !s.trim().is_empty())
                .map(ToString::to_string)
                .ok_or_else(|| format!("non-string or empty element in '{key}'"))
        })
        .collect()
}

impl FullResultDefinitionPolicy {
    pub fn from_json(val: &JsonValue) -> Result<Self, String> {
        let obj = val
            .as_object()
            .ok_or("definition policy must be a JSON object")?;
        if obj.get("schema_version").and_then(JsonValue::as_int) != Some(1) {
            return Err("unsupported definition policy schema_version".to_string());
        }
        let policy_files = req_str_vec(obj, "policy_files")?;
        if policy_files.is_empty() {
            return Err("definition policy policy_files must be non-empty".to_string());
        }
        let scope_config_path = req_str(obj, "scope_config_path")?;
        if !policy_files.contains(&scope_config_path) {
            return Err(
                "definition policy policy_files must include scope_config_path".to_string(),
            );
        }
        let prefixes = req_str_vec(obj, "allowed_governance_test_prefixes")?;
        if prefixes.is_empty() {
            return Err("allowed_governance_test_prefixes must be non-empty".to_string());
        }
        Ok(Self {
            receipt_schema: req_str(obj, "receipt_schema")?,
            periodic_admission_schema: req_str(obj, "periodic_admission_schema")?,
            main_fast_admission_schema: req_str(obj, "main_fast_admission_schema")?,
            explicit_full_gate_job: req_str(obj, "explicit_full_gate_job")?,
            scope_config_path,
            command_center_group: req_str(obj, "command_center_group")?,
            command_center_target_job: req_str(obj, "command_center_target_job")?,
            policy_files,
            custody_platform_file: req_str(obj, "custody_platform_file")?,
            custody_compile_proof_file: req_str(obj, "custody_compile_proof_file")?,
            allowed_governance_test_prefixes: prefixes,
            worker_build_contract_key: req_str(obj, "worker_build_contract_key")?,
            custody_capture_contract_key: req_str(obj, "custody_capture_contract_key")?,
            custody_capture_files: req_str_vec(obj, "custody_capture_files")?,
            trailing_optional_files_before_tree: req_str_vec(
                obj,
                "trailing_optional_files_before_tree",
            )?,
            trailing_optional_trees: req_str_vec(obj, "trailing_optional_trees")?,
            trailing_optional_files_after_tree: req_str_vec(
                obj,
                "trailing_optional_files_after_tree",
            )?,
            main_fast_cache_rotation_files: req_str_vec(obj, "main_fast_cache_rotation_files")?
                .into_iter()
                .collect(),
            main_fast_cache_rotation_prefixes: req_str_vec(
                obj,
                "main_fast_cache_rotation_prefixes",
            )?,
        })
    }
}

fn is_hex64(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn read_non_symlink_string(path: &Path, label: &str) -> Result<String, String> {
    let meta = fs::symlink_metadata(path)
        .map_err(|e| format!("cannot stat {label} '{}': {e}", path.display()))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(format!(
            "{label} must be a regular non-symlink file: {}",
            path.display()
        ));
    }
    fs::read_to_string(path).map_err(|e| format!("cannot read {label} '{}': {e}", path.display()))
}

fn git_raw(repo_root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args(args)
        .output()
        .map_err(|e| format!("failed to invoke git {:?}: {e}", args))?;
    if !out.status.success() {
        return Err(format!(
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(out.stdout)
}

fn git_blob_exists(repo_root: &Path, revision: &str, rel_path: &str) -> Result<bool, String> {
    let spec = format!("{revision}:{rel_path}");
    let out = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args(["cat-file", "-t", &spec])
        .output()
        .map_err(|e| format!("failed to invoke git cat-file: {e}"))?;
    if !out.status.success() {
        return Ok(false);
    }
    let kind = String::from_utf8_lossy(&out.stdout);
    if kind.trim() != "blob" {
        return Err(format!("'{spec}' is not a regular git blob"));
    }
    Ok(true)
}

fn git_read_blob(repo_root: &Path, revision: &str, rel_path: &str) -> Result<Vec<u8>, String> {
    if !git_blob_exists(repo_root, revision, rel_path)? {
        return Err(format!("missing required git blob '{revision}:{rel_path}'"));
    }
    git_raw(repo_root, &["show", &format!("{revision}:{rel_path}")])
}

fn is_valid_test_rel_path(path: &str, allowed_prefixes: &[String]) -> bool {
    if !allowed_prefixes.iter().any(|p| path.starts_with(p)) || !path.ends_with(".test.py") {
        return false;
    }
    if path
        .split('/')
        .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return false;
    }
    if path
        .chars()
        .any(|ch| matches!(ch, '\\' | '*' | '?' | '[' | ']') || (ch as u32) < 32)
    {
        return false;
    }
    true
}

pub fn compute_definition_digest(
    repo_root: &Path,
    revision: &str,
    dp: &FullResultDefinitionPolicy,
) -> Result<String, String> {
    if !is_hex40(revision) {
        return Err("expected an immutable 40-character commit SHA".to_string());
    }
    let mut ordered_entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut seen_paths: BTreeSet<String> = BTreeSet::new();
    let mut push_blob = |rel_path: &str, skip_if_seen: bool| -> Result<Option<Vec<u8>>, String> {
        if skip_if_seen && seen_paths.contains(rel_path) {
            return Ok(None);
        }
        let bytes = git_read_blob(repo_root, revision, rel_path)?;
        if seen_paths.insert(rel_path.to_string()) {
            ordered_entries.push((rel_path.to_string(), bytes.clone()));
        }
        Ok(Some(bytes))
    };

    let mut scope_bytes: Option<Vec<u8>> = None;
    for path in &dp.policy_files {
        let b = push_blob(path, false)?.unwrap();
        if path == &dp.scope_config_path {
            scope_bytes = Some(b);
        }
    }
    let scope_raw = String::from_utf8(scope_bytes.ok_or("missing scope_config_path bytes")?)
        .map_err(|_| "scope config is not valid UTF-8")?;
    let scope_val = parse_json_strict(&scope_raw)?;
    let config = scope_val
        .as_object()
        .ok_or("invalid trusted scope definition")?;

    if let Some(cev) = config.get("custody_execution_version") {
        if cev.as_int() != Some(1) {
            return Err("invalid trusted custody execution definition".to_string());
        }
        let _ = push_blob(&dp.custody_platform_file, false)?;
    }
    if let Some(ccpv) = config.get("custody_compile_proof_version") {
        if ccpv.as_int() != Some(1)
            || config
                .get("custody_execution_version")
                .and_then(JsonValue::as_int)
                != Some(1)
            || config
                .get("workspace_support_partition_version")
                .and_then(JsonValue::as_int)
                != Some(1)
        {
            return Err("invalid trusted custody compile proof definition".to_string());
        }
        let _ = push_blob(&dp.custody_compile_proof_file, false)?;
    }
    if let Some(cptv) = config.get("custody_policy_tests_version")
        && (cptv.as_int() != Some(1)
            || config
                .get("custody_compile_proof_version")
                .and_then(JsonValue::as_int)
                != Some(1))
    {
        return Err("invalid trusted custody policy tests definition".to_string());
    }
    if let Some(cnsv) = config.get("custody_node_shards_version")
        && (cnsv.as_int() != Some(2)
            || config
                .get("custody_execution_version")
                .and_then(JsonValue::as_int)
                != Some(1))
    {
        return Err("invalid trusted custody_node_shards_version definition".to_string());
    }

    for cap in [
        "main_fast_range_recovery_version",
        "main_fast_coalesce_concurrency_version",
        "draft_pr_heavy_ci_skip_version",
        "ordinary_dynamic_partition_version",
        "standalone_cargo_manifest_scope_version",
        "ordinary_controls_in_rust_baseline_version",
        "scoped_production_cfg_version",
        "auxiliary_workflow_consolidation_version",
        "command_center_offline_version",
    ] {
        if let Some(v) = config.get(cap)
            && v.as_int() != Some(1)
        {
            return Err(format!("invalid trusted {cap} definition"));
        }
    }
    if config.contains_key("command_center_offline_version") {
        let cc_job = config
            .get("group_jobs")
            .and_then(JsonValue::as_object)
            .and_then(|gj| gj.get(&dp.command_center_group))
            .and_then(JsonValue::as_str);
        if cc_job != Some(dp.command_center_target_job.as_str()) {
            return Err("invalid trusted command_center_offline_version definition".to_string());
        }
    }
    if let Some(v) = config.get("ordinary_scope_config_slice_version")
        && !matches!(v.as_int(), Some(1 | 2))
    {
        return Err("invalid trusted ordinary_scope_config_slice_version definition".to_string());
    }
    if let Some(v) = config.get("workspace_member_cargo_manifest_scope_version")
        && !matches!(v.as_int(), Some(1..=3))
    {
        return Err(
            "invalid trusted workspace_member_cargo_manifest_scope_version definition".to_string(),
        );
    }
    if let Some(v) = config.get("workspace_support_direct_gate_version")
        && (!matches!(v.as_int(), Some(1..=3))
            || config
                .get("workspace_support_partition_version")
                .and_then(JsonValue::as_int)
                != Some(1))
    {
        return Err("invalid trusted workspace_support_direct_gate_version definition".to_string());
    }
    if let Some(v) = config.get("contract_job_consolidation_version")
        && !matches!(v.as_int(), Some(1..=6))
    {
        return Err("invalid trusted contract_job_consolidation_version definition".to_string());
    }
    if config.contains_key("group_jobs")
        || config.contains_key("contract_job_consolidation_version")
    {
        let cv = config
            .get("contract_job_consolidation_version")
            .and_then(JsonValue::as_int);
        let groups_arr = config.get("groups").and_then(JsonValue::as_array);
        let overrides = config
            .get("group_jobs")
            .and_then(JsonValue::as_object)
            .filter(|m| !m.is_empty());
        let (Some(cv), Some(groups_arr), Some(overrides)) = (cv, groups_arr, overrides) else {
            return Err("invalid trusted contract job consolidation definition".to_string());
        };
        if !(1..=6).contains(&cv) {
            return Err("invalid trusted contract job consolidation definition".to_string());
        }
        let mut group_names = BTreeSet::new();
        let mut default_jobs = BTreeSet::new();
        for gv in groups_arr {
            if let Some(gs) = gv.as_str() {
                group_names.insert(gs.to_string());
                default_jobs.insert(gs.replace('_', "-"));
            }
        }
        for (grp, jval) in overrides {
            let Some(jstr) = jval.as_str() else {
                return Err("invalid trusted consolidated group job mapping".to_string());
            };
            if !group_names.contains(grp)
                || !default_jobs.contains(jstr)
                || jstr == grp.replace('_', "-")
            {
                return Err("invalid trusted consolidated group job mapping".to_string());
            }
        }
    }

    let mut contract_tests: BTreeSet<String> = BTreeSet::new();
    if let Some(gov_val) = config.get("workflow_governance_python_tests") {
        let gov_arr = gov_val
            .as_array()
            .filter(|a| !a.is_empty() && a.len() <= 256)
            .ok_or("invalid complete governance Python definition")?;
        let mut seen_gov = BTreeSet::new();
        for pv in gov_arr {
            let Some(ps) = pv.as_str() else {
                return Err("invalid complete governance Python definition".to_string());
            };
            if !is_valid_test_rel_path(ps, &dp.allowed_governance_test_prefixes)
                || !seen_gov.insert(ps.to_string())
            {
                return Err("invalid complete governance Python definition".to_string());
            }
            contract_tests.insert(ps.to_string());
        }
    }

    if config.contains_key("python_control_contract_version")
        || config.contains_key("python_control_contracts")
    {
        if config
            .get("python_control_contract_version")
            .and_then(JsonValue::as_int)
            != Some(1)
        {
            return Err("invalid trusted Python contract definition".to_string());
        }
        let contracts = config
            .get("python_control_contracts")
            .and_then(JsonValue::as_object)
            .filter(|m| !m.is_empty())
            .ok_or("invalid trusted Python contract definition")?;
        let scripts_only = vec!["scripts/".to_string()];
        for cval in contracts.values() {
            let tests_arr = cval
                .as_object()
                .and_then(|o| o.get("tests"))
                .and_then(JsonValue::as_array)
                .filter(|a| !a.is_empty())
                .ok_or("missing trusted Python contract tests")?;
            for tv in tests_arr {
                let Some(ts) = tv.as_str() else {
                    return Err("invalid trusted Python contract test path".to_string());
                };
                if !is_valid_test_rel_path(ts, &scripts_only) {
                    return Err("invalid trusted Python contract test path".to_string());
                }
                contract_tests.insert(ts.to_string());
            }
        }
        if contracts.contains_key(&dp.worker_build_contract_key) {
            let _ = push_blob(&dp.worker_build_contract_key, false)?;
        }
        if contracts.contains_key(&dp.custody_capture_contract_key) {
            for cfile in &dp.custody_capture_files {
                let _ = push_blob(cfile, false)?;
            }
        }
    }

    for path in contract_tests {
        let _ = push_blob(&path, true)?;
    }

    for opt_before in &dp.trailing_optional_files_before_tree {
        if git_blob_exists(repo_root, revision, opt_before)? {
            let _ = push_blob(opt_before, false)?;
        }
    }
    for opt_tree in &dp.trailing_optional_trees {
        let raw = git_raw(
            repo_root,
            &["ls-tree", "-r", "--name-only", revision, "--", opt_tree],
        )?;
        let text =
            String::from_utf8(raw).map_err(|_| format!("non-UTF-8 path under '{opt_tree}'"))?;
        let mut tree_paths: Vec<&str> = text.lines().filter(|l| !l.is_empty()).collect();
        tree_paths.sort_unstable();
        for tp in tree_paths {
            let _ = push_blob(tp, true)?;
        }
    }
    for opt_after in &dp.trailing_optional_files_after_tree {
        if git_blob_exists(repo_root, revision, opt_after)? {
            let _ = push_blob(opt_after, false)?;
        }
    }

    let mut outer = Sha256::new();
    for (path, content) in &ordered_entries {
        let mut inner = Sha256::new();
        inner.update(content);
        let content_digest = inner.finalize();
        outer.update(path.as_bytes());
        outer.update(&[0u8]);
        outer.update(&content_digest);
    }
    let final_bytes = outer.finalize();
    let mut hex_out = String::with_capacity(64);
    for b in final_bytes {
        let _ = write!(hex_out, "{b:02x}");
    }
    Ok(hex_out)
}

fn validate_full_plan_with_context(
    plan: &JsonValue,
    needs: &JsonValue,
    config_obj: &BTreeMap<String, JsonValue>,
    context_obj: &BTreeMap<String, JsonValue>,
    gp: &GatePolicy,
) -> Result<(), String> {
    let plan_obj = plan.as_object().ok_or("full plan must be a JSON object")?;
    let needs_obj = needs
        .as_object()
        .ok_or("full needs must be a JSON object")?;
    let jobs = configured_group_jobs(config_obj, Some(plan_obj), gp)?;
    let all_retired = retired_group_jobs(config_obj, Some(plan_obj), gp)?;
    let present_retired: BTreeSet<String> = all_retired
        .into_iter()
        .filter(|j| needs_obj.contains_key(j))
        .collect();

    let event_name = context_obj
        .get("event_name")
        .and_then(JsonValue::as_str)
        .ok_or("context missing event_name")?;
    let git_ref = context_obj
        .get("ref")
        .and_then(JsonValue::as_str)
        .ok_or("context missing ref")?;
    let workflow_sha = context_obj
        .get("workflow_sha")
        .and_then(JsonValue::as_str)
        .ok_or("context missing workflow_sha")?;
    let source_sha = plan_obj
        .get("source_sha")
        .and_then(JsonValue::as_str)
        .ok_or("plan missing source_sha")?;
    let run_mode = if event_name == "workflow_dispatch" {
        "full"
    } else {
        ""
    };

    validate_full_gate(
        plan,
        needs,
        &jobs,
        &present_retired,
        gp,
        event_name,
        git_ref,
        workflow_sha,
        source_sha,
        run_mode,
    )
}

pub fn make_full_receipt(
    repo_root: &Path,
    plan: &JsonValue,
    needs: &JsonValue,
    config_obj: &BTreeMap<String, JsonValue>,
    context: &JsonValue,
    gp: &GatePolicy,
    dp: &FullResultDefinitionPolicy,
) -> Result<JsonValue, String> {
    let ctx_obj = context
        .as_object()
        .ok_or("receipt context must be a JSON object")?;
    for req_s in [
        "repository",
        "event_name",
        "ref",
        "workflow_sha",
        "workflow_ref",
    ] {
        let Some(v) = ctx_obj.get(req_s).and_then(JsonValue::as_str) else {
            return Err(format!("receipt context missing string '{req_s}'"));
        };
        if v.trim().is_empty() {
            return Err(format!("receipt context '{req_s}' must be non-empty"));
        }
    }
    let run_id = ctx_obj
        .get("run_id")
        .and_then(JsonValue::as_int)
        .ok_or("invalid Actions run identity")?;
    let run_attempt = ctx_obj
        .get("run_attempt")
        .and_then(JsonValue::as_int)
        .ok_or("invalid Actions run identity")?;
    if run_id < 1 || run_attempt < 1 {
        return Err("invalid Actions run identity".to_string());
    }

    validate_full_plan_with_context(plan, needs, config_obj, ctx_obj, gp)?;

    let plan_obj = plan.as_object().unwrap();
    let is_bootstrap = match plan_obj.get("bootstrap_full") {
        None => false,
        Some(v) => v.as_bool().ok_or("plan bootstrap_full must be a boolean")?,
    };
    let def_val = if is_bootstrap {
        JsonValue::Null
    } else {
        let policy_sha = plan_obj
            .get("policy_sha")
            .and_then(JsonValue::as_str)
            .ok_or("plan missing policy_sha")?;
        JsonValue::Str(compute_definition_digest(repo_root, policy_sha, dp)?)
    };

    let mut receipt = BTreeMap::new();
    jput_str(&mut receipt, "schema", dp.receipt_schema.clone());
    jput(&mut receipt, "coverage_version", JsonValue::Int(1));
    jput(&mut receipt, "context", context.clone());
    jput(&mut receipt, "definition_sha256", def_val);
    jput(&mut receipt, "plan", plan.clone());
    jput(&mut receipt, "needs", needs.clone());
    Ok(JsonValue::Object(receipt))
}

pub struct VerifyReceiptRequest<'a> {
    pub receipt: &'a JsonValue,
    pub run: &'a JsonValue,
    pub jobs: &'a JsonValue,
    pub source_sha: &'a str,
    pub repository: &'a str,
    pub valid_workflows: &'a BTreeMap<String, i64>,
    pub config_obj: &'a BTreeMap<String, JsonValue>,
    pub expected_digest: &'a str,
    pub gp: &'a GatePolicy,
    pub dp: &'a FullResultDefinitionPolicy,
}

pub fn verify_full_receipt(req: &VerifyReceiptRequest<'_>) -> Result<(), String> {
    if !is_hex40(req.source_sha) {
        return Err("expected an immutable 40-character commit SHA".to_string());
    }
    if !is_hex64(req.expected_digest) {
        return Err("expected a 64-character hex definition_sha256".to_string());
    }
    if req.valid_workflows.is_empty() {
        return Err("unknown canonical Rust workflow".to_string());
    }
    let robj = req.receipt.as_object().ok_or("unsupported full result")?;
    if robj.get("schema").and_then(JsonValue::as_str) != Some(req.dp.receipt_schema.as_str())
        || robj.get("coverage_version").and_then(JsonValue::as_int) != Some(1)
    {
        return Err("unsupported full result".to_string());
    }
    let ctx = robj
        .get("context")
        .and_then(JsonValue::as_object)
        .ok_or("missing full result context or plan")?;
    let plan_val = robj
        .get("plan")
        .ok_or("missing full result context or plan")?;
    let plan = plan_val
        .as_object()
        .ok_or("missing full result context or plan")?;
    let needs_val = robj.get("needs").ok_or("missing full result needs")?;

    match plan.get("bootstrap_full") {
        None | Some(JsonValue::Bool(false)) => {}
        Some(JsonValue::Bool(true)) => {
            return Err("bootstrap validation cannot qualify a release".to_string());
        }
        Some(_) => return Err("invalid bootstrap_full flag in receipt plan".to_string()),
    }

    let run = req
        .run
        .as_object()
        .ok_or("run payload must be a JSON object")?;
    let wf_path = run
        .get("path")
        .and_then(JsonValue::as_str)
        .ok_or("run is not a successful trusted full workflow")?;
    let Some(&expected_wf_id) = req.valid_workflows.get(wf_path) else {
        return Err("run is not a successful trusted full workflow".to_string());
    };
    let run_ev = run.get("event").and_then(JsonValue::as_str);
    if run.get("workflow_id").and_then(JsonValue::as_int) != Some(expected_wf_id)
        || run.get("head_branch").and_then(JsonValue::as_str) != Some("main")
        || !matches!(run_ev, Some("schedule" | "workflow_dispatch"))
        || run.get("status").and_then(JsonValue::as_str) != Some("completed")
        || run.get("conclusion").and_then(JsonValue::as_str) != Some("success")
    {
        return Err("run is not a successful trusted full workflow".to_string());
    }

    let run_head_sha = run
        .get("head_sha")
        .and_then(JsonValue::as_str)
        .filter(|s| is_hex40(s))
        .ok_or("run missing valid 40-hex head_sha")?;
    let run_id = run
        .get("id")
        .and_then(JsonValue::as_int)
        .filter(|&id| id >= 1)
        .ok_or("run missing positive id")?;
    let run_attempt = run
        .get("run_attempt")
        .and_then(JsonValue::as_int)
        .filter(|&a| a >= 1)
        .ok_or("run missing positive run_attempt")?;
    let expected_wf_ref = format!("{}/{wf_path}@refs/heads/main", req.repository);

    if ctx.get("repository").and_then(JsonValue::as_str) != Some(req.repository)
        || ctx.get("ref").and_then(JsonValue::as_str) != Some("refs/heads/main")
        || ctx.get("workflow_ref").and_then(JsonValue::as_str) != Some(expected_wf_ref.as_str())
        || ctx.get("workflow_sha").and_then(JsonValue::as_str) != Some(run_head_sha)
        || ctx.get("event_name").and_then(JsonValue::as_str) != run_ev
        || ctx.get("run_id").and_then(JsonValue::as_int) != Some(run_id)
        || ctx.get("run_attempt").and_then(JsonValue::as_int) != Some(run_attempt)
    {
        return Err("result does not belong to the actual trusted Actions attempt".to_string());
    }

    if plan.get("source_sha").and_then(JsonValue::as_str) != Some(req.source_sha)
        || plan.get("tested_sha").and_then(JsonValue::as_str) != Some(req.source_sha)
        || plan.get("policy_sha").and_then(JsonValue::as_str) != Some(run_head_sha)
    {
        return Err("full result source or policy does not match".to_string());
    }
    if robj.get("definition_sha256").and_then(JsonValue::as_str) != Some(req.expected_digest) {
        return Err("full result uses a different check/workflow definition".to_string());
    }

    validate_full_plan_with_context(plan_val, needs_val, req.config_obj, ctx, req.gp)?;

    let jobs_arr = req
        .jobs
        .as_array()
        .ok_or("jobs payload must be a JSON array")?;
    let mut matching_gates = Vec::new();
    for jv in jobs_arr {
        let jo = jv.as_object().ok_or("job entry must be a JSON object")?;
        if jo.get("name").and_then(JsonValue::as_str)
            == Some(req.dp.explicit_full_gate_job.as_str())
        {
            matching_gates.push(jo);
        }
    }
    if matching_gates.len() != 1
        || matching_gates[0].get("status").and_then(JsonValue::as_str) != Some("completed")
        || matching_gates[0]
            .get("conclusion")
            .and_then(JsonValue::as_str)
            != Some("success")
        || matching_gates[0]
            .get("run_attempt")
            .and_then(JsonValue::as_int)
            != Some(run_attempt)
    {
        return Err("missing, ambiguous or unsuccessful full gate in actual jobs".to_string());
    }
    Ok(())
}

pub fn classify_main_fast_rotation_files(
    repo_root: &Path,
    base_sha: &str,
    head_sha: &str,
    dp: &FullResultDefinitionPolicy,
) -> Vec<String> {
    if base_sha.is_empty()
        || head_sha.is_empty()
        || base_sha == head_sha
        || !is_hex40(base_sha)
        || !is_hex40(head_sha)
    {
        return Vec::new();
    }
    for rev in [base_sha, head_sha] {
        let ok = Command::new("git")
            .arg("-C")
            .arg(repo_root)
            .args(["cat-file", "-e", &format!("{rev}^{{commit}}")])
            .output()
            .is_ok_and(|o| o.status.success());
        if !ok {
            return Vec::new();
        }
    }
    let Ok(raw) = git_raw(
        repo_root,
        &["diff", "--name-only", &format!("{base_sha}..{head_sha}")],
    ) else {
        return Vec::new();
    };
    let Ok(text) = String::from_utf8(raw) else {
        return Vec::new();
    };
    let mut matched: BTreeSet<String> = BTreeSet::new();
    for line in text.lines() {
        let p = line.trim();
        if p.is_empty() {
            continue;
        }
        if dp.main_fast_cache_rotation_files.contains(p)
            || dp
                .main_fast_cache_rotation_prefixes
                .iter()
                .any(|pref| p.starts_with(pref))
        {
            matched.insert(p.to_string());
        }
    }
    matched.into_iter().collect()
}

fn load_context_from_env() -> Result<JsonValue, String> {
    let mut ctx = BTreeMap::new();
    for (field, env_key) in [
        ("repository", "GITHUB_REPOSITORY"),
        ("event_name", "GITHUB_EVENT_NAME"),
        ("ref", "GITHUB_REF"),
        ("workflow_sha", "GITHUB_WORKFLOW_SHA"),
        ("workflow_ref", "GITHUB_WORKFLOW_REF"),
    ] {
        let val = std::env::var(env_key)
            .map_err(|_| format!("missing required environment variable {env_key}"))?;
        jput_str(&mut ctx, field, val);
    }
    let run_id: i64 = std::env::var("GITHUB_RUN_ID")
        .map_err(|_| "missing GITHUB_RUN_ID".to_string())?
        .parse()
        .map_err(|_| "invalid integer GITHUB_RUN_ID".to_string())?;
    let run_attempt: i64 = std::env::var("GITHUB_RUN_ATTEMPT")
        .map_err(|_| "missing GITHUB_RUN_ATTEMPT".to_string())?
        .parse()
        .map_err(|_| "invalid integer GITHUB_RUN_ATTEMPT".to_string())?;
    jput(&mut ctx, "run_id", JsonValue::Int(run_id));
    jput(&mut ctx, "run_attempt", JsonValue::Int(run_attempt));
    Ok(JsonValue::Object(ctx))
}

pub fn cmd_full_result(args: &[String]) -> i32 {
    let Some(sub) = args.first().map(String::as_str) else {
        eprintln!(
            "Usage: oasis7-ci full-result <definition-digest|produce|verify-receipt|periodic-decision|periodic-health|main-fast-rotation> [options]"
        );
        return 2;
    };
    if matches!(sub, "--help" | "-h") {
        println!(
            "Usage: oasis7-ci full-result <definition-digest|produce|verify-receipt|periodic-decision|periodic-health|main-fast-rotation> [options]"
        );
        return 0;
    }

    let res = run_subcommand(sub, &args[1..]);
    match res {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("ci-full-result: {err}");
            1
        }
    }
}

fn run_subcommand(sub: &str, args: &[String]) -> Result<(), String> {
    let mut repo_root = PathBuf::from(".");
    let mut revision: Option<String> = None;
    let mut def_policy_path: Option<PathBuf> = None;
    let mut gate_policy_path: Option<PathBuf> = None;
    let mut config_path: Option<PathBuf> = None;
    let mut plan_inline: Option<String> = None;
    let mut plan_file: Option<PathBuf> = None;
    let mut needs_inline: Option<String> = None;
    let mut needs_file: Option<PathBuf> = None;
    let mut context_file: Option<PathBuf> = None;
    let mut output_path: Option<PathBuf> = None;
    let mut github_output_path: Option<PathBuf> = None;
    let mut receipt_file: Option<PathBuf> = None;
    let mut run_file: Option<PathBuf> = None;
    let mut jobs_file: Option<PathBuf> = None;
    let mut workflows_file: Option<PathBuf> = None;
    let mut history_file: Option<PathBuf> = None;
    let mut runs_file: Option<PathBuf> = None;
    let mut observations_file: Option<PathBuf> = None;
    let mut control_failures_file: Option<PathBuf> = None;
    let mut same_sha_obs_file: Option<PathBuf> = None;
    let mut source_sha: Option<String> = None;
    let mut repository: Option<String> = None;
    let mut digest_arg: Option<String> = None;
    let mut now_iso: Option<String> = None;
    let mut workflow_id: Option<i64> = None;
    let mut freshness_secs: i64 = SAME_SHA_FRESHNESS_SECONDS;
    let mut start_gap_secs: i64 = 5 * 3600;
    let mut run_budget_secs: i64 = 4 * 3600;
    let mut base_sha: Option<String> = None;
    let mut head_sha: Option<String> = None;
    let mut json_out = false;

    let mut i = 0;
    while i < args.len() {
        let take = |idx: &mut usize, flag: &str| -> Result<String, String> {
            let v = args
                .get(*idx + 1)
                .ok_or_else(|| format!("{flag} requires an argument"))?;
            *idx += 2;
            Ok(v.clone())
        };
        match args[i].as_str() {
            "--repo-root" => repo_root = PathBuf::from(take(&mut i, "--repo-root")?),
            "--revision" => revision = Some(take(&mut i, "--revision")?),
            "--definition-policy" => {
                def_policy_path = Some(PathBuf::from(take(&mut i, "--definition-policy")?))
            }
            "--gate-policy" => {
                gate_policy_path = Some(PathBuf::from(take(&mut i, "--gate-policy")?))
            }
            "--config" => config_path = Some(PathBuf::from(take(&mut i, "--config")?)),
            "--plan" => plan_inline = Some(take(&mut i, "--plan")?),
            "--plan-file" => plan_file = Some(PathBuf::from(take(&mut i, "--plan-file")?)),
            "--needs" => needs_inline = Some(take(&mut i, "--needs")?),
            "--needs-file" => needs_file = Some(PathBuf::from(take(&mut i, "--needs-file")?)),
            "--context-file" => context_file = Some(PathBuf::from(take(&mut i, "--context-file")?)),
            "--output" => output_path = Some(PathBuf::from(take(&mut i, "--output")?)),
            "--github-output" => {
                github_output_path = Some(PathBuf::from(take(&mut i, "--github-output")?))
            }
            "--receipt-file" => receipt_file = Some(PathBuf::from(take(&mut i, "--receipt-file")?)),
            "--run-file" => run_file = Some(PathBuf::from(take(&mut i, "--run-file")?)),
            "--jobs-file" => jobs_file = Some(PathBuf::from(take(&mut i, "--jobs-file")?)),
            "--workflows-file" => {
                workflows_file = Some(PathBuf::from(take(&mut i, "--workflows-file")?))
            }
            "--history-file" => history_file = Some(PathBuf::from(take(&mut i, "--history-file")?)),
            "--runs-file" => runs_file = Some(PathBuf::from(take(&mut i, "--runs-file")?)),
            "--observations-file" => {
                observations_file = Some(PathBuf::from(take(&mut i, "--observations-file")?))
            }
            "--control-failures-file" => {
                control_failures_file =
                    Some(PathBuf::from(take(&mut i, "--control-failures-file")?))
            }
            "--same-sha-observations-file" => {
                same_sha_obs_file =
                    Some(PathBuf::from(take(&mut i, "--same-sha-observations-file")?))
            }
            "--source" => source_sha = Some(take(&mut i, "--source")?),
            "--repository" => repository = Some(take(&mut i, "--repository")?),
            "--digest" => digest_arg = Some(take(&mut i, "--digest")?),
            "--now" => now_iso = Some(take(&mut i, "--now")?),
            "--workflow-id" => {
                workflow_id = Some(
                    take(&mut i, "--workflow-id")?
                        .parse()
                        .map_err(|_| "invalid integer --workflow-id".to_string())?,
                );
            }
            "--freshness-seconds" => {
                freshness_secs = take(&mut i, "--freshness-seconds")?
                    .parse()
                    .map_err(|_| "invalid integer --freshness-seconds".to_string())?;
            }
            "--start-gap-seconds" => {
                start_gap_secs = take(&mut i, "--start-gap-seconds")?
                    .parse()
                    .map_err(|_| "invalid integer --start-gap-seconds".to_string())?;
            }
            "--run-budget-seconds" => {
                run_budget_secs = take(&mut i, "--run-budget-seconds")?
                    .parse()
                    .map_err(|_| "invalid integer --run-budget-seconds".to_string())?;
            }
            "--base" => base_sha = Some(take(&mut i, "--base")?),
            "--head" => head_sha = Some(take(&mut i, "--head")?),
            "--json" => {
                json_out = true;
                i += 1;
            }
            other => return Err(format!("unknown argument '{other}' for full-result {sub}")),
        }
    }

    let load_dp = |p_opt: Option<PathBuf>| -> Result<FullResultDefinitionPolicy, String> {
        let p = p_opt.ok_or("--definition-policy <path> is required")?;
        let raw = read_non_symlink_string(&p, "definition policy")?;
        FullResultDefinitionPolicy::from_json(&parse_json_strict(&raw)?)
    };
    let load_gp = |p_opt: Option<PathBuf>| -> Result<GatePolicy, String> {
        let p = p_opt.ok_or("--gate-policy <path> is required")?;
        let raw = read_non_symlink_string(&p, "gate policy")?;
        GatePolicy::from_json(&parse_json_strict(&raw)?)
    };

    match sub {
        "definition-digest" => {
            let rev = revision.ok_or("--revision <40hex> is required")?;
            let dp = load_dp(def_policy_path)?;
            let digest = compute_definition_digest(&repo_root, &rev, &dp)?;
            if json_out {
                let mut m = BTreeMap::new();
                jput_str(&mut m, "revision", rev);
                jput_str(&mut m, "definition_sha256", digest);
                println!("{}", JsonValue::Object(m).to_compact_json());
            } else {
                println!("{digest}");
            }
            Ok(())
        }
        "produce" => {
            if plan_inline.is_some() && plan_file.is_some() {
                return Err("--plan and --plan-file are mutually exclusive".to_string());
            }
            if needs_inline.is_some() && needs_file.is_some() {
                return Err("--needs and --needs-file are mutually exclusive".to_string());
            }
            let plan_raw = match (&plan_inline, &plan_file) {
                (Some(s), None) => s.clone(),
                (None, Some(p)) => read_non_symlink_string(p, "plan file")?,
                _ => return Err("one of --plan or --plan-file is required".to_string()),
            };
            let needs_raw = match (&needs_inline, &needs_file) {
                (Some(s), None) => s.clone(),
                (None, Some(p)) => read_non_symlink_string(p, "needs file")?,
                _ => return Err("one of --needs or --needs-file is required".to_string()),
            };
            let cfg_p = config_path.ok_or("--config <path> is required")?;
            let out_p = output_path.ok_or("--output <path> is required")?;
            let dp = load_dp(def_policy_path)?;
            let gp = load_gp(gate_policy_path)?;
            let plan_val = parse_json_strict(&plan_raw)?;
            let needs_val = parse_json_strict(&needs_raw)?;
            let cfg_val = parse_json_strict(&read_non_symlink_string(&cfg_p, "scope config")?)?;
            let cfg_obj = cfg_val
                .as_object()
                .ok_or("scope config must be a JSON object")?;
            let ctx_val = match context_file {
                Some(cp) => parse_json_strict(&read_non_symlink_string(&cp, "context file")?)?,
                None => load_context_from_env()?,
            };
            let receipt = make_full_receipt(
                &repo_root, &plan_val, &needs_val, cfg_obj, &ctx_val, &gp, &dp,
            )?;
            if let Some(parent) = out_p.parent()
                && !parent.as_os_str().is_empty()
            {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            fs::write(&out_p, format!("{}\n", receipt.to_pretty_json()))
                .map_err(|e| format!("cannot write receipt '{}': {e}", out_p.display()))?;
            let src = plan_val
                .as_object()
                .and_then(|o| o.get("source_sha"))
                .and_then(JsonValue::as_str)
                .unwrap_or("");
            println!("Complete CI result recorded for {src}.");
            Ok(())
        }
        "verify-receipt" => {
            let rec_p = receipt_file.ok_or("--receipt-file <path> is required")?;
            let run_p = run_file.ok_or("--run-file <path> is required")?;
            let jobs_p = jobs_file.ok_or("--jobs-file <path> is required")?;
            let wf_p = workflows_file.ok_or("--workflows-file <path> is required")?;
            let cfg_p = config_path.ok_or("--config <path> is required")?;
            let src = source_sha.ok_or("--source <40hex> is required")?;
            let repo = repository.ok_or("--repository <owner/repo> is required")?;
            let dp = load_dp(def_policy_path)?;
            let gp = load_gp(gate_policy_path)?;

            let receipt_val = parse_json_strict(&read_non_symlink_string(&rec_p, "receipt file")?)?;
            let run_val = parse_json_strict(&read_non_symlink_string(&run_p, "run file")?)?;
            let jobs_val = parse_json_strict(&read_non_symlink_string(&jobs_p, "jobs file")?)?;
            let wf_val = parse_json_strict(&read_non_symlink_string(&wf_p, "workflows file")?)?;
            let wf_obj = wf_val
                .as_object()
                .ok_or("workflows file must be a JSON object")?;
            let mut valid_workflows = BTreeMap::new();
            for (k, v) in wf_obj {
                let wid = v
                    .as_int()
                    .filter(|&id| id >= 1)
                    .ok_or("workflow ID must be a positive integer")?;
                valid_workflows.insert(k.clone(), wid);
            }
            let cfg_val = parse_json_strict(&read_non_symlink_string(&cfg_p, "scope config")?)?;
            let cfg_obj = cfg_val
                .as_object()
                .ok_or("scope config must be a JSON object")?;

            let expected_digest = match digest_arg {
                Some(d) => d,
                None => {
                    let pol_sha = run_val
                        .as_object()
                        .and_then(|r| r.get("head_sha"))
                        .and_then(JsonValue::as_str)
                        .ok_or("run missing head_sha")?;
                    compute_definition_digest(&repo_root, pol_sha, &dp)?
                }
            };

            verify_full_receipt(&VerifyReceiptRequest {
                receipt: &receipt_val,
                run: &run_val,
                jobs: &jobs_val,
                source_sha: &src,
                repository: &repo,
                valid_workflows: &valid_workflows,
                config_obj: cfg_obj,
                expected_digest: &expected_digest,
                gp: &gp,
                dp: &dp,
            })?;
            if json_out {
                println!("{{\"verified\":true,\"source_sha\":\"{src}\"}}");
            } else {
                println!("ok: verified full result receipt for {src}");
            }
            Ok(())
        }
        "periodic-decision" => {
            let hist_p = history_file.ok_or("--history-file <path> is required")?;
            let ctx_p = context_file.ok_or("--context-file <path> is required")?;
            let now = now_iso.ok_or("--now <iso8601> is required")?;
            let dp = load_dp(def_policy_path)?;
            if let Some(ref d) = digest_arg
                && !is_hex64(d)
            {
                return Err("--digest must be a 64-character lowercase hex SHA-256".to_string());
            }
            let hist_val = parse_json_strict(&read_non_symlink_string(&hist_p, "history file")?)?;
            let ctx_val = parse_json_strict(&read_non_symlink_string(&ctx_p, "context file")?)?;
            let decision = evaluate_periodic_decision(
                &hist_val,
                &ctx_val,
                &PeriodicDecisionParams {
                    admission_schema: &dp.periodic_admission_schema,
                    receipt_schema: &dp.receipt_schema,
                    now_iso: &now,
                    digest: digest_arg.as_deref(),
                    workflow_id,
                    freshness_seconds: freshness_secs,
                },
            )?;
            if let Some(out_p) = output_path {
                fs::write(&out_p, format!("{}\n", decision.to_pretty_json()))
                    .map_err(|e| e.to_string())?;
            }
            if let Some(gh_out) = github_output_path {
                let dobj = decision.as_object().unwrap();
                let rf = dobj
                    .get("run_full")
                    .and_then(JsonValue::as_bool)
                    .unwrap_or(false);
                let rsn = dobj.get("reason").and_then(JsonValue::as_str).unwrap_or("");
                let mut existing = fs::read_to_string(&gh_out).unwrap_or_default();
                let _ = writeln!(existing, "run_full={rf}");
                let _ = writeln!(existing, "reason={rsn}");
                fs::write(&gh_out, existing).map_err(|e| e.to_string())?;
            }
            println!("{}", decision.to_compact_json());
            Ok(())
        }
        "periodic-health" => {
            let runs_p = runs_file.ok_or("--runs-file <path> is required")?;
            let now = now_iso.ok_or("--now <iso8601> is required")?;
            let runs_val = parse_json_strict(&read_non_symlink_string(&runs_p, "runs file")?)?;
            let obs_val = match observations_file {
                Some(p) => Some(parse_json_strict(&read_non_symlink_string(
                    &p,
                    "observations file",
                )?)?),
                None => None,
            };
            let cf_val = match control_failures_file {
                Some(p) => Some(parse_json_strict(&read_non_symlink_string(
                    &p,
                    "control failures file",
                )?)?),
                None => None,
            };
            let sso_val = match same_sha_obs_file {
                Some(p) => Some(parse_json_strict(&read_non_symlink_string(
                    &p,
                    "same-sha observations file",
                )?)?),
                None => None,
            };
            let report = evaluate_periodic_health(
                &runs_val,
                &PeriodicHealthParams {
                    now_iso: &now,
                    start_gap_secs,
                    run_budget_secs,
                    freshness_secs,
                    observations_val: obs_val.as_ref(),
                    control_failures_val: cf_val.as_ref(),
                    same_sha_obs_val: sso_val.as_ref(),
                },
            )?;
            println!("{}", report.to_compact_json());
            Ok(())
        }
        "main-fast-rotation" => {
            let base = base_sha.ok_or("--base <40hex> is required")?;
            let head = head_sha.ok_or("--head <40hex> is required")?;
            let dp = load_dp(def_policy_path)?;
            let files = classify_main_fast_rotation_files(&repo_root, &base, &head, &dp);
            let arr = JsonValue::Array(files.into_iter().map(JsonValue::Str).collect());
            println!("{}", arr.to_compact_json());
            Ok(())
        }
        other => Err(format!("unknown full-result subcommand '{other}'")),
    }
}
