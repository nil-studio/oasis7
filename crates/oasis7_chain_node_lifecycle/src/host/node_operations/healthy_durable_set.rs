//! Operating-domain coordination for healthy replica replacement.
//! Local progress is a retry cursor; only opaque dual native verification can
//! authorize activation or completion.
use super::super::{formal_live_runtime::FormalRuntimeInstanceV1, node_lifecycle::local_io as io};
use oasis7_distfs::controlled_authority::formal::{
    EndpointSignerBindingV1, SignedNormalDurableSetTransitionV1,
};
use serde::{Deserialize, Serialize};
use std::{net::SocketAddr, path::PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct HealthyDurableSetAuthorizationV1 {
    pub expected_owner: FormalRuntimeInstanceV1,
    pub successor_runtime_config_file: PathBuf,
    pub successor_replica: EndpointSignerBindingV1,
    pub primary_management: SocketAddr,
    pub replica_management: SocketAddr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum HealthyStageV1 {
    Prepared,
    PreparingArm,
    WaitingQualifiedBoundary,
    StoppingOldOwner,
    SealingOldPair,
    WaitingExternalCandidates,
    InstallingCandidates,
    ActivatingCandidates,
    WaitingFreshNormalBoundary,
    PublishingMarker,
    ReopeningOriginalC0,
    WaitingFirstNormalQualified,
    Completed,
    Cancelled,
}
impl HealthyStageV1 {
    pub(super) fn cancellation_allowed(self) -> bool {
        self == Self::Prepared
    }
    pub(super) fn ordinal(self) -> u8 {
        match self {
            Self::Prepared => 0,
            Self::PreparingArm => 1,
            Self::WaitingQualifiedBoundary => 2,
            Self::StoppingOldOwner => 3,
            Self::SealingOldPair => 4,
            Self::WaitingExternalCandidates => 5,
            Self::InstallingCandidates => 6,
            Self::ActivatingCandidates => 7,
            Self::WaitingFreshNormalBoundary => 8,
            Self::PublishingMarker => 9,
            Self::ReopeningOriginalC0 => 10,
            Self::WaitingFirstNormalQualified => 11,
            Self::Completed => 12,
            Self::Cancelled => 13,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct HealthyDurableSetPlanV1 {
    pub api_version: String,
    pub request_digest: String,
    pub core_operation_id: String,
    pub predecessor_config_file: PathBuf,
    pub predecessor_config_digest: String,
    pub successor_config_digest: String,
    pub writer_directory: PathBuf,
    pub authority_context_digest: String,
    pub external_initial_pin_digest: String,
    pub external_read_trust_digest: String,
    pub authorization: HealthyDurableSetAuthorizationV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct HealthyDurableSetProgressV1 {
    pub api_version: String,
    pub plan_digest: String,
    pub stage: HealthyStageV1,
    pub transition: Option<SignedNormalDurableSetTransitionV1>,
    pub activation_step:
        Option<oasis7_world_service::formal_read::FormalNormalDurableSetReadStepV1>,
    pub successor_owner: Option<FormalRuntimeInstanceV1>,
    pub blocker: Option<String>,
    pub boundary_record_id: Option<String>,
    pub old_seals:
        [Option<oasis7_distfs::controlled_authority::formal::fencing::EpochSealReceiptV1>; 2],
    pub installs:
        [Option<oasis7_distfs::controlled_authority::formal::DurableSetInstallReceiptV1>; 2],
    pub normal_readback: Option<HealthyNormalReadbackV1>,
}
impl HealthyDurableSetProgressV1 {
    pub(super) fn new(plan: &HealthyDurableSetPlanV1) -> Result<Self, String> {
        Ok(Self {
            api_version: "oasis7.healthy-durable-set-progress/v1".into(),
            plan_digest: io::digest(plan)?,
            stage: HealthyStageV1::Prepared,
            transition: None,
            activation_step: None,
            successor_owner: None,
            blocker: None,
            boundary_record_id: None,
            old_seals: [None, None],
            installs: [None, None],
            normal_readback: None,
        })
    }
    pub(super) fn validate(&self, plan: &HealthyDurableSetPlanV1) -> Result<(), String> {
        if self.api_version != "oasis7.healthy-durable-set-progress/v1"
            || self.plan_digest != io::digest(plan)?
        {
            return Err("healthy operation progress differs from immutable admission plan".into());
        }
        if let Some(signed) = &self.transition {
            let mut expected_replica = plan.authorization.successor_replica.clone();
            expected_replica.instance.authority_epoch = signed.body.successor.epoch;
            if signed.body.operation_id != plan.core_operation_id
                || signed.body.successor.replica != expected_replica
            {
                return Err(
                    "healthy operation transition differs from exact operation/replica".into(),
                );
            }
        } else if self.stage.ordinal() >= HealthyStageV1::WaitingQualifiedBoundary.ordinal()
            && self.stage != HealthyStageV1::Cancelled
        {
            return Err("healthy operation stage lacks original signed transition".into());
        }
        if let Some(step) = &self.activation_step {
            if self.transition.as_ref() != Some(&step.transition) {
                return Err("healthy operation activation differs from original transition".into());
            }
        } else if self.stage.ordinal() >= HealthyStageV1::ActivatingCandidates.ordinal()
            && self.stage != HealthyStageV1::Cancelled
        {
            return Err("healthy operation stage lacks dual install evidence".into());
        }
        if let Some(owner) = &self.successor_owner
            && (owner.incarnation == plan.authorization.expected_owner.incarnation
                || owner.config_digest != plan.successor_config_digest
                || owner.world_id != plan.authorization.expected_owner.world_id
                || owner.chain_id != plan.authorization.expected_owner.chain_id)
        {
            return Err("healthy operation reopened owner identity mismatch".into());
        }
        Ok(())
    }
}

pub(super) fn prepare_plan(
    request_digest: &str,
    predecessor_config_file: &std::path::Path,
    authorization: HealthyDurableSetAuthorizationV1,
) -> Result<HealthyDurableSetPlanV1, String> {
    use super::super::{formal_live_config::FormalLiveConfigV1, formal_live_runtime};
    if request_digest.len() != 64
        || !request_digest.bytes().all(|b| b.is_ascii_hexdigit())
        || !predecessor_config_file.is_absolute()
        || !authorization.successor_runtime_config_file.is_absolute()
        || authorization.primary_management == authorization.replica_management
    {
        return Err(
            "healthy replica replacement requires exact request/config/management identities"
                .into(),
        );
    }
    for path in [
        predecessor_config_file,
        authorization.successor_runtime_config_file.as_path(),
    ] {
        io::reject_symlinks(path)?;
        super::super::controlled_live_config::require_private_owned(path, false)?;
    }
    let predecessor = FormalLiveConfigV1::load(predecessor_config_file)?;
    let successor = FormalLiveConfigV1::load(&authorization.successor_runtime_config_file)?;
    if predecessor.recovery.is_some() || successor.recovery.is_some() {
        return Err("healthy adapter currently requires original C0 normal lineage, not recovery-origin authority".into());
    }
    // Compare complete resolved configurations, permitting exactly one network
    // route update. The fixed external trust, writer key, C0 and P stay bound.
    let mut successor_config = successor.config.clone();
    successor_config.replica = predecessor.config.replica;
    if io::digest(&successor_config)? != io::digest(&predecessor.config)?
        || successor.config.writer_directory != predecessor.config.writer_directory
        || successor.config.primary != predecessor.config.primary
        || successor.trust.checkpoint_digest != predecessor.trust.checkpoint_digest
        || io::digest(&successor.trust)? != io::digest(&predecessor.trust)?
        || successor.writer_key.to_bytes() != predecessor.writer_key.to_bytes()
    {
        return Err(
            "healthy replacement must preserve complete C0/writer/P/fixed trust configuration"
                .into(),
        );
    }
    let predecessor_config_digest = io::sha256(predecessor_config_file)?;
    let (_, startup) = super::super::formal_live_history::from_validated_for_runtime(
        &predecessor,
        formal_live_runtime::business_reader_for(&predecessor)?,
    )?;
    let old = startup.anchor.authority();
    let owner = formal_live_runtime::current_operation_owner(predecessor_config_file)?;
    if owner.state != "ready"
        || owner.instance != authorization.expected_owner
        || owner.instance.config_digest != predecessor_config_digest
        || owner.instance.authority_id != old.authority_id().map_err(|e| e.to_string())?
    {
        return Err("healthy replacement requires the exact ready formal owner".into());
    }
    let target = &authorization.successor_replica;
    target.instance.validate().map_err(|e| e.to_string())?;
    if target.instance.world_id != old.definition().world.world_id
        || target.instance.chain_id != old.definition().world.chain_id
        || target.instance.genesis_digest != old.definition().world.genesis_digest
    {
        return Err("healthy target replica world/chain/genesis binding mismatch".into());
    }
    if target.instance.endpoint_role
        != oasis7_distfs::controlled_authority::replicated_protocol::EndpointRole::Replica
        || target.instance.endpoint_id == old.definition().primary.instance.endpoint_id
        || target.instance.endpoint_id == old.definition().replica.instance.endpoint_id
        || target.fault_domain_id == old.definition().primary.fault_domain_id
    {
        return Err("healthy replacement requires a distinct replica and independent declared failure domain".into());
    }
    let core_operation_id = io::digest(&("oasis7.healthy-operation.v1", request_digest))?;
    Ok(HealthyDurableSetPlanV1 {
        api_version: "oasis7.healthy-durable-set-plan/v1".into(),
        request_digest: request_digest.into(),
        core_operation_id,
        predecessor_config_file: predecessor_config_file.into(),
        predecessor_config_digest,
        successor_config_digest: io::sha256(&authorization.successor_runtime_config_file)?,
        writer_directory: predecessor.config.writer_directory.clone(),
        authority_context_digest: old.context_digest().map_err(|e| e.to_string())?,
        external_initial_pin_digest: predecessor.trust.checkpoint_digest.clone(),
        external_read_trust_digest: io::digest(&predecessor.trust)?,
        authorization,
    })
}

#[path = "healthy_durable_set_advance.rs"]
mod advance_ops;
#[path = "healthy_durable_set_readback.rs"]
mod readback;
use advance_ops::advance;
pub(super) use readback::{HealthyNormalReadbackV1, fresh_normal_readback};

pub(super) fn plan(request: super::model::Request) -> Result<super::model::Record, String> {
    use super::model::{Kind, OperationAuthorizationV1, Record};
    if request.kind != Kind::RemoveCriticalReplica
        || request.managed_target.is_some()
        || request.expected_instance.is_some()
        || request.migration.is_some()
        || request.package_upgrade.is_some()
    {
        return Err(
            "healthy durable-set replacement is an exact local formal-owner operation".into(),
        );
    }
    let authorization = match &request.authorization {
        Some(OperationAuthorizationV1::HealthyDurableSet { authorization }) => {
            authorization.as_ref().clone()
        }
        _ => return Err("DURABILITY_WOULD_DROP: remove-critical-replica requires typed HealthyDurableSet replacement authorization".into()),
    };
    if request.world_id != authorization.expected_owner.world_id
        || request.chain_id != authorization.expected_owner.chain_id
        || request.expected_generation != authorization.expected_owner.authority_epoch
        || request.expected_config_digest != authorization.expected_owner.config_digest
    {
        return Err("healthy operation request differs from exact predecessor owner".into());
    }
    let request_digest = io::digest(&request)?;
    let plan = prepare_plan(&request_digest, &request.config, authorization)?;
    let progress = HealthyDurableSetProgressV1::new(&plan)?;
    Ok(Record {
        request,
        request_digest,
        revision: 1,
        state: "queued".into(),
        stage: "healthy_prepared".into(),
        dispatched: false,
        cancel_requested: false,
        recovered: false,
        blocker: None,
        results: vec![],
        remote_results: vec![],
        action_attempts: vec![],
        migration_receipt: None,
        migration_capacity_plan: None,
        protected_handoff_plan: None,
        formal_handoff: None,
        healthy_durable_set_plan: Some(plan),
        healthy_durable_set_progress: Some(progress),
        operation_result: None,
        package_upgrade_progress: None,
    })
}

pub(super) fn validate_record(record: &super::model::Record) -> Result<(), String> {
    let plan = record
        .healthy_durable_set_plan
        .as_ref()
        .ok_or("healthy operation missing immutable plan")?;
    let progress = record
        .healthy_durable_set_progress
        .as_ref()
        .ok_or("healthy operation missing durable progress")?;
    if plan.api_version != "oasis7.healthy-durable-set-plan/v1"
        || plan.request_digest != record.request_digest
        || plan.predecessor_config_file != record.request.config
        || plan.authorization.expected_owner.config_digest != record.request.expected_config_digest
        || record
            .request
            .authorization
            .as_ref()
            .map(|auth| match auth {
                super::model::OperationAuthorizationV1::HealthyDurableSet { authorization } => {
                    authorization.as_ref() == &plan.authorization
                }
                _ => false,
            })
            != Some(true)
        || !record.results.is_empty()
        || !record.remote_results.is_empty()
        || !record.action_attempts.is_empty()
        || record.protected_handoff_plan.is_some()
        || record.formal_handoff.is_some()
        || record.migration_receipt.is_some()
        || record.package_upgrade_progress.is_some()
    {
        return Err("healthy operation record carries unrelated or mismatched evidence".into());
    }
    progress.validate(plan)?;
    if !matches!(
        record.state.as_str(),
        "queued" | "running" | "reconciling" | "succeeded" | "cancelled"
    ) {
        return Err("invalid healthy operation state".into());
    }
    if let Some(result) = &record.operation_result {
        result.validate_record_binding(record)?;
    }
    if (record.state == "succeeded") != (progress.stage == HealthyStageV1::Completed)
        || (record.state == "cancelled") != (progress.stage == HealthyStageV1::Cancelled)
        || (progress.stage == HealthyStageV1::Completed
            && (progress.normal_readback.is_none() || progress.successor_owner.is_none()))
    {
        return Err("healthy operation terminal state lacks verified completion evidence".into());
    }
    Ok(())
}

fn save(
    store: &mut super::store::Store,
    mut record: super::model::Record,
) -> Result<super::model::Record, String> {
    record.operation_result = Some(super::result::OperationResultV1::collect(&record)?);
    let revision = record.revision;
    store.cas(record, revision)
}

pub(super) fn cancel(
    store: &mut super::store::Store,
    id: &str,
    revision: u64,
) -> Result<super::model::Record, String> {
    let mut record = store.get_at_revision(id, revision)?;
    if record.terminal() {
        return Ok(record);
    }
    let progress = record
        .healthy_durable_set_progress
        .as_mut()
        .ok_or("healthy progress missing")?;
    if !progress.stage.cancellation_allowed() {
        return Err("CANCELLATION_AFTER_ARM: original signed boundary may be armed; reconcile forward, never retract or reseal under a different identity".into());
    }
    progress.stage = HealthyStageV1::Cancelled;
    record.cancel_requested = true;
    record.state = "cancelled".into();
    record.stage = "healthy_cancelled".into();
    save(store, record)
}

pub(super) fn resume(
    store: &mut super::store::Store,
    id: &str,
    revision: u64,
) -> Result<super::model::Record, String> {
    let mut record = store.get_at_revision(id, revision)?;
    if record.terminal() {
        return Ok(record);
    }
    validate_record(&record)?;
    let plan = record
        .healthy_durable_set_plan
        .clone()
        .ok_or("healthy plan missing")?;
    if io::sha256(&plan.predecessor_config_file)? != plan.predecessor_config_digest
        || io::sha256(&plan.authorization.successor_runtime_config_file)?
            != plan.successor_config_digest
    {
        return Err("healthy operation immutable configuration changed".into());
    }
    let mut progress = record
        .healthy_durable_set_progress
        .clone()
        .ok_or("healthy progress missing")?;
    if progress.stage == HealthyStageV1::Prepared {
        progress.stage = HealthyStageV1::PreparingArm;
        record.dispatched = true;
        record.state = "running".into();
        record.stage = "healthy_preparing_arm".into();
        record.healthy_durable_set_progress = Some(progress.clone());
        record = save(store, record)?; // before irreversible native arm
    }
    match advance(&plan, &mut progress) {
        Ok(()) => {
            progress.blocker = None;
            record.blocker = None;
        }
        Err(error) => {
            let reason: String = error
                .chars()
                .filter(|c| !c.is_control())
                .take(2048)
                .collect();
            progress.blocker = Some(reason.clone());
            record.blocker = Some(reason);
            record.state = "reconciling".into();
        }
    }
    if progress.stage == HealthyStageV1::Completed {
        record.state = "succeeded".into();
    }
    record.stage = format!("healthy_{:?}", progress.stage).to_ascii_lowercase();
    record.healthy_durable_set_progress = Some(progress);
    save(store, record)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn healthy_cancellation_ends_before_native_arm_dispatch() {
        assert!(HealthyStageV1::Prepared.cancellation_allowed());
        for stage in [
            HealthyStageV1::PreparingArm,
            HealthyStageV1::WaitingQualifiedBoundary,
            HealthyStageV1::StoppingOldOwner,
            HealthyStageV1::SealingOldPair,
            HealthyStageV1::WaitingExternalCandidates,
            HealthyStageV1::InstallingCandidates,
            HealthyStageV1::ActivatingCandidates,
            HealthyStageV1::WaitingFreshNormalBoundary,
            HealthyStageV1::PublishingMarker,
            HealthyStageV1::ReopeningOriginalC0,
            HealthyStageV1::WaitingFirstNormalQualified,
            HealthyStageV1::Completed,
            HealthyStageV1::Cancelled,
        ] {
            assert!(!stage.cancellation_allowed(), "{stage:?}");
        }
    }
}
