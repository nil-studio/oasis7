use super::super::model::{Kind, OperationAuthorizationV1, Record, Request};
use super::{PLAN_API, ProtectedSignerHandoffPlanV1, RECEIPT_API, ValidatedHandoffInputs};
use crate::{
    formal_live_config::{FormalLiveConfigV1, ValidatedFormalLiveConfigV1},
    formal_live_runtime::FormalRuntimeInstanceV1,
    node_lifecycle::local_io as io,
};
use oasis7_distfs::controlled_authority::formal::VerifiedRecoveryBootstrapV1;
use std::path::{Path, PathBuf};

/// Revalidates the exact admitted source bundle. A changed key, trust file,
/// permission, config, or writer directory blocks progress without changing
/// the World epoch or silently accepting the new source.
pub(in super::super) fn validate_plan_inputs(
    request: &Request,
    plan: &ProtectedSignerHandoffPlanV1,
) -> Result<ValidatedHandoffInputs, String> {
    validate_persisted_plan(request, plan)?;
    if absolute_existing_path(&request.config)? != plan.predecessor_config_file
        || io::sha256(&plan.predecessor_config_file)? != plan.predecessor_config_digest
    {
        return Err(
            "FENCING_UNPROVEN: predecessor config changed after operation admission".into(),
        );
    }
    let successor_path = match request.authorization.as_ref() {
        Some(OperationAuthorizationV1::ProtectedSignerTransfer {
            formal_live_config_file,
            ..
        }) => absolute_existing_path(formal_live_config_file)?,
        _ => return Err("FENCING_UNPROVEN: protected transfer authorization missing".into()),
    };
    if successor_path != plan.successor_config_file
        || io::sha256(&successor_path)? != plan.successor_config_digest
    {
        return Err("FENCING_UNPROVEN: successor config changed after operation admission".into());
    }
    let predecessor = FormalLiveConfigV1::load(&plan.predecessor_config_file)?;
    let successor = FormalLiveConfigV1::load(&plan.successor_config_file)?;
    if input_bundle_digest(&plan.predecessor_config_file, &predecessor)?
        != plan.predecessor_input_bundle_digest
        || recovery_permission_digest(&predecessor)? != plan.predecessor_recovery_digest
        || input_bundle_digest(&plan.successor_config_file, &successor)?
            != plan.successor_input_bundle_digest
        || recovery_permission_digest(&successor)? != Some(plan.recovery_permission_digest.clone())
        || canonical_existing_path(&predecessor.config.writer_directory)?
            != plan.predecessor_writer_directory
        || canonical_existing_path(&successor.config.writer_directory)?
            != plan.successor_writer_directory
    {
        return Err("FENCING_UNPROVEN: formal trust, signer, recovery permission, or writer directory changed after admission".into());
    }
    validate_config_pair(
        request,
        &plan.predecessor_instance,
        &plan.target_signer_public_key,
        &predecessor,
        &successor,
    )?;
    Ok(ValidatedHandoffInputs {
        predecessor,
        successor,
    })
}

