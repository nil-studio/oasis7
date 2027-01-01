//! Query, promotion, and rollback state transitions for local package upgrades.

use super::{
    LOCAL_NATIVE_PROFILE, LocalActionRecord, LocalInstance, PackageOperationState,
    PackagePromotionReceiptV1, PackageRollbackReceiptV1, PackageStageReceiptV1, PackageUpgradeV1,
    action_id, actions, compatibility, io, parse_stage_or_promotion, require_digest,
    require_owner_matches, run_helper, validate_failed_start, validate_operation_id,
    validate_progress_fields, validate_stage_binding, validate_stopped_action,
};
use std::path::Path;

pub(crate) fn query(
    config_path: &Path,
    request: &PackageUpgradeV1,
    operation_id: &str,
    operation_request_digest: &str,
) -> Result<PackageOperationState, String> {
    request.validate_staged()?;
    validate_operation_id(operation_id)?;
    require_digest(operation_request_digest)?;
    // Query reconciles durable promotion/rollback intents. Hold the same
    // transient admission fence used by start and stop so recovery writes
    // cannot race a new local generation. Read node.json directly because a
    // crash may have installed only one member of a config/binding pair;
    // data_dir is invariant across the candidate-chain update.
    let config_path = io::regular(config_path)?;
    let config = super::super::model::NodeConfig::load(&config_path)?;
    let _admission = super::super::process::admission_lock(&config.identity.data_dir)?;
    let args = vec![
        "--operation-mode".into(),
        "query".into(),
        "--operation-id".into(),
        operation_id.into(),
        "--action-id".into(),
        action_id(operation_id, "stage"),
        "--operation-record-digest".into(),
        operation_request_digest.into(),
        "--operation-profile".into(),
        request.profile.clone(),
    ];
    let output = run_helper(request, &args)?;
    let state = parse_stage_or_promotion(
        &output.stdout,
        operation_id,
        operation_request_digest,
        &request.profile,
    )?;
    if let Some((stage, promotion, rollback)) = &state {
        validate_progress_fields(
            request,
            operation_id,
            operation_request_digest,
            stage.clone(),
            promotion.clone(),
            rollback.clone(),
        )?;
    }
    Ok(state)
}

