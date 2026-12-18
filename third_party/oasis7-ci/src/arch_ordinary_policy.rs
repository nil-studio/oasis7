//! Domain-neutral `ordinary-targets` fast-plan coverage validator for `oasis7-ci check-graph`.
//!
//! Validates version-specific inline (`v1`) and artifact-mode (`v2`/`v4`) execution inventories,
//! plan/checkout SHA identities, pinned `policy_sha` capability bindings, and reverse-consumer
//! dependency closure proofs before allowing profile compilation to be deferred to full runs.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use crate::arch_check::MetaPackage;
use crate::arch_feature_policy::run_clean_cmd;
use crate::json_lite::{JsonValue, parse_json_strict};

fn is_hex40_or_64(s: &str) -> bool {
    (s.len() == 40 || s.len() == 64)
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn is_valid_ident_or_hyphen(s: &str) -> bool {
    let mut bytes = s.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return false;
    }
    bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn parse_unique_nonempty_str_list(
    val: Option<&JsonValue>,
    allow_empty: bool,
    err: &str,
) -> Result<Vec<String>, String> {
    let arr = val
        .and_then(JsonValue::as_array)
        .ok_or_else(|| err.to_string())?;
    if !allow_empty && arr.is_empty() {
        return Err(err.to_string());
    }
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let s = item.as_str().ok_or_else(|| err.to_string())?;
        if s.is_empty() || s.contains('\n') || s.contains('\r') || !seen.insert(s.to_string()) {
            return Err(err.to_string());
        }
        out.push(s.to_string());
    }
    Ok(out)
}

fn validate_inline_fast_targets(
    plan: &BTreeMap<String, JsonValue>,
    req_pkgs: &BTreeSet<String>,
) -> Result<BTreeSet<String>, String> {
    if plan
        .get("fast_test_inventory_version")
        .and_then(JsonValue::as_int)
        != Some(1)
    {
        return Err("ordinary-targets v1 requires fast_test_inventory_version = 1".to_string());
    }
    let targets = plan
        .get("ordinary_fast_targets")
        .and_then(JsonValue::as_array)
        .ok_or_else(|| "ordinary-targets requires a complete fast target inventory".to_string())?;
    if targets.is_empty() {
        return Err("ordinary-targets requires a complete fast target inventory".to_string());
    }
    let required_fields = [
        "package",
        "target_kind",
        "target_name",
        "default_features",
        "features",
        "cases",
    ];
    let mut identities = BTreeSet::new();
    let mut covered_owners = BTreeSet::new();

    for tval in targets {
        let tobj = tval
            .as_object()
            .ok_or_else(|| "invalid ordinary target identity".to_string())?;
        if !required_fields.iter().all(|k| tobj.contains_key(*k))
            || tobj
                .keys()
                .any(|k| !required_fields.contains(&k.as_str()) && k != "case_prefixes")
        {
            return Err("invalid ordinary target identity".to_string());
        }
        let pkg = tobj
            .get("package")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| "invalid ordinary target identity".to_string())?;
        let tkind = tobj
            .get("target_kind")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| "invalid ordinary target identity".to_string())?;
        let tname = tobj
            .get("target_name")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| "invalid ordinary target identity".to_string())?;
        let def_feats = tobj
            .get("default_features")
            .and_then(JsonValue::as_bool)
            .ok_or_else(|| "invalid ordinary target identity".to_string())?;
        if !req_pkgs.contains(pkg)
            || !matches!(tkind, "lib" | "test")
            || !is_valid_ident_or_hyphen(tname)
        {
            return Err("invalid ordinary target identity".to_string());
        }
        let feats = parse_unique_nonempty_str_list(
            tobj.get("features"),
            true,
            "invalid ordinary target features",
        )?;
        if feats.iter().any(|f| !is_valid_ident_or_hyphen(f)) {
            return Err("invalid ordinary target features".to_string());
        }
        let _cases = parse_unique_nonempty_str_list(
            tobj.get("cases"),
            false,
            "invalid ordinary target cases",
        )?;
        if let Some(prefixes_val) = tobj.get("case_prefixes") {
            let _ = parse_unique_nonempty_str_list(
                Some(prefixes_val),
                false,
                "invalid ordinary target case_prefixes",
            )?;
        }
        let mut sorted_feats = feats.clone();
        sorted_feats.sort();
        let identity = (
            pkg.to_string(),
            tkind.to_string(),
            tname.to_string(),
            def_feats,
            sorted_feats,
        );
        if !identities.insert(identity) {
            return Err("duplicate ordinary target identity".to_string());
        }
        covered_owners.insert(pkg.to_string());
    }
    Ok(covered_owners)
}

