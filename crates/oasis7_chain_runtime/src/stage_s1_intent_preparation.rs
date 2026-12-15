//! Bind one staged original to the authenticated writer and its input policy.
use super::{
    AssetAdmittedIntent, IntentParent, IntentPath, VerifiedIntent, prefix::AdmittedPrefixInputs,
};
use oasis7_cas::verified_retention::RetentionError;
use oasis7_cas::verified_retention::{MeteredAssetLeaseError, PreparedConsumedAssetLease};
use oasis7_client_api::orthogonal_response::IntentReceipt;
use oasis7_proto::{memory_budget::MemoryClass, orthogonal_intent::MAX_BLOB_REFS_PER_INTENT};
use oasis7_runtime::stage_s1::anchored_writer::{
    PreparedAppendError, PreparedIntentAppendIdentity,
};
use oasis7_runtime::stage_s1::{
    anchored_writer::{QualifiedIntentAppend, QualifiedIntentTip},
    command_wal::PreparedWalFrame,
    dedup_table::{DedupSlot64, PreparedDedupBatch},
    host_contract::actor_key_digest,
    prepared_original::prepare_stage_s1_original_frame,
};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, ControlPageError, StageS1OriginalExpectation, StageS1OriginalKind,
    StageS1OriginalLimits, StageS1OriginalOperation, StageS1OriginalReadError,
    StageS1OriginalReceipt, StageS1OriginalWrite,
};
use std::io;

// The native WAL watermark's established expired-no-op outcome code.
const OUTCOME_EXPIRED_NOOP: u16 = 1;

/// The original frame, writer, next watermark and any leased CAS subset stay
/// together while the actual Runtime candidate is private.
pub(super) struct PreparedIntent<'owner, 'cas, 'staged> {
    wal: PreparedIntentWal<'owner, 'cas, 'staged>,
    receipt: &'staged IntentReceipt,
}

/// The candidate FIFO is represented by one physical frame and one native
/// no-fail watermark update. Both still belong to the held writer.
pub(super) struct PreparedIntentPrefix<'owner, 'cas, 'staged, 'run, 'budget, C> {
    wal: PreparedIntentWal<'owner, 'cas, 'staged>,
    ctx: &'run mut ControlPageContext<'budget, C>,
}

struct PreparedIntentWal<'owner, 'cas, 'staged> {
    append: QualifiedIntentAppend<'owner>,
    frame: PreparedWalFrame,
    ledger: [u8; 32],
    commit_tick: u64,
    watermarks: PreparedDedupBatch<'owner>,
    binding: &'owner mut super::DedupCheckpointBinding,
    consumed: Option<PreparedConsumedAssetLease<'cas, 'staged>>,
}

/// The exact FIFO frame is durable and its consumed assets are retained.
pub(super) struct DurableIntentPrefix<'owner> {
    ledger: [u8; 32],
    commit_tick: u64,
    watermarks: PreparedDedupBatch<'owner>,
    binding: &'owner mut super::DedupCheckpointBinding,
}

#[derive(Debug)]
pub(super) enum PersistIntentPrefixError {
    Rejected(io::Error),
    RetentionPreflight(MeteredAssetLeaseError<ControlPageError>),
    WriterRecoveryRequired(io::Error),
    RetentionRecoveryRequired(RetentionError),
}

