//! Phase 3b rollout switches and `R3` evidence-backed `CompileUnitIdentity` compile deduplicator.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use crate::policy_pins::{is_lower_hex_n, is_printable_ascii, is_safe_identifier};
use crate::sha256::{Sha256, json_escape};
use crate::toml_lite::{TomlTable, TomlValue};

/// Three independent default-`false` dark rollout switches for Phase 3b (`#9003` / `#8835`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Phase3bRolloutFlags {
    pub enable_inline_container_cache: bool,
    pub enable_rust_planner: bool,
    pub enable_evidence_compile_dedup: bool,
}

impl Phase3bRolloutFlags {
    pub fn from_optional_toml(raw: Option<&TomlValue>) -> Result<Self, String> {
        let Some(val) = raw else {
            return Ok(Self::default());
        };
        let tbl = val
            .as_table()
            .ok_or("[phase3b_flags] must be a TOML table")?;
        for key in tbl.keys() {
            if !matches!(
                key.as_str(),
                "enable_inline_container_cache"
                    | "enable_rust_planner"
                    | "enable_evidence_compile_dedup"
            ) {
                return Err(format!("unknown key '{key}' in [phase3b_flags]"));
            }
        }
        Ok(Self {
            enable_inline_container_cache: opt_bool(
                tbl,
                "enable_inline_container_cache",
                "[phase3b_flags]",
            )?,
            enable_rust_planner: opt_bool(tbl, "enable_rust_planner", "[phase3b_flags]")?,
            enable_evidence_compile_dedup: opt_bool(
                tbl,
                "enable_evidence_compile_dedup",
                "[phase3b_flags]",
            )?,
        })
    }

    pub fn try_apply_cli_arg(&mut self, args: &[String], idx: &mut usize) -> Result<bool, String> {
        let arg = args[*idx].as_str();
        let (flag_name, inline_val) = match arg.split_once('=') {
            Some((k, v)) => (k, Some(v)),
            None => (arg, None),
        };
        let slot = match flag_name {
            "--enable-inline-container-cache" => &mut self.enable_inline_container_cache,
            "--enable-rust-planner" => &mut self.enable_rust_planner,
            "--enable-evidence-compile-dedup" => &mut self.enable_evidence_compile_dedup,
            _ => return Ok(false),
        };
        if let Some(raw_v) = inline_val {
            *slot = parse_cli_bool(flag_name, raw_v)?;
            *idx += 1;
        } else if let Some(next) = args.get(*idx + 1).map(String::as_str)
            && matches!(next, "true" | "false")
        {
            *slot = parse_cli_bool(flag_name, next)?;
            *idx += 2;
        } else {
            *slot = true;
            *idx += 1;
        }
        Ok(true)
    }

    #[must_use]
    pub fn to_json_object(&self) -> String {
        format!(
            "{{\"enable_inline_container_cache\": {}, \"enable_rust_planner\": {}, \"enable_evidence_compile_dedup\": {}}}",
            self.enable_inline_container_cache,
            self.enable_rust_planner,
            self.enable_evidence_compile_dedup
        )
    }
}

fn opt_bool(tbl: &TomlTable, key: &str, scope: &str) -> Result<bool, String> {
    match tbl.get(key) {
        None => Ok(false),
        Some(v) => v
            .as_bool()
            .ok_or_else(|| format!("{scope}.{key} must be a boolean")),
    }
}

fn parse_cli_bool(flag: &str, raw: &str) -> Result<bool, String> {
    match raw {
        "true" => Ok(true),
        "false" => Ok(false),
        other => Err(format!(
            "invalid boolean value '{other}' for {flag} (expected 'true' or 'false')"
        )),
    }
}

/// Raw per-invocation Cargo unit compilation evidence attached to a planned check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileUnitEvidence {
    pub package_name: String,
    pub target_kind: String,
    pub target_name: String,
    pub compile_context: String,
    pub execution_mode: String,
    pub profile: String,
    pub default_features: bool,
    pub active_features: BTreeSet<String>,
    pub dep_closure_fingerprint: String,
}

