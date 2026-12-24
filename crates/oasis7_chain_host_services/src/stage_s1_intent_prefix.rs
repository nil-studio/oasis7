//! Verify a bounded FIFO of same-tick originals before admitting any assets.
use super::{
    AssetAdmissionError, AssetLease, BlobRefList, ControlPageContext, ControlPageError,
    HostAdmissionError, IntentParent, PreflightError, SequenceDecision, SessionAuthorityView,
    StageS1IntentOwner, VerifiedAssetScope, VerifiedIntent, WalFence, actor_key_digest,
    verify_current_intent,
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, ReservedValue};
use std::io;

// Match the Stage S1 original wire and prepared durable watermark batch.
const MAX_ORDERED_INTENTS: usize = 128;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum PrefixDecision {
    Fresh,
    Expired,
    ReadCommittedHistory,
    PendingInPrefix,
}

pub(super) struct OrderedIntent<'wire> {
    original: VerifiedIntent<'wire>,
    pub(super) starting_spend: u64,
    actor_key: [u8; 16],
    fresh_blob_refs: Option<BlobRefList>,
}

impl<'wire> OrderedIntent<'wire> {
    pub(super) fn original(&self) -> &VerifiedIntent<'wire> {
        &self.original
    }

    pub(super) fn fresh_blob_refs(&self) -> Option<&BlobRefList> {
        self.fresh_blob_refs.as_ref()
    }
}

/// The actual writer and one continuing Control run stay borrowed through
/// admission, asset lease and candidate frame preparation.
pub(super) struct IntentPrefix<'owner, 'wire, 'run, 'budget, C> {
    parent: IntentParent<'owner>,
    commit_tick: u64,
    ordered: Vec<OrderedIntent<'wire>>,
    allocation: MemoryReservation,
    ctx: &'run mut ControlPageContext<'budget, C>,
}

pub(super) struct AssetAdmittedPrefix<'owner, 'wire, 'cas, 'run, 'budget, C> {
    prefix: IntentPrefix<'owner, 'wire, 'run, 'budget, C>,
    authorized_refs: BlobRefList,
    lease: Option<AssetLease<'cas>>,
}

pub(super) struct AdmittedPrefixInputs<'owner, 'wire, 'cas, 'run, 'budget, C> {
    pub(super) parent: IntentParent<'owner>,
    pub(super) commit_tick: u64,
    pub(super) ordered: ReservedValue<Vec<OrderedIntent<'wire>>>,
    pub(super) authorized_refs: BlobRefList,
    pub(super) lease: Option<AssetLease<'cas>>,
    pub(super) ctx: &'run mut ControlPageContext<'budget, C>,
}

impl StageS1IntentOwner {
    pub(super) fn begin_intent_prefix<'owner, 'wire, 'run, 'budget, C: FnMut() -> bool>(
        &'owner mut self,
        capacity: usize,
        fence: WalFence<'_>,
        ctx: &'run mut ControlPageContext<'budget, C>,
    ) -> Result<IntentPrefix<'owner, 'wire, 'run, 'budget, C>, HostAdmissionError> {
        if !(1..=MAX_ORDERED_INTENTS).contains(&capacity) {
            return Err(HostAdmissionError::Invalid(
                "Stage S1 intent prefix capacity",
            ));
        }
        let parent = self.qualify_intent_parent(fence, ctx)?;
        let commit_tick = parent
            .append
            .tip()
            .tick()
            .checked_add(1)
            .ok_or(HostAdmissionError::Sequence(SequenceDecision::Exhausted))?;
        let (ordered, allocation) = ctx
            .contribute(|ctx| -> Result<_, PreflightError> {
                ctx.qualify_owned_control_allocations()?;
                let bytes = capacity * size_of::<OrderedIntent<'wire>>();
                ctx.charge_work(
                    3,
                    (bytes + size_of::<IntentPrefix<'owner, 'wire, 'run, 'budget, C>>()) as u64,
                )?;
                let fee = ctx
                    .memory_budget()
                    .reserve(bytes, MemoryClass::Ordinary)
                    .map_err(|error| PreflightError::Io(io::Error::other(error)))?;
                let mut ordered = Vec::new();
                ordered
                    .try_reserve_exact(capacity)
                    .map_err(|error| PreflightError::Io(io::Error::other(error)))?;
                if ordered.capacity() != capacity {
                    return Err(
                        ControlPageError::Invalid("Stage S1 prefix physical capacity").into(),
                    );
                }
                Ok((ordered, fee))
            })
            .map_err(PreflightError::into_host)?;
        Ok(IntentPrefix {
            parent,
            commit_tick,
            ordered,
            allocation,
            ctx,
        })
    }
}