impl<'owner> PreparedIntentWal<'owner, '_, '_> {
    fn persist<C: FnMut() -> bool>(
        self,
        fence: super::WalFence<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<DurableIntentPrefix<'owner>, PersistIntentPrefixError> {
        let Self {
            append,
            frame,
            ledger,
            commit_tick,
            watermarks,
            binding,
            consumed,
        } = self;
        let consumed = consumed
            .map(|lease| lease.precharge_commit(|visits, bytes| ctx.charge_work(visits, bytes)))
            .transpose()
            .map_err(PersistIntentPrefixError::RetentionPreflight)?;
        let identity = append
            .prepared_identity(&frame, ledger, |visits, bytes| {
                let fixed = 2 * size_of::<PreparedIntentAppendIdentity>()
                    + size_of::<DurableIntentPrefix<'_>>();
                ctx.charge_work(visits + 1, bytes + fixed as u64)
                    .map_err(io::Error::other)
            })
            .map_err(PersistIntentPrefixError::Rejected)?;
        let confirmation =
            append.commit_prepared_confirmed(frame, ledger, fence, |visits, bytes| {
                ctx.charge_work(visits, bytes).map_err(io::Error::other)
            });
        let failure = match confirmation {
            Ok(confirmation) if confirmation.matches(&identity) => {
                if let Some(consumed) = consumed {
                    consumed
                        .commit_after_durable()
                        .map_err(PersistIntentPrefixError::RetentionRecoveryRequired)?;
                }
                return Ok(DurableIntentPrefix {
                    ledger,
                    commit_tick,
                    watermarks,
                    binding,
                });
            }
            Err(PreparedAppendError::Rejected(error)) => {
                return Err(PersistIntentPrefixError::Rejected(error));
            }
            Err(PreparedAppendError::RecoveryRequired(error)) => error,
            Ok(_) => io::Error::other("confirmed WAL original differs from the prepared FIFO"),
        };
        if let Some(consumed) = consumed {
            consumed.require_recovery();
        }
        Err(PersistIntentPrefixError::WriterRecoveryRequired(failure))
    }
}

impl DurableIntentPrefix<'_> {
    pub(super) fn install_watermarks(self) {
        self.watermarks.install();
        self.binding.tick = self.commit_tick;
        self.binding.ledger = self.ledger;
    }
}

impl<'owner, C: FnMut() -> bool> PreparedIntentPrefix<'owner, '_, '_, '_, '_, C> {
    #[cfg(test)]
    pub(super) fn observe_ledger(&self) -> [u8; 32] {
        self.wal.ledger
    }

    pub(super) fn persist_originals(
        self,
        fence: super::WalFence<'_>,
    ) -> Result<DurableIntentPrefix<'owner>, PersistIntentPrefixError> {
        self.wal.persist(fence, self.ctx)
    }
}

impl<'owner> PreparedIntent<'owner, '_, '_> {
    pub(super) fn persist<C: FnMut() -> bool>(
        self,
        fence: super::WalFence<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(DurableIntentPrefix<'owner>, IntentReceipt), PersistIntentPrefixError> {
        let receipt = self.receipt.clone();
        let durable = self.wal.persist(fence, ctx)?;
        Ok((durable, receipt))
    }
}

#[cfg(test)]
impl PreparedIntent<'_, '_, '_> {
    pub(super) fn observations(&self) -> ([u8; 32], [u8; 32], u64, &IntentReceipt) {
        (
            self.wal.ledger,
            self.wal.append.tip().ledger(),
            self.wal.binding.tick,
            self.receipt,
        )
    }
}

#[derive(Debug)]
pub(super) enum PrepareIntentError {
    ForeignOriginal,
    Control(ControlPageError),
    Original(StageS1OriginalReadError),
    Assets(MeteredAssetLeaseError<ControlPageError>),
    Watermarks(io::Error),
}