/// Validated, concrete per-unit compilation identity (`R3` proof object).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileUnitIdentity {
    pub package_name: String,
    pub target_kind: String,
    pub target_name: String,
    pub compile_context: String,
    pub execution_mode: String,
    pub profile: String,
    pub default_features: bool,
    pub active_features: BTreeSet<String>,
    pub canonical_dep_fingerprint: String,
}

impl CompileUnitEvidence {
    pub fn from_toml_table(tbl: &TomlTable, scope: &str) -> Result<Self, String> {
        for key in tbl.keys() {
            if !matches!(
                key.as_str(),
                "package_name"
                    | "target_kind"
                    | "target_name"
                    | "compile_context"
                    | "execution_mode"
                    | "profile"
                    | "default_features"
                    | "active_features"
                    | "dep_closure_fingerprint"
            ) {
                return Err(format!("unknown key '{key}' in {scope}"));
            }
        }
        let package_name = opt_raw_str(tbl, "package_name", scope)?;
        let target_kind = opt_raw_str(tbl, "target_kind", scope)?;
        let target_name = opt_raw_str(tbl, "target_name", scope)?;
        let compile_context = opt_raw_str(tbl, "compile_context", scope)?;
        let execution_mode = opt_raw_str(tbl, "execution_mode", scope)?;
        let profile = opt_raw_str(tbl, "profile", scope)?;
        let default_features = match tbl.get("default_features") {
            Some(v) => v
                .as_bool()
                .ok_or_else(|| format!("{scope}.default_features must be a boolean"))?,
            None => false,
        };
        let mut active_features = BTreeSet::new();
        if let Some(arr_val) = tbl.get("active_features") {
            let arr = arr_val
                .as_array()
                .ok_or_else(|| format!("{scope}.active_features must be an array"))?;
            for (idx, item) in arr.iter().enumerate() {
                let s = item
                    .as_str()
                    .ok_or_else(|| format!("{scope}.active_features[{idx}] must be a string"))?;
                active_features.insert(s.to_string());
            }
        }
        let dep_closure_fingerprint = opt_raw_str(tbl, "dep_closure_fingerprint", scope)?;

        Ok(Self {
            package_name,
            target_kind,
            target_name,
            compile_context,
            execution_mode,
            profile,
            default_features,
            active_features,
            dep_closure_fingerprint,
        })
    }

    /// Validates completeness fail-closed. Missing, empty, wildcard, plural target_kind, or
    /// non-64-hex fingerprints return `None` so the check is never deduplicated or a provider.
    #[must_use]
    pub fn validated_identity(&self) -> Option<CompileUnitIdentity> {
        if !is_safe_identifier(&self.package_name)
            || !is_singular_cargo_target_kind(&self.target_kind)
            || !is_concrete_target_token(&self.target_name)
            || !is_non_empty_clean_token(&self.compile_context)
            || !is_non_empty_clean_token(&self.execution_mode)
            || !is_non_empty_clean_token(&self.profile)
        {
            return None;
        }
        if self
            .active_features
            .iter()
            .any(|f| !is_non_empty_clean_token(f) || f.contains(['*', '?', '[', ']']))
        {
            return None;
        }
        let canonical_dep_fingerprint =
            normalize_sha256_fingerprint(&self.dep_closure_fingerprint)?;

        Some(CompileUnitIdentity {
            package_name: self.package_name.clone(),
            target_kind: self.target_kind.clone(),
            target_name: self.target_name.clone(),
            compile_context: self.compile_context.clone(),
            execution_mode: self.execution_mode.clone(),
            profile: self.profile.clone(),
            default_features: self.default_features,
            active_features: self.active_features.clone(),
            canonical_dep_fingerprint,
        })
    }

