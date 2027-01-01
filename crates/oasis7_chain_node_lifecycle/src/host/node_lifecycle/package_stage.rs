//! Staging and candidate-chain plan verification for local package upgrades.

use super::{
    LOCAL_NATIVE_PROFILE, LocalInstance, PackageStageReceiptV1, PackageUpgradeV1, action_id,
    actions, candidate_chain, compatibility, io, parse_stage_or_promotion, require_digest,
    require_live_owner, require_owner_matches, run_helper, validate_operation_id,
    validate_stage_binding,
};
use std::path::{Path, PathBuf};

pub(crate) fn stage(
    config_path: &Path,
    request: &PackageUpgradeV1,
    operation_id: &str,
    operation_request_digest: &str,
    expected: &LocalInstance,
) -> Result<PackageStageReceiptV1, String> {
    request.validate()?;
    request.validate_current_preimage()?;
    if request.profile != LOCAL_NATIVE_PROFILE {
        return Err("operation-record package stage requires the local-native executable compatibility probe; the Linux/systemd adapter has no verified rollback probe input".into());
    }
    validate_operation_id(operation_id)?;
    require_digest(operation_request_digest)?;
    let initial_binding = actions::binding(config_path)?;
    let initial_plan =
        prepare_request_candidate_plan(config_path, request, operation_id, &initial_binding)?;
    // The supervisor intentionally holds process.lock for its entire lifetime.
    // Stage only takes the transient admission fence, then proves the exact
    // owner through its control/status path; this excludes concurrent start,
    // stop, and management admissions without stopping the live process.
    let _admission = super::super::process::admission_lock(&initial_binding.data_dir)?;
    let binding = actions::binding(config_path)?;
    if binding.data_dir != initial_binding.data_dir
        || binding.config_digest != initial_binding.config_digest
    {
        return Err("package stage lifecycle configuration changed before admission".into());
    }
    let candidate_plan =
        prepare_request_candidate_plan(config_path, request, operation_id, &binding)?;
    if candidate_plan.as_ref().map(|item| &item.plan)
        != initial_plan.as_ref().map(|item| &item.plan)
    {
        return Err(
            "candidate chain config or package plan changed while waiting for lifecycle admission"
                .into(),
        );
    }
    require_owner_matches(binding.current.as_ref(), expected)?;
    require_live_owner(&super::super::process::status(&binding.data_dir)?, expected)?;
    let compatibility_plan = if request.profile == LOCAL_NATIVE_PROFILE {
        let plan = compatibility::capture(config_path, &binding.data_dir, request, operation_id)?;
        Some(plan)
    } else {
        None
    };
    let mut args = vec![
        "--operation-mode".into(),
        "stage".into(),
        "--operation-id".into(),
        operation_id.into(),
        "--action-id".into(),
        action_id(operation_id, "stage"),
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
    ];
    if let Some(compatibility) = &compatibility_plan {
        if let Some(candidate) = &candidate_plan {
            args.extend([
                "--candidate-chain-plan".into(),
                candidate.path.display().to_string(),
                "--candidate-chain-plan-sha256".into(),
                candidate.sha256.clone(),
            ]);
        } else {
            args.extend([
                "--candidate-chain-plan".into(),
                String::new(),
                "--candidate-chain-plan-sha256".into(),
                String::new(),
            ]);
        }
        args.extend([
            "--runtime-compatibility-plan".into(),
            compatibility.path.display().to_string(),
            "--runtime-compatibility-plan-sha256".into(),
            compatibility.sha256.clone(),
        ]);
    }
    let output = run_helper(request, &args)?;
    let readback = actions::binding(config_path)?;
    if readback.data_dir != binding.data_dir || readback.config_digest != binding.config_digest {
        return Err("package stage changed the local lifecycle configuration".into());
    }
    require_owner_matches(readback.current.as_ref(), expected)?;
    require_live_owner(&super::super::process::status(&binding.data_dir)?, expected)?;
    let (stage_receipt, promotion_receipt, rollback_receipt) = parse_stage_or_promotion(
        &output.stdout,
        operation_id,
        operation_request_digest,
        &request.profile,
    )?
    .ok_or("package helper returned no stage receipt")?;
    if promotion_receipt.is_some() || rollback_receipt.is_some() {
        return Err("package stage receipt differs from exact OperationRecord owner".into());
    }
    validate_stage_binding(
        &stage_receipt,
        request,
        operation_id,
        operation_request_digest,
        expected,
    )?;
    if let Some(candidate) = candidate_plan.as_ref() {
        validate_stage_candidate_plan(&stage_receipt, &candidate.plan, &candidate.sha256)?;
    } else if stage_receipt.candidate_chain_plan_sha256.is_some() {
        return Err("package stage returned an unexpected candidate-chain plan receipt".into());
    }
    match compatibility_plan.as_ref() {
        Some(plan) => {
            compatibility::validate_stage_receipt(&stage_receipt, &plan.path, &plan.sha256)?
        }
        None if stage_receipt.runtime_compatibility_plan_path.is_some()
            || stage_receipt.runtime_compatibility_plan_sha256.is_some() =>
        {
            return Err("package stage returned an unexpected runtime compatibility plan".into());
        }
        None => {}
    }
    Ok(stage_receipt)
}