impl<'owner> IntentParent<'owner> {
    /// Changing session authority changes the original writer's height but consumes
    /// neither an Intent sequence nor a CAS reference.
    pub(super) fn persist_authority<C: FnMut() -> bool>(
        self,
        staged: &StageS1OriginalWrite<'_>,
        limits: StageS1OriginalLimits,
        fence: super::WalFence<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<DurableIntentPrefix<'owner>, super::HostAdmissionError> {
        use super::HostAdmissionError;
        let Self {
            append,
            watermarks,
            binding,
        } = self;
        let invalid = HostAdmissionError::Invalid("paid gameplay session original");
        let [operation] = staged.operations else {
            return Err(invalid);
        };
        let tick = append.tip().tick().checked_add(1).ok_or(invalid)?;
        if !matches!(
            (operation.kind, &operation.receipt),
            (
                StageS1OriginalKind::Register,
                StageS1OriginalReceipt::Register(_)
            ) | (
                StageS1OriginalKind::Revoke,
                StageS1OriginalReceipt::Revoke(_)
            )
        ) || staged.consumed.iter().next().is_some()
            || !matches_parent(append.tip(), &staged.identity, tick)
            || !watermarks.uses_paid_budget(ctx.memory_budget())
        {
            return Err(HostAdmissionError::Invalid(
                "paid gameplay session original",
            ));
        }
        let (frame, ledger) = prepare_stage_s1_original_frame(ctx, staged, limits)
            .map_err(|error| HostAdmissionError::Persistence(io::Error::other(error)))?;
        let memory = ctx.memory_budget().clone();
        let watermarks = watermarks
            .prepare_publish_batch(&[], &memory, &mut |visits, bytes| {
                ctx.charge_work(visits, bytes).map_err(io::Error::other)
            })
            .map_err(HostAdmissionError::Persistence)?;
        PreparedIntentWal {
            append,
            frame,
            ledger,
            commit_tick: tick,
            watermarks,
            binding,
            consumed: None,
        }
        .persist(fence, ctx)
        .map_err(persist_error)
    }
}

pub(super) fn persist_error(error: PersistIntentPrefixError) -> super::HostAdmissionError {
    use super::HostAdmissionError;
    match error {
        PersistIntentPrefixError::WriterRecoveryRequired(_)
        | PersistIntentPrefixError::RetentionRecoveryRequired(_) => {
            HostAdmissionError::RecoveryRequired
        }
        PersistIntentPrefixError::Rejected(error) => HostAdmissionError::Persistence(error),
        PersistIntentPrefixError::RetentionPreflight(error) => {
            HostAdmissionError::Persistence(io::Error::other(format!("{error:?}")))
        }
    }
}

impl<'owner, 'wire, 'cas> AssetAdmittedIntent<'owner, 'wire, 'cas> {
    /// Prepare the already classified original against the actual WAL
    /// parent. This wire descriptor does not attest a native World candidate.
    pub(super) fn prepare_original<'staged, C: FnMut() -> bool>(
        self,
        staged: &StageS1OriginalWrite<'staged>,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedIntent<'owner, 'cas, 'staged>, PrepareIntentError> {
        let (
            IntentParent {
                append,
                watermarks,
                binding,
            },
            original,
            path,
            lease,
        ) = self.into_inputs();
        let (commit_tick, expired) = match path {
            IntentPath::Fresh { commit_tick } => (commit_tick, false),
            IntentPath::Expired { commit_tick } => (commit_tick, true),
            IntentPath::HistoryRequired => return Err(PrepareIntentError::ForeignOriginal),
        };
        let [operation] = staged.operations else {
            return Err(PrepareIntentError::ForeignOriginal);
        };
        let StageS1OriginalReceipt::Intent(receipt) = &operation.receipt else {
            return Err(PrepareIntentError::ForeignOriginal);
        };
        let tip = append.tip();
        let bound = 2 * original.signed_bytes.len()
            + size_of::<PreparedIntent<'_, '_, '_>>()
            + size_of::<StageS1OriginalExpectation>()
            + size_of::<IntentReceipt>();
        ctx.charge_work(12, bound as u64)
            .map_err(PrepareIntentError::Control)?;
        if !watermarks.uses_paid_budget(ctx.memory_budget()) {
            return Err(PrepareIntentError::Control(ControlPageError::Invalid(
                "Stage S1 watermark source pool",
            )));
        }
        if !matches_parent(tip, &staged.identity, commit_tick)
            || !matches_original(&original, operation, receipt, expired)
        {
            return Err(PrepareIntentError::ForeignOriginal);
        }

        let consumed = match (expired, lease) {
            (false, Some(lease)) => Some(
                lease
                    .prepare_consumed(staged.consumed, |visits, bytes| {
                        ctx.charge_work(visits, bytes)
                    })
                    .map_err(PrepareIntentError::Assets)?,
            ),
            (true, None)
                if operation.spend == 0
                    && operation.event_start == operation.event_end
                    && staged.consumed.iter().next().is_none() =>
            {
                None
            }
            _ => return Err(PrepareIntentError::ForeignOriginal),
        };
        let (frame, ledger) = prepare_stage_s1_original_frame(ctx, staged, limits)
            .map_err(PrepareIntentError::Original)?;
        let slot = watermark_slot(tip, receipt, ctx)?;
        let memory = ctx.memory_budget().clone();
        let watermarks = watermarks
            .prepare_publish_batch(&[slot], &memory, &mut |visits, bytes| {
                ctx.charge_work(visits, bytes).map_err(io::Error::other)
            })
            .map_err(PrepareIntentError::Watermarks)?;
        Ok(PreparedIntent {
            wal: PreparedIntentWal {
                append,
                frame,
                ledger,
                commit_tick,
                watermarks,
                binding,
                consumed,
            },
            receipt,
        })
    }
}