    #[must_use]
    pub fn to_replay_contract_json(&self, satisfied_by: Option<&str>) -> String {
        let feats: Vec<String> = self
            .active_features
            .iter()
            .map(|f| format!("\"{}\"", json_escape(f)))
            .collect();
        let sat = match satisfied_by {
            Some(id) => format!("\"{}\"", json_escape(id)),
            None => "null".to_string(),
        };
        format!(
            "{{\"compile_context\": \"{}\", \"default_features\": {}, \"execution_mode\": \"{}\", \"features\": [{}], \"input_fingerprint\": \"{}\", \"package\": \"{}\", \"profile\": \"{}\", \"satisfied_by\": {}, \"target_kind\": \"{}\", \"target_name\": \"{}\"}}",
            json_escape(&self.compile_context),
            self.default_features,
            json_escape(&self.execution_mode),
            feats.join(", "),
            json_escape(&self.dep_closure_fingerprint),
            json_escape(&self.package_name),
            json_escape(&self.profile),
            sat,
            json_escape(&self.target_kind),
            json_escape(&self.target_name),
        )
    }
}

impl CompileUnitIdentity {
    /// True iff all 8 per-unit compilation configuration dimensions match bit-for-bit
    /// (`#8812` / `#8833` / `#8663` zero cross-feature / cross-profile / cross-target coupling).
    #[must_use]
    pub fn same_unit_configuration(&self, other: &Self) -> bool {
        self.package_name == other.package_name
            && self.target_kind == other.target_kind
            && self.target_name == other.target_name
            && self.compile_context == other.compile_context
            && self.profile == other.profile
            && self.default_features == other.default_features
            && self.active_features == other.active_features
            && self.canonical_dep_fingerprint == other.canonical_dep_fingerprint
    }

    #[must_use]
    pub fn unit_equivalence_sha256(&self) -> String {
        let mut hasher = Sha256::new();
        hash_field(&mut hasher, "compile-unit-eq-v1");
        hash_field(&mut hasher, &self.package_name);
        hash_field(&mut hasher, &self.target_kind);
        hash_field(&mut hasher, &self.target_name);
        hash_field(&mut hasher, &self.compile_context);
        hash_field(&mut hasher, &self.profile);
        hash_field(&mut hasher, if self.default_features { "1" } else { "0" });
        hash_u64(&mut hasher, self.active_features.len() as u64);
        for feat in &self.active_features {
            hash_field(&mut hasher, feat);
        }
        hash_field(&mut hasher, &self.canonical_dep_fingerprint);
        digest_to_hex(hasher.finalize())
    }

    #[must_use]
    pub fn identity_sha256(&self) -> String {
        let mut hasher = Sha256::new();
        hash_field(&mut hasher, "compile-unit-id-v1");
        hash_field(&mut hasher, &self.unit_equivalence_sha256());
        hash_field(&mut hasher, &self.execution_mode);
        digest_to_hex(hasher.finalize())
    }
}

fn opt_raw_str(tbl: &TomlTable, key: &str, scope: &str) -> Result<String, String> {
    match tbl.get(key) {
        None => Ok(String::new()),
        Some(v) => v
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| format!("{scope}.{key} must be a string")),
    }
}

fn is_non_empty_clean_token(s: &str) -> bool {
    let trimmed = s.trim();
    !trimmed.is_empty()
        && trimmed == s
        && is_printable_ascii(s)
        && !s.bytes().any(|b| b.is_ascii_whitespace())
}

fn is_singular_cargo_target_kind(s: &str) -> bool {
    matches!(
        s,
        "lib" | "rlib" | "proc-macro" | "bin" | "test" | "bench" | "example" | "custom-build"
    )
}

fn is_concrete_target_token(s: &str) -> bool {
    if !is_non_empty_clean_token(s) || s.contains(['*', '?', '[', ']']) {
        return false;
    }
    !matches!(
        s.to_ascii_lowercase().as_str(),
        "all" | "all-targets" | "all_targets" | "--all-targets" | "workspace" | "--workspace"
    )
}

#[must_use]
pub fn normalize_sha256_fingerprint(raw: &str) -> Option<String> {
    let hex_part = raw.strip_prefix("sha256:").unwrap_or(raw);
    if is_lower_hex_n(hex_part, 64) {
        Some(hex_part.to_string())
    } else {
        None
    }
}