pub(in super::super) fn validate_persisted_plan(
    request: &Request,
    plan: &ProtectedSignerHandoffPlanV1,
) -> Result<(), String> {
    let (successor_config, signer, predecessor) = match request.authorization.as_ref() {
        Some(OperationAuthorizationV1::ProtectedSignerTransfer {
            formal_live_config_file,
            target_signer_public_key,
            expected_predecessor_instance: Some(predecessor),
        }) => (
            formal_live_config_file,
            target_signer_public_key,
            predecessor,
        ),
        _ => {
            return Err(
                "FENCING_UNPROVEN: stored request lacks exact protected transfer authorization"
                    .into(),
            );
        }
    };
    if plan.api_version != PLAN_API
        || plan.request_digest != io::digest(request)?
        || request.kind != Kind::ProtectedSignerMigration
        || request.managed_target.is_some()
        || request.migration.is_some()
        || request.expected_instance.is_some()
        || request.world_id != plan.predecessor_instance.world_id
        || request.chain_id != plan.predecessor_instance.chain_id
        || request.expected_generation != plan.predecessor_instance.authority_epoch
        || request.config != plan.predecessor_config_file
        || successor_config != &plan.successor_config_file
        || signer != &plan.target_signer_public_key
        || predecessor.as_ref() != &plan.predecessor_instance
        || plan.predecessor_instance.api_version != "oasis7.formal-runtime-owner/v1"
        || plan.predecessor_instance.operation_id.is_empty()
        || !is_owner_incarnation(&plan.predecessor_instance.incarnation)
        || !is_digest(&plan.predecessor_instance.request_digest)
        || plan.predecessor_instance.config_digest != request.expected_config_digest
        || plan.predecessor_instance.node_id.trim().is_empty()
        || !is_digest(&plan.predecessor_instance.authority_id)
        || plan.predecessor_instance.profile_version != 2
        || plan.predecessor_config_digest != request.expected_config_digest
        || !is_digest(&plan.predecessor_config_digest)
        || !is_digest(&plan.predecessor_input_bundle_digest)
        || !is_digest(&plan.successor_config_digest)
        || !is_digest(&plan.successor_input_bundle_digest)
        || !is_digest(&plan.recovery_permission_digest)
        || plan
            .predecessor_recovery_digest
            .as_ref()
            .is_some_and(|digest| !is_digest(digest))
        || !is_public_key(&plan.target_signer_public_key)
        || !plan.predecessor_config_file.is_absolute()
        || !plan.successor_config_file.is_absolute()
        || !plan.predecessor_writer_directory.is_absolute()
        || !plan.successor_writer_directory.is_absolute()
        || plan.predecessor_config_file == plan.successor_config_file
        || plan.predecessor_writer_directory == plan.successor_writer_directory
        || plan
            .predecessor_writer_directory
            .starts_with(&plan.successor_writer_directory)
        || plan
            .successor_writer_directory
            .starts_with(&plan.predecessor_writer_directory)
    {
        return Err(
            "FENCING_UNPROVEN: stored handoff plan does not bind the exact request and identities"
                .into(),
        );
    }
    Ok(())
}

pub(super) fn validate_config_pair(
    request: &Request,
    predecessor: &FormalRuntimeInstanceV1,
    target_signer: &str,
    old: &ValidatedFormalLiveConfigV1,
    new: &ValidatedFormalLiveConfigV1,
) -> Result<(), String> {
    let old_authority = old.active_authority();
    let new_authority = new.active_authority();
    let old_authority_id = old_authority
        .authority_id()
        .map_err(|error| error.to_string())?;
    let new_authority_id = new_authority
        .authority_id()
        .map_err(|error| error.to_string())?;
    let recovery = new
        .recovery
        .as_ref()
        .ok_or("FENCING_UNPROVEN: successor has no externally verified recovery permission")?;
    let recovery_predecessor = recovery.active_predecessor();
    if old.config.node_id != predecessor.node_id
        || old_authority_id != predecessor.authority_id
        || old_authority.definition().epoch != predecessor.authority_epoch
        || old_authority.definition().profile_version != 2
        || old_authority.definition().world.world_id != request.world_id
        || old_authority.definition().world.chain_id != request.chain_id
        || new.config.node_id != old.config.node_id
        || new_authority.definition().profile_version != 2
        || new_authority.definition().epoch <= old_authority.definition().epoch
        || new_authority.definition().world != old_authority.definition().world
        || new_authority_id == old_authority_id
        || new_authority.definition().writer_public_key != target_signer
        || recovery_predecessor
            .authority_id()
            .map_err(|error| error.to_string())?
            != old_authority_id
        || recovery_predecessor.definition() != old_authority.definition()
        || recovery.recovery().successor().definition() != new_authority.definition()
        || recovery.cut().record().world != old_authority.definition().world
        || recovery.cut().record().position != new.anchor.head().record().position
        || recovery.cut().head() != new.anchor.head().head()
    {
        return Err("FENCING_UNPROVEN: predecessor, successor authority, recovery cut, or requested signer differs".into());
    }
    Ok(())
}

