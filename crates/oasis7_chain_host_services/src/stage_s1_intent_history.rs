//! Exact original receipt readback from the writer that classified the intent.
use super::{
    ClassifiedIntent, ControlPageContext, ControlPageError, HostAdmissionError, IntentParent,
    IntentPath,
};
use oasis7_client_api::orthogonal_response::{AuthorityOperation, IntentReceipt};
use oasis7_proto::{
    memory_budget::{MemoryClass, ReservedValue},
    orthogonal_intent::{SessionDelegationCert, SessionRevocation},
};
use oasis7_runtime::stage_s1::FactoryHistory;
use oasis7_runtime::stage_s1::anchored_writer::{AnchorRecoveryWork, QualifiedIntentTip, WalFence};
use oasis7_world_state::control_page_cbor::{
    StageS1OriginalExpectation, StageS1OriginalKind, StageS1OriginalLimits,
    StageS1OriginalReadError, StageS1OriginalReceipt,
};
use oasis7_world_state::session_delegation::SessionAuthorityOriginal;
use std::{io, mem::size_of};

enum MatchedOriginal {
    Exact(IntentReceipt),
    Changed,
}

impl ClassifiedIntent<'_, '_> {
    /// A match is provisional until every later frame and the live writer
    /// endpoint have passed. The watermark never supplies a receipt.
    // dark: #8601
    pub(crate) fn read_retained_original<C: FnMut() -> bool>(
        self,
        fence: WalFence<'_>,
        anchor_work: &mut AnchorRecoveryWork,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<IntentReceipt>, HostAdmissionError> {
        if !matches!(self.path, IntentPath::HistoryRequired) {
            return Err(HostAdmissionError::Invalid(
                "Stage S1 original history path",
            ));
        }
        let memory = ctx.memory_budget().clone();
        let mut found = None;
        ctx.contribute(|ctx| -> Result<(), super::PreflightError> {
            if !self.parent.watermarks.uses_paid_budget(&memory) {
                return Err(ControlPageError::Invalid("Stage S1 original history pool").into());
            }
            self.parent
                .append
                .scan_factory_history(&memory, anchor_work, fence, |frame, parent_ledger| {
                    let decoded = ctx
                        .decode_stage_s1_original_record(
                            &frame.payload,
                            StageS1OriginalExpectation {
                                tick: frame.tick,
                                leader_epoch: frame.epoch,
                                parent_ledger,
                            },
                            limits,
                        )
                        .map_err(data_error)?;
                    let record = decoded.metadata();
                    for operation in record.operations {
                        ctx.charge_work(1, 1 + 32 + 4 + 8)
                            .map_err(io::Error::other)?;
                        if (
                            operation.kind,
                            operation.actor,
                            operation.epoch,
                            operation.sequence,
                        ) != (
                            StageS1OriginalKind::Intent,
                            self.original.actor_pubkey,
                            self.original.session_epoch,
                            self.original.client_seq,
                        ) {
                            continue;
                        }
                        if found.is_some() {
                            return Err(corrupt("duplicate Stage S1 retained original"));
                        }
                        let StageS1OriginalReceipt::Intent(receipt) = &operation.receipt else {
                            return Err(corrupt("Stage S1 retained receipt kind"));
                        };
                        let bytes = self.original.signed_bytes;
                        ctx.charge_work(1, bytes.len() as u64)
                            .map_err(io::Error::other)?;
                        found = Some(if operation.original.as_slice() == bytes {
                            ctx.charge_work(1, size_of::<IntentReceipt>() as u64)
                                .map_err(io::Error::other)?;
                            MatchedOriginal::Exact(receipt.clone())
                        } else {
                            MatchedOriginal::Changed
                        });
                    }
                    Ok(record.ledger)
                })
                .map_err(super::PreflightError::Io)
        })
        .map_err(super::PreflightError::into_host)?;
        match found {
            Some(MatchedOriginal::Exact(receipt)) => Ok(Some(receipt)),
            Some(MatchedOriginal::Changed) => Err(HostAdmissionError::Invalid(
                "different signed Stage S1 original for committed sequence",
            )),
            None => Ok(None),
        }
    }
}

pub(super) fn data_error(error: StageS1OriginalReadError) -> io::Error {
    match error {
        StageS1OriginalReadError::Control(error) => io::Error::other(error),
        error => io::Error::new(io::ErrorKind::InvalidData, error),
    }
}

fn corrupt(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

/// Readback of one exact signed authority original. This can inform a
/// separately authorized history response, never current authority or install.
pub(super) struct RetainedAuthorityOriginal {
    tip: QualifiedIntentTip,
    receipt: AuthorityOperation,
    operation_digest: [u8; 32],
    parent_ledger: [u8; 32],
    frame_ledger: [u8; 32],
}

impl RetainedAuthorityOriginal {
    pub(super) fn receipt(&self) -> &AuthorityOperation {
        &self.receipt
    }
}

pub(super) struct AuthorityKey {
    pub(super) kind: StageS1OriginalKind,
    pub(super) actor: [u8; 32],
    pub(super) epoch: u32,
    pub(super) sequence: u64,
    pub(super) registration_window: Option<std::ops::RangeInclusive<u64>>,
}

impl IntentParent<'_> {
    /// Borrowed writer identity and one continuing paid scan are the only
    /// source of this proof. An unavailable archive is not an empty history.
    // dark: #8601
    pub(super) fn read_retained_authority_original<C: FnMut() -> bool>(
        self,
        query: SessionAuthorityOriginal<'_>,
        fence: WalFence<'_>,
        anchor_work: &mut AnchorRecoveryWork,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<ReservedValue<RetainedAuthorityOriginal>>, HostAdmissionError> {
        let tip = *self.append.tip();
        let epoch = match &fence {
            WalFence::Local(_) => None,
            WalFence::Fenced(sequencer, _) => Some(sequencer.lease().active_epoch),
        };
        if epoch != tip.fence_epoch() {
            return Err(HostAdmissionError::RecoveryRequired);
        }
        let memory = ctx.memory_budget().clone();
        if !self.watermarks.uses_paid_budget(&memory) {
            return Err(HostAdmissionError::Invalid(
                "Stage S1 authority history pool",
            ));
        }
        let Some((key, bytes)) = authority_key(query, tip.world(), ctx)
            .map_err(|error| super::PreflightError::Control(error).into_host())?
        else {
            return Err(HostAdmissionError::Unauthorized(
                "Stage S1 authority history wire or signature",
            ));
        };
        let mut matched_identity = false;
        let mut found = None;
        ctx.contribute(|ctx| -> Result<(), super::PreflightError> {
            self.append
                .scan_factory_history(&memory, anchor_work, fence, |frame, parent_ledger| {
                    let original = ctx
                        .decode_stage_s1_original_record(
                            &frame.payload,
                            StageS1OriginalExpectation {
                                tick: frame.tick,
                                leader_epoch: frame.epoch,
                                parent_ledger,
                            },
                            limits,
                        )
                        .map_err(data_error)?;
                    ctx.check_stage_s1_original_authority_events(&original, tip.world())
                        .map_err(data_error)?;
                    let record = original.metadata();
                    for operation in record.operations {
                        ctx.charge_work(1, 1 + 32 + 4 + 8)
                            .map_err(io::Error::other)?;
                        if (operation.kind, operation.actor, operation.sequence)
                            != (key.kind, key.actor, key.sequence)
                            || (key.kind == StageS1OriginalKind::Register
                                && operation.epoch != key.epoch)
                        {
                            continue;
                        }
                        if std::mem::replace(&mut matched_identity, true) {
                            return Err(corrupt("duplicate Stage S1 retained authority original"));
                        }
                        let receipt = match (&operation.receipt, key.kind) {
                            (
                                StageS1OriginalReceipt::Register(receipt),
                                StageS1OriginalKind::Register,
                            )
                            | (
                                StageS1OriginalReceipt::Revoke(receipt),
                                StageS1OriginalKind::Revoke,
                            ) => receipt,
                            _ => return Err(corrupt("Stage S1 retained authority receipt kind")),
                        };
                        ctx.charge_work(1, bytes.len() as u64)
                            .map_err(io::Error::other)?;
                        if operation.original.as_slice() != bytes {
                            continue;
                        }
                        if key
                            .registration_window
                            .as_ref()
                            .is_some_and(|window| !window.contains(&frame.tick))
                        {
                            return Err(corrupt("Stage S1 retained registration time"));
                        }
                        let size = size_of::<RetainedAuthorityOriginal>();
                        ctx.charge_work(1, size as u64).map_err(io::Error::other)?;
                        let fee = memory
                            .reserve(size, MemoryClass::Ordinary)
                            .map_err(io::Error::other)?;
                        found = Some(fee.retain(RetainedAuthorityOriginal {
                            tip,
                            receipt: receipt.clone(),
                            operation_digest: operation.digest,
                            parent_ledger,
                            frame_ledger: record.ledger,
                        }));
                    }
                    Ok(record.ledger)
                })
                .map_err(super::PreflightError::Io)?;
            // contribute also polls the same context after the final physical
            // guard and ownership release, before the provisional proof escapes.
            Ok(())
        })
        .map_err(super::PreflightError::into_host)?;
        if matched_identity && found.is_none() {
            return Err(HostAdmissionError::Invalid(
                "different signed Stage S1 authority original for committed identity",
            ));
        }
        Ok(found)
    }
}

pub(super) fn authority_key<'wire, C: FnMut() -> bool>(
    query: SessionAuthorityOriginal<'wire>,
    world: [u8; 16],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<(AuthorityKey, &'wire [u8])>, ControlPageError> {
    let (kind, bytes) = match query {
        SessionAuthorityOriginal::Register(bytes) => (StageS1OriginalKind::Register, bytes),
        SessionAuthorityOriginal::Revoke(bytes) => (StageS1OriginalKind::Revoke, bytes),
    };
    // Both wire decoders below have exact fixed lengths and verify immutable
    // signed bytes without requiring any current session or caller clock.
    ctx.charge_work(4, 3 * bytes.len().min(256) as u64)?;
    let (actor, epoch, sequence, registration_window) = match kind {
        StageS1OriginalKind::Register => {
            let Ok(original) = SessionDelegationCert::decode_borrowed(bytes) else {
                return Ok(None);
            };
            let cert = original.certificate();
            if cert.world_id != world
                || cert.allowed_scope_mask & !oasis7_proto::orthogonal_intent::KNOWN_SCOPE_MASK != 0
                || original
                    .verify(
                        cert.issued_at_tick,
                        cert.session_epoch,
                        cert.allowed_scope_mask,
                        0,
                    )
                    .is_err()
            {
                return Ok(None);
            }
            (
                cert.actor_id,
                cert.session_epoch,
                u64::from(cert.session_epoch),
                Some(cert.issued_at_tick..=cert.expires_at_tick),
            )
        }
        StageS1OriginalKind::Revoke => {
            let Ok(original) = SessionRevocation::decode(bytes) else {
                return Ok(None);
            };
            if original.world_id != world || original.verify_signature().is_err() {
                return Ok(None);
            }
            (
                original.actor_id,
                original.revoked_epoch,
                original.revocation_nonce,
                None,
            )
        }
        StageS1OriginalKind::Intent => unreachable!("authority wire kind"),
    };
    Ok(Some((
        AuthorityKey {
            kind,
            actor,
            epoch,
            sequence,
            registration_window,
        },
        bytes,
    )))
}

#[cfg(all(test, unix))]
#[path = "stage_s1_intent_authority_history_tests.rs"]
mod authority_history_tests;

#[path = "stage_s1_resume_closure.rs"]
mod resume_closure;

impl IntentParent<'_> {
    pub(super) fn resume_view<C: FnMut() -> bool>(
        &self,
        actor: [u8; 32],
        epoch: u32,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<oasis7_runtime::stage_s1::host_contract::ResumeView, HostAdmissionError> {
        let tip = self.append.tip();
        ctx.charge_work(1, (2 * (16 + 32 + 32) + "oasis7.dedup.key.v1".len()) as u64)
            .map_err(|e| super::PreflightError::Control(e).into_host())?;
        let key = super::actor_key_digest(tip.world(), actor);
        let slot = self
            .watermarks
            .lookup_metered(&key, epoch, &mut |visits, bytes| {
                ctx.charge_work(visits, bytes).map_err(io::Error::other)
            })
            .map_err(HostAdmissionError::Persistence)?;
        ctx.charge_work(2, 128)
            .map_err(|e| super::PreflightError::Control(e).into_host())?;
        if slot.is_some_and(|slot| {
            slot.session_epoch != epoch || slot.last_seq == 0 || slot.actor_key_digest != key
        }) {
            return Err(super::PreflightError::Control(ControlPageError::Invalid(
                "resume writer binding",
            ))
            .into_host());
        }
        Ok(oasis7_runtime::stage_s1::host_contract::ResumeView {
            current_tick: tip.tick(),
            slot,
        })
    }

    /// Missing historical records are not proof of an outcome. Only include
    /// physical originals in the last protocol window, never synthesize a
    /// receipt from the high-water slot.
    // dark: #8601
    pub(super) fn read_resume_records<C: FnMut() -> bool>(
        self,
        actor: [u8; 32],
        epoch: u32,
        fence: WalFence<'_>,
        anchor_work: &mut AnchorRecoveryWork,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<
        (
            u64,
            ReservedValue<oasis7_client_api::orthogonal_response::ResumeResult>,
        ),
        HostAdmissionError,
    > {
        use super::PreflightError;
        use oasis7_client_api::orthogonal_response::{MAX_RESUME_RECORDS, ResumeResult};
        let view = self.resume_view(actor, epoch, ctx)?;
        let memory = ctx.memory_budget().clone();
        ctx.contribute(|ctx| -> Result<_, PreflightError> {
            ctx.qualify_owned_control_allocations()?;
            let tip = self.append.tip();
            let world = tip.world();
            ctx.charge_work(1, 128)?;
            if !self.watermarks.uses_paid_budget(&memory) || tip.tick() != view.current_tick {
                return Err(ControlPageError::Invalid("resume writer binding").into());
            }
            let last = view.slot.map(|slot| slot.last_seq);
            let capacity = last.unwrap_or(0).min(MAX_RESUME_RECORDS as u64) as usize;
            let bytes = size_of::<ResumeResult>() + capacity * size_of::<IntentReceipt>();
            ctx.charge_work(1, bytes as u64)?;
            let fee = memory
                .reserve(bytes, MemoryClass::Ordinary)
                .map_err(|e| PreflightError::Io(io::Error::other(e)))?;
            let mut records = Vec::new();
            records
                .try_reserve_exact(capacity)
                .map_err(|e| PreflightError::Io(io::Error::other(e)))?;
            if records.capacity() != capacity {
                return Err(ControlPageError::Invalid("resume record capacity").into());
            }
            let mut previous = 0;
            let mut closure = resume_closure::ClosureScan::default();
            self.append
                .scan_factory_history(&memory, anchor_work, fence, |frame, parent_ledger| {
                    let decoded = ctx
                        .decode_stage_s1_original_record(
                            &frame.payload,
                            StageS1OriginalExpectation {
                                tick: frame.tick,
                                leader_epoch: frame.epoch,
                                parent_ledger,
                            },
                            limits,
                        )
                        .map_err(data_error)?;
                    ctx.check_stage_s1_original_authority_events(&decoded, world)
                        .map_err(data_error)?;
                    let record = decoded.metadata();
                    for operation in record.operations {
                        ctx.charge_work(2, 1 + 32 + 4 + 8)
                            .map_err(io::Error::other)?;
                        if operation.actor != actor {
                            continue;
                        }
                        closure.observe(operation, epoch, world, frame.tick, ctx)?;
                        if operation.kind != StageS1OriginalKind::Intent || operation.epoch != epoch
                        {
                            continue;
                        }
                        let slot = view
                            .slot
                            .ok_or_else(|| corrupt("resume missing watermark"))?;
                        let StageS1OriginalReceipt::Intent(receipt) = &operation.receipt else {
                            return Err(corrupt("resume original kind"));
                        };
                        let seq = operation.sequence;
                        ctx.charge_work(2, size_of::<IntentReceipt>() as u64)
                            .map_err(io::Error::other)?;
                        // A retained suffix can start after sequence 1. Once
                        // present, its originals must form one continuous
                        // chain through the durable high-water receipt.
                        if seq == 0
                            || (previous != 0 && seq.checked_sub(1) != Some(previous))
                            || seq > slot.last_seq
                            || (seq == slot.last_seq
                                && (receipt.receipt_hash != slot.receipt_hash
                                    || receipt.outcome_code != slot.outcome_code))
                            || !crate::stage_s1_intent_verification::retained_intent_has_identity(
                                &operation.original,
                                world,
                                actor,
                                epoch,
                                seq,
                                ctx,
                            )
                            .map_err(io::Error::other)?
                        {
                            return Err(corrupt("resume original order or identity"));
                        }
                        previous = seq;
                        if seq > slot.last_seq.saturating_sub(MAX_RESUME_RECORDS as u64) {
                            records.push(receipt.clone());
                        }
                    }
                    if frame.tick == view.current_tick && previous != 0 && Some(previous) != last {
                        return Err(corrupt("resume original suffix below watermark"));
                    }
                    Ok(record.ledger)
                })
                .map_err(PreflightError::Io)?;
            Ok((
                view.current_tick,
                fee.retain(ResumeResult {
                    closed_epoch: closure.proof,
                    actor_pubkey: actor,
                    session_epoch: epoch,
                    last_committed_seq: last.map(Into::into),
                    records,
                }),
            ))
        })
        .map_err(PreflightError::into_host)
    }
}
