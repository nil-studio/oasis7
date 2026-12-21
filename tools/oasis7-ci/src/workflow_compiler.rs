//! Single-source 5-stage DAG workflow compiler for `rust.yml` and `rust-full.yml`.
//!
//! Consumes ONLY `StaticTopologyProjection`, `[images]`, and `ci_version` so dynamic routing,
//! feature flags, transition flags, and package overrides produce 0-byte YAML drift.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use crate::cargo_target_fs::{next_staging_nonce, now_epoch_ns};
use crate::policy::{
    EXPLICIT_FULL_GATE_JOB, REQUIRED_PR_GATE_JOB, StageLaneSpec, StaticTopologyProjection,
    is_lower_hex_n, is_valid_version_token, load_policy_from_path, validate_cron_expr,
    validate_lane_command, validate_pinned_action_ref, validate_pinned_image_ref,
    validate_runner_label, validate_workflow_template_rel_path,
};
use crate::sha256::sha256_hex;

const TRUSTED_CACHE_MAINTENANCE_IF: &str = "${{ (github.event_name == 'push' || github.event_name == 'schedule' || github.event_name == 'workflow_dispatch') && github.ref == 'refs/heads/main' && needs.select.outputs.trusted_source == 'true' && github.workflow_sha == github.sha }}";
const PLACEHOLDER_PREFIX: &str = "@@OASIS7_CI:";
const PLACEHOLDER_SUFFIX: &str = "@@";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledWorkflows {
    pub rust_yml: String,
    pub rust_full_yml: String,
    pub topology_sha256: String,
    pub static_projection_sha256: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkflowFlavor {
    PrFast,
    PeriodicFull,
}

#[must_use]
pub fn resolve_repo_root_from_policy_path(policy_path: &Path) -> PathBuf {
    let Some(parent) = policy_path.parent() else {
        return PathBuf::from(".");
    };
    if parent.as_os_str().is_empty() {
        return PathBuf::from(".");
    }
    if parent.file_name().and_then(|s| s.to_str()) == Some("ci") {
        match parent.parent() {
            Some(grand) if !grand.as_os_str().is_empty() => grand.to_path_buf(),
            _ => PathBuf::from("."),
        }
    } else {
        parent.to_path_buf()
    }
}

pub fn compile_workflows(
    proj: &StaticTopologyProjection,
    images: &BTreeMap<String, String>,
    ci_version: &str,
) -> Result<CompiledWorkflows, String> {
    compile_workflows_with_root(proj, images, ci_version, None)
}

pub fn compile_workflows_with_root(
    proj: &StaticTopologyProjection,
    images: &BTreeMap<String, String>,
    ci_version: &str,
    repo_root: Option<&Path>,
) -> Result<CompiledWorkflows, String> {
    verify_static_projection_invariants(proj, images, ci_version)?;

    let topology_sha256 = compute_topology_digest(proj);
    let static_projection_sha256 = compute_static_projection_digest(proj, images, ci_version);

    let (rust_yml, rust_full_yml) = if let Some(tmpl) = &proj.workflow_templates {
        let root = repo_root.ok_or_else(|| {
            "workflow_templates require a repository root path (use compile_workflows_with_root or policy_path APIs)"
                .to_string()
        })?;
        let raw_rust = read_verified_template_file(
            root,
            &tmpl.rust_template_path,
            &tmpl.rust_template_sha256,
        )?;
        let raw_full = read_verified_template_file(
            root,
            &tmpl.rust_full_template_path,
            &tmpl.rust_full_template_sha256,
        )?;
        let rendered_rust = render_pinned_template(
            &raw_rust,
            &tmpl.rust_template_path,
            proj,
            images,
            ci_version,
            &topology_sha256,
            &static_projection_sha256,
        )?;
        let rendered_full = render_pinned_template(
            &raw_full,
            &tmpl.rust_full_template_path,
            proj,
            images,
            ci_version,
            &topology_sha256,
            &static_projection_sha256,
        )?;
        (rendered_rust, rendered_full)
    } else {
        let rendered_rust = render_single_workflow(
            WorkflowFlavor::PrFast,
            proj,
            images,
            ci_version,
            &topology_sha256,
            &static_projection_sha256,
        )?;
        let rendered_full = render_single_workflow(
            WorkflowFlavor::PeriodicFull,
            proj,
            images,
            ci_version,
            &topology_sha256,
            &static_projection_sha256,
        )?;
        (rendered_rust, rendered_full)
    };

    Ok(CompiledWorkflows {
        rust_yml,
        rust_full_yml,
        topology_sha256,
        static_projection_sha256,
    })
}

pub fn render_workflows_to_dir(
    policy_path: &Path,
    out_dir: &Path,
) -> Result<CompiledWorkflows, String> {
    let policy = load_policy_from_path(policy_path)?;
    let repo_root = resolve_repo_root_from_policy_path(policy_path);
    let compiled = compile_workflows_with_root(
        &policy.static_topology_projection,
        &policy.images,
        &policy.ci_version,
        Some(&repo_root),
    )?;

    if out_dir.exists() {
        let meta = fs::symlink_metadata(out_dir)
            .map_err(|e| format!("cannot stat output dir '{}': {e}", out_dir.display()))?;
        if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
            return Err(format!(
                "output dir '{}' must be a regular non-symlink directory",
                out_dir.display()
            ));
        }
    } else {
        fs::create_dir_all(out_dir)
            .map_err(|e| format!("cannot create output dir '{}': {e}", out_dir.display()))?;
    }

    write_workflows_atomically(out_dir, &compiled.rust_yml, &compiled.rust_full_yml)?;
    Ok(compiled)
}

