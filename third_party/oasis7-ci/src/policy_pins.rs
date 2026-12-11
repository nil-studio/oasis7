//! Pinning, printable-ASCII, version-token, runner-label, cron, and canonical baseline policy helpers.

use crate::toml_lite::{TomlTable, TomlValue};

#[must_use]
pub fn is_printable_ascii(s: &str) -> bool {
    s.bytes().all(|b| (0x20..=0x7E).contains(&b))
}

#[must_use]
pub fn is_valid_version_token(v: &str) -> bool {
    let bytes = v.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && bytes[0].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(*b, b'.' | b'_' | b'-'))
}

#[must_use]
pub fn is_safe_identifier(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

#[must_use]
pub fn is_safe_flag_token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

#[must_use]
pub fn is_lower_hex_n(s: &str, expected_len: usize) -> bool {
    s.len() == expected_len
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn validate_printable_ascii_table(tbl: &TomlTable, scope: &str) -> Result<(), String> {
    for (key, val) in tbl {
        if key.is_empty() || !is_printable_ascii(key) {
            return Err(format!(
                "non-printable or non-ASCII key '{key}' forbidden in {scope}"
            ));
        }
        validate_printable_ascii_value(val, &format!("{scope}.{key}"))?;
    }
    Ok(())
}

fn validate_printable_ascii_value(val: &TomlValue, scope: &str) -> Result<(), String> {
    match val {
        TomlValue::Str(s) => {
            if !is_printable_ascii(s) {
                return Err(format!(
                    "non-printable, control, or non-ASCII character forbidden in {scope}"
                ));
            }
            Ok(())
        }
        TomlValue::Array(items) => {
            for (idx, item) in items.iter().enumerate() {
                validate_printable_ascii_value(item, &format!("{scope}[{idx}]"))?;
            }
            Ok(())
        }
        TomlValue::Table(sub) => validate_printable_ascii_table(sub, scope),
        TomlValue::Int(_) | TomlValue::Bool(_) => Ok(()),
    }
}

pub fn validate_pinned_image_ref(role: &str, image_ref: &str) -> Result<(), String> {
    if !is_printable_ascii(image_ref) || image_ref.bytes().any(|b| b.is_ascii_whitespace()) {
        return Err(format!(
            "image '{role}' must be printable ASCII without whitespace: '{image_ref}'"
        ));
    }
    let Some((repo_part, digest_part)) = image_ref.split_once("@sha256:") else {
        return Err(format!(
            "image '{role}' must be pinned with '@sha256:<64 lowercase hex>': '{image_ref}'"
        ));
    };
    let valid_oci_repo = !repo_part.is_empty()
        && repo_part.as_bytes()[0].is_ascii_alphanumeric()
        && repo_part
            .as_bytes()
            .last()
            .is_some_and(u8::is_ascii_alphanumeric)
        && !repo_part.contains("..")
        && !repo_part.contains("//")
        && repo_part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b':' | b'-'));
    if !valid_oci_repo || !is_lower_hex_n(digest_part, 64) {
        return Err(format!(
            "image '{role}' has invalid OCI repository or @sha256:<64 lowercase hex> pin: '{image_ref}'"
        ));
    }
    Ok(())
}

pub fn validate_pinned_action_ref(
    label: &str,
    action_ref: &str,
    expected_repo: Option<&str>,
) -> Result<(), String> {
    if !is_printable_ascii(action_ref) || action_ref.bytes().any(|b| b.is_ascii_whitespace()) {
        return Err(format!(
            "{label} must be printable ASCII without whitespace: '{action_ref}'"
        ));
    }
    let Some((repo_part, sha_part)) = action_ref.rsplit_once('@') else {
        return Err(format!(
            "{label} must be pinned to '<owner>/<repo>@<40 lowercase hex>': '{action_ref}'"
        ));
    };
    let segments: Vec<&str> = repo_part.split('/').collect();
    let valid_repo = segments.len() >= 2
        && segments.iter().all(|seg| {
            !seg.is_empty()
                && *seg != "."
                && *seg != ".."
                && (seg.as_bytes()[0].is_ascii_alphanumeric() || seg.as_bytes()[0] == b'_')
                && seg
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        });
    if !valid_repo || !is_lower_hex_n(sha_part, 40) {
        return Err(format!(
            "{label} is not pinned to a valid '<owner>/<repo>@<40 lowercase hex>' commit SHA: '{action_ref}'"
        ));
    }
    if let Some(exp) = expected_repo
        && repo_part != exp
    {
        return Err(format!(
            "{label} must reference '{exp}@<40hex>', got '{action_ref}'"
        ));
    }
    Ok(())
}

pub fn validate_runner_label(label: &str, runner: &str) -> Result<(), String> {
    if runner.is_empty()
        || !runner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(format!("{label} has invalid runner label '{runner}'"));
    }
    Ok(())
}

pub fn validate_cron_expr(cron: &str) -> Result<(), String> {
    if !is_printable_ascii(cron) || cron.trim() != cron {
        return Err(format!("invalid full_schedule_cron '{cron}'"));
    }
    let fields: Vec<&str> = cron.split(' ').collect();
    let valid = fields.len() == 5
        && fields.iter().all(|field| {
            !field.is_empty()
                && field
                    .bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'*' | b'/' | b',' | b'-'))
        });
    if !valid {
        return Err(format!(
            "invalid full_schedule_cron '{cron}' (expected 5 space-separated [0-9*/,-]+ fields)"
        ));
    }
    Ok(())
}