pub(crate) fn promote(
    config_path: &Path,
    request: &PackageUpgradeV1,
    operation_id: &str,
    operation_request_digest: &str,
    expected: &LocalInstance,
    stage: &PackageStageReceiptV1,
    stop_action: &LocalActionRecord,
) -> Result<PackagePromotionReceiptV1, String> {
    request.validate_staged()?;
    validate_operation_id(operation_id)?;
    require_digest(operation_request_digest)?;
    validate_stage_binding(
        stage,
        request,
        operation_id,
        operation_request_digest,
        expected,
    )?;
    let stop_action_id = format!("op:{operation_id}:stop");
    validate_stopped_action(stop_action, expected, &stop_action_id)?;

    // A completed or interrupted helper promotion may already have installed
    // the candidate node config. Read its durable transaction before deriving
    // a new plan from the now-promoted config; a retry must resume the original
    // stage plan, never reinterpret the candidate as a fresh preimage.
    if let Some((returned_stage, promotion, rollback)) =
        query(config_path, request, operation_id, operation_request_digest)?
    {
        if returned_stage != *stage {
            return Err(
                "package promotion retry returned a different immutable stage receipt".into(),
            );
        }
        if rollback.is_some() {
            return Err("package promotion transaction is already rolled back".into());
        }
        if let Some(receipt) = promotion {
            return Ok(receipt);
        }
    }

    let binding = actions::binding(config_path)?;
    // Acquire the lifecycle ownership lock before reading current owner or
    // stop evidence. This keeps the proof and filesystem promotion in one
    // exact local-owner critical section.
    let _admission = super::super::process::admission_lock(&binding.data_dir)?;
    let _owner_lock = super::super::process::lock(&binding.data_dir)?;
    require_owner_matches(binding.current.as_ref(), expected)?;
    let current = binding
        .current
        .as_ref()
        .ok_or("stopped package owner missing")?;
    if !matches!(current.state.as_str(), "stopped" | "failed") || current.runtime_pid.is_some() {
        return Err("package promotion requires exact stopped owner with no runtime pid".into());
    }
    let actual_stop = actions::query(&binding.data_dir, &stop_action_id)?
        .ok_or("exact stopped action receipt is missing")?;
    validate_stopped_action(&actual_stop, expected, &stop_action_id)?;
    if io::digest(&actual_stop)? != io::digest(stop_action)? {
        return Err("stop receipt changed before package promotion".into());
    }

    // The package helper independently rereads the owner and stop receipt on
    // this same target host while the native process lock remains held.
    let output = run_helper(
        request,
        &[
            "--operation-mode".into(),
            "promote".into(),
            "--operation-id".into(),
            operation_id.into(),
            "--action-id".into(),
            action_id(operation_id, "stage"),
            "--promotion-action-id".into(),
            action_id(operation_id, "promote"),
            "--operation-request-digest".into(),
            stage.request_digest.clone(),
            "--operation-record-digest".into(),
            operation_request_digest.into(),
            "--operation-profile".into(),
            request.profile.clone(),
            "--lifecycle-data-dir".into(),
            binding.data_dir.display().to_string(),
            "--expected-instance-id".into(),
            expected.incarnation.clone(),
            "--expected-incarnation".into(),
            expected.incarnation.clone(),
            "--expected-generation".into(),
            expected.generation.to_string(),
            "--expected-config-digest".into(),
            expected.config_digest.clone(),
            "--expected-instance-action-id".into(),
            expected.action_id.clone(),
            "--stop-action-id".into(),
            stop_action_id.clone(),
        ],
    )?;
    let Some((returned_stage, Some(receipt), None)) = parse_stage_or_promotion(
        &output.stdout,
        operation_id,
        operation_request_digest,
        &request.profile,
    )?
    else {
        return Err("package promotion helper returned no durable promoted receipt".into());
    };
    if returned_stage != *stage
        || receipt.action_id != action_id(operation_id, "promote")
        || receipt.stop_action_id != stop_action_id
        || receipt.stop_receipt_sha256 != io::digest(stop_action)?
        || io::digest(&receipt.stopped_owner)? != io::digest(&stop_action.target)?
    {
        return Err("package promotion receipt differs from the exact stopped owner".into());
    }
    let readback = actions::binding(config_path)?;
    require_owner_matches(readback.current.as_ref(), expected)?;
    if let Some(candidate_config_digest) = stage.candidate_node_config_digest.as_deref() {
        if readback.config_digest != candidate_config_digest
            || receipt.candidate_node_config_digest.as_deref() != Some(candidate_config_digest)
            || receipt.candidate_binding_digest != stage.candidate_binding_digest
            || receipt.candidate_anchor_digest != stage.candidate_anchor_digest
        {
            return Err(
                "promoted lifecycle config/binding differs from the exact candidate chain plan"
                    .into(),
            );
        }
    } else if readback.config_digest != binding.config_digest
        || receipt.candidate_node_config_digest.is_some()
        || receipt.candidate_binding_digest.is_some()
        || receipt.candidate_anchor_digest.is_some()
    {
        return Err("package promotion unexpectedly changed the lifecycle chain config".into());
    }
    validate_progress_fields(
        request,
        operation_id,
        operation_request_digest,
        stage.clone(),
        Some(receipt.clone()),
        None,
    )?;
    Ok(receipt)
}

pub(crate) struct RollbackContext<'a> {
    pub(crate) operation_id: &'a str,
    pub(crate) operation_request_digest: &'a str,
    pub(crate) expected: &'a LocalInstance,
    pub(crate) stage: &'a PackageStageReceiptV1,
    pub(crate) promotion: &'a PackagePromotionReceiptV1,
    pub(crate) failed_start: &'a LocalActionRecord,
}