pub(super) fn is_public_key(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(super) fn is_owner_incarnation(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(super) fn input_bundle_digest(
    config_file: &Path,
    validated: &ValidatedFormalLiveConfigV1,
) -> Result<String, String> {
    let mut inputs = vec![
        ("formal_config", io::sha256(config_file)?),
        (
            "node_keypair",
            io::sha256(
                &validated
                    .config
                    .node_keypair_directory
                    .join(crate::node_keypair_config::PROVISIONED_NODE_KEYPAIR_FILE),
            )?,
        ),
        ("writer_key", io::sha256(&validated.config.writer_key_file)?),
        (
            "external_formal_read_trust",
            io::sha256(&validated.config.formal_read_trust_file)?,
        ),
    ];
    if let Some(path) = validated.config.approved_initial_file.as_deref() {
        inputs.push(("approved_initial", io::sha256(path)?));
    }
    if let Some(path) = validated.config.recovery_permission_file.as_deref() {
        inputs.push(("recovery_permission", io::sha256(path)?));
    }
    if let Some(path) = validated.config.recovery_issuer_minimum_file.as_deref() {
        inputs.push(("recovery_issuer_minimum", io::sha256(path)?));
    }
    inputs.sort_by_key(|(name, _)| *name);
    io::digest(&("oasis7.formal-handoff-inputs/v1", inputs))
}

pub(super) fn recovery_permission_digest(
    validated: &ValidatedFormalLiveConfigV1,
) -> Result<Option<String>, String> {
    let Some(recovery) = validated.recovery.as_ref() else {
        return Ok(None);
    };
    Ok(Some(digest_verified_recovery(recovery, validated)?))
}

pub(super) fn digest_verified_recovery(
    recovery: &VerifiedRecoveryBootstrapV1,
    validated: &ValidatedFormalLiveConfigV1,
) -> Result<String, String> {
    io::digest(&(
        "oasis7.formal-handoff-recovery/v1",
        &validated.trust.checkpoint_digest,
        validated.anchor.checkpoint(),
        recovery.permission_evidence(),
        recovery.external_issuer_minimum(),
        recovery.cut().record(),
        recovery.cut().finalizing_authority_id(),
        recovery.active_predecessor().definition(),
        recovery.recovery().successor().definition(),
    ))
}

/// Structural store validation. It does not treat a persisted receipt as
/// fresh protocol evidence; only `resume` can create it after native restores.
pub(in super::super) fn validate_persisted_record(record: &Record) -> Result<(), String> {
    if record.request.kind != Kind::ProtectedSignerMigration {
        if record.protected_handoff_plan.is_some() || record.formal_handoff.is_some() {
            return Err("non-handoff operation contains protected handoff material".into());
        }
        return Ok(());
    }
    let plan = record
        .protected_handoff_plan
        .as_ref()
        .ok_or("protected handoff record omits its immutable admission plan")?;
    validate_persisted_plan(&record.request, plan)?;
    if !record.results.is_empty()
        || !record.remote_results.is_empty()
        || record.migration_receipt.is_some()
        || record.migration_capacity_plan.is_some()
        || !record.action_attempts.is_empty()
        || record.recovered
    {
        return Err(
            "protected handoff contains unrelated local, remote, or migration evidence".into(),
        );
    }
    let state_stage_valid = matches!(
        (
            record.state.as_str(),
            record.stage.as_str(),
            record.dispatched,
            record.formal_handoff.is_some(),
        ),
        ("queued", "prepared", false, false)
            | ("blocked", "prepared", false, false)
            | ("cancelled", "prepared_cancelled", false, false)
            | (
                "running" | "reconciling",
                "predecessor_stopping",
                true,
                false
            )
            | (
                "running" | "reconciling",
                "successor_preflight",
                true,
                false
            )
            | ("running" | "reconciling", "successor_starting", true, false)
            | ("running" | "reconciling", "successor_running", true, false)
            | (
                "succeeded",
                "successor_qualified_readback_verified",
                true,
                true
            )
    );
    if !state_stage_valid {
        return Err("protected handoff state/stage does not match its durable transition".into());
    }
    if (record.state == "queued" && record.cancel_requested)
        || (record.state == "cancelled" && !record.cancel_requested)
    {
        return Err("protected handoff cancellation flag differs from its state".into());
    }
    match (
        &record.formal_handoff,
        record.state.as_str(),
        record.stage.as_str(),
    ) {
        (None, "succeeded", _) | (Some(_), _, _) => {
            let receipt = record
                .formal_handoff
                .as_ref()
                .ok_or("successful handoff has no verified receipt")?;
            let (successor_config, signer, _) = match record.request.authorization.as_ref() {
                Some(OperationAuthorizationV1::ProtectedSignerTransfer {
                    formal_live_config_file,
                    target_signer_public_key,
                    expected_predecessor_instance: Some(_),
                }) => (formal_live_config_file, target_signer_public_key, ()),
                _ => {
                    return Err(
                        "protected handoff receipt has no exact request authorization".into(),
                    );
                }
            };
            if record.state != "succeeded"
                || record.stage != "successor_qualified_readback_verified"
                || !record.dispatched
                || receipt.api_version != RECEIPT_API
                || receipt.operation_id != record.request.operation_id
                || receipt.request_digest != record.request_digest
                || receipt.predecessor_instance != plan.predecessor_instance
                || !receipt.predecessor_stopped
                || receipt.successor_instance.operation_id != record.request.operation_id
                || receipt.successor_instance.request_digest != record.request_digest
                || receipt.successor_instance.api_version != "oasis7.formal-runtime-owner/v1"
                || !is_owner_incarnation(&receipt.successor_instance.incarnation)
                || receipt.successor_instance.config_digest != plan.successor_config_digest
                || receipt.successor_instance.node_id != plan.predecessor_instance.node_id
                || receipt.successor_instance.world_id != record.request.world_id
                || receipt.successor_instance.chain_id != record.request.chain_id
                || receipt.successor_instance.authority_epoch
                    <= plan.predecessor_instance.authority_epoch
                || receipt.successor_instance.profile_version != 2
                || !is_digest(&receipt.successor_instance.authority_id)
                || receipt.active_authority_id != receipt.successor_instance.authority_id
                || !is_digest(&receipt.active_authority_id)
                || receipt.active_authority_epoch != receipt.successor_instance.authority_epoch
                || receipt.profile_version != 2
                || receipt.qualified_position < plan.recovery_cut_position
                || !is_digest(&receipt.qualified_record_id)
                || !is_digest(&receipt.after_state_root)
                || !is_digest(&receipt.primary_checkpoint_digest)
                || !is_digest(&receipt.replica_checkpoint_digest)
                || !is_digest(&receipt.qualified_evidence_digest)
                || receipt.recovery_permission_digest != plan.recovery_permission_digest
                || receipt.recovery_permission_digest.is_empty()
                || successor_config != &plan.successor_config_file
                || signer != &plan.target_signer_public_key
            {
                return Err("protected handoff receipt differs from the exact admitted request or verified readback".into());
            }
        }
        (None, _, _) => {}
    }
    Ok(())
}

pub(super) fn absolute_existing_path(path: &Path) -> Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err("formal handoff requires absolute config paths".into());
    }
    let absolute = path.to_path_buf();
    io::reject_symlinks(&absolute)?;
    if !absolute.is_file() {
        return Err(format!(
            "formal handoff config is not a regular file: {}",
            absolute.display()
        ));
    }
    crate::controlled_live_config::require_private_owned(&absolute, false)?;
    Ok(absolute)
}

pub(super) fn canonical_existing_path(path: &Path) -> Result<PathBuf, String> {
    io::reject_symlinks(path)?;
    std::fs::canonicalize(path).map_err(|error| error.to_string())
}

pub(super) fn is_digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}