fn validate_materialized_execution_contract(
    contract_val: &JsonValue,
    req_pkgs: &BTreeSet<String>,
) -> Result<(), String> {
    let raw = contract_val
        .as_object()
        .ok_or_else(|| "invalid ordinary_execution_contract".to_string())?;
    let mode = raw.get("mode").and_then(JsonValue::as_str);
    if !matches!(mode, Some("artifact-v1" | "artifact-v2"))
        || raw.get("version").and_then(JsonValue::as_int).is_none()
    {
        return Err("invalid ordinary_execution_contract mode or version".to_string());
    }
    let _partitions = parse_unique_nonempty_str_list(
        raw.get("partitions"),
        false,
        "ordinary_execution_contract requires non-empty partitions",
    )?;
    let pkgs_obj = raw
        .get("packages")
        .and_then(JsonValue::as_object)
        .ok_or_else(|| "ordinary_execution_contract missing packages inventory".to_string())?;
    let contract_pkgs: BTreeSet<String> = pkgs_obj.keys().cloned().collect();
    if contract_pkgs != *req_pkgs {
        return Err(
            "ordinary_execution_contract packages disagree with oasis7_required_packages"
                .to_string(),
        );
    }
    Ok(())
}

fn load_git_scope_config(repo_root: &Path, policy_sha: &str) -> Result<Option<JsonValue>, String> {
    let cat_type = run_clean_cmd(
        repo_root,
        &[
            "git",
            "cat-file",
            "-t",
            &format!("{policy_sha}:scripts/ci-required-scope.json"),
        ],
    );
    let Ok(kind) = cat_type else {
        return Ok(None);
    };
    if kind.trim() != "blob" {
        return Err("policy_sha scripts/ci-required-scope.json must be a regular blob".to_string());
    }
    let raw = run_clean_cmd(
        repo_root,
        &[
            "git",
            "show",
            &format!("{policy_sha}:scripts/ci-required-scope.json"),
        ],
    )?;
    let parsed = parse_json_strict(&raw)?;
    if parsed.as_object().is_none() {
        return Err("invalid policy_sha scripts/ci-required-scope.json".to_string());
    }
    Ok(Some(parsed))
}