impl<'owner, 'cas, 'run, 'budget, C: FnMut() -> bool>
    AdmittedPrefixInputs<'owner, '_, 'cas, 'run, 'budget, C>
{
    /// Bind the one candidate frame's exact FIFO and asset subset before the
    /// original, native watermark plan and physical lease can travel together.
    pub(super) fn prepare_originals<'staged>(
        self,
        staged: &StageS1OriginalWrite<'staged>,
        limits: StageS1OriginalLimits,
    ) -> Result<PreparedIntentPrefix<'owner, 'cas, 'staged, 'run, 'budget, C>, PrepareIntentError>
    {
        let AdmittedPrefixInputs {
            parent:
                IntentParent {
                    append,
                    watermarks,
                    binding,
                },
            commit_tick,
            ordered,
            authorized_refs,
            lease,
            ctx,
        } = self;
        let tip = append.tip();
        let slot_bytes = ordered.len() * size_of::<DedupSlot64>();
        ctx.charge_work(
            5,
            (size_of::<PreparedIntentPrefix<'_, '_, '_, '_, '_, C>>() + slot_bytes) as u64,
        )
        .map_err(PrepareIntentError::Control)?;
        if !ordered.uses_budget(ctx.memory_budget())
            || !watermarks.uses_paid_budget(ctx.memory_budget())
            || !matches_parent(tip, &staged.identity, commit_tick)
            || ordered.len() != staged.operations.len()
        {
            return Err(PrepareIntentError::ForeignOriginal);
        }
        let memory = ctx.memory_budget().clone();
        let _slot_allocation = memory
            .reserve(slot_bytes, MemoryClass::Ordinary)
            .map_err(|error| PrepareIntentError::Watermarks(io::Error::other(error)))?;
        let mut slots = Vec::new();
        slots
            .try_reserve_exact(ordered.len())
            .map_err(|error| PrepareIntentError::Watermarks(io::Error::other(error)))?;
        if slots.capacity() != ordered.len() {
            return Err(PrepareIntentError::ForeignOriginal);
        }
        for (index, (candidate, operation)) in ordered.iter().zip(staged.operations).enumerate() {
            let original = candidate.original();
            ctx.charge_work(
                8,
                (2 * original.signed_bytes.len() + size_of::<IntentReceipt>()) as u64,
            )
            .map_err(PrepareIntentError::Control)?;
            let StageS1OriginalReceipt::Intent(receipt) = &operation.receipt else {
                return Err(PrepareIntentError::ForeignOriginal);
            };
            let expired = candidate.fresh_blob_refs().is_none();
            if !matches_original(original, operation, receipt, expired)
                || (expired
                    && (operation.spend != 0 || operation.event_start != operation.event_end))
            {
                return Err(PrepareIntentError::ForeignOriginal);
            }
            // Every row was authenticated against the same committed tip.
            // Sum prior validated deltas for this particular actor and epoch,
            // including non-adjacent operations. The FIFO is capped at 128.
            ctx.charge_work(
                1 + index as u64,
                24 + index as u64 * (32 + 4 + 8 + 8 + 32 + 8),
            )
            .map_err(PrepareIntentError::Control)?;
            let mut cumulative = candidate
                .starting_spend
                .checked_add(operation.spend)
                .ok_or(PrepareIntentError::ForeignOriginal)?;
            for (prior, delta) in ordered[..index].iter().zip(&staged.operations[..index]) {
                let previous = prior.original();
                if previous.actor_pubkey == original.actor_pubkey
                    && previous.session_epoch == original.session_epoch
                {
                    if prior.starting_spend != candidate.starting_spend
                        || previous.delegation.certificate_digest
                            != original.delegation.certificate_digest
                        || previous.delegation.max_quota_spend
                            != original.delegation.max_quota_spend
                    {
                        return Err(PrepareIntentError::ForeignOriginal);
                    }
                    cumulative = cumulative
                        .checked_add(delta.spend)
                        .ok_or(PrepareIntentError::ForeignOriginal)?;
                }
            }
            if cumulative > original.delegation.max_quota_spend {
                return Err(PrepareIntentError::ForeignOriginal);
            }
            slots.push(watermark_slot(tip, receipt, ctx)?);
        }
        for consumed in staged.consumed.iter() {
            let references = MAX_BLOB_REFS_PER_INTENT as u64;
            ctx.charge_work(
                1 + references,
                2 * references * size_of_val(consumed) as u64,
            )
            .map_err(PrepareIntentError::Control)?;
            if !authorized_refs
                .iter()
                .any(|authorized| authorized == consumed)
            {
                return Err(PrepareIntentError::ForeignOriginal);
            }
        }
        let consumed = match lease {
            Some(lease) => Some(
                lease
                    .prepare_consumed(staged.consumed, |visits, bytes| {
                        ctx.charge_work(visits, bytes)
                    })
                    .map_err(PrepareIntentError::Assets)?,
            ),
            None if staged.consumed.iter().next().is_none() => None,
            None => return Err(PrepareIntentError::ForeignOriginal),
        };
        let watermarks = watermarks
            .prepare_publish_batch(&slots, &memory, &mut |visits, bytes| {
                ctx.charge_work(visits, bytes).map_err(io::Error::other)
            })
            .map_err(PrepareIntentError::Watermarks)?;
        let (frame, ledger) = prepare_stage_s1_original_frame(ctx, staged, limits)
            .map_err(PrepareIntentError::Original)?;
        Ok(PreparedIntentPrefix {
            wal: PreparedIntentWal {
                append,
                frame,
                ledger,
                commit_tick,
                watermarks,
                binding,
                consumed,
            },
            ctx,
        })
    }
}