pub fn verify_workflows_on_disk(policy_path: &Path, workflows_dir: &Path) -> Result<(), String> {
    let policy = load_policy_from_path(policy_path)?;
    let repo_root = resolve_repo_root_from_policy_path(policy_path);
    let compiled = compile_workflows_with_root(
        &policy.static_topology_projection,
        &policy.images,
        &policy.ci_version,
        Some(&repo_root),
    )?;

    let dir_meta = fs::symlink_metadata(workflows_dir).map_err(|e| {
        format!(
            "cannot stat workflows dir '{}': {e}",
            workflows_dir.display()
        )
    })?;
    if dir_meta.file_type().is_symlink() || !dir_meta.file_type().is_dir() {
        return Err(format!(
            "workflows dir '{}' must be a non-symlink directory",
            workflows_dir.display()
        ));
    }

    let mut mismatches = Vec::new();
    for (filename, expected) in [
        ("rust.yml", compiled.rust_yml.as_str()),
        ("rust-full.yml", compiled.rust_full_yml.as_str()),
    ] {
        let path = workflows_dir.join(filename);
        let actual = read_regular_file(&path)?;
        if actual != expected {
            mismatches.push(format_drift_diagnostic(&path, expected, &actual));
        }
    }

    if mismatches.is_empty() {
        Ok(())
    } else {
        Err(mismatches.join("\n"))
    }
}

fn verify_static_projection_invariants(
    proj: &StaticTopologyProjection,
    images: &BTreeMap<String, String>,
    ci_version: &str,
) -> Result<(), String> {
    if !is_valid_version_token(ci_version) {
        return Err(format!("invalid ci_version '{ci_version}'"));
    }
    if images.is_empty() {
        return Err("[images] must not be empty".to_string());
    }
    for (role, image_ref) in images {
        validate_pinned_image_ref(role, image_ref)?;
    }
    validate_pinned_action_ref(
        "checkout_action",
        &proj.checkout_action,
        Some("actions/checkout"),
    )?;
    validate_pinned_action_ref(
        "rust_cache_action",
        &proj.rust_cache_action,
        Some("Swatinem/rust-cache"),
    )?;
    validate_runner_label("default_runner", &proj.default_runner)?;
    validate_cron_expr(&proj.full_schedule_cron)?;

    if let Some(tmpl) = &proj.workflow_templates {
        validate_workflow_template_rel_path("rust_template_path", &tmpl.rust_template_path)?;
        validate_workflow_template_rel_path(
            "rust_full_template_path",
            &tmpl.rust_full_template_path,
        )?;
        if tmpl.rust_template_path == tmpl.rust_full_template_path {
            return Err(
                "rust_template_path and rust_full_template_path must be distinct files".to_string(),
            );
        }
        if !is_lower_hex_n(&tmpl.rust_template_sha256, 64)
            || !is_lower_hex_n(&tmpl.rust_full_template_sha256, 64)
        {
            return Err(
                "rust_template_sha256 and rust_full_template_sha256 must be 64 lowercase hex characters"
                    .to_string(),
            );
        }
    }

    if proj.terminal_gates.pr_gate_job != REQUIRED_PR_GATE_JOB {
        return Err(format!(
            "terminal_gates.pr_gate_job must be '{REQUIRED_PR_GATE_JOB}'"
        ));
    }
    if proj.terminal_gates.full_gate_job != EXPLICIT_FULL_GATE_JOB {
        return Err(format!(
            "terminal_gates.full_gate_job must be '{EXPLICIT_FULL_GATE_JOB}'"
        ));
    }
    if proj.select.timeout_pr_minutes == 0
        || proj.select.timeout_full_minutes < proj.select.timeout_pr_minutes
    {
        return Err("select stage violates timeout monotonicity".to_string());
    }
    if proj.terminal_gates.timeout_pr_minutes == 0
        || proj.terminal_gates.timeout_full_minutes < proj.terminal_gates.timeout_pr_minutes
    {
        return Err("terminal_gates stage violates timeout monotonicity".to_string());
    }
    if !images.contains_key(&proj.select.image_role)
        || !images.contains_key(&proj.terminal_gates.image_role)
    {
        return Err("select or terminal_gates references undeclared image_role".to_string());
    }

    for lane in std::iter::once(&proj.preflight)
        .chain(proj.targeted_lanes.iter())
        .chain(proj.heavy_full_lanes.iter())
    {
        validate_runner_label(&lane.job_id, &lane.runner)?;
        validate_lane_command(&lane.job_id, &lane.command)?;
        if !images.contains_key(&lane.image_role) {
            return Err(format!(
                "lane '{}' references undeclared image_role '{}'",
                lane.job_id, lane.image_role
            ));
        }
        if lane.timeout_pr_minutes == 0 || lane.timeout_full_minutes < lane.timeout_pr_minutes {
            return Err(format!(
                "lane '{}' violates timeout monotonicity ({} < {})",
                lane.job_id, lane.timeout_full_minutes, lane.timeout_pr_minutes
            ));
        }
    }

    if !proj.preflight.uses_rust_cache && !proj.targeted_lanes.iter().any(|l| l.uses_rust_cache) {
        return Err(
            "at least one preflight or targeted lane must enable uses_rust_cache = true"
                .to_string(),
        );
    }

    if let Some(cm) = &proj.cache_maintenance
        && cm.enabled
    {
        if cm.job_id != "cache-maintenance" && cm.job_id != "cache-bootstrap-maintenance" {
            return Err(format!("invalid cache_maintenance.job_id '{}'", cm.job_id));
        }
        if cm.timeout_full_minutes == 0 || !images.contains_key(&cm.image_role) {
            return Err("invalid cache_maintenance timeout or image_role".to_string());
        }
        validate_runner_label("cache_maintenance.runner", &cm.runner)?;
    }

    Ok(())
}