impl<'wire, C: FnMut() -> bool> IntentPrefix<'_, 'wire, '_, '_, C> {
    pub(super) fn commit_tick(&self) -> u64 {
        self.commit_tick
    }

    pub(super) fn ordered(&self) -> &[OrderedIntent<'wire>] {
        &self.ordered
    }

    pub(super) fn push(
        &mut self,
        original: VerifiedIntent<'wire>,
        authority: SessionAuthorityView,
    ) -> Result<PrefixDecision, HostAdmissionError> {
        let ctx = &mut *self.ctx;
        let tip = self.parent.append.tip();
        if authority.current_tick != tip.tick() {
            return Err(HostAdmissionError::RecoveryRequired);
        }
        if !self.allocation.uses_budget(ctx.memory_budget())
            || !self.parent.watermarks.uses_paid_budget(ctx.memory_budget())
        {
            return Err(HostAdmissionError::Invalid("Stage S1 prefix memory pool"));
        }
        let fresh_blob_refs = verify_current_intent(tip.world(), &original, authority, ctx)?;
        self.push_authenticated(original, fresh_blob_refs, authority.cumulative_quota_spend)
    }

    // dark: #8601. The Runtime reads the certificate from the retained
    // registry at this writer tip, never from a caller-provided view.
    pub(super) fn push_wire(
        &mut self,
        world: &oasis7_runtime::World,
        bytes: &'wire [u8],
    ) -> Result<PrefixDecision, HostAdmissionError> {
        let (original, refs, starting_spend) =
            oasis7_runtime::stage_s1::intent_wire::authenticate_gameplay_wire_with_spend(
                world,
                &self.parent.append,
                bytes,
                self.ctx,
            )?;
        self.push_authenticated(original, refs, starting_spend)
    }

    fn push_authenticated(
        &mut self,
        original: VerifiedIntent<'wire>,
        fresh_blob_refs: BlobRefList,
        starting_spend: u64,
    ) -> Result<PrefixDecision, HostAdmissionError> {
        let ctx = &mut *self.ctx;
        let tip = self.parent.append.tip();
        let (key, decision) = ctx
            .contribute(|ctx| -> Result<_, PreflightError> {
                let length = self.ordered.len() as u64;
                ctx.charge_work(
                    3 + length,
                    (2 * (16 + 32 + 32)
                        + "oasis7.dedup.key.v1".len()
                        + size_of::<OrderedIntent<'wire>>()) as u64
                        + length * (16 + 4 + 8),
                )?;
                let key = actor_key_digest(tip.world(), original.actor_pubkey);
                let pending = self.ordered.iter().rev().find(|candidate| {
                    candidate.actor_key == key
                        && candidate.original.session_epoch == original.session_epoch
                });
                if let Some(last) =
                    pending.filter(|last| original.client_seq > last.original.client_seq)
                {
                    let Some(expected) = last.original.client_seq.checked_add(1) else {
                        return Ok((key, Some(SequenceDecision::Exhausted)));
                    };
                    let decision = if original.client_seq == expected {
                        SequenceDecision::Execute
                    } else {
                        SequenceDecision::GapDetected { expected }
                    };
                    return Ok((key, Some(decision)));
                }
                let durable = self
                    .parent
                    .watermarks
                    .classify_metered(
                        &key,
                        original.session_epoch,
                        original.client_seq,
                        &mut |visits, bytes| {
                            ctx.charge_work(visits, bytes).map_err(io::Error::other)
                        },
                    )
                    .map_err(PreflightError::Io)?;
                // Some contiguous sequence numbers exist only in this prefix.
                // These deliberately never match a durable original.
                let decision = match (pending, durable) {
                    (Some(_), SequenceDecision::Execute | SequenceDecision::GapDetected { .. }) => {
                        None
                    }
                    (_, durable) => Some(durable),
                };
                Ok((key, decision))
            })
            .map_err(PreflightError::into_host)?;
        match decision {
            None => {
                // A contiguous but provisional sequence may refer to any
                // earlier entry, not necessarily the actor's last one.
                let count = self.ordered.len() as u64;
                ctx.charge_work(
                    count + 1,
                    count * (16 + 4 + 8) + 2 * original.signed_bytes.len() as u64,
                )
                .map_err(|e| PreflightError::Control(e).into_host())?;
                let same = self.ordered.iter().any(|candidate| {
                    candidate.actor_key == key
                        && candidate.original.session_epoch == original.session_epoch
                        && candidate.original.client_seq == original.client_seq
                        && candidate.original.signed_bytes == original.signed_bytes
                });
                return if same {
                    Ok(PrefixDecision::PendingInPrefix)
                } else {
                    Err(HostAdmissionError::Invalid(
                        "different signed Stage S1 original for pending sequence",
                    ))
                };
            }
            Some(SequenceDecision::Execute) => {}
            Some(SequenceDecision::Cached(_) | SequenceDecision::StaleSequence) => {
                return Ok(PrefixDecision::ReadCommittedHistory);
            }
            Some(other) => return Err(HostAdmissionError::Sequence(other)),
        }
        if self.ordered.len() == self.ordered.capacity() {
            return Err(HostAdmissionError::Invalid("Stage S1 intent prefix full"));
        }
        let (decision, fresh_blob_refs) = if original.max_tick_expiry < self.commit_tick {
            (PrefixDecision::Expired, None)
        } else {
            (PrefixDecision::Fresh, Some(fresh_blob_refs))
        };
        self.ordered.push(OrderedIntent {
            original,
            starting_spend,
            actor_key: key,
            fresh_blob_refs,
        });
        Ok(decision)
    }
}