fn matches_parent(
    tip: &QualifiedIntentTip,
    identity: &StageS1OriginalExpectation,
    commit_tick: u64,
) -> bool {
    identity.tick == commit_tick
        && identity.parent_ledger == tip.ledger()
        && identity.leader_epoch >= tip.committed_epoch()
        && tip
            .fence_epoch()
            .is_none_or(|epoch| epoch == identity.leader_epoch)
}

fn matches_original(
    original: &VerifiedIntent<'_>,
    operation: &StageS1OriginalOperation,
    receipt: &IntentReceipt,
    expired: bool,
) -> bool {
    operation.kind == StageS1OriginalKind::Intent
        && operation.actor == original.actor_pubkey
        && operation.epoch == original.session_epoch
        && operation.sequence == original.client_seq
        && operation.original.as_slice() == original.signed_bytes
        && (receipt.outcome_code == OUTCOME_EXPIRED_NOOP) == expired
}

fn watermark_slot<C: FnMut() -> bool>(
    tip: &QualifiedIntentTip,
    receipt: &IntentReceipt,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<DedupSlot64, PrepareIntentError> {
    ctx.charge_work(1, (2 * (16 + 32 + 32) + "oasis7.dedup.key.v1".len()) as u64)
        .map_err(PrepareIntentError::Control)?;
    Ok(DedupSlot64 {
        last_seq: receipt.client_seq.get(),
        session_epoch: receipt.session_epoch,
        outcome_code: receipt.outcome_code,
        last_active_window: 0,
        actor_key_digest: actor_key_digest(tip.world(), receipt.actor_pubkey),
        receipt_hash: receipt.receipt_hash,
    })
}