fn compute_topology_digest(proj: &StaticTopologyProjection) -> String {
    let mut repr = String::new();
    let _ = writeln!(repr, "stage1:select");
    let _ = writeln!(repr, "stage2:preflight:{}", proj.preflight.job_id);
    for lane in &proj.targeted_lanes {
        let _ = writeln!(repr, "stage3:targeted:{}", lane.job_id);
    }
    for lane in &proj.heavy_full_lanes {
        let _ = writeln!(repr, "stage4:heavy_full:{}", lane.job_id);
    }
    if let Some(cm) = &proj.cache_maintenance
        && cm.enabled
    {
        let _ = writeln!(repr, "stage4_aux:maintenance:{}", cm.job_id);
    }
    let _ = writeln!(
        repr,
        "stage5:gates:{}:{}",
        proj.terminal_gates.pr_gate_job, proj.terminal_gates.full_gate_job
    );
    sha256_hex(repr.as_bytes())
}

fn compute_static_projection_digest(
    proj: &StaticTopologyProjection,
    images: &BTreeMap<String, String>,
    ci_version: &str,
) -> String {
    let mut repr = String::new();
    let _ = writeln!(repr, "ci_version={ci_version}");
    for (role, iref) in images {
        let _ = writeln!(repr, "image.{role}={iref}");
    }
    let _ = writeln!(repr, "checkout_action={}", proj.checkout_action);
    let _ = writeln!(repr, "rust_cache_action={}", proj.rust_cache_action);
    let _ = writeln!(repr, "default_runner={}", proj.default_runner);
    let _ = writeln!(
        repr,
        "candidate_cache_mode={}",
        proj.candidate_cache_mode.as_policy_str()
    );
    let _ = writeln!(repr, "full_schedule_cron={}", proj.full_schedule_cron);
    if let Some(tmpl) = &proj.workflow_templates {
        let _ = writeln!(
            repr,
            "workflow_templates={}:{}:{}:{}",
            tmpl.rust_template_path,
            tmpl.rust_template_sha256,
            tmpl.rust_full_template_path,
            tmpl.rust_full_template_sha256
        );
    }
    let _ = writeln!(
        repr,
        "select={}:{}:{}:{}",
        proj.select.runner,
        proj.select.image_role,
        proj.select.timeout_pr_minutes,
        proj.select.timeout_full_minutes
    );
    append_lane_digest_line(&mut repr, "preflight", &proj.preflight);
    for lane in &proj.targeted_lanes {
        append_lane_digest_line(&mut repr, "targeted", lane);
    }
    for lane in &proj.heavy_full_lanes {
        append_lane_digest_line(&mut repr, "heavy_full", lane);
    }
    if let Some(cm) = &proj.cache_maintenance {
        let _ = writeln!(
            repr,
            "cache_maintenance={}:{}:{}:{}:{}",
            cm.enabled, cm.job_id, cm.runner, cm.image_role, cm.timeout_full_minutes
        );
    }
    let _ = writeln!(
        repr,
        "terminal_gates={}:{}:{}:{}:{}:{}",
        proj.terminal_gates.pr_gate_job,
        proj.terminal_gates.full_gate_job,
        proj.terminal_gates.runner,
        proj.terminal_gates.image_role,
        proj.terminal_gates.timeout_pr_minutes,
        proj.terminal_gates.timeout_full_minutes
    );
    sha256_hex(repr.as_bytes())
}

