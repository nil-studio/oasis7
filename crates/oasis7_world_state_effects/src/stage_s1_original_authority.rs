//! Bind original authority receipts to the exact durable event and wire fields.
use super::{
    ControlPageContext, ControlPageError, StageS1OriginalKind, StageS1OriginalOperation,
    StageS1OriginalReadError, StageS1OriginalReceipt, StageS1OriginalRecord, WorldEvent,
};
use crate::{CapabilityAuthorizationEvent as Authorization, WorldEventBody};
use oasis7_proto::orthogonal_intent::{SessionDelegationCert, SessionRevocation};

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Check the native event ranges and receipt hashes in this original.
    /// Ordered Runtime replay still verifies historical signatures and eligibility.
    // dark: #8601
    pub fn check_stage_s1_original_authority_events(
        &mut self,
        record: &StageS1OriginalRecord,
        world: [u8; 16],
    ) -> Result<(), StageS1OriginalReadError> {
        self.contribute(|ctx| {
            if !record.uses_budget(ctx.memory_budget()) {
                return Err(ControlPageError::Invalid("original authority event pool").into());
            }
            let original = record.metadata();
            let events = record.events();
            for operation in original.operations {
                ctx.charge_work(1, 0)?;
                let owned = &events[operation.event_start..operation.event_end];
                if operation.kind == StageS1OriginalKind::Intent {
                    refuse_unowned_authority(owned, ctx)?;
                } else {
                    check_event(operation, owned, world, original.tick, ctx)?;
                }
            }
            refuse_unowned_authority(&events[original.tail], ctx)
        })
    }
}

fn refuse_unowned_authority<C: FnMut() -> bool>(
    events: &[WorldEvent],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), StageS1OriginalReadError> {
    for event in events {
        ctx.charge_work(1, 0)?;
        if matches!(
            event.body,
            WorldEventBody::CapabilityAuthorization(
                Authorization::SessionDelegationRegistered { .. }
                    | Authorization::SessionDelegationRevoked { .. }
            )
        ) {
            return Err(StageS1OriginalReadError::Malformed);
        }
    }
    Ok(())
}

fn check_event<C: FnMut() -> bool>(
    operation: &StageS1OriginalOperation,
    events: &[WorldEvent],
    world: [u8; 16],
    tick: u64,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), StageS1OriginalReadError> {
    use StageS1OriginalReadError::Malformed;

    let [event] = events else {
        return Err(Malformed);
    };
    if operation.spend != 0 || event.caused_by.is_some() {
        return Err(Malformed);
    }
    let bytes = operation.original.as_slice();
    ctx.charge_work(5, bytes.len().saturating_mul(2) as u64)?;
    let (original_bytes, host_tick, receipt, signed_identity) =
        match (&event.body, &operation.receipt) {
            (
                WorldEventBody::CapabilityAuthorization(
                    Authorization::SessionDelegationRegistered {
                        certificate_bytes,
                        host_tick,
                    },
                ),
                StageS1OriginalReceipt::Register(receipt),
            ) => {
                let cert = SessionDelegationCert::decode_borrowed(bytes).map_err(|_| Malformed)?;
                let cert = cert.certificate();
                (
                    certificate_bytes,
                    host_tick,
                    receipt,
                    (
                        cert.world_id,
                        cert.actor_id,
                        cert.session_epoch,
                        u64::from(cert.session_epoch),
                    ),
                )
            }
            (
                WorldEventBody::CapabilityAuthorization(Authorization::SessionDelegationRevoked {
                    revocation_bytes,
                    host_tick,
                }),
                StageS1OriginalReceipt::Revoke(receipt),
            ) => {
                let revoke = SessionRevocation::decode(bytes).map_err(|_| Malformed)?;
                (
                    revocation_bytes,
                    host_tick,
                    receipt,
                    (
                        revoke.world_id,
                        revoke.actor_id,
                        revoke.revoked_epoch,
                        revoke.revocation_nonce,
                    ),
                )
            }
            _ => return Err(Malformed),
        };
    if *host_tick != tick
        || original_bytes != bytes
        || signed_identity != (world, operation.actor, operation.epoch, operation.sequence)
    {
        return Err(Malformed);
    }
    let canonical = ctx.canonical_sha256(event)?;
    ctx.charge_work(1, 64)?;
    let mut hash = [0; 32];
    hex::decode_to_slice(canonical.as_bytes(), &mut hash).map_err(|_| Malformed)?;
    if receipt.receipt_hash != hash {
        return Err(Malformed);
    }
    Ok(())
}