pub fn validate_lane_command(scope: &str, cmd: &str) -> Result<(), String> {
    if cmd.trim().is_empty() || !is_printable_ascii(cmd) {
        return Err(format!(
            "{scope}.command must be a non-empty single-line printable ASCII command"
        ));
    }
    if cmd.contains("${{") {
        return Err(format!(
            "{scope}.command must not contain GitHub Actions '${{{{' expression interpolation"
        ));
    }
    if cmd.contains("policy_sha") || cmd.contains("BASE_SHA") {
        return Err(format!(
            "{scope}.command must not reference policy_sha/BASE_SHA outside 'select'"
        ));
    }
    Ok(())
}

pub fn validate_workflow_template_rel_path(label: &str, rel_path: &str) -> Result<(), String> {
    if rel_path.is_empty()
        || !is_printable_ascii(rel_path)
        || rel_path
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b == b'\\')
    {
        return Err(format!(
            "{label} must be printable ASCII without whitespace or backslashes: '{rel_path}'"
        ));
    }
    if !rel_path.starts_with("ci/workflows/") || !rel_path.ends_with(".yml.tmpl") {
        return Err(format!(
            "{label} must reside under locked 'ci/workflows/*.yml.tmpl', got '{rel_path}'"
        ));
    }
    let segments: Vec<&str> = rel_path.split('/').collect();
    let valid_segments = segments.len() >= 3
        && segments.iter().all(|seg| {
            !seg.is_empty()
                && *seg != "."
                && *seg != ".."
                && seg.as_bytes()[0].is_ascii_alphanumeric()
                && seg
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        });
    if !valid_segments {
        return Err(format!(
            "{label} contains unsafe or empty path segment: '{rel_path}'"
        ));
    }
    Ok(())
}

#[must_use]
pub fn default_canonical_policy_toml() -> &'static str {
    r#"ci_version = "0.1.0"
carrier_kind = "rust-cli-v1"

[images]
ci_runtime = "ghcr.io/nil-studio/oasis7/ci-runtime@sha256:159486c1ab45ed380edc10703af0dd480df377be88d1420aa859cb141677dac6"
ci_rust_build = "ghcr.io/nil-studio/oasis7/ci-rust-build@sha256:259486c1ab45ed380edc10703af0dd480df377be88d1420aa859cb141677dac6"

[static_topology_projection]
checkout_action = "actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1"
rust_cache_action = "Swatinem/rust-cache@779680da715d629ac1d338a641029a2f4372abb5"
default_runner = "ubuntu-24.04"
candidate_cache_mode = "read-only"
full_schedule_cron = "17 */4 * * *"

[static_topology_projection.select]
runner = "ubuntu-24.04"
image_role = "ci_runtime"
timeout_pr_minutes = 5
timeout_full_minutes = 5

[static_topology_projection.preflight]
job_id = "fast-preflight"
runner = "ubuntu-24.04"
image_role = "ci_runtime"
timeout_pr_minutes = 5
timeout_full_minutes = 10
uses_rust_cache = false
command = "oasis7-ci verify-workflows --check"

[[static_topology_projection.targeted_lanes]]
job_id = "compile-and-artifact-build"
runner = "ubuntu-24.04"
image_role = "ci_rust_build"
timeout_pr_minutes = 15
timeout_full_minutes = 35
uses_rust_cache = true
command = "oasis7-ci execute-lane --lane compile-and-artifact-build"

[[static_topology_projection.targeted_lanes]]
job_id = "targeted-sharded-execution"
runner = "ubuntu-24.04"
image_role = "ci_rust_build"
timeout_pr_minutes = 15
timeout_full_minutes = 40
uses_rust_cache = true
command = "oasis7-ci execute-lane --lane targeted-sharded-execution"

[[static_topology_projection.heavy_full_lanes]]
job_id = "full-cpu-parallel-pool"
runner = "ubuntu-24.04"
image_role = "ci_rust_build"
timeout_pr_minutes = 20
timeout_full_minutes = 60
uses_rust_cache = true
command = "oasis7-ci execute-lane --lane full-cpu-parallel-pool"

[[static_topology_projection.heavy_full_lanes]]
job_id = "full-serial-timing-pool"
runner = "ubuntu-24.04"
image_role = "ci_rust_build"
timeout_pr_minutes = 20
timeout_full_minutes = 60
uses_rust_cache = true
command = "oasis7-ci execute-lane --lane full-serial-timing-pool --test-threads 1"

[static_topology_projection.cache_maintenance]
enabled = true
job_id = "cache-maintenance"
runner = "ubuntu-24.04"
image_role = "ci_rust_build"
timeout_full_minutes = 30

[static_topology_projection.terminal_gates]
pr_gate_job = "required-gate"
full_gate_job = "explicit-full-gate"
runner = "ubuntu-24.04"
image_role = "ci_runtime"
timeout_pr_minutes = 5
timeout_full_minutes = 10

[routing]
docs_only_fast_exit = true
max_shard_slots = 4

[feature_flags]
shadow_reconcile = false
compile_unit_dedup = false

[[transition_flags]]
flag = "topology_shadow_v1"
target_version = "0.2.0"
retire_by_version = "0.4.0"
introduced_pr = 8985

[package_overrides.sample_alpha_pkg]
cost_weight = 2
serial_timing_pool = false
"#
}