fn append_lane_digest_line(buf: &mut String, prefix: &str, lane: &StageLaneSpec) {
    let _ = writeln!(
        buf,
        "{prefix}.{}:{}:{}:{}:{}:{}:{}",
        lane.job_id,
        lane.runner,
        lane.image_role,
        lane.timeout_pr_minutes,
        lane.timeout_full_minutes,
        lane.uses_rust_cache,
        lane.command
    );
}

fn read_verified_template_file(
    repo_root: &Path,
    rel_path: &str,
    expected_sha256: &str,
) -> Result<String, String> {
    let root_meta = fs::symlink_metadata(repo_root).map_err(|e| {
        format!(
            "cannot stat repository root '{}' for workflow template '{}': {e}",
            repo_root.display(),
            rel_path
        )
    })?;
    if root_meta.file_type().is_symlink() || !root_meta.file_type().is_dir() {
        return Err(format!(
            "repository root '{}' must be a regular non-symlink directory",
            repo_root.display()
        ));
    }

    let segments: Vec<&str> = rel_path.split('/').collect();
    let mut cur = repo_root.to_path_buf();
    for (idx, seg) in segments.iter().enumerate() {
        cur.push(seg);
        let meta = fs::symlink_metadata(&cur).map_err(|e| {
            format!(
                "missing or unreadable workflow template path '{}' ('{}'): {e}",
                rel_path,
                cur.display()
            )
        })?;
        if meta.file_type().is_symlink() {
            return Err(format!(
                "workflow template path '{}' must not traverse symlinks ('{}')",
                rel_path,
                cur.display()
            ));
        }
        let is_last = idx + 1 == segments.len();
        if is_last {
            if !meta.file_type().is_file() {
                return Err(format!(
                    "workflow template '{}' must be a regular file",
                    cur.display()
                ));
            }
        } else if !meta.file_type().is_dir() {
            return Err(format!(
                "workflow template parent '{}' is not a directory",
                cur.display()
            ));
        }
    }

    let bytes = fs::read(&cur)
        .map_err(|e| format!("cannot read workflow template '{}': {e}", cur.display()))?;
    if bytes.contains(&0u8) {
        return Err(format!(
            "NUL byte forbidden in workflow template '{rel_path}'"
        ));
    }
    let actual_sha256 = sha256_hex(&bytes);
    if actual_sha256 != expected_sha256 {
        return Err(format!(
            "workflow template '{rel_path}' SHA-256 mismatch: expected {expected_sha256}, got {actual_sha256}"
        ));
    }
    let text = String::from_utf8(bytes)
        .map_err(|e| format!("workflow template '{rel_path}' is not valid UTF-8: {e}"))?;
    if text.contains('\r') {
        return Err(format!(
            "workflow template '{rel_path}' must use LF line endings (CR byte forbidden)"
        ));
    }
    Ok(text)
}