#[must_use]
pub fn is_test_execution_mode(mode: &str) -> bool {
    matches!(
        mode,
        "cargo-test-run" | "test-run" | "nextest" | "cargo-nextest-run"
    )
}

/// Authoritative Cargo/rustc execution-mode dominance lattice (`[P1-1]`).
#[must_use]
pub fn authoritative_mode_can_satisfy(provider_mode: &str, consumer_mode: &str) -> bool {
    if is_test_execution_mode(consumer_mode) {
        return false;
    }
    if provider_mode == consumer_mode {
        return true;
    }
    if is_test_execution_mode(provider_mode) {
        matches!(
            consumer_mode,
            "cargo-test-no-run" | "cargo-build" | "cargo-check"
        )
    } else if matches!(provider_mode, "cargo-test-no-run" | "cargo-build")
        || provider_mode == "clippy-driver"
    {
        consumer_mode == "cargo-check"
    } else {
        false
    }
}

pub(crate) fn hash_u64(hasher: &mut Sha256, val: u64) {
    hasher.update(&val.to_be_bytes());
}

pub(crate) fn hash_field(hasher: &mut Sha256, field: &str) {
    hash_u64(hasher, field.len() as u64);
    hasher.update(field.as_bytes());
}

pub(crate) fn digest_to_hex(digest: [u8; 32]) -> String {
    let mut out = String::with_capacity(64);
    for byte in digest {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Planned Cargo invocation check before/after `R3` evidence-backed deduplication.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedInvocationCheck {
    pub check_id: String,
    pub job_id: String,
    pub command: String,
    pub is_test_execution: bool,
    pub satisfies_modes: BTreeSet<String>,
    pub evidence: Option<CompileUnitEvidence>,
    pub satisfied_by: Option<String>,
    pub identity_sha256: Option<String>,
}

impl PlannedInvocationCheck {
    #[must_use]
    pub fn effective_is_test_execution(&self) -> bool {
        self.is_test_execution
            || self
                .evidence
                .as_ref()
                .is_some_and(|ev| is_test_execution_mode(&ev.execution_mode))
    }

    #[must_use]
    pub fn to_json_object(&self) -> String {
        let sat = match &self.satisfied_by {
            Some(id) => format!("\"{}\"", json_escape(id)),
            None => "null".to_string(),
        };
        let id_sha = match &self.identity_sha256 {
            Some(h) => format!("\"{}\"", json_escape(h)),
            None => "null".to_string(),
        };
        let modes: Vec<String> = self
            .satisfies_modes
            .iter()
            .map(|m| format!("\"{}\"", json_escape(m)))
            .collect();
        format!(
            "{{\"check_id\": \"{}\", \"command\": \"{}\", \"evidence_complete\": {}, \"identity_sha256\": {}, \"is_test_execution\": {}, \"job_id\": \"{}\", \"satisfied_by\": {}, \"satisfies_modes\": [{}]}}",
            json_escape(&self.check_id),
            json_escape(&self.command),
            self.identity_sha256.is_some(),
            id_sha,
            self.effective_is_test_execution(),
            json_escape(&self.job_id),
            sat,
            modes.join(", "),
        )
    }
}

/// Verifiable receipt proving why a redundant compile-only check was satisfied by a provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DedupReceipt {
    pub consumer_check_id: String,
    pub provider_check_id: String,
    pub package_name: String,
    pub target_kind: String,
    pub target_name: String,
    pub consumer_execution_mode: String,
    pub provider_execution_mode: String,
    pub unit_equivalence_sha256: String,
    pub consumer_identity_sha256: String,
    pub provider_identity_sha256: String,
}

impl DedupReceipt {
    #[must_use]
    pub fn to_json_object(&self) -> String {
        format!(
            "{{\"consumer_check_id\": \"{}\", \"consumer_execution_mode\": \"{}\", \"consumer_identity_sha256\": \"{}\", \"package_name\": \"{}\", \"provider_check_id\": \"{}\", \"provider_execution_mode\": \"{}\", \"provider_identity_sha256\": \"{}\", \"target_kind\": \"{}\", \"target_name\": \"{}\", \"unit_equivalence_sha256\": \"{}\"}}",
            json_escape(&self.consumer_check_id),
            json_escape(&self.consumer_execution_mode),
            json_escape(&self.consumer_identity_sha256),
            json_escape(&self.package_name),
            json_escape(&self.provider_check_id),
            json_escape(&self.provider_execution_mode),
            json_escape(&self.provider_identity_sha256),
            json_escape(&self.target_kind),
            json_escape(&self.target_name),
            json_escape(&self.unit_equivalence_sha256),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileDedupResult {
    pub original_count: usize,
    pub retained_count: usize,
    pub deduped_count: usize,
    pub checks: Vec<PlannedInvocationCheck>,
    pub receipts: Vec<DedupReceipt>,
}

/// Pure `R3` per-invocation compile deduplicator.
#[must_use]
pub fn deduplicate_invocations(
    checks: &[PlannedInvocationCheck],
    flags: Phase3bRolloutFlags,
) -> CompileDedupResult {
    let validated: Vec<Option<CompileUnitIdentity>> = checks
        .iter()
        .map(|chk| {
            chk.evidence
                .as_ref()
                .and_then(CompileUnitEvidence::validated_identity)
        })
        .collect();

    let mut out_checks: Vec<PlannedInvocationCheck> = checks
        .iter()
        .zip(&validated)
        .map(|(chk, ident)| {
            let mut copy = chk.clone();
            copy.satisfied_by = None;
            copy.identity_sha256 = ident.as_ref().map(CompileUnitIdentity::identity_sha256);
            copy
        })
        .collect();

    if !flags.enable_evidence_compile_dedup {
        return CompileDedupResult {
            original_count: out_checks.len(),
            retained_count: out_checks.len(),
            deduped_count: 0,
            checks: out_checks,
            receipts: Vec::new(),
        };
    }

    // Order candidates so non-suppressible test executions and broader authoritative compile
    // supersets become retained providers first, with original index as deterministic tie-breaker.
    let mut order: Vec<usize> = (0..checks.len()).collect();
    order.sort_by(|&a, &b| {
        let a_test = out_checks[a].effective_is_test_execution();
        let b_test = out_checks[b].effective_is_test_execution();
        let a_pm = validated[a].as_ref().map(|id| id.execution_mode.as_str());
        let b_pm = validated[b].as_ref().map(|id| id.execution_mode.as_str());
        let a_breadth = compile_only_superset_breadth(a_pm, &out_checks[a].satisfies_modes);
        let b_breadth = compile_only_superset_breadth(b_pm, &out_checks[b].satisfies_modes);
        b_test
            .cmp(&a_test)
            .then_with(|| b_breadth.cmp(&a_breadth))
            .then_with(|| a.cmp(&b))
    });

    let mut retained_providers: Vec<(usize, CompileUnitIdentity)> = Vec::new();
    let mut indexed_receipts: Vec<(usize, DedupReceipt)> = Vec::new();

    for idx in order {
        let Some(ident) = validated[idx].clone() else {
            // Fail-closed: incomplete or missing evidence is never deduplicated and never a provider.
            continue;
        };

        if out_checks[idx].effective_is_test_execution() {
            // Real test execution can NEVER be suppressed by any check.
            retained_providers.push((idx, ident));
            continue;
        }

        let matched_provider = retained_providers.iter().find(|(p_idx, p_ident)| {
            p_ident.same_unit_configuration(&ident)
                && authoritative_mode_can_satisfy(&p_ident.execution_mode, &ident.execution_mode)
                && (p_ident.execution_mode == ident.execution_mode
                    || out_checks[*p_idx]
                        .satisfies_modes
                        .contains(&ident.execution_mode))
        });

        if let Some((p_idx, p_ident)) = matched_provider {
            let provider_id = out_checks[*p_idx].check_id.clone();
            out_checks[idx].satisfied_by = Some(provider_id.clone());
            indexed_receipts.push((
                idx,
                DedupReceipt {
                    consumer_check_id: out_checks[idx].check_id.clone(),
                    provider_check_id: provider_id,
                    package_name: ident.package_name.clone(),
                    target_kind: ident.target_kind.clone(),
                    target_name: ident.target_name.clone(),
                    consumer_execution_mode: ident.execution_mode.clone(),
                    provider_execution_mode: p_ident.execution_mode.clone(),
                    unit_equivalence_sha256: ident.unit_equivalence_sha256(),
                    consumer_identity_sha256: ident.identity_sha256(),
                    provider_identity_sha256: p_ident.identity_sha256(),
                },
            ));
        } else {
            retained_providers.push((idx, ident));
        }
    }

    indexed_receipts.sort_by_key(|(idx, _)| *idx);
    let receipts: Vec<DedupReceipt> = indexed_receipts.into_iter().map(|(_, r)| r).collect();
    let deduped_count = receipts.len();
    let retained_count = out_checks.len() - deduped_count;

    CompileDedupResult {
        original_count: out_checks.len(),
        retained_count,
        deduped_count,
        checks: out_checks,
        receipts,
    }
}

fn compile_only_superset_breadth(provider_mode: Option<&str>, modes: &BTreeSet<String>) -> usize {
    let Some(pm) = provider_mode else {
        return 0;
    };
    modes
        .iter()
        .filter(|cm| cm.as_str() != pm && authoritative_mode_can_satisfy(pm, cm.as_str()))
        .count()
}

pub(crate) fn path_under_prefix(path: &str, prefix: &str) -> bool {
    path == prefix
        || (path.len() > prefix.len()
            && path.starts_with(prefix)
            && path.as_bytes()[prefix.len()] == b'/')
}

pub(crate) fn normalize_host_docker_target(pkg: &str, raw: &str) -> (String, String, String) {
    let parts: Vec<&str> = raw.split(':').collect();
    match parts.as_slice() {
        [p, k, n] => ((*k).to_string(), (*n).to_string(), format!("{p}:{k}:{n}")),
        [k, n] => ((*k).to_string(), (*n).to_string(), format!("{pkg}:{k}:{n}")),
        [n] => (
            "test".to_string(),
            (*n).to_string(),
            format!("{pkg}:test:{n}"),
        ),
        _ => ("test".to_string(), raw.to_string(), format!("{pkg}:{raw}")),
    }
}

#[must_use]
pub fn glob_matches(pattern: &str, path: &str) -> bool {
    let p_segs: Vec<&str> = pattern.split('/').collect();
    let s_segs: Vec<&str> = path.split('/').collect();
    let (pn, sn) = (p_segs.len(), s_segs.len());
    let mut dp = vec![vec![false; sn + 1]; pn + 1];
    dp[0][0] = true;
    for i in 1..=pn {
        if p_segs[i - 1] == "**" {
            dp[i][0] = dp[i - 1][0];
        }
    }
    for i in 1..=pn {
        for j in 1..=sn {
            if p_segs[i - 1] == "**" {
                dp[i][j] = dp[i - 1][j] || dp[i][j - 1];
            } else if seg_glob_matches(p_segs[i - 1].as_bytes(), s_segs[j - 1].as_bytes()) {
                dp[i][j] = dp[i - 1][j - 1];
            }
        }
    }
    dp[pn][sn]
}

fn seg_glob_matches(pat: &[u8], text: &[u8]) -> bool {
    let (m, n) = (pat.len(), text.len());
    let mut dp = vec![vec![false; n + 1]; m + 1];
    dp[0][0] = true;
    for i in 1..=m {
        if pat[i - 1] == b'*' {
            dp[i][0] = dp[i - 1][0];
        }
    }
    for i in 1..=m {
        for j in 1..=n {
            if pat[i - 1] == b'*' {
                dp[i][j] = dp[i - 1][j] || dp[i][j - 1];
            } else if pat[i - 1] == b'?' || pat[i - 1] == text[j - 1] {
                dp[i][j] = dp[i - 1][j - 1];
            }
        }
    }
    dp[m][n]
}