fn is_hex40_strict(s: &str) -> bool {
    s.len() == 40
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn check_deployed_scope_capability_at_refs(repo_root: &Path, refs: &[&str], field: &str) -> bool {
    let rel_path = "scripts/ci-required-scope.json";
    let mut unique_refs = BTreeSet::new();
    for r in refs {
        unique_refs.insert(*r);
    }
    for r in unique_refs {
        let Ok(ls_out) = run_clean_cmd(repo_root, &["git", "ls-tree", r, "--", rel_path]) else {
            return false;
        };
        let line = ls_out.trim();
        let Some((left, right)) = line.split_once('\t') else {
            return false;
        };
        let parts: Vec<&str> = left.split(' ').collect();
        if right != rel_path
            || parts.len() != 3
            || parts[0] != "100644"
            || parts[1] != "blob"
            || !is_hex40_strict(parts[2])
        {
            return false;
        }
        let Ok(raw) = run_clean_cmd(repo_root, &["git", "show", &format!("{r}:{rel_path}")]) else {
            return false;
        };
        let Ok(parsed) = parse_json_strict(&raw) else {
            return false;
        };
        let Some(obj) = parsed.as_object() else {
            return false;
        };
        if obj.get(field).and_then(JsonValue::as_int) != Some(1) {
            return false;
        }
    }
    true
}

fn registry_retirement_supported(
    repo_root: &Path,
    plan_opt: Option<&JsonValue>,
    arch_plan: &BTreeMap<String, JsonValue>,
    member_names: &BTreeSet<String>,
    tested_head: &str,
) -> bool {
    let Some(ver_val) = arch_plan.get("registry_retirement_version") else {
        return true;
    };
    if ver_val.as_int() != Some(1)
        || arch_plan.get("version").and_then(JsonValue::as_int) != Some(1)
        || arch_plan.get("mode").and_then(JsonValue::as_str) != Some("targeted")
        || arch_plan.contains_key("feature_policy_scope_version")
        || arch_plan.contains_key("build_policy")
        || arch_plan.contains_key("build_policy_version")
        || arch_plan.contains_key("test_profile_tiering")
        || arch_plan.contains_key("test_profile_tiering_version")
    {
        return false;
    }
    let Some(plan) = plan_opt.and_then(JsonValue::as_object) else {
        return false;
    };
    if plan.get("scope").and_then(JsonValue::as_str) != Some("targeted")
        || !matches!(
            plan.get("execution_profile").and_then(JsonValue::as_str),
            Some("pr-fast" | "main-fast")
        )
    {
        return false;
    }
    let Some(wq) = plan
        .get("windows_qualification")
        .and_then(JsonValue::as_object)
    else {
        return false;
    };
    if wq.len() != 3
        || wq.get("version").and_then(JsonValue::as_int) != Some(1)
        || wq.get("mode").and_then(JsonValue::as_str) != Some("full")
        || !wq
            .get("packages")
            .and_then(JsonValue::as_array)
            .is_some_and(|a| a.is_empty())
    {
        return false;
    }
    let Some(groups_arr) = plan.get("groups").and_then(JsonValue::as_array) else {
        return false;
    };
    let mut group_set = BTreeSet::new();
    for gv in groups_arr {
        let Some(gs) = gv.as_str() else {
            return false;
        };
        group_set.insert(gs);
    }
    if !group_set.contains("rust_baseline") || !group_set.contains("cargo_tooling_contracts") {
        return false;
    }
    let Ok(inputs) = parse_unique_nonempty_str_list(arch_plan.get("packages"), false, "inputs")
    else {
        return false;
    };
    if inputs.iter().any(|p| !member_names.contains(p)) {
        return false;
    }
    let Some(p_src) = plan.get("source_sha").and_then(JsonValue::as_str) else {
        return false;
    };
    let Some(p_tst) = plan.get("tested_sha").and_then(JsonValue::as_str) else {
        return false;
    };
    let Some(p_pol) = plan.get("policy_sha").and_then(JsonValue::as_str) else {
        return false;
    };
    if !is_hex40_strict(p_src)
        || !is_hex40_strict(p_tst)
        || !is_hex40_strict(p_pol)
        || arch_plan.get("tested").and_then(JsonValue::as_str) != Some(tested_head)
        || p_tst != tested_head
        || arch_plan.get("source").and_then(JsonValue::as_str) != Some(p_src)
    {
        return false;
    }
    check_deployed_scope_capability_at_refs(
        repo_root,
        &[p_pol, tested_head],
        "architecture_registry_retirement_version",
    )
}

fn feature_policy_scope_supported(
    repo_root: &Path,
    plan_opt: Option<&JsonValue>,
    arch_plan: &BTreeMap<String, JsonValue>,
    member_names: &BTreeSet<String>,
    tested_head: &str,
) -> bool {
    let Some(ver_val) = arch_plan.get("feature_policy_scope_version") else {
        return true;
    };
    if ver_val.as_int() != Some(1)
        || arch_plan.get("version").and_then(JsonValue::as_int) != Some(1)
        || arch_plan.get("mode").and_then(JsonValue::as_str) != Some("targeted")
        || arch_plan.contains_key("registry_retirement_version")
        || arch_plan.contains_key("build_policy")
        || arch_plan.contains_key("build_policy_version")
        || arch_plan.contains_key("test_profile_tiering")
        || arch_plan.contains_key("test_profile_tiering_version")
    {
        return false;
    }
    let Some(plan) = plan_opt.and_then(JsonValue::as_object) else {
        return false;
    };
    if plan.get("scope").and_then(JsonValue::as_str) != Some("targeted")
        || !matches!(
            plan.get("execution_profile").and_then(JsonValue::as_str),
            Some("pr-fast" | "main-fast")
        )
    {
        return false;
    }
    let Ok(inputs) = parse_unique_nonempty_str_list(arch_plan.get("packages"), false, "inputs")
    else {
        return false;
    };
    let mut sorted_inputs = inputs.clone();
    sorted_inputs.sort();
    if inputs != sorted_inputs || inputs.iter().any(|p| !member_names.contains(p)) {
        return false;
    }
    let Some(wq) = plan
        .get("windows_qualification")
        .and_then(JsonValue::as_object)
    else {
        return false;
    };
    let wq_pkgs = wq
        .get("packages")
        .and_then(JsonValue::as_array)
        .and_then(|arr| {
            arr.iter()
                .map(|v| v.as_str().map(ToString::to_string))
                .collect::<Option<Vec<String>>>()
        });
    if wq.len() != 3
        || wq.get("version").and_then(JsonValue::as_int) != Some(1)
        || wq.get("mode").and_then(JsonValue::as_str) != Some("targeted")
        || wq_pkgs.as_ref() != Some(&inputs)
    {
        return false;
    }
    let Some(groups_arr) = plan.get("groups").and_then(JsonValue::as_array) else {
        return false;
    };
    let mut group_set = BTreeSet::new();
    for gv in groups_arr {
        let Some(gs) = gv.as_str() else {
            return false;
        };
        group_set.insert(gs);
    }
    if !group_set.contains("rust_baseline") || !group_set.contains("cargo_tooling_contracts") {
        return false;
    }
    let Some(p_src) = plan.get("source_sha").and_then(JsonValue::as_str) else {
        return false;
    };
    let Some(p_tst) = plan.get("tested_sha").and_then(JsonValue::as_str) else {
        return false;
    };
    let Some(p_pol) = plan.get("policy_sha").and_then(JsonValue::as_str) else {
        return false;
    };
    if !is_hex40_strict(p_src)
        || !is_hex40_strict(p_tst)
        || !is_hex40_strict(p_pol)
        || arch_plan.get("tested").and_then(JsonValue::as_str) != Some(tested_head)
        || p_tst != tested_head
        || arch_plan.get("source").and_then(JsonValue::as_str) != Some(p_src)
    {
        return false;
    }
    check_deployed_scope_capability_at_refs(
        repo_root,
        &[p_pol, tested_head],
        "architecture_feature_policy_scope_version",
    )
}

pub(crate) fn validate_scope_and_tiering_capabilities(
    checkout: &OrdinaryPolicyCheckout<'_>,
    plan_opt: Option<&JsonValue>,
    arch_plan: &BTreeMap<String, JsonValue>,
    members: &[&MetaPackage],
) -> Result<bool, String> {
    let member_names: BTreeSet<String> = members.iter().map(|m| m.name.clone()).collect();
    let retirement_ok = registry_retirement_supported(
        checkout.repo_root,
        plan_opt,
        arch_plan,
        &member_names,
        checkout.tested_head,
    );
    let feature_scope_ok = feature_policy_scope_supported(
        checkout.repo_root,
        plan_opt,
        arch_plan,
        &member_names,
        checkout.tested_head,
    );
    let scope_supported = retirement_ok && feature_scope_ok;
    if !scope_supported {
        return Ok(false);
    }
    if let Some(tpt_ver_val) = arch_plan.get("test_profile_tiering_version") {
        let tpt_ver = tpt_ver_val
            .as_int()
            .ok_or_else(|| "invalid architecture test profile tiering version".to_string())?;
        if matches!(tpt_ver, 1 | 2)
            && (arch_plan
                .get("test_profile_tiering")
                .and_then(JsonValue::as_str)
                != Some("defer-full-tests")
                || arch_plan.contains_key("build_policy")
                || arch_plan.contains_key("build_policy_version")
                || arch_plan.contains_key("registry_retirement_version")
                || arch_plan.contains_key("feature_policy_scope_version")
                || arch_plan.get("version").and_then(JsonValue::as_int) != Some(1)
                || arch_plan.get("mode").and_then(JsonValue::as_str) != Some("targeted"))
        {
            return Err("invalid defer-full-tests architecture policy".to_string());
        }
    } else if arch_plan.contains_key("test_profile_tiering") {
        return Err("test_profile_tiering requires test_profile_tiering_version".to_string());
    }
    Ok(true)
}

pub(crate) struct OrdinaryPolicyCheckout<'a> {
    pub(crate) repo_root: &'a Path,
    pub(crate) tested_head: &'a str,
    pub(crate) expected_source_sha: &'a str,
    pub(crate) clean: bool,
}