impl<'owner, 'wire, 'run, 'budget, C: FnMut() -> bool>
    IntentPrefix<'owner, 'wire, 'run, 'budget, C>
{
    /// Lease the bounded union of distinct Fresh references. The fixed native
    /// consumed-reference format closes this prefix at its common size limit.
    pub(super) fn lease_assets<'cas>(
        self,
        scope: &'cas VerifiedAssetScope,
    ) -> Result<AssetAdmittedPrefix<'owner, 'wire, 'cas, 'run, 'budget, C>, AssetAdmissionError>
    {
        let ctx = &mut *self.ctx;
        if self.ordered.is_empty() || !self.allocation.uses_budget(ctx.memory_budget()) {
            return Err(AssetAdmissionError::Source);
        }
        let memory = ctx.memory_budget().clone();
        ctx.contribute(|ctx| -> Result<(), PreflightError> {
            let parent = self.parent.streams();
            ctx.charge_work(4, 256)?;
            if parent.binding.tick.checked_add(1) != Some(self.commit_tick)
                || parent.binding != self.parent.append.tip().dedup_binding()
            {
                return Err(ControlPageError::Invalid("Stage S1 prefix stream parent").into());
            }
            parent
                .table
                .preflight_sequences(
                    &self.ordered,
                    |row| {
                        (
                            row.actor_key,
                            row.original.session_epoch,
                            row.original.client_seq,
                        )
                    },
                    &memory,
                    &mut |visits, bytes| ctx.charge_work(visits, bytes).map_err(io::Error::other),
                )
                .map_err(PreflightError::Io)
        })
        .map_err(|e| AssetAdmissionError::Host(e.into_host()))?;
        let mut union = BlobRefList::default();
        let mut references = 0;
        let mut fresh = false;
        ctx.charge_work(2, size_of::<BlobRefList>() as u64)?;
        for candidate in &self.ordered {
            ctx.charge_work(1, 0)?;
            let Some(refs) = candidate.fresh_blob_refs() else {
                continue;
            };
            fresh = true;
            for reference in refs.iter() {
                ctx.charge_work(
                    2 + references,
                    (1 + references) * size_of_val(reference) as u64,
                )?;
                if let Some(previous) = union.iter().find(|entry| entry.cid == reference.cid) {
                    if previous != reference {
                        return Err(AssetAdmissionError::Source);
                    }
                    continue;
                }
                union
                    .push(*reference)
                    .map_err(|_| AssetAdmissionError::Source)?;
                references += 1;
            }
        }
        let lease = if fresh {
            Some(
                self.parent
                    .lease_assets(scope, &union, self.commit_tick, ctx)?,
            )
        } else {
            None
        };
        Ok(AssetAdmittedPrefix {
            prefix: self,
            authorized_refs: union,
            lease,
        })
    }
}

impl<'owner, 'wire, 'cas, 'run, 'budget, C>
    AssetAdmittedPrefix<'owner, 'wire, 'cas, 'run, 'budget, C>
{
    pub(super) fn into_inputs(self) -> AdmittedPrefixInputs<'owner, 'wire, 'cas, 'run, 'budget, C> {
        let IntentPrefix {
            parent,
            commit_tick,
            ordered,
            allocation,
            ctx,
        } = self.prefix;
        AdmittedPrefixInputs {
            parent,
            commit_tick,
            ordered: allocation.retain(ordered),
            authorized_refs: self.authorized_refs,
            lease: self.lease,
            ctx,
        }
    }
}