struct PersistedCandidatePlan {
    plan: candidate_chain::CandidateChainPlanV1,
    path: PathBuf,
    sha256: String,
}

fn prepare_request_candidate_plan(
    config_path: &Path,
    request: &PackageUpgradeV1,
    operation_id: &str,
    binding: &super::super::actions::LocalBinding,
) -> Result<Option<PersistedCandidatePlan>, String> {
    let Some(input) = request.candidate_chain_config.as_ref() else {
        return Ok(None);
    };
    if request.profile != LOCAL_NATIVE_PROFILE {
        return Err(
            "candidate chain config is supported only for local-native package upgrades".into(),
        );
    }
    let artifact = request
        .native_artifact
        .as_ref()
        .ok_or("candidate chain config has no native runtime artifact")?;
    let plan = candidate_chain::prepare_candidate_chain(config_path, input, artifact, request)?;
    let (path, sha256) =
        candidate_chain::persist_immutable_plan(&binding.data_dir, operation_id, &plan)?;
    Ok(Some(PersistedCandidatePlan { plan, path, sha256 }))
}

fn validate_stage_candidate_plan(
    stage: &PackageStageReceiptV1,
    plan: &candidate_chain::CandidateChainPlanV1,
    plan_sha256: &str,
) -> Result<(), String> {
    candidate_chain::validate_captured_anchor(
        &plan.input,
        &plan.input_bytes,
        &plan.candidate_anchor,
    )?;
    let candidate_node_config: super::super::model::NodeConfig =
        serde_json::from_str(&plan.candidate_node_config_bytes)
            .map_err(|error| format!("decode immutable candidate node config: {error}"))?;
    let candidate_node_binding: super::super::model::IdentityBinding =
        serde_json::from_str(&plan.candidate_node_binding_bytes)
            .map_err(|error| format!("decode immutable candidate node binding: {error}"))?;
    if io::digest(&plan.candidate_anchor)? != plan.candidate_anchor_digest
        || candidate_node_config != plan.candidate_node_config
        || candidate_node_binding != plan.candidate_node_binding
        || plan.candidate_node_config.identity.chain != plan.candidate_anchor
        || plan.candidate_node_binding.chain != plan.candidate_anchor
        || io::digest(&plan.candidate_node_config)? != plan.candidate_node_config_digest
        || io::digest(&plan.candidate_node_binding)? != plan.candidate_binding_digest
        || candidate_chain::sha256_bytes(plan.candidate_node_config_bytes.as_bytes())
            != plan.candidate_node_config_bytes_sha256
        || candidate_chain::sha256_bytes(plan.candidate_node_binding_bytes.as_bytes())
            != plan.candidate_node_binding_bytes_sha256
    {
        return Err(
            "immutable candidate-chain plan bytes do not reproduce their bound anchors and config"
                .into(),
        );
    }
    let expected = [
        (
            "candidate_chain_plan_sha256",
            stage.candidate_chain_plan_sha256.as_deref(),
            plan_sha256,
        ),
        (
            "prior_node_config_digest",
            stage.prior_node_config_digest.as_deref(),
            &plan.prior_node_config_digest,
        ),
        (
            "prior_binding_digest",
            stage.prior_binding_digest.as_deref(),
            &plan.prior_binding_digest,
        ),
        (
            "candidate_node_config_digest",
            stage.candidate_node_config_digest.as_deref(),
            &plan.candidate_node_config_digest,
        ),
        (
            "candidate_binding_digest",
            stage.candidate_binding_digest.as_deref(),
            &plan.candidate_binding_digest,
        ),
        (
            "prior_anchor_digest",
            stage.prior_anchor_digest.as_deref(),
            &plan.prior_anchor_digest,
        ),
        (
            "candidate_anchor_digest",
            stage.candidate_anchor_digest.as_deref(),
            &plan.candidate_anchor_digest,
        ),
        (
            "candidate_manifest_sha256",
            stage.candidate_manifest_sha256.as_deref(),
            &plan.candidate_manifest_sha256,
        ),
        (
            "candidate_bundle_sha256",
            stage.candidate_bundle_sha256.as_deref(),
            &plan.candidate_bundle_sha256,
        ),
        (
            "candidate_runtime_sha256",
            stage.candidate_runtime_sha256.as_deref(),
            &plan.candidate_runtime_sha256,
        ),
        (
            "candidate_buildinfo_sha256",
            stage.candidate_buildinfo_sha256.as_deref(),
            &plan.candidate_buildinfo_sha256,
        ),
    ];
    if stage.candidate_chain_config_path.as_ref() != Some(&plan.input.path)
        || stage.candidate_chain_config_sha256.as_deref() != Some(plan.input.sha256.as_str())
    {
        return Err(
            "package stage receipt candidate-chain input pin differs from the immutable request"
                .into(),
        );
    }
    if let Some((field, _, _)) = expected
        .iter()
        .find(|(_, actual, expected)| *actual != Some(*expected))
    {
        return Err(format!(
            "package stage receipt {field} differs from the immutable candidate plan"
        ));
    }
    Ok(())
}