fn render_pinned_template(
    raw_template: &str,
    label: &str,
    proj: &StaticTopologyProjection,
    images: &BTreeMap<String, String>,
    ci_version: &str,
    topology_sha256: &str,
    static_projection_sha256: &str,
) -> Result<String, String> {
    let body_src = strip_existing_generated_header(raw_template);
    let substituted = substitute_template_placeholders(
        body_src,
        label,
        proj,
        images,
        ci_version,
        topology_sha256,
        static_projection_sha256,
    )?;

    let mut out = String::with_capacity(substituted.len() + 220);
    let _ = writeln!(
        out,
        "# @generated by oasis7-ci {ci_version} topology={topology_sha256} static_policy_projection={static_projection_sha256}"
    );
    let _ = writeln!(
        out,
        "# DO NOT EDIT MANUALLY - regenerate via 'oasis7-ci render-workflows'"
    );
    out.push_str(&substituted);
    if !out.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

fn strip_existing_generated_header(raw: &str) -> &str {
    let Some(rest_1) = raw.strip_prefix("# @generated by oasis7-ci ") else {
        return raw;
    };
    let Some((_, after_line_1)) = rest_1.split_once('\n') else {
        return "";
    };
    if let Some(rest_2) = after_line_1.strip_prefix("# DO NOT EDIT MANUALLY") {
        match rest_2.split_once('\n') {
            Some((_, after_line_2)) => after_line_2,
            None => "",
        }
    } else {
        after_line_1
    }
}

fn substitute_template_placeholders(
    body: &str,
    label: &str,
    proj: &StaticTopologyProjection,
    images: &BTreeMap<String, String>,
    ci_version: &str,
    topology_sha256: &str,
    static_projection_sha256: &str,
) -> Result<String, String> {
    let mut out = String::with_capacity(body.len() + 512);
    let mut cursor = 0usize;

    while let Some(rel_start) = body[cursor..].find(PLACEHOLDER_PREFIX) {
        let start = cursor + rel_start;
        out.push_str(&body[cursor..start]);

        let token_start = start + PLACEHOLDER_PREFIX.len();
        let tail = &body[token_start..];
        let line_bound = tail.find('\n').unwrap_or(tail.len());
        let Some(rel_end) = tail[..line_bound].find(PLACEHOLDER_SUFFIX) else {
            return Err(format!(
                "unclosed '{PLACEHOLDER_PREFIX}...{PLACEHOLDER_SUFFIX}' placeholder in '{label}' at byte offset {start}"
            ));
        };
        let token = &tail[..rel_end];
        let replacement = resolve_placeholder_token(
            token,
            label,
            proj,
            images,
            ci_version,
            topology_sha256,
            static_projection_sha256,
        )?;
        out.push_str(replacement);
        cursor = token_start + rel_end + PLACEHOLDER_SUFFIX.len();
    }

    out.push_str(&body[cursor..]);
    if out.contains(PLACEHOLDER_PREFIX) {
        return Err(format!(
            "unresolved '{PLACEHOLDER_PREFIX}' placeholder remained after rendering '{label}'"
        ));
    }
    Ok(out)
}

fn resolve_placeholder_token<'a>(
    token: &str,
    label: &str,
    proj: &'a StaticTopologyProjection,
    images: &'a BTreeMap<String, String>,
    ci_version: &'a str,
    topology_sha256: &'a str,
    static_projection_sha256: &'a str,
) -> Result<&'a str, String> {
    match token {
        "CI_VERSION" => Ok(ci_version),
        "TOPOLOGY_SHA256" => Ok(topology_sha256),
        "STATIC_POLICY_PROJECTION_SHA256" => Ok(static_projection_sha256),
        "CHECKOUT_ACTION" => Ok(&proj.checkout_action),
        "RUST_CACHE_ACTION" => Ok(&proj.rust_cache_action),
        "DEFAULT_RUNNER" => Ok(&proj.default_runner),
        "CANDIDATE_CACHE_MODE" => Ok(proj.candidate_cache_mode.as_workflow_yaml_str()),
        "FULL_SCHEDULE_CRON" => Ok(&proj.full_schedule_cron),
        _ => {
            if let Some(role) = token.strip_prefix("IMAGE:") {
                return images.get(role).map(String::as_str).ok_or_else(|| {
                    format!("template '{label}' references undeclared [images] role '{role}'")
                });
            }
            if let Some(role) = token.strip_prefix("IMAGE_DIGEST_HEX:") {
                let full_ref = images.get(role).ok_or_else(|| {
                    format!("template '{label}' references undeclared [images] role '{role}'")
                })?;
                let (_, digest_hex) = full_ref.split_once("@sha256:").ok_or_else(|| {
                    format!("image role '{role}' lacks '@sha256:' digest separator")
                })?;
                return Ok(digest_hex);
            }
            Err(format!(
                "unknown placeholder '{PLACEHOLDER_PREFIX}{token}{PLACEHOLDER_SUFFIX}' in '{label}'"
            ))
        }
    }
}

