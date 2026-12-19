//! Domain-neutral bundle manifest model, declarative policy, and base execution item helpers
//! for `oasis7-ci test-bundle`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::execute_lane_partitions::validate_ordinary_harness_costs;
use crate::json_lite::{JsonValue, jput, jput_str};
use crate::test_bundle::{
    is_hex64, is_safe_token, jarr_strs, parse_sorted_unique_strings, read_checked_json_object,
    resolve_checked_existing_path, validate_rel_bundle_path,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetMatchRule {
    pub package: String,
    pub target: String,
    pub target_kind: String,
    pub variant: String,
}

#[derive(Debug, Clone)]
pub struct TestBundlePolicy {
    pub primary_runtime_target: Option<TargetMatchRule>,
    pub splittable_packages: BTreeSet<String>,
    pub worker_companion_binary: Option<String>,
    pub worker_consumer_packages: BTreeSet<String>,
    pub companion_prefix: String,
    pub excluded_partitions: BTreeSet<String>,
    pub explicit_partitions: Option<Vec<String>>,
    pub allow_empty_partitions: bool,
    pub host_docker_targets: BTreeSet<(String, String, String)>,
    pub exclusive_cases: BTreeMap<String, BTreeSet<String>>,
    pub slow_cases: BTreeMap<String, BTreeSet<String>>,
    pub slow_timeout_seconds: u64,
    pub slow_scheduling_floor_ms: i64,
    pub default_timeout_seconds: u64,
    pub formal_timeout_seconds: u64,
    pub receipt_names: (String, String),
    pub shard_suites: BTreeMap<String, Vec<String>>,
    pub binary_dependencies: BTreeMap<String, Vec<String>>,
    pub harness_costs_override: Option<JsonValue>,
    pub full_tier_feature: Option<String>,
    pub plan_full_tier: bool,
    pub cost_variant_fallbacks: BTreeMap<String, Vec<String>>,
    pub worker_consumer_binaries: Option<BTreeSet<String>>,
}

impl Default for TestBundlePolicy {
    fn default() -> Self {
        Self {
            primary_runtime_target: None,
            splittable_packages: BTreeSet::new(),
            worker_companion_binary: None,
            worker_consumer_packages: BTreeSet::new(),
            companion_prefix: "required-executable-".to_string(),
            excluded_partitions: BTreeSet::from(["controls".to_string()]),
            explicit_partitions: None,
            allow_empty_partitions: false,
            host_docker_targets: BTreeSet::new(),
            exclusive_cases: BTreeMap::new(),
            slow_cases: BTreeMap::new(),
            slow_timeout_seconds: 1200,
            slow_scheduling_floor_ms: 85_000,
            default_timeout_seconds: 600,
            formal_timeout_seconds: 2400,
            receipt_names: ("ordinary-delivery-common.json".to_string(), "ordinary-delivery-partition.json".to_string()),
            shard_suites: BTreeMap::new(),
            binary_dependencies: BTreeMap::new(),
            harness_costs_override: None,
            full_tier_feature: None,
            plan_full_tier: false,
            cost_variant_fallbacks: BTreeMap::new(),
            worker_consumer_binaries: None,
        }
    }
}

fn json_nonempty_strs(val: &JsonValue, label: &str) -> Result<Vec<String>, String> {
    val.as_array()
        .ok_or_else(|| format!("policy {label} must be an array"))?
        .iter()
        .map(|v| v.as_str().filter(|s| !s.is_empty()).map(str::to_string).ok_or_else(|| format!("invalid string in {label}")))
        .collect()
}

impl TestBundlePolicy {
    pub fn from_json(obj: &BTreeMap<String, JsonValue>) -> Result<Self, String> {
        let mut pol = Self::default();
        if let Some(prt) = obj.get("primary_runtime_target") {
            let o = prt.as_object().ok_or("policy primary_runtime_target must be an object")?;
            let pkg = o.get("package").and_then(JsonValue::as_str).filter(|s| !s.is_empty()).ok_or("primary_runtime_target missing package")?;
            pol.primary_runtime_target = Some(TargetMatchRule {
                package: pkg.to_string(),
                target: o.get("target").and_then(JsonValue::as_str).unwrap_or(pkg).to_string(),
                target_kind: o.get("target_kind").and_then(JsonValue::as_str).unwrap_or("lib").to_string(),
                variant: o.get("variant").and_then(JsonValue::as_str).unwrap_or("required").to_string(),
            });
        }
        if let Some(v) = obj.get("splittable_packages") {
            pol.splittable_packages = json_nonempty_strs(v, "splittable_packages")?.into_iter().collect();
        }
        if let Some(v) = obj.get("worker_consumer_packages") {
            pol.worker_consumer_packages = json_nonempty_strs(v, "worker_consumer_packages")?.into_iter().collect();
        }
        if let Some(v) = obj.get("excluded_partitions") {
            pol.excluded_partitions = json_nonempty_strs(v, "excluded_partitions")?.into_iter().collect();
        }
        if let Some(v) = obj.get("partitions") {
            let parts = json_nonempty_strs(v, "partitions")?;
            let mut seen = BTreeSet::new();
            if parts.is_empty() || parts.iter().any(|s| !is_safe_token(s) || s == "common" || !seen.insert(s)) {
                return Err("invalid or duplicate policy partitions".to_string());
            }
            pol.explicit_partitions = Some(parts);
        }
        if let Some(b) = obj.get("allow_empty_partitions").and_then(JsonValue::as_bool) {
            pol.allow_empty_partitions = b;
        }
        pol.worker_companion_binary = obj.get("worker_companion_binary").and_then(JsonValue::as_str).map(str::to_string);
        if let Some(pfx) = obj.get("companion_prefix").and_then(JsonValue::as_str) {
            pol.companion_prefix = pfx.to_string();
        }
        if let Some(arr) = obj.get("host_docker_targets").and_then(JsonValue::as_array) {
            for item in arr {
                let o = item.as_object().ok_or("host_docker_targets item must be an object")?;
                let (Some(p), Some(k), Some(n)) = (
                    o.get("package").and_then(JsonValue::as_str).filter(|s| !s.is_empty()),
                    o.get("target_kind").and_then(JsonValue::as_str).filter(|s| !s.is_empty()),
                    o.get("target_name").and_then(JsonValue::as_str).filter(|s| !s.is_empty()),
                ) else {
                    return Err("invalid host_docker_targets item".to_string());
                };
                pol.host_docker_targets.insert((p.to_string(), k.to_string(), n.to_string()));
            }
        }
        for (key, dst) in [("exclusive_cases", &mut pol.exclusive_cases), ("slow_cases", &mut pol.slow_cases)] {
            if let Some(map_obj) = obj.get(key).and_then(JsonValue::as_object) {
                for (pkg, val) in map_obj {
                    dst.insert(pkg.clone(), json_nonempty_strs(val, key)?.into_iter().collect());
                }
            }
        }
        if let Some(n) = obj.get("slow_timeout_seconds").and_then(JsonValue::as_int).filter(|&n| n >= 1) {
            pol.slow_timeout_seconds = u64::try_from(n).unwrap_or(1200);
        }
        if let Some(n) = obj.get("slow_scheduling_floor_ms").and_then(JsonValue::as_int).filter(|&n| n >= 0) {
            pol.slow_scheduling_floor_ms = n;
        }
        if let Some(n) = obj.get("default_timeout_seconds").and_then(JsonValue::as_int).filter(|&n| n >= 1) {
            pol.default_timeout_seconds = u64::try_from(n).unwrap_or(600);
        }
        if let Some(n) = obj.get("formal_timeout_seconds").and_then(JsonValue::as_int).filter(|&n| n >= 1) {
            pol.formal_timeout_seconds = u64::try_from(n).unwrap_or(2400);
        }
        if let Some(rn) = obj.get("receipt_names").and_then(JsonValue::as_array) {
            if rn.len() != 2 {
                return Err("policy receipt_names must contain [common, partition]".to_string());
            }
            let c = rn[0].as_str().filter(|s| is_safe_token(s) && *s != "manifest.json").ok_or("invalid common receipt filename")?;
            let p = rn[1].as_str().filter(|s| is_safe_token(s) && *s != "manifest.json" && *s != c).ok_or("invalid partition receipt filename")?;
            pol.receipt_names = (c.to_string(), p.to_string());
        }
        if let Some(sh) = obj.get("shard_suites").and_then(JsonValue::as_object) {
            for (k, v) in sh {
                pol.shard_suites.insert(k.clone(), json_nonempty_strs(v, "shard_suites")?);
            }
        }
        if let Some(bd) = obj.get("binary_dependencies").and_then(JsonValue::as_object) {
            for (k, v) in bd {
                let list = json_nonempty_strs(v, "binary_dependencies")?;
                if list.iter().any(|s| !is_safe_token(s)) {
                    return Err("invalid binary in binary_dependencies".to_string());
                }
                pol.binary_dependencies.insert(k.clone(), list);
            }
        }
        if let Some(hc) = obj.get("ordinary_harness_costs") {
            validate_ordinary_harness_costs(hc)?;
            pol.harness_costs_override = Some(hc.clone());
        }
        if let Some(ft) = obj.get("full_tier_feature") {
            if !ft.is_null() {
                pol.full_tier_feature = Some(ft.as_str().filter(|s| !s.is_empty()).ok_or("policy full_tier_feature must be a non-empty string")?.to_string());
            }
        }
        if let Some(b) = obj.get("plan_full_tier").and_then(JsonValue::as_bool) {
            pol.plan_full_tier = b;
        }
        if let Some(cvf) = obj.get("cost_variant_fallbacks").and_then(JsonValue::as_object) {
            for (k, v) in cvf {
                pol.cost_variant_fallbacks.insert(k.clone(), json_nonempty_strs(v, "cost_variant_fallbacks")?);
            }
        }
        if let Some(wcb) = obj.get("worker_consumer_binaries") {
            if !wcb.is_null() {
                pol.worker_consumer_binaries = Some(json_nonempty_strs(wcb, "worker_consumer_binaries")?.into_iter().collect());
            }
        }
        Ok(pol)
    }

    pub fn matches_primary_runtime(&self, bin: &BinaryRecord) -> bool {
        self.primary_runtime_target.as_ref().is_some_and(|r| {
            bin.package == r.package && bin.target == r.target && bin.target_kind == [r.target_kind.as_str()] && bin.variant == r.variant
        })
    }

    pub fn is_full_tier_binary(&self, bin: &BinaryRecord) -> bool {
        if bin.features_present {
            self.full_tier_feature.as_deref().is_some_and(|ft| bin.features.iter().any(|f| f == ft))
        } else {
            self.plan_full_tier
        }
    }
}

#[derive(Debug, Clone)]
pub struct BinaryRecord {
    pub logical_name: String,
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
    pub package: String,
    pub target: String,
    pub target_kind: Vec<String>,
    pub variant: String,
    pub test: bool,
    pub ordinary: bool,
    pub cwd: String,
    pub tests: Vec<String>,
    pub ignored_tests: BTreeSet<String>,
    pub libraries: Vec<String>,
    pub cargo_bin_exe_deps: Option<Vec<String>>,
    pub unused_companion_executable: bool,
    pub features: Vec<String>,
    pub features_present: bool,
}

impl BinaryRecord {
    pub fn active_tests(&self) -> BTreeSet<String> {
        self.tests.iter().filter(|t| !self.ignored_tests.contains(*t)).cloned().collect()
    }

    pub fn kind_joined(&self) -> String {
        self.target_kind.join("-")
    }
}

#[derive(Debug, Clone)]
pub struct ParsedBundle {
    pub raw: BTreeMap<String, JsonValue>,
    pub scope: String,
    pub binaries: BTreeMap<String, BinaryRecord>,
    pub included_binaries: Vec<String>,
    pub libraries: BTreeMap<String, String>,
    pub extra_resources: BTreeMap<String, String>,
}

impl ParsedBundle {
    pub fn from_manifest(raw: BTreeMap<String, JsonValue>) -> Result<Self, String> {
        let scope = raw.get("scope").and_then(JsonValue::as_str).unwrap_or("ordinary").to_string();
        let bins_obj = raw.get("binaries").and_then(JsonValue::as_object).filter(|b| !b.is_empty()).ok_or("bundle manifest missing non-empty binaries map")?;

        let mut binaries = BTreeMap::new();
        for (logical, val) in bins_obj {
            if !is_safe_token(logical) {
                return Err(format!("unsafe logical binary name '{logical}'"));
            }
            let obj = val.as_object().ok_or_else(|| format!("binary '{logical}' must be an object"))?;
            let path = obj.get("path").and_then(JsonValue::as_str).ok_or_else(|| format!("binary '{logical}' missing path"))?;
            validate_rel_bundle_path(path)?;
            let sha = obj.get("sha256").and_then(JsonValue::as_str).filter(|s| is_hex64(s)).ok_or_else(|| format!("binary '{logical}' has invalid sha256"))?;
            let bytes = obj.get("bytes").and_then(JsonValue::as_int).filter(|&n| n >= 0).map_or(0, |n| u64::try_from(n).unwrap_or(0));
            let target_kind = match obj.get("target_kind") {
                Some(v @ JsonValue::Array(_)) => json_nonempty_strs(v, "target_kind")?,
                Some(JsonValue::Str(s)) if !s.is_empty() => vec![s.clone()],
                _ => vec!["test".to_string()],
            };
            let cwd = obj.get("cwd").and_then(JsonValue::as_str).unwrap_or(".").to_string();
            if cwd != "." {
                validate_rel_bundle_path(&cwd)?;
            }
            let tests = parse_sorted_unique_strings(obj.get("tests"), "binary.tests")?;
            let ignored_vec = parse_sorted_unique_strings(obj.get("ignored_tests"), "binary.ignored_tests")?;
            let tests_set: BTreeSet<&str> = tests.iter().map(String::as_str).collect();
            if ignored_vec.iter().any(|ig| !tests_set.contains(ig.as_str())) {
                return Err(format!("binary '{logical}' ignored_tests must be a subset of tests"));
            }
            let libraries = match obj.get("libraries") {
                Some(v) => v.as_array().ok_or("binary libraries must be array")?.iter().map(|x| x.as_str().map(str::to_string).ok_or_else(|| "invalid library string".to_string())).collect::<Result<Vec<_>, _>>()?,
                None => Vec::new(),
            };
            let cargo_bin_exe_deps = obj.get("cargo_bin_exe_deps").and_then(JsonValue::as_array).map(|a| a.iter().filter_map(JsonValue::as_str).map(str::to_string).collect());
            let (features, features_present) = match obj.get("features") {
                Some(v) => (
                    v.as_array()
                        .ok_or_else(|| format!("binary '{logical}' features must be an array"))?
                        .iter()
                        .map(|x| x.as_str().map(str::to_string).ok_or_else(|| format!("binary '{logical}' features must contain strings")))
                        .collect::<Result<Vec<_>, _>>()?,
                    true,
                ),
                None => (Vec::new(), false),
            };

            binaries.insert(
                logical.clone(),
                BinaryRecord {
                    logical_name: logical.clone(),
                    path: path.to_string(),
                    sha256: sha.to_string(),
                    bytes,
                    package: obj.get("package").and_then(JsonValue::as_str).unwrap_or(logical.as_str()).to_string(),
                    target: obj.get("target").and_then(JsonValue::as_str).unwrap_or(logical.as_str()).to_string(),
                    target_kind,
                    variant: obj.get("variant").and_then(JsonValue::as_str).unwrap_or("required").to_string(),
                    test: obj.get("test").and_then(JsonValue::as_bool).unwrap_or(true),
                    ordinary: obj.get("ordinary").and_then(JsonValue::as_bool).unwrap_or(false),
                    cwd,
                    tests,
                    ignored_tests: ignored_vec.into_iter().collect(),
                    libraries,
                    cargo_bin_exe_deps,
                    unused_companion_executable: obj.get("unused_companion_executable").and_then(JsonValue::as_bool).unwrap_or(false),
                    features,
                    features_present,
                },
            );
        }

        let included_binaries = match raw.get("included_binaries") {
            Some(inc) => {
                let list = parse_sorted_unique_strings(Some(inc), "included_binaries")?;
                if let Some(miss) = list.iter().find(|n| !binaries.contains_key(*n)) {
                    return Err(format!("included_binaries references unknown binary '{miss}'"));
                }
                list
            }
            None => binaries.keys().cloned().collect(),
        };

        let mut libraries = BTreeMap::new();
        if let Some(libs_obj) = raw.get("libraries").and_then(JsonValue::as_object) {
            for (k, v) in libs_obj {
                validate_rel_bundle_path(k)?;
                let sha = v.as_str().filter(|s| is_hex64(s)).ok_or_else(|| format!("invalid library sha256 for '{k}'"))?;
                libraries.insert(k.clone(), sha.to_string());
            }
        }

        let mut extra_resources = BTreeMap::new();
        if let Some(res_obj) = raw.get("resources").and_then(JsonValue::as_object) {
            for (p, s_val) in res_obj {
                let s = s_val.as_str().ok_or_else(|| format!("resource '{p}' sha256 must be string"))?;
                insert_resource_checked(&mut extra_resources, p, s)?;
            }
        }
        for key in ["preview_provider", "builtin_test_resources", "deferred_host_docker_wasm_fixtures"] {
            if let Some(val) = raw.get(key) {
                collect_nested_path_sha_records(val, &mut extra_resources)?;
            }
        }
        Ok(Self { raw, scope, binaries, included_binaries, libraries, extra_resources })
    }
}

fn insert_resource_checked(dst: &mut BTreeMap<String, String>, path: &str, sha: &str) -> Result<(), String> {
    validate_rel_bundle_path(path)?;
    if !is_hex64(sha) || dst.get(path).is_some_and(|prev| prev != sha) {
        return Err(format!("invalid or conflicting resource digest for '{path}'"));
    }
    dst.insert(path.to_string(), sha.to_string());
    Ok(())
}

fn collect_nested_path_sha_records(val: &JsonValue, dst: &mut BTreeMap<String, String>) -> Result<(), String> {
    match val {
        JsonValue::Object(map) => {
            if let (Some(p), Some(s)) = (map.get("path").and_then(JsonValue::as_str), map.get("sha256").and_then(JsonValue::as_str)) {
                insert_resource_checked(dst, p, s)?;
            } else {
                for child in map.values() {
                    collect_nested_path_sha_records(child, dst)?;
                }
            }
        }
        JsonValue::Array(arr) => {
            for child in arr {
                collect_nested_path_sha_records(child, dst)?;
            }
        }
        _ => {}
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntrySelector {
    Batch { skip: Vec<String>, skip_exact: Vec<String>, batch_label: Option<String> },
    Filter { pattern: String, count: usize },
    Exact { case_name: String, ignored: bool },
}

#[derive(Debug, Clone)]
pub struct RawExecutionItem {
    pub suite: String,
    pub binary: String,
    pub selector: EntrySelector,
    pub exclusive: bool,
    pub estimated_ms: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct RunnableTestEntry {
    pub suite: String,
    pub name: String,
    pub binary: String,
    pub binary_path: String,
    pub args: Vec<String>,
    pub cwd: String,
    pub expected_count: Option<usize>,
    pub exclusive: bool,
    pub timeout_seconds: u64,
    pub estimated_ms: Option<i64>,
    pub mode: String,
    pub partition: Option<String>,
    pub shard: Option<String>,
    pub env: BTreeMap<String, String>,
}

impl RunnableTestEntry {
    pub fn to_json_value(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        jput_str(&mut m, "suite", &self.suite);
        jput_str(&mut m, "name", &self.name);
        jput_str(&mut m, "binary", &self.binary);
        jput_str(&mut m, "binary_path", &self.binary_path);
        jput(&mut m, "args", jarr_strs(self.args.iter().cloned()));
        jput_str(&mut m, "cwd", &self.cwd);
        jput(&mut m, "expected_count", self.expected_count.map_or(JsonValue::Null, |n| JsonValue::Int(i64::try_from(n).unwrap_or(0))));
        jput(&mut m, "exclusive", JsonValue::Bool(self.exclusive));
        jput(&mut m, "timeout_seconds", JsonValue::Int(i64::try_from(self.timeout_seconds).unwrap_or(600)));
        if let Some(ms) = self.estimated_ms {
            jput(&mut m, "estimated_ms", JsonValue::Int(ms));
        }
        jput_str(&mut m, "mode", &self.mode);
        if let Some(ref p) = self.partition {
            jput_str(&mut m, "partition", p);
        }
        if let Some(ref s) = self.shard {
            jput_str(&mut m, "shard", s);
        }
        jput(&mut m, "env", JsonValue::Object(self.env.iter().map(|(k, v)| (k.clone(), JsonValue::Str(v.clone()))).collect()));
        JsonValue::Object(m)
    }

    pub fn from_json_value(val: &JsonValue) -> Result<Self, String> {
        let o = val.as_object().ok_or("runnable entry must be a JSON object")?;
        let suite = o.get("suite").and_then(JsonValue::as_str).filter(|s| !s.is_empty()).ok_or("entry missing suite")?.to_string();
        let name = o.get("name").and_then(JsonValue::as_str).filter(|s| !s.is_empty()).ok_or("entry missing name")?.to_string();
        let binary_path = o.get("binary_path").and_then(JsonValue::as_str).filter(|s| !s.is_empty()).ok_or("entry missing binary_path")?.to_string();
        if !binary_path.starts_with('/') {
            validate_rel_bundle_path(&binary_path)?;
        }
        let args = o
            .get("args")
            .and_then(JsonValue::as_array)
            .ok_or("entry missing args array")?
            .iter()
            .map(|a| a.as_str().filter(|s| !s.contains('\0')).map(str::to_string).ok_or_else(|| "invalid entry arg".to_string()))
            .collect::<Result<Vec<_>, _>>()?;
        let expected_count = match o.get("expected_count") {
            None | Some(JsonValue::Null) => None,
            Some(JsonValue::Int(n)) if *n >= 0 => Some(usize::try_from(*n).unwrap_or(0)),
            _ => return Err("invalid expected_count in runnable entry".to_string()),
        };
        let mut env = BTreeMap::new();
        if let Some(env_obj) = o.get("env").and_then(JsonValue::as_object) {
            for (k, v) in env_obj {
                env.insert(k.clone(), v.as_str().ok_or("entry env values must be strings")?.to_string());
            }
        }
        Ok(Self {
            suite,
            binary: o.get("binary").and_then(JsonValue::as_str).unwrap_or(name.as_str()).to_string(),
            name,
            binary_path,
            args,
            cwd: o.get("cwd").and_then(JsonValue::as_str).unwrap_or(".").to_string(),
            expected_count,
            exclusive: o.get("exclusive").and_then(JsonValue::as_bool).unwrap_or(false),
            timeout_seconds: o.get("timeout_seconds").and_then(JsonValue::as_int).filter(|&n| n >= 1).map_or(600, |n| u64::try_from(n).unwrap_or(600)),
            estimated_ms: o.get("estimated_ms").and_then(JsonValue::as_int),
            mode: o.get("mode").and_then(JsonValue::as_str).unwrap_or("batch").to_string(),
            partition: o.get("partition").and_then(JsonValue::as_str).map(str::to_string),
            shard: o.get("shard").and_then(JsonValue::as_str).map(str::to_string),
            env,
        })
    }
}

pub fn resolve_effective_plan<'a>(
    bundle: &'a ParsedBundle,
    plan_override: Option<&'a BTreeMap<String, JsonValue>>,
) -> Result<Option<&'a BTreeMap<String, JsonValue>>, String> {
    let embedded = bundle.raw.get("execution_plan").and_then(JsonValue::as_object);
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
        let s = item.as_str().filter(|s| is_safe_token(s) && *s != "common").ok_or("invalid partition identifier in plan")?;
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
) -> Result<Vec<RawExecutionItem>, String> {
    let deferred_map = extract_deferred_cases(plan);
    let prefix_filters = extract_case_prefix_filters(plan);
    let mut items = Vec::new();
    for (bin_name, bin) in &bundle.binaries {
        if !bin.ordinary {
            continue;
        }
        let active = bin.active_tests();
        let deferred = deferred_map.get(bin_name).cloned().unwrap_or_default();
        let excluded: BTreeSet<String> = active.intersection(&deferred).cloned().collect();
        let remaining: BTreeSet<String> = active.difference(&excluded).cloned().collect();
        if remaining.is_empty() {
            continue;
        }
        let kind0 = bin.target_kind.first().map_or("", String::as_str);
        let key = (bin.package.clone(), kind0.to_string(), bin.target.clone(), bin.variant.clone());
        let selected: BTreeSet<String> = match prefix_filters.get(&key) {
            Some(pfxs) => remaining.iter().filter(|c| pfxs.iter().any(|pfx| c.starts_with(pfx.as_str()))).cloned().collect(),
            None => remaining.clone(),
        };
        if selected.is_empty() {
            return Err(format!("ordinary binary '{bin_name}' has empty selected case inventory"));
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

    if let Some(snaps) = bundle.raw.get("snapshot_regressions").and_then(JsonValue::as_array) {
        for s_item in snaps {
            let pair = s_item.as_array().filter(|a| a.len() == 2).ok_or("invalid snapshot_regressions entry")?;
            let (Some(owner), Some(pattern)) = (pair[0].as_str(), pair[1].as_str()) else {
                return Err("invalid snapshot_regressions entry".to_string());
            };
            let bin = bundle.binaries.get(owner).ok_or_else(|| format!("missing snapshot harness '{owner}'"))?;
            let count = bin.active_tests().iter().filter(|n| n.contains(pattern)).count();
            if count == 0 {
                return Err(format!("snapshot regression '{pattern}' matched 0 cases in '{owner}'"));
            }
            items.push(RawExecutionItem {
                suite: "ordinary".to_string(),
                binary: owner.to_string(),
                selector: EntrySelector::Filter { pattern: pattern.to_string(), count },
                exclusive: false,
                estimated_ms: None,
            });
        }
    }
    Ok(items)
}

fn extract_deferred_cases(plan: Option<&BTreeMap<String, JsonValue>>) -> BTreeMap<String, BTreeSet<String>> {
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
                out.insert(k.clone(), arr.iter().filter_map(JsonValue::as_str).map(str::to_string).collect());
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
    for (prefix, key) in [("required-fast-", "ordinary_fast_targets"), ("required-full-fast-", "ordinary_full_fast_targets")] {
        let Some(arr) = p.get(key).and_then(JsonValue::as_array) else {
            continue;
        };
        for (idx, o) in arr.iter().enumerate().filter_map(|(i, v)| v.as_object().map(|o| (i, o))) {
            if let (Some(cp_arr), Some(pkg), Some(kind), Some(tname)) = (
                o.get("case_prefixes").and_then(JsonValue::as_array),
                o.get("package").and_then(JsonValue::as_str),
                o.get("target_kind").and_then(JsonValue::as_str),
                o.get("target_name").and_then(JsonValue::as_str),
            ) {
                let pfxs: Vec<String> = cp_arr.iter().filter_map(JsonValue::as_str).map(str::to_string).collect();
                if !pfxs.is_empty() {
                    out.insert((pkg.to_string(), kind.to_string(), tname.to_string(), format!("{prefix}{idx}")), pfxs);
                }
            }
        }
    }
    out
}

pub fn item_resolved_cases(item: &RawExecutionItem, bin: &BinaryRecord) -> Result<BTreeSet<String>, String> {
    let active = bin.active_tests();
    let cases: BTreeSet<String> = match &item.selector {
        EntrySelector::Batch { skip, skip_exact, .. } => {
            let mut rem = active;
            for s in skip.iter().chain(skip_exact.iter()) {
                rem.remove(s);
            }
            rem
        }
        EntrySelector::Filter { pattern, count } => {
            let matched: BTreeSet<String> = active.into_iter().filter(|n| n.contains(pattern.as_str())).collect();
            if matched.len() != *count {
                return Err(format!("filter '{pattern}' on '{}' count mismatch", bin.logical_name));
            }
            matched
        }
        EntrySelector::Exact { case_name, ignored } => {
            let present = if *ignored { bin.ignored_tests.contains(case_name) } else { active.contains(case_name) };
            if !present {
                return Err(format!("case '{case_name}' missing or mismatched in '{}'", bin.logical_name));
            }
            BTreeSet::from([case_name.clone()])
        }
    };
    if cases.is_empty() {
        return Err(format!("execution item for '{}' resolved to 0 runnable cases", bin.logical_name));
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
        if active.len() > hit.len() {
            let mut new_skip: BTreeSet<String> = skip_exact.iter().cloned().collect();
            new_skip.extend(hit.iter().cloned());
            out.push(RawExecutionItem {
                suite: item.suite.clone(),
                binary: item.binary.clone(),
                selector: EntrySelector::Batch { skip: skip.clone(), skip_exact: new_skip.into_iter().collect(), batch_label: batch_label.clone() },
                exclusive: item.exclusive,
                estimated_ms: item.estimated_ms,
            });
        }
        for case_name in hit {
            out.push(RawExecutionItem {
                suite: item.suite.clone(),
                binary: item.binary.clone(),
                selector: EntrySelector::Exact { case_name, ignored: false },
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
        (Some(_), Some(_)) => return Err("specify either --manifest or --bundle, not both".to_string()),
        (Some(m), None) => m.to_path_buf(),
        (None, Some(b)) => resolve_checked_existing_path(b, "manifest.json")?,
        (None, None) => return Err(format!("{cmd_name} requires --manifest or --bundle")),
    };
    let bundle = ParsedBundle::from_manifest(read_checked_json_object(&mf_file, "manifest.json")?.1)?;
    let (plan, policy) = load_plan_and_policy(plan_file, policy_file)?;
    Ok(LoadedBundleContext { bundle, plan, policy })
}