pub(crate) fn rollback(
    config_path: &Path,
    request: &PackageUpgradeV1,
    context: RollbackContext<'_>,
) -> Result<PackageRollbackReceiptV1, String> {
    let RollbackContext {
        operation_id,
        operation_request_digest,
        expected,
        stage,
        promotion,
        failed_start,
    } = context;
    request.validate_staged()?;
    if request.profile != LOCAL_NATIVE_PROFILE {
        return Err("operation-record rollback requires an executable-bound compatibility probe; the Linux/systemd adapter has no verified rollback probe input".into());
    }
    validate_operation_id(operation_id)?;
    require_digest(operation_request_digest)?;
    validate_failed_start(
        request,
        operation_id,
        operation_request_digest,
        expected,
        stage,
        promotion,
        failed_start,
    )?;
    validate_progress_fields(
        request,
        operation_id,
        operation_request_digest,
        stage.clone(),
        Some(promotion.clone()),
        None,
    )?;

    let binding = actions::binding(config_path)?;
    let _admission = super::super::process::admission_lock(&binding.data_dir)?;
    let _owner_lock = super::super::process::lock(&binding.data_dir)?;
    let current = super::super::process::read_instance(&binding.data_dir)?;
    require_owner_matches(current.as_ref(), &failed_start.target)?;
    let stored: LocalActionRecord = io::read(&super::super::process::action_path(
        &binding.data_dir,
        &failed_start.action_id,
    )?)?;
    validate_failed_start(
        request,
        operation_id,
        operation_request_digest,
        expected,
        stage,
        promotion,
        &stored,
    )?;
    if io::digest(&stored)? != io::digest(failed_start)? {
        return Err("failed promoted start receipt changed before package rollback".into());
    }

    let compatibility_path = stage
        .runtime_compatibility_plan_path
        .as_deref()
        .ok_or("package rollback has no immutable executable compatibility plan")?;
    let compatibility_sha256 = stage
        .runtime_compatibility_plan_sha256
        .as_deref()
        .ok_or("package rollback has no immutable compatibility plan digest")?;
    let compatibility_plan = compatibility::load_exact(compatibility_path, compatibility_sha256)?;
    if compatibility_plan.operation_id != operation_id
        || compatibility_plan.profile != request.profile
        || compatibility_plan.candidate_runtime_sha256 != promotion.runtime_sha256
    {
        return Err(
            "rollback compatibility plan differs from the exact staged/promoted artifact".into(),
        );
    }
    // Run the exact prior binary's read-only decoder against the current data
    // before asking the helper to write rollback intent or restore any file.
    compatibility::probe_prior_against_current_data(
        &compatibility_plan,
        config_path,
        &binding.data_dir,
    )?;

    let failed_start_receipt_sha256 = io::digest(failed_start)?;
    let output = run_helper(
        request,
        &[
            "--operation-mode".into(),
            "rollback".into(),
            "--operation-id".into(),
            operation_id.into(),
            "--action-id".into(),
            action_id(operation_id, "stage"),
            "--operation-record-digest".into(),
            operation_request_digest.into(),
            "--operation-request-digest".into(),
            stage.request_digest.clone(),
            "--operation-profile".into(),
            request.profile.clone(),
            "--lifecycle-data-dir".into(),
            binding.data_dir.display().to_string(),
            "--expected-instance-id".into(),
            expected.incarnation.clone(),
            "--expected-incarnation".into(),
            expected.incarnation.clone(),
            "--expected-generation".into(),
            expected.generation.to_string(),
            "--expected-config-digest".into(),
            expected.config_digest.clone(),
            "--expected-instance-action-id".into(),
            expected.action_id.clone(),
            "--promotion-action-id".into(),
            action_id(operation_id, "promote"),
            "--stop-action-id".into(),
            promotion.stop_action_id.clone(),
            "--failed-start-action-id".into(),
            failed_start.action_id.clone(),
            "--failed-start-receipt-sha256".into(),
            failed_start_receipt_sha256,
            "--rollback-action-id".into(),
            action_id(operation_id, "rollback"),
            "--runtime-compatibility-plan".into(),
            compatibility_path.display().to_string(),
            "--runtime-compatibility-plan-sha256".into(),
            compatibility_sha256.into(),
        ],
    )?;
    let Some((returned_stage, Some(returned_promotion), Some(receipt))) = parse_stage_or_promotion(
        &output.stdout,
        operation_id,
        operation_request_digest,
        &request.profile,
    )?
    else {
        return Err("package rollback helper returned no durable rollback receipt".into());
    };
    if returned_stage != *stage || returned_promotion != *promotion {
        return Err("package rollback receipt differs from the exact stage/promotion".into());
    }
    validate_progress_fields(
        request,
        operation_id,
        operation_request_digest,
        stage.clone(),
        Some(promotion.clone()),
        Some(receipt.clone()),
    )?;
    Ok(receipt)
}