pub(crate) fn verify_ordinary_targets_fast_plan(
    checkout: &OrdinaryPolicyCheckout<'_>,
    plan_opt: Option<&JsonValue>,
    arch_plan: &BTreeMap<String, JsonValue>,
    packages: &[MetaPackage],
    members: &[&MetaPackage],
) -> Result<bool, String> {
    let repo_root = checkout.repo_root;
    let tested_head = checkout.tested_head;
    let expected_source_sha = checkout.expected_source_sha;
    let clean = checkout.clean;
    let Some(bpv_val) = arch_plan.get("build_policy_version") else {
        return Ok(false);
    };
    let bpv = bpv_val
        .as_int()
        .ok_or_else(|| "invalid architecture build policy version".to_string())?;
    // Version 3 (and unknown versions) are reserved as the fallback compilation sentinel.
    if !matches!(bpv, 1 | 2 | 4 | 5 | 6) {
        return Ok(false);
    }

    if arch_plan.get("build_policy").and_then(JsonValue::as_str) != Some("ordinary-targets")
        || arch_plan.get("version").and_then(JsonValue::as_int) != Some(1)
        || arch_plan.get("mode").and_then(JsonValue::as_str) != Some("targeted")
        || arch_plan.contains_key("feature_policy_scope_version")
        || (matches!(bpv, 5 | 6)
            && (arch_plan.contains_key("registry_retirement_version")
                || arch_plan.contains_key("test_profile_tiering")
                || arch_plan.contains_key("test_profile_tiering_version")))
    {
        return Err("invalid ordinary-targets architecture policy".to_string());
    }

    let plan = plan_opt
        .and_then(JsonValue::as_object)
        .ok_or_else(|| "ordinary-targets requires a valid fast plan".to_string())?;
    if plan.get("fast_plan_version").and_then(JsonValue::as_int) != Some(1) {
        return Err("ordinary-targets requires fast_plan_version = 1".to_string());
    }

    let scope = plan.get("scope").and_then(JsonValue::as_str);
    let profile = plan.get("execution_profile").and_then(JsonValue::as_str);
    let groups_vec = parse_unique_nonempty_str_list(
        plan.get("groups"),
        false,
        "ordinary-targets requires valid non-duplicate groups",
    )?;
    let groups: BTreeSet<String> = groups_vec.into_iter().collect();
    let base_groups = ["baseline", "rust_baseline", "oasis7_required"];

    let empty_arr = |k: &str| {
        plan.get(k)
            .and_then(JsonValue::as_array)
            .is_some_and(|a| a.is_empty())
    };
    let allow_v6_tp =
        bpv == 6 && plan.get("test_policy_changed").and_then(JsonValue::as_bool) == Some(true);
    let tp_ok =
        allow_v6_tp || plan.get("test_policy_changed").and_then(JsonValue::as_bool) == Some(false);
    let exc_ok = allow_v6_tp || empty_arr("fast_plan_exceptions");

    if scope != Some("targeted")
        || !matches!(profile, Some("pr-fast" | "main-fast"))
        || !base_groups.iter().all(|g| groups.contains(*g))
        || !tp_ok
        || plan.contains_key("ordinary_full_fast_targets")
        || !exc_ok
        || !empty_arr("formal_suites")
        || (bpv <= 2 && !empty_arr("oasis7_required_wasm_packages"))
    {
        return Err(
            "ordinary-targets requires the complete bounded fast plan without extra matrices"
                .to_string(),
        );
    }

    let p_source = plan
        .get("source_sha")
        .and_then(JsonValue::as_str)
        .ok_or_else(|| "missing source_sha in ordinary-targets plan".to_string())?;
    let p_tested = plan
        .get("tested_sha")
        .and_then(JsonValue::as_str)
        .ok_or_else(|| "missing tested_sha in ordinary-targets plan".to_string())?;
    if arch_plan.get("source").and_then(JsonValue::as_str) != Some(p_source)
        || arch_plan.get("tested").and_then(JsonValue::as_str) != Some(p_tested)
        || p_source != expected_source_sha
        || p_tested != tested_head
    {
        return Err("execution plan identity mismatch on source_sha or tested_sha".to_string());
    }

    let raw_inputs_vec = parse_unique_nonempty_str_list(
        arch_plan.get("packages"),
        false,
        "ordinary fast target owners do not cover every direct architecture input",
    )?;
    let arch_inputs: BTreeSet<String> = raw_inputs_vec.into_iter().collect();

    let req_pkgs_vec = parse_unique_nonempty_str_list(
        plan.get("oasis7_required_packages"),
        false,
        "ordinary-targets requires non-empty oasis7_required_packages",
    )?;
    let req_pkgs: BTreeSet<String> = req_pkgs_vec.into_iter().collect();

    let mut policy_cfg_opt: Option<JsonValue> = None;
    let covered_owners: BTreeSet<String>;

    if bpv == 1 {
        if plan
            .get("fast_execution_version")
            .and_then(JsonValue::as_int)
            != Some(1)
            || plan.get("ordinary_execution").and_then(JsonValue::as_str) != Some("inline")
            || plan.contains_key("ordinary_artifact_partition_version")
            || plan.contains_key("ordinary_partitions")
        {
            return Err("ordinary-targets v1 requires inline fast execution".to_string());
        }
        covered_owners = validate_inline_fast_targets(plan, &req_pkgs)?;
    } else {
        let policy_sha = plan
            .get("policy_sha")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| "ordinary-targets artifact mode requires policy_sha".to_string())?;
        if plan.contains_key("fast_execution_version")
            || plan.get("ordinary_execution").and_then(JsonValue::as_str) == Some("inline")
            || plan.contains_key("ordinary_fast_targets")
            || plan.contains_key("fast_test_inventory_version")
            || !matches!(
                plan.get("ordinary_artifact_partition_version")
                    .and_then(JsonValue::as_int),
                Some(1 | 2)
            )
            || plan
                .get("ordinary_controls_in_rust_baseline_version")
                .and_then(JsonValue::as_int)
                != Some(1)
            || plan
                .get("ordinary_clippy_group")
                .and_then(JsonValue::as_str)
                != Some("rust_baseline")
            || plan.get("ordinary_wasm_group").and_then(JsonValue::as_str) != Some("rust_baseline")
            || !is_hex40_or_64(policy_sha)
        {
            return Err(
                "ordinary-targets v2 requires the complete artifact-mode fast plan".to_string(),
            );
        }

        if let Some(parts_val) = plan.get("ordinary_partitions") {
            let _ = parse_unique_nonempty_str_list(
                Some(parts_val),
                false,
                "ordinary-targets artifact mode requires non-empty ordinary_partitions",
            )?;
        }
        if let Some(contract_val) = plan.get("ordinary_execution_contract") {
            validate_materialized_execution_contract(contract_val, &req_pkgs)?;
        }

        let resolved_policy_commit = run_clean_cmd(
            repo_root,
            &["git", "rev-parse", &format!("{policy_sha}^{{commit}}")],
        )
        .map_err(|_| "ordinary-targets policy_sha does not resolve to a commit".to_string())?;
        if resolved_policy_commit.trim() != policy_sha {
            return Err("ordinary-targets policy_sha must be a canonical commit OID".to_string());
        }

        let disk_scope_path = repo_root.join("scripts/ci-required-scope.json");
        policy_cfg_opt = load_git_scope_config(repo_root, policy_sha)?;
        if policy_cfg_opt.is_some() || disk_scope_path.exists() {
            let pcfg = policy_cfg_opt
                .as_ref()
                .and_then(JsonValue::as_object)
                .ok_or_else(|| {
                    "ordinary-targets v2 requires trusted policy capability".to_string()
                })?;
            if pcfg
                .get("architecture_artifact_build_policy_version")
                .and_then(JsonValue::as_int)
                != Some(1)
            {
                return Err("ordinary-targets v2 requires trusted policy capability".to_string());
            }
            let policy_req: BTreeSet<String> = parse_unique_nonempty_str_list(
                pcfg.get("oasis7_required_packages"),
                false,
                "invalid trusted oasis7_required_packages",
            )?
            .into_iter()
            .collect();

            let disk_raw = fs::read_to_string(&disk_scope_path)
                .map_err(|_| "missing tested scripts/ci-required-scope.json".to_string())?;
            let disk_json = parse_json_strict(&disk_raw)?;
            let disk_req: BTreeSet<String> = parse_unique_nonempty_str_list(
                disk_json
                    .as_object()
                    .and_then(|o| o.get("oasis7_required_packages")),
                false,
                "invalid tested oasis7_required_packages",
            )?
            .into_iter()
            .collect();

            let trusted_intersection: BTreeSet<String> =
                policy_req.intersection(&disk_req).cloned().collect();
            if !req_pkgs.is_subset(&trusted_intersection) {
                return Err(
                    "plan oasis7_required_packages exceeds pinned policy_sha intersection"
                        .to_string(),
                );
            }
        } else {
            // Standalone workspace without scripts/ci-required-scope.json must carry a
            // materialized ordinary_execution_contract proving partition + package coverage.
            let contract_val = plan.get("ordinary_execution_contract").ok_or_else(|| {
                "ordinary-targets v2 requires trusted policy capability or ordinary_execution_contract"
                    .to_string()
            })?;
            validate_materialized_execution_contract(contract_val, &req_pkgs)?;
        }
        covered_owners = req_pkgs.clone();
    }

    // Legacy v5/v6 support-reader plans are validated for structural/capability errors above,
    // and fall back to real profile compilation rather than suppressing builds for non-ordinary inputs.
    if matches!(bpv, 5 | 6) {
        return Ok(false);
    }

    if !arch_inputs.is_subset(&covered_owners) {
        return Err(
            "ordinary fast target owners do not cover every direct architecture input".to_string(),
        );
    }

    let extra_groups: BTreeSet<String> = groups
        .iter()
        .filter(|g| !base_groups.contains(&g.as_str()))
        .cloned()
        .collect();
    if matches!(bpv, 1 | 2 | 4) && extra_groups.contains("workspace_support") {
        return Err(
            "workspace_support group is not allowed in ordinary-targets v1/v2/v4".to_string(),
        );
    }

    let consumers_map = match arch_plan.get("consumer_groups") {
        None => BTreeMap::new(),
        Some(v) => v.as_object().cloned().ok_or_else(|| {
            "extra native groups require exact reverse-consumer evidence".to_string()
        })?,
    };
    let consumer_keys: BTreeSet<String> = consumers_map.keys().cloned().collect();
    if consumer_keys != extra_groups {
        return Err("extra native groups require exact reverse-consumer evidence".to_string());
    }

    let mut wasm_pkgs = Vec::new();
    if bpv == 4 {
        wasm_pkgs = parse_unique_nonempty_str_list(
            plan.get("oasis7_required_wasm_packages"),
            true,
            "invalid oasis7_required_wasm_packages",
        )?;
        let mut sorted_wasm = wasm_pkgs.clone();
        sorted_wasm.sort();
        if wasm_pkgs != sorted_wasm {
            return Err("oasis7_required_wasm_packages must be sorted".to_string());
        }
        if wasm_pkgs.is_empty() && extra_groups.is_empty() {
            return Err(
                "ordinary-targets v4 requires portable WASM or extended consumer groups"
                    .to_string(),
            );
        }
    }

    if bpv == 4 || !extra_groups.is_empty() {
        let affected_vec = parse_unique_nonempty_str_list(
            plan.get("affected_packages"),
            false,
            "invalid reverse-consumer package or policy identity",
        )?;
        let affected: BTreeSet<String> = affected_vec.into_iter().collect();
        let policy_sha = plan
            .get("policy_sha")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| "invalid reverse-consumer package or policy identity".to_string())?;
        if !arch_inputs.is_subset(&affected) || !is_hex40_or_64(policy_sha) {
            return Err("invalid reverse-consumer package or policy identity".to_string());
        }

        let mut workspace_ids = BTreeMap::new();
        for m in members {
            workspace_ids.insert(m.name.clone(), m.id.clone());
        }
        if workspace_ids.len() != members.len()
            || arch_inputs.iter().any(|p| !workspace_ids.contains_key(p))
        {
            return Err("direct inputs have no unique actual workspace identity".to_string());
        }

        let mut reverse: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for p in packages {
            for edge in &p.resolved_deps {
                reverse
                    .entry(edge.pkg.clone())
                    .or_default()
                    .insert(p.id.clone());
            }
        }
        let mut closure: BTreeSet<String> = arch_inputs
            .iter()
            .map(|name| workspace_ids[name].clone())
            .collect();
        let mut pending: Vec<String> = closure.iter().cloned().collect();
        while let Some(cur) = pending.pop() {
            if let Some(consumers) = reverse.get(&cur) {
                for c in consumers {
                    if closure.insert(c.clone()) {
                        pending.push(c.clone());
                    }
                }
            }
        }
        let actual_consumers: BTreeSet<String> = workspace_ids
            .iter()
            .filter(|(name, id)| closure.contains(*id) && !arch_inputs.contains(*name))
            .map(|(name, _)| name.clone())
            .collect();

        if policy_cfg_opt.is_none() {
            policy_cfg_opt = load_git_scope_config(repo_root, policy_sha)?;
        }

        if bpv == 4 {
            let pcfg = policy_cfg_opt
                .as_ref()
                .and_then(JsonValue::as_object)
                .ok_or_else(|| {
                    "ordinary-targets v4 requires trusted policy wasm inventory".to_string()
                })?;
            let trusted_wasm: BTreeSet<String> = parse_unique_nonempty_str_list(
                pcfg.get("oasis7_required_wasm_packages"),
                true,
                "invalid policy_sha oasis7_required_wasm_packages",
            )?
            .into_iter()
            .collect();
            let wasm_set: BTreeSet<String> = wasm_pkgs.into_iter().collect();
            let affected_wasm: BTreeSet<String> =
                affected.intersection(&trusted_wasm).cloned().collect();
            if !wasm_set.is_subset(&trusted_wasm) || wasm_set != affected_wasm {
                return Err(
                    "ordinary-targets v4 requires affected portable WASM alignment".to_string(),
                );
            }
            if clean {
                let expected_wasm: BTreeSet<String> = trusted_wasm
                    .iter()
                    .filter(|name| {
                        workspace_ids
                            .get(*name)
                            .is_some_and(|id| closure.contains(id))
                    })
                    .cloned()
                    .collect();
                if wasm_set != expected_wasm {
                    return Err(
                        "ordinary-targets v4 requires exact affected portable WASM package coverage"
                            .to_string(),
                    );
                }
            }
        }

        if !extra_groups.is_empty() {
            let group_map = policy_cfg_opt
                .as_ref()
                .and_then(JsonValue::as_object)
                .and_then(|o| o.get("package_groups"))
                .and_then(JsonValue::as_object)
                .ok_or_else(|| "invalid trusted reverse-consumer group mapping".to_string())?;
            let allowed_affected: BTreeSet<String> =
                affected.difference(&arch_inputs).cloned().collect();

            for (group, names_val) in &consumers_map {
                let names_vec = parse_unique_nonempty_str_list(
                    Some(names_val),
                    false,
                    &format!("unproved native reverse-consumer group: {group}"),
                )?;
                let names: BTreeSet<String> = names_vec.into_iter().collect();
                let mapped_ok = names.iter().all(|name| {
                    group_map
                        .get(name)
                        .and_then(JsonValue::as_array)
                        .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some(group.as_str())))
                });
                if !names.is_subset(&allowed_affected)
                    || (clean && !names.is_subset(&actual_consumers))
                    || !mapped_ok
                {
                    return Err(format!("unproved native reverse-consumer group: {group}"));
                }
            }
        }
    }

    Ok(clean)
}