fn render_single_workflow(
    flavor: WorkflowFlavor,
    proj: &StaticTopologyProjection,
    images: &BTreeMap<String, String>,
    ci_version: &str,
    topology_sha256: &str,
    static_projection_sha256: &str,
) -> Result<String, String> {
    let mut out = String::with_capacity(4096);
    let _ = writeln!(
        out,
        "# @generated by oasis7-ci {ci_version} topology={topology_sha256} static_policy_projection={static_projection_sha256}"
    );
    let _ = writeln!(
        out,
        "# DO NOT EDIT MANUALLY - regenerate via 'oasis7-ci render-workflows'"
    );

    match flavor {
        WorkflowFlavor::PrFast => {
            out.push_str("name: Rust\n\n");
            out.push_str("on:\n");
            out.push_str("  push:\n");
            out.push_str("    branches: [\"main\"]\n");
            out.push_str("  pull_request:\n");
            out.push_str("    branches: [\"main\"]\n");
            out.push_str("  merge_group:\n\n");
        }
        WorkflowFlavor::PeriodicFull => {
            out.push_str("name: Rust Full\n\n");
            out.push_str("on:\n");
            out.push_str("  schedule:\n");
            let _ = writeln!(out, "    - cron: \"{}\"", proj.full_schedule_cron);
            out.push_str("  workflow_dispatch:\n");
            out.push_str("    inputs:\n");
            out.push_str("      run_mode:\n");
            out.push_str("        description: \"Periodic or candidate full regression\"\n");
            out.push_str("        required: true\n");
            out.push_str("        default: full\n");
            out.push_str("        type: string\n\n");
        }
    }

    out.push_str("permissions:\n");
    out.push_str("  contents: read\n\n");
    let _ = writeln!(
        out,
        "cache-mode: {}\n",
        proj.candidate_cache_mode.as_workflow_yaml_str()
    );
    out.push_str("jobs:\n");

    // Stage 1: select (trusted policy_sha anchoring)
    let select_image = images
        .get(&proj.select.image_role)
        .ok_or_else(|| "missing select image".to_string())?;
    let select_timeout = match flavor {
        WorkflowFlavor::PrFast => proj.select.timeout_pr_minutes,
        WorkflowFlavor::PeriodicFull => proj.select.timeout_full_minutes,
    };
    out.push_str("  select:\n");
    let _ = writeln!(out, "    runs-on: {}", proj.select.runner);
    let _ = writeln!(out, "    timeout-minutes: {select_timeout}");
    out.push_str("    permissions:\n");
    out.push_str("      contents: read\n");
    out.push_str("    container:\n");
    let _ = writeln!(out, "      image: {select_image}");
    out.push_str("      options: --user 1001:1001\n");
    out.push_str("    outputs:\n");
    out.push_str("      policy_sha: ${{ steps.select.outputs.policy_sha }}\n");
    out.push_str("      trusted_source: ${{ steps.select.outputs.trusted_source }}\n");
    out.push_str("    steps:\n");
    let _ = writeln!(out, "      - uses: {}", proj.checkout_action);
    out.push_str("        with:\n");
    out.push_str("          persist-credentials: false\n");
    out.push_str("          fetch-depth: 0\n");
    out.push_str("      - name: Anchor trusted policy_sha\n");
    out.push_str("        id: select\n");
    match flavor {
        WorkflowFlavor::PrFast => {
            out.push_str("        env:\n");
            out.push_str("          BASE_SHA: ${{ github.event.pull_request.base.sha || github.event.merge_group.base_sha || github.event.before }}\n");
            out.push_str("        run: |\n");
            out.push_str("          set -euo pipefail\n");
            out.push_str("          git cat-file -e \"${BASE_SHA}^{commit}\"\n");
            out.push_str("          policy_sha=\"${BASE_SHA}\"\n");
            out.push_str(
                "          printf 'policy_sha=%s\\n' \"${policy_sha}\" >> \"${GITHUB_OUTPUT}\"\n",
            );
            out.push_str("          printf 'trusted_source=false\\n' >> \"${GITHUB_OUTPUT}\"\n");
        }
        WorkflowFlavor::PeriodicFull => {
            out.push_str("        env:\n");
            out.push_str("          WORKFLOW_SHA: ${{ github.workflow_sha }}\n");
            out.push_str("        run: |\n");
            out.push_str("          set -euo pipefail\n");
            out.push_str("          if [[ \"${GITHUB_REF:-}\" == \"refs/heads/main\" ]]; then\n");
            out.push_str(
                "            policy_sha=\"$(git rev-parse --verify \"${WORKFLOW_SHA}^{commit}\")\"\n",
            );
            out.push_str("            printf 'trusted_source=true\\n' >> \"${GITHUB_OUTPUT}\"\n");
            out.push_str("          else\n");
            out.push_str("            git fetch --no-tags origin '+refs/heads/main:refs/remotes/origin/main'\n");
            out.push_str(
                "            policy_sha=\"$(git rev-parse --verify 'refs/remotes/origin/main^{commit}')\"\n",
            );
            out.push_str("            printf 'trusted_source=false\\n' >> \"${GITHUB_OUTPUT}\"\n");
            out.push_str("          fi\n");
            out.push_str(
                "          printf 'policy_sha=%s\\n' \"${policy_sha}\" >> \"${GITHUB_OUTPUT}\"\n",
            );
        }
    }

    // Stage 2: preflight
    render_lane_job(&mut out, flavor, proj, images, &proj.preflight, &["select"])?;

    // Stage 3: targeted_lanes
    let targeted_needs = ["select", proj.preflight.job_id.as_str()];
    for lane in &proj.targeted_lanes {
        render_lane_job(&mut out, flavor, proj, images, lane, &targeted_needs)?;
    }

    // Stage 4: heavy_full_lanes & optional trusted cache-maintenance (rust-full.yml only)
    let mut gate_needs: Vec<&str> = Vec::new();
    gate_needs.push("select");
    gate_needs.push(proj.preflight.job_id.as_str());
    for lane in &proj.targeted_lanes {
        gate_needs.push(lane.job_id.as_str());
    }

    if flavor == WorkflowFlavor::PeriodicFull {
        let mut heavy_needs: Vec<&str> = Vec::with_capacity(2 + proj.targeted_lanes.len());
        heavy_needs.push("select");
        heavy_needs.push(proj.preflight.job_id.as_str());
        for lane in &proj.targeted_lanes {
            heavy_needs.push(lane.job_id.as_str());
        }
        for lane in &proj.heavy_full_lanes {
            render_lane_job(&mut out, flavor, proj, images, lane, &heavy_needs)?;
            gate_needs.push(lane.job_id.as_str());
        }

        if let Some(cm) = &proj.cache_maintenance
            && cm.enabled
        {
            let cm_image = images
                .get(&cm.image_role)
                .ok_or_else(|| "missing cache_maintenance image".to_string())?;
            let _ = writeln!(out, "\n  {}:", cm.job_id);
            out.push_str("    needs: [select]\n");
            let _ = writeln!(out, "    if: {TRUSTED_CACHE_MAINTENANCE_IF}");
            let _ = writeln!(out, "    runs-on: {}", cm.runner);
            let _ = writeln!(out, "    timeout-minutes: {}", cm.timeout_full_minutes);
            out.push_str("    permissions:\n");
            out.push_str("      contents: read\n");
            out.push_str("      actions: write\n");
            out.push_str("    container:\n");
            let _ = writeln!(out, "      image: {cm_image}");
            out.push_str("      options: --user 1001:1001 --init\n");
            out.push_str("    steps:\n");
            let _ = writeln!(out, "      - uses: {}", proj.checkout_action);
            out.push_str("        with:\n");
            out.push_str("          persist-credentials: false\n");
            out.push_str("      - name: Refresh trusted main workspace cache\n");
            out.push_str("        run: |\n");
            out.push_str("          oasis7-ci cache-refresh --trusted-main\n");
        }
    }

    // Stage 5: terminal aggregator gate
    let (gate_name, gate_timeout) = match flavor {
        WorkflowFlavor::PrFast => (
            proj.terminal_gates.pr_gate_job.as_str(),
            proj.terminal_gates.timeout_pr_minutes,
        ),
        WorkflowFlavor::PeriodicFull => (
            proj.terminal_gates.full_gate_job.as_str(),
            proj.terminal_gates.timeout_full_minutes,
        ),
    };
    let gate_image = images
        .get(&proj.terminal_gates.image_role)
        .ok_or_else(|| "missing terminal_gates image".to_string())?;
    let _ = writeln!(out, "\n  {gate_name}:");
    let _ = writeln!(out, "    needs: [{}]", gate_needs.join(", "));
    let _ = writeln!(out, "    runs-on: {}", proj.terminal_gates.runner);
    let _ = writeln!(out, "    timeout-minutes: {gate_timeout}");
    out.push_str("    permissions:\n");
    out.push_str("      contents: read\n");
    out.push_str("    container:\n");
    let _ = writeln!(out, "      image: {gate_image}");
    out.push_str("      options: --user 1001:1001\n");
    out.push_str("    steps:\n");
    let _ = writeln!(out, "      - name: Verify {gate_name} completion");
    out.push_str("        run: |\n");
    let _ = writeln!(out, "          echo \"{gate_name} passed\"");

    Ok(out)
}

