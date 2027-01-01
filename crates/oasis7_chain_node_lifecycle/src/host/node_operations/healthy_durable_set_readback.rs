//! Dual normal-endpoint readback verification for healthy durable-set replacement.

use super::io;
use serde::{Deserialize, Serialize};

/// Fresh normal-port evidence. This function never consumes an installed flag
/// or local progress as authority; activation is an opaque dual-signed token.
pub(in super::super) fn fresh_normal_readback(
    validated: &super::super::super::formal_live_config::ValidatedFormalLiveConfigV1,
    activation: &oasis7_distfs::controlled_authority::formal::VerifiedDurableSetActivationV1,
    require_new_normal_execution: bool,
) -> Result<HealthyNormalReadbackV1, String> {
    use oasis7_distfs::controlled_authority::{
        formal::{FormalCompletionBranchV1, FormalRecordKindV1, transport::RemoteFormalEndpoint},
        replicated_protocol::EndpointRole,
    };
    let boundary = activation.boundary();
    let make = |address, role| {
        RemoteFormalEndpoint::new(
            address,
            validated.timeout,
            activation.successor().clone(),
            role,
            validated.writer_key.clone(),
            boundary.head(),
        )
        .map_err(|e| e.to_string())
    };
    let mut primary = make(validated.config.primary, EndpointRole::Primary)?;
    let mut replica = make(validated.config.replica, EndpointRole::Replica)?;
    if require_new_normal_execution {
        let p = primary
            .restore_first_normal_with_durable_set(validated.anchor.authority(), activation, None)
            .map_err(|e| format!("fresh successor primary first Normal historical read: {e}"))?;
        let r = replica
            .restore_first_normal_with_durable_set(
                validated.anchor.authority(),
                activation,
                Some(&p.reference()),
            )
            .map_err(|e| {
                format!("fresh successor replica exact first Normal historical read: {e}")
            })?;
        if p.commit().record() != r.commit().record()
            || p.proof() != r.proof()
            || p.authority().context_digest().map_err(|e| e.to_string())?
                != activation
                    .successor()
                    .context_digest()
                    .map_err(|e| e.to_string())?
            || r.authority().context_digest().map_err(|e| e.to_string())?
                != activation
                    .successor()
                    .context_digest()
                    .map_err(|e| e.to_string())?
        {
            return Err("dual fresh endpoints disagree on exact first Normal qualified cut".into());
        }
        return Ok(HealthyNormalReadbackV1 {
            position: p.commit().record().position,
            record_id: p.reference().record_id,
            after_state_root: p.commit().record().after_state_root.clone(),
            authority_id: activation
                .successor()
                .authority_id()
                .map_err(|e| e.to_string())?,
            primary_checkpoint_digest: io::digest(p.checkpoint())?,
            replica_checkpoint_digest: io::digest(r.checkpoint())?,
            qualified_evidence_digest: io::digest(p.proof())?,
        });
    }
    let p = primary
        .restore_native_current_with_durable_set(validated.anchor.authority(), activation, None)
        .map_err(|e| format!("fresh successor primary native read: {e}"))?;
    let r = replica
        .restore_native_current_with_durable_set(validated.anchor.authority(), activation, None)
        .map_err(|e| format!("fresh successor replica native read: {e}"))?;
    if p.pending().is_some()
        || r.pending().is_some()
        || p.commit().record() != r.commit().record()
        || p.proof() != r.proof()
        || p.active_authority()
            .context_digest()
            .map_err(|e| e.to_string())?
            != activation
                .successor()
                .context_digest()
                .map_err(|e| e.to_string())?
        || r.active_authority()
            .context_digest()
            .map_err(|e| e.to_string())?
            != activation
                .successor()
                .context_digest()
                .map_err(|e| e.to_string())?
    {
        return Err(
            "dual fresh normal native endpoints do not expose the same complete qualified cut"
                .into(),
        );
    }
    if require_new_normal_execution {
        if p.commit().record().position <= boundary.record().position
            || p.commit().record().kind != FormalRecordKindV1::Execution
            || p.proof().decision.branch != FormalCompletionBranchV1::Normal
        {
            return Err(
                "waiting for first new Normal P/R qualified execution beyond healthy H".into(),
            );
        }
    } else if p.commit().record() != boundary.record() {
        return Err("fresh normal endpoint activation readback differs from exact H".into());
    }
    Ok(HealthyNormalReadbackV1 {
        position: p.commit().record().position,
        record_id: p.commit().head().record_id,
        after_state_root: p.commit().record().after_state_root.clone(),
        authority_id: activation
            .successor()
            .authority_id()
            .map_err(|e| e.to_string())?,
        primary_checkpoint_digest: io::digest(p.checkpoint())?,
        replica_checkpoint_digest: io::digest(r.checkpoint())?,
        qualified_evidence_digest: io::digest(p.proof())?,
    })
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct HealthyNormalReadbackV1 {
    pub position: u64,
    pub record_id: String,
    pub after_state_root: String,
    pub authority_id: String,
    pub primary_checkpoint_digest: String,
    pub replica_checkpoint_digest: String,
    pub qualified_evidence_digest: String,
}
