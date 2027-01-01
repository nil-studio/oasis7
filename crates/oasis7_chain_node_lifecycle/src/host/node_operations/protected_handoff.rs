//! Exact, proof-backed handoff between formal runtime owner processes.
//!
//! The operation record binds both config bundles before dispatch. Resume is
//! query-first and each irreversible transition is persisted before it runs.
//! Local owner state is used only to control exact processes; completion also
//! requires independently restoring both signed formal endpoints.
use super::super::{
    formal_live_config::{FormalLiveConfigV1, ValidatedFormalLiveConfigV1},
    formal_live_runtime::{self, FormalRuntimeInstanceV1, FormalRuntimeOwnerSnapshotV1},
    node_lifecycle::local_io as io,
};
use super::model::{Kind, OperationAuthorizationV1, Record, Request};
use oasis7_distfs::controlled_authority::{
    formal::transport::RemoteFormalEndpoint, replicated_protocol::EndpointRole,
};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, time::Duration};

const PLAN_API: &str = "oasis7.protected-signer-handoff-plan/v1";
const RECEIPT_API: &str = "oasis7.protected-signer-handoff-receipt/v1";

#[path = "protected_handoff_readback.rs"]
mod readback;

#[path = "protected_handoff_validation.rs"]
mod validation;
use super::super::formal_live_runtime::bounded_reason;
use validation::*;
pub(super) use validation::{validate_persisted_record, validate_plan_inputs};
/// Non-secret, immutable admission facts. Secret bytes stay in the private
/// source files and are re-read only through the hardened formal config loader.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ProtectedSignerHandoffPlanV1 {
    pub api_version: String,
    pub request_digest: String,
    pub predecessor_config_file: PathBuf,
    pub predecessor_config_digest: String,
    pub predecessor_input_bundle_digest: String,
    pub predecessor_recovery_digest: Option<String>,
    pub predecessor_writer_directory: PathBuf,
    pub predecessor_instance: FormalRuntimeInstanceV1,
    pub successor_config_file: PathBuf,
    pub successor_config_digest: String,
    pub successor_input_bundle_digest: String,
    pub recovery_permission_digest: String,
    pub recovery_cut_position: u64,
    pub successor_writer_directory: PathBuf,
    pub target_signer_public_key: String,
}