fn render_lane_job(
    out: &mut String,
    flavor: WorkflowFlavor,
    proj: &StaticTopologyProjection,
    images: &BTreeMap<String, String>,
    lane: &StageLaneSpec,
    needs: &[&str],
) -> Result<(), String> {
    let image = images
        .get(&lane.image_role)
        .ok_or_else(|| format!("missing image for role '{}'", lane.image_role))?;
    let timeout = match flavor {
        WorkflowFlavor::PrFast => lane.timeout_pr_minutes,
        WorkflowFlavor::PeriodicFull => lane.timeout_full_minutes,
    };
    let _ = writeln!(out, "\n  {}:", lane.job_id);
    let _ = writeln!(out, "    needs: [{}]", needs.join(", "));
    let _ = writeln!(out, "    runs-on: {}", lane.runner);
    let _ = writeln!(out, "    timeout-minutes: {timeout}");
    out.push_str("    permissions:\n");
    out.push_str("      contents: read\n");
    let _ = writeln!(
        out,
        "    cache-mode: {}",
        proj.candidate_cache_mode.as_workflow_yaml_str()
    );
    out.push_str("    container:\n");
    let _ = writeln!(out, "      image: {image}");
    out.push_str("      options: --user 1001:1001 --init\n");
    out.push_str("    steps:\n");
    let _ = writeln!(out, "      - uses: {}", proj.checkout_action);
    out.push_str("        with:\n");
    out.push_str("          persist-credentials: false\n");
    if lane.uses_rust_cache {
        let _ = writeln!(out, "      - uses: {}", proj.rust_cache_action);
        out.push_str("        with:\n");
        out.push_str("          save-if: false\n");
    }
    let _ = writeln!(out, "      - name: Execute {}", lane.job_id);
    out.push_str("        run: |\n");
    let _ = writeln!(out, "          {}", lane.command);
    Ok(())
}

fn read_regular_file(path: &Path) -> Result<String, String> {
    let meta = fs::symlink_metadata(path)
        .map_err(|e| format!("missing or unreadable workflow '{}': {e}", path.display()))?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(format!(
            "workflow '{}' must be a regular non-symlink file",
            path.display()
        ));
    }
    fs::read_to_string(path).map_err(|e| format!("cannot read workflow '{}': {e}", path.display()))
}

fn check_non_symlink_workflow_dst(path: &Path) -> Result<(), String> {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(format!(
                "refusing to overwrite symlink workflow '{}'",
                path.display()
            ));
        }
        if !meta.file_type().is_file() {
            return Err(format!(
                "workflow destination '{}' is not a regular file",
                path.display()
            ));
        }
    }
    Ok(())
}

fn stage_temp_workflow(out_dir: &Path, name: &str, content: &str) -> Result<PathBuf, String> {
    let pid = std::process::id();
    for _ in 0..16 {
        let tmp = out_dir.join(format!(
            ".{name}.tmp.{pid}.{}.{}",
            now_epoch_ns(),
            next_staging_nonce()
        ));
        match OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(mut f) => {
                if let Err(e) = f.write_all(content.as_bytes()).and_then(|()| f.flush()) {
                    let _ = fs::remove_file(&tmp);
                    return Err(format!("cannot write workflow '{}': {e}", tmp.display()));
                }
                return Ok(tmp);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(format!(
                    "cannot create staged workflow '{}': {e}",
                    tmp.display()
                ));
            }
        }
    }
    Err(format!(
        "exhausted retries creating staged workflow for '{name}'"
    ))
}

fn write_workflows_atomically(
    out_dir: &Path,
    rust_yml: &str,
    rust_full_yml: &str,
) -> Result<(), String> {
    let rust_dst = out_dir.join("rust.yml");
    let full_dst = out_dir.join("rust-full.yml");
    check_non_symlink_workflow_dst(&rust_dst)?;
    check_non_symlink_workflow_dst(&full_dst)?;

    let prev_rust = rust_dst.exists().then(|| fs::read(&rust_dst).ok()).flatten();
    let tmp_rust = stage_temp_workflow(out_dir, "rust.yml", rust_yml)?;
    let tmp_full = match stage_temp_workflow(out_dir, "rust-full.yml", rust_full_yml) {
        Ok(p) => p,
        Err(err) => {
            let _ = fs::remove_file(&tmp_rust);
            return Err(err);
        }
    };

    if let Err(e) = fs::rename(&tmp_rust, &rust_dst) {
        let _ = fs::remove_file(&tmp_rust);
        let _ = fs::remove_file(&tmp_full);
        return Err(format!(
            "cannot finalize workflow '{}': {e}",
            rust_dst.display()
        ));
    }
    if let Err(e) = fs::rename(&tmp_full, &full_dst) {
        let _ = fs::remove_file(&tmp_full);
        match prev_rust {
            Some(bytes) => {
                let _ = fs::write(&rust_dst, bytes);
            }
            None => {
                let _ = fs::remove_file(&rust_dst);
            }
        }
        return Err(format!(
            "cannot finalize workflow '{}': {e}",
            full_dst.display()
        ));
    }
    Ok(())
}

fn format_drift_diagnostic(path: &Path, expected: &str, actual: &str) -> String {
    let exp_lines: Vec<&str> = expected.lines().collect();
    let act_lines: Vec<&str> = actual.lines().collect();
    let max_common = exp_lines.len().min(act_lines.len());
    for idx in 0..max_common {
        if exp_lines[idx] != act_lines[idx] {
            return format!(
                "workflow drift detected in '{}' at line {}:\n  expected: {}\n  actual:   {}",
                path.display(),
                idx + 1,
                exp_lines[idx],
                act_lines[idx]
            );
        }
    }
    format!(
        "workflow drift detected in '{}': expected {} bytes ({} lines), got {} bytes ({} lines)",
        path.display(),
        expected.len(),
        exp_lines.len(),
        actual.len(),
        act_lines.len()
    )
}