pub(super) struct ValidatedHandoffInputs {
    predecessor: ValidatedFormalLiveConfigV1,
    successor: ValidatedFormalLiveConfigV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FormalHandoffReadbackV1 {
    pub active_authority_id: String,
    pub active_authority_epoch: u64,
    pub profile_version: u32,
    pub qualified_position: u64,
    pub qualified_record_id: String,
    pub after_state_root: String,
    pub primary_checkpoint_digest: String,
    pub replica_checkpoint_digest: String,
    pub qualified_evidence_digest: String,
    pub recovery_permission_digest: String,
}

/// Plan is produced once, during admission, and persisted before any process
/// action. The predecessor must be the exact currently-ready owner instance.
pub(super) fn prepare_plan(request: &Request) -> Result<ProtectedSignerHandoffPlanV1, String> {
    let (successor_config, target_signer, predecessor) = match request.authorization.as_ref() {
        Some(OperationAuthorizationV1::ProtectedSignerTransfer {
            formal_live_config_file,
            target_signer_public_key,
            expected_predecessor_instance: Some(predecessor),
        }) => (
            formal_live_config_file,
            target_signer_public_key,
            predecessor,
        ),
        Some(OperationAuthorizationV1::ProtectedSignerTransfer {
            expected_predecessor_instance: None,
            ..
        }) => return Err("FENCING_UNPROVEN: exact predecessor owner instance is required".into()),
        _ => {
            return Err(
                "FENCING_UNPROVEN: typed protected signer transfer authorization required".into(),
            );
        }
    };
    if request.kind != Kind::ProtectedSignerMigration
        || request.managed_target.is_some()
        || request.migration.is_some()
        || request.expected_instance.is_some()
        || request.expected_generation != predecessor.authority_epoch
        || request.expected_config_digest != predecessor.config_digest
        || predecessor.profile_version != 2
        || predecessor.node_id.trim().is_empty()
        || !is_digest(&predecessor.config_digest)
    {
        return Err(
            "FENCING_UNPROVEN: request does not bind an exact profile-2 predecessor".into(),
        );
    }

    let predecessor_config_file = absolute_existing_path(&request.config)?;
    let successor_config_file = absolute_existing_path(successor_config)?;
    let predecessor_real_path =
        std::fs::canonicalize(&predecessor_config_file).map_err(|error| error.to_string())?;
    let successor_real_path =
        std::fs::canonicalize(&successor_config_file).map_err(|error| error.to_string())?;
    if predecessor_real_path == successor_real_path {
        return Err(
            "FENCING_UNPROVEN: predecessor and successor formal configs must be distinct".into(),
        );
    }
    let predecessor_config_digest = io::sha256(&predecessor_config_file)?;
    if predecessor_config_digest != predecessor.config_digest
        || predecessor_config_digest != request.expected_config_digest
    {
        return Err(
            "FENCING_UNPROVEN: predecessor formal config differs from exact owner identity".into(),
        );
    }
    let predecessor_inputs = FormalLiveConfigV1::load(&predecessor_config_file)?;
    let successor_inputs = FormalLiveConfigV1::load(&successor_config_file)?;
    validate_config_pair(
        request,
        predecessor,
        target_signer,
        &predecessor_inputs,
        &successor_inputs,
    )?;

    let predecessor_writer_directory =
        canonical_existing_path(&predecessor_inputs.config.writer_directory)?;
    let successor_writer_directory =
        canonical_existing_path(&successor_inputs.config.writer_directory)?;
    if predecessor_writer_directory == successor_writer_directory
        || predecessor_writer_directory.starts_with(&successor_writer_directory)
        || successor_writer_directory.starts_with(&predecessor_writer_directory)
    {
        return Err("FENCING_UNPROVEN: predecessor and successor need separate non-nested private writer directories".into());
    }

    let predecessor_input_bundle_digest =
        input_bundle_digest(&predecessor_config_file, &predecessor_inputs)?;
    let successor_config_digest = io::sha256(&successor_config_file)?;
    let successor_input_bundle_digest =
        input_bundle_digest(&successor_config_file, &successor_inputs)?;

    let plan = ProtectedSignerHandoffPlanV1 {
        api_version: PLAN_API.into(),
        request_digest: io::digest(request)?,
        predecessor_config_file,
        predecessor_config_digest,
        predecessor_input_bundle_digest,
        predecessor_recovery_digest: recovery_permission_digest(&predecessor_inputs)?,
        predecessor_writer_directory,
        predecessor_instance: predecessor.as_ref().clone(),
        successor_config_file,
        successor_config_digest,
        successor_input_bundle_digest,
        recovery_permission_digest: recovery_permission_digest(&successor_inputs)?
            .ok_or("FENCING_UNPROVEN: successor has no verified recovery permission")?,
        recovery_cut_position: successor_inputs
            .recovery
            .as_ref()
            .ok_or("FENCING_UNPROVEN: successor has no verified recovery permission")?
            .cut()
            .record()
            .position,
        successor_writer_directory,
        target_signer_public_key: target_signer.clone(),
    };

    // Validate both externally pinned endpoints before stopping the current
    // owner. This is a read-only proof check; it makes an invalid successor
    // configuration fail before any local lifecycle transition.
    restore_successor_endpoints(&successor_inputs, &plan.recovery_permission_digest)?;
    let owner = query_predecessor(&plan)?;
    if owner.state != "ready" {
        return Err(format!(
            "FENCING_UNPROVEN: exact predecessor owner is not ready ({})",
            owner.state
        ));
    }
    Ok(plan)
}

fn query_predecessor(
    plan: &ProtectedSignerHandoffPlanV1,
) -> Result<FormalRuntimeOwnerSnapshotV1, String> {
    let instance = &plan.predecessor_instance;
    let snapshot = formal_live_runtime::query_operation_owner(
        &plan.predecessor_config_file,
        &instance.operation_id,
        &instance.request_digest,
        &instance.config_digest,
        Some(&instance.incarnation),
    )?
    .ok_or("FENCING_UNPROVEN: exact predecessor owner receipt is absent")?;
    if snapshot.instance != *instance {
        return Err(
            "FENCING_UNPROVEN: predecessor owner response differs from exact admitted instance"
                .into(),
        );
    }
    Ok(snapshot)
}

fn query_successor(
    plan: &ProtectedSignerHandoffPlanV1,
    request: &Request,
) -> Result<Option<FormalRuntimeOwnerSnapshotV1>, String> {
    formal_live_runtime::query_operation_owner(
        &plan.successor_config_file,
        &request.operation_id,
        &plan.request_digest,
        &plan.successor_config_digest,
        None,
    )
}

/// Query first; stop only the exact admitted incarnation. A lost stop reply is
/// resolved by its durable owner state and never by process id or socket deletion.
fn stop_predecessor(
    plan: &ProtectedSignerHandoffPlanV1,
    timeout: Duration,
) -> Result<FormalRuntimeOwnerSnapshotV1, String> {
    let before = query_predecessor(plan)?;
    if before.state == "stopped" {
        return Ok(before);
    }
    if before.state != "ready" {
        return Err(format!(
            "ORIGINAL_OUTCOME_UNKNOWN: predecessor owner state is {}",
            before.state
        ));
    }
    let _ = formal_live_runtime::stop_operation_owner(
        &plan.predecessor_config_file,
        &plan.predecessor_instance,
        timeout.min(Duration::from_secs(60)),
    );
    let after = query_predecessor(plan)?;
    if after.state != "stopped" {
        return Err(format!(
            "ORIGINAL_OUTCOME_UNKNOWN: predecessor stop readback is {}",
            after.state
        ));
    }
    Ok(after)
}

fn launch_successor(
    plan: &ProtectedSignerHandoffPlanV1,
    request: &Request,
    timeout: Duration,
) -> Result<FormalRuntimeOwnerSnapshotV1, String> {
    let _ = formal_live_runtime::launch_operation_owner(
        &plan.successor_config_file,
        &request.operation_id,
        &plan.request_digest,
        &plan.successor_config_digest,
        timeout.min(Duration::from_secs(60)),
    );
    let snapshot = query_successor(plan, request)?
        .ok_or("ORIGINAL_OUTCOME_UNKNOWN: successor owner record is absent after launch attempt")?;
    if snapshot.state != "ready" {
        return Err(format!(
            "ORIGINAL_OUTCOME_UNKNOWN: successor owner readback is {}",
            snapshot.state
        ));
    }
    Ok(snapshot)
}

/// Independently restores both signed successor endpoints after process start.
/// The receipt is constructed only from typed native restore tokens, never from
/// process-owner status.
fn verify_successor_readback(
    request: &Request,
    validated: &ValidatedFormalLiveConfigV1,
    plan: &ProtectedSignerHandoffPlanV1,
    owner: &FormalRuntimeOwnerSnapshotV1,
) -> Result<FormalHandoffReadbackV1, String> {
    let authority = validated.active_authority().clone();
    let authority_id = authority
        .authority_id()
        .map_err(|error| error.to_string())?;
    if owner.state != "ready"
        || owner.instance.operation_id != request.operation_id
        || owner.instance.request_digest != plan.request_digest
        || owner.instance.config_digest != plan.successor_config_digest
        || owner.instance.node_id != validated.config.node_id
        || owner.instance.world_id != authority.definition().world.world_id
        || owner.instance.chain_id != authority.definition().world.chain_id
        || owner.instance.authority_id != authority_id
        || owner.instance.authority_epoch != authority.definition().epoch
        || owner.instance.profile_version != 2
    {
        return Err("FENCING_UNPROVEN: successor runtime owner does not match the validated recovery authority".into());
    }
    readback::verify_successor_published_cut(
        validated,
        &plan.recovery_permission_digest,
        &plan.predecessor_writer_directory,
    )
}

fn restore_successor_endpoints(
    validated: &ValidatedFormalLiveConfigV1,
    expected_recovery_permission_digest: &str,
) -> Result<FormalHandoffReadbackV1, String> {
    let recovery = validated
        .recovery
        .as_ref()
        .ok_or("FENCING_UNPROVEN: successor recovery permission disappeared")?;
    let authority = validated.active_authority().clone();
    let authority_id = authority
        .authority_id()
        .map_err(|error| error.to_string())?;
    let minimum = validated.anchor.head().head().clone();
    let endpoint = |address, role| {
        RemoteFormalEndpoint::new(
            address,
            validated.timeout,
            authority.clone(),
            role,
            validated.writer_key.clone(),
            minimum.clone(),
        )
        .map_err(|error| format!("successor formal {role:?} endpoint: {error}"))
    };
    let primary = endpoint(validated.config.primary, EndpointRole::Primary)?
        .restore_native_current(
            recovery.original_authority(),
            Some(recovery.recovery()),
            Some(recovery.cut()),
        )
        .map_err(|error| format!("successor primary native restore: {error}"))?;
    let replica = endpoint(validated.config.replica, EndpointRole::Replica)?
        .restore_native_current(
            recovery.original_authority(),
            Some(recovery.recovery()),
            Some(recovery.cut()),
        )
        .map_err(|error| format!("successor replica native restore: {error}"))?;
    let primary_commit = primary.commit();
    let replica_commit = replica.commit();
    let primary_head = primary_commit.head();
    let replica_head = replica_commit.head();
    if primary
        .active_authority()
        .authority_id()
        .map_err(|error| error.to_string())?
        != authority_id
        || replica
            .active_authority()
            .authority_id()
            .map_err(|error| error.to_string())?
            != authority_id
        || primary.minimum() != &minimum
        || replica.minimum() != &minimum
        || primary_head != replica_head
        || primary_commit.record() != replica_commit.record()
        || primary_commit.finalizing_authority_id() != replica_commit.finalizing_authority_id()
        || primary.candidate() != replica.candidate()
        || primary.proof() != replica.proof()
        || primary.pending() != replica.pending()
        || !primary.checkpoint().head.qualified
        || !replica.checkpoint().head.qualified
        || primary.checkpoint().head.position != primary_head.position
        || replica.checkpoint().head.position != replica_head.position
        || primary.checkpoint().head.decision_hash != primary_head.record_id
        || replica.checkpoint().head.decision_hash != replica_head.record_id
        || primary_head.position < recovery.cut().record().position
    {
        return Err("FENCING_UNPROVEN: independently restored successor endpoints differ or lack a qualified head".into());
    }
    let record = primary_commit.record();
    if record.world != authority.definition().world
        || record.position != primary_head.position
        || record.record_id().map_err(|error| error.to_string())? != primary_head.record_id
        || record.after_state_root.is_empty()
    {
        return Err("FENCING_UNPROVEN: successor qualified record identity is incomplete".into());
    }
    let primary_checkpoint_digest = io::digest(primary.checkpoint())?;
    let replica_checkpoint_digest = io::digest(replica.checkpoint())?;
    let qualified_evidence_digest = io::digest(&(
        record,
        primary.candidate(),
        primary.proof(),
        primary_commit.finalizing_authority_id(),
        &primary_head,
        &primary_checkpoint_digest,
        &replica_checkpoint_digest,
    ))?;
    let recovery_permission_digest = recovery_permission_digest(validated)?
        .ok_or("FENCING_UNPROVEN: successor recovery permission is absent")?;
    if recovery_permission_digest != expected_recovery_permission_digest {
        return Err(
            "FENCING_UNPROVEN: successor recovery permission differs from admission".into(),
        );
    }
    Ok(FormalHandoffReadbackV1 {
        active_authority_id: authority_id,
        active_authority_epoch: authority.definition().epoch,
        profile_version: authority.definition().profile_version,
        qualified_position: primary_head.position,
        qualified_record_id: primary_head.record_id,
        after_state_root: record.after_state_root.clone(),
        primary_checkpoint_digest,
        replica_checkpoint_digest,
        qualified_evidence_digest,
        recovery_permission_digest,
    })
}

/// Executes one query-first reconciliation pass. The caller persists the
/// admission plan before calling this function; each process effect is then
/// preceded by a durable stage update. Resume after dispatch never relaunches
/// an owner when its immutable receipt is absent or ambiguous.
pub(super) fn resume(
    store: &mut super::store::Store,
    id: &str,
    expected_revision: u64,
) -> Result<Record, String> {
    let mut record = store.get(id)?;
    if record.revision != expected_revision {
        return Err("operation CAS revision changed".into());
    }
    if record.terminal() {
        return Ok(record);
    }
    if record.request.kind != Kind::ProtectedSignerMigration {
        return Err("protected handoff executor received a different operation kind".into());
    }
    let Some(plan) = record.protected_handoff_plan.clone() else {
        return Err(
            "ORIGINAL_OUTCOME_UNKNOWN: protected handoff has no immutable admission plan".into(),
        );
    };
    if let Err(error) = validate_plan_inputs(&record.request, &plan) {
        record.state = if record.dispatched {
            "reconciling"
        } else {
            "blocked"
        }
        .into();
        record.blocker = Some(bounded_reason(&error));
        return persist(store, record);
    }
    if record.stage == "prepared" {
        record.state = "running".into();
        record.stage = "predecessor_stopping".into();
        record.dispatched = true;
        record.blocker = None;
        record = persist(store, record)?;
    }
    let inputs = validate_plan_inputs(&record.request, &plan)?;
    let timeout = inputs.predecessor.timeout.min(inputs.successor.timeout);
    if record.stage == "predecessor_stopping" {
        match stop_predecessor(&plan, timeout) {
            Ok(_) => {
                record.state = "running".into();
                record.stage = "successor_preflight".into();
                record.blocker = None;
                record = persist(store, record)?;
            }
            Err(error) => return persist_unknown(store, record, error),
        }
    }
    if record.stage == "successor_preflight" {
        match query_predecessor(&plan) {
            Ok(snapshot) if snapshot.state == "stopped" => {}
            Ok(snapshot) => {
                return persist_unknown(
                    store,
                    record,
                    format!(
                        "FENCING_UNPROVEN: predecessor stop readback is {}",
                        snapshot.state
                    ),
                );
            }
            Err(error) => return persist_unknown(store, record, error),
        }
        if let Err(error) =
            restore_successor_endpoints(&inputs.successor, &plan.recovery_permission_digest)
        {
            return persist_unknown(store, record, error);
        }
        match query_successor(&plan, &record.request) {
            Ok(Some(snapshot)) if snapshot.state == "ready" => {
                if !successor_owner_matches(&snapshot, &record.request, &plan, &inputs.successor)? {
                    return persist_unknown(
                        store,
                        record,
                        "FENCING_UNPROVEN: existing successor owner differs from the exact request"
                            .into(),
                    );
                }
                record.state = "running".into();
                record.stage = "successor_running".into();
                record.blocker = None;
                record = persist(store, record)?;
            }
            Ok(Some(snapshot)) => {
                return persist_unknown(
                    store,
                    record,
                    format!(
                        "ORIGINAL_OUTCOME_UNKNOWN: exact successor owner state is {}",
                        snapshot.state
                    ),
                );
            }
            Ok(None) => {
                record.state = "running".into();
                record.stage = "successor_starting".into();
                record.dispatched = true;
                record.blocker = None;
                record = persist(store, record)?;
                match launch_successor(&plan, &record.request, timeout) {
                    Ok(snapshot)
                        if successor_owner_matches(
                            &snapshot,
                            &record.request,
                            &plan,
                            &inputs.successor,
                        )? =>
                    {
                        record.stage = "successor_running".into();
                        record.blocker = None;
                        record = persist(store, record)?;
                    }
                    Ok(_) => {
                        return persist_unknown(
                            store,
                            record,
                            "FENCING_UNPROVEN: successor owner identity differs after launch"
                                .into(),
                        );
                    }
                    Err(error) => return persist_unknown(store, record, error),
                }
            }
            Err(error) => return persist_unknown(store, record, error),
        }
    } else if record.stage == "successor_starting" {
        match query_successor(&plan, &record.request) {
            Ok(Some(snapshot)) if snapshot.state == "ready" => {
                if !successor_owner_matches(&snapshot, &record.request, &plan, &inputs.successor)? {
                    return persist_unknown(store, record, "FENCING_UNPROVEN: successor owner identity differs from admission".into());
                }
                record.state = "running".into();
                record.stage = "successor_running".into();
                record.blocker = None;
                record = persist(store, record)?;
            }
            Ok(Some(snapshot)) => {
                return persist_unknown(
                    store,
                    record,
                    format!("ORIGINAL_OUTCOME_UNKNOWN: successor owner state is {}", snapshot.state),
                )
            }
            Ok(None) => {
                return persist_unknown(store, record, "ORIGINAL_OUTCOME_UNKNOWN: successor launch was durably dispatched but no immutable owner receipt exists; query only".into())
            }
            Err(error) => return persist_unknown(store, record, error),
        }
    }
    if record.stage != "successor_running" {
        return persist_unknown(
            store,
            record,
            "ORIGINAL_OUTCOME_UNKNOWN: unsupported protected handoff stage; query only".into(),
        );
    }
    let owner = match query_successor(&plan, &record.request) {
        Ok(Some(snapshot)) => snapshot,
        Ok(None) => {
            return persist_unknown(
                store,
                record,
                "ORIGINAL_OUTCOME_UNKNOWN: successor owner receipt disappeared; query only".into(),
            );
        }
        Err(error) => return persist_unknown(store, record, error),
    };
    if !successor_owner_matches(&owner, &record.request, &plan, &inputs.successor)? {
        return persist_unknown(
            store,
            record,
            "FENCING_UNPROVEN: successor owner identity changed before formal readback".into(),
        );
    }
    let readback =
        match verify_successor_readback(&record.request, &inputs.successor, &plan, &owner) {
            Ok(readback) => readback,
            Err(error) => return persist_unknown(store, record, error),
        };
    let stopped = match query_predecessor(&plan) {
        Ok(snapshot) if snapshot.state == "stopped" => snapshot,
        Ok(snapshot) => {
            return persist_unknown(
                store,
                record,
                format!(
                    "FENCING_UNPROVEN: predecessor is not confirmed stopped ({})",
                    snapshot.state
                ),
            );
        }
        Err(error) => return persist_unknown(store, record, error),
    };
    let _ = stopped;
    record.formal_handoff = Some(build_receipt(&record, &plan, &owner, &readback)?);
    record.state = "succeeded".into();
    record.stage = "successor_qualified_readback_verified".into();
    record.blocker = None;
    persist(store, record)
}

pub(super) fn cancel(
    store: &mut super::store::Store,
    id: &str,
    expected_revision: u64,
) -> Result<Record, String> {
    let mut record = store.get(id)?;
    if record.revision != expected_revision {
        return Err("operation CAS revision changed".into());
    }
    if record.terminal() {
        return Ok(record);
    }
    record.cancel_requested = true;
    if record.dispatched {
        record.state = "reconciling".into();
        record.blocker = Some("CANCELLATION_AFTER_DISPATCH: protected handoff cannot be rolled back; resume queries the exact predecessor and successor owners".into());
    } else {
        record.state = "cancelled".into();
        record.stage = "prepared_cancelled".into();
        record.blocker = None;
    }
    persist(store, record)
}

fn successor_owner_matches(
    snapshot: &FormalRuntimeOwnerSnapshotV1,
    request: &Request,
    plan: &ProtectedSignerHandoffPlanV1,
    validated: &ValidatedFormalLiveConfigV1,
) -> Result<bool, String> {
    let authority = validated.active_authority();
    Ok(snapshot.state == "ready"
        && snapshot.api_version == "oasis7.formal-runtime-owner/v1"
        && snapshot.instance.api_version == "oasis7.formal-runtime-owner/v1"
        && snapshot.instance.operation_id == request.operation_id
        && snapshot.instance.request_digest == plan.request_digest
        && snapshot.instance.config_digest == plan.successor_config_digest
        && snapshot.instance.node_id == validated.config.node_id
        && snapshot.instance.world_id == request.world_id
        && snapshot.instance.chain_id == request.chain_id
        && snapshot.instance.authority_id
            == authority
                .authority_id()
                .map_err(|error| error.to_string())?
        && snapshot.instance.authority_epoch == authority.definition().epoch
        && is_owner_incarnation(&snapshot.instance.incarnation)
        && snapshot.instance.profile_version == 2)
}

fn build_receipt(
    record: &Record,
    plan: &ProtectedSignerHandoffPlanV1,
    successor: &FormalRuntimeOwnerSnapshotV1,
    readback: &FormalHandoffReadbackV1,
) -> Result<super::model::ProtectedSignerHandoffReceiptV1, String> {
    let predecessor = query_predecessor(plan)?;
    if predecessor.state != "stopped"
        || successor.state != "ready"
        || successor.instance.operation_id != record.request.operation_id
        || successor.instance.request_digest != record.request_digest
        || successor.instance.config_digest != plan.successor_config_digest
        || readback.profile_version != 2
        || readback.active_authority_id != successor.instance.authority_id
        || readback.active_authority_epoch != successor.instance.authority_epoch
        || readback.recovery_permission_digest != plan.recovery_permission_digest
        || !is_digest(&readback.primary_checkpoint_digest)
        || !is_digest(&readback.replica_checkpoint_digest)
        || !is_digest(&readback.qualified_evidence_digest)
    {
        return Err("FENCING_UNPROVEN: final protected handoff readback does not match exact owner receipts".into());
    }
    Ok(super::model::ProtectedSignerHandoffReceiptV1 {
        api_version: RECEIPT_API.into(),
        operation_id: record.request.operation_id.clone(),
        request_digest: record.request_digest.clone(),
        predecessor_instance: plan.predecessor_instance.clone(),
        successor_instance: successor.instance.clone(),
        predecessor_stopped: true,
        active_authority_id: readback.active_authority_id.clone(),
        active_authority_epoch: readback.active_authority_epoch,
        profile_version: readback.profile_version,
        qualified_position: readback.qualified_position,
        qualified_record_id: readback.qualified_record_id.clone(),
        after_state_root: readback.after_state_root.clone(),
        primary_checkpoint_digest: readback.primary_checkpoint_digest.clone(),
        replica_checkpoint_digest: readback.replica_checkpoint_digest.clone(),
        qualified_evidence_digest: readback.qualified_evidence_digest.clone(),
        recovery_permission_digest: readback.recovery_permission_digest.clone(),
    })
}

fn persist_unknown(
    store: &mut super::store::Store,
    mut record: Record,
    reason: String,
) -> Result<Record, String> {
    record.state = if record.dispatched {
        "reconciling"
    } else {
        "blocked"
    }
    .into();
    record.blocker = Some(bounded_reason(&reason));
    persist(store, record)
}

fn persist(store: &mut super::store::Store, record: Record) -> Result<Record, String> {
    let revision = record.revision;
    store.cas(record, revision)
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "protected_handoff_tests.rs"]
mod tests;
