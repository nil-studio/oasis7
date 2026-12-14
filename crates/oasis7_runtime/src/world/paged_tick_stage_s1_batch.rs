//! Ordered Runtime admission. Host checks the first sequence of each stream
//! against durable watermarks and supplies only new business originals.
use super::*;
use crate::stage_s1::{anchored_writer::QualifiedIntentTip, host_contract::DelegationLimits};
use oasis7_cas::verified_retention::{AssetLease, MeteredAssetLeaseError, VerifiedAssetScope};
use oasis7_proto::orthogonal_intent::{
    BlobRefList, IntentEnvelope, MAX_BLOB_REFS_PER_INTENT, MAX_INTENT_BYTES,
};

pub(in super::super) struct Original<'a> {
    pub(in super::super) intent: VerifiedIntent<'a>,
    pub(in super::super) envelope: IntentEnvelope,
    pub(in super::super) starting_spend: u64,
    pub(in super::super) ordinal: u32,
}

pub(in super::super) struct Admitted<'a> {
    pub(in super::super) parent: &'a QualifiedIntentTip,
    pub(in super::super) ordered: ReservedValue<Vec<Original<'a>>>,
    pub(in super::super) lease: Option<AssetLease<'a>>,
    _fee: MemoryReservation,
}

fn append_fresh<C: FnMut() -> bool>(
    union: &mut BlobRefList,
    refs: &BlobRefList,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), PagedActionError> {
    for item in refs.iter() {
        let visits = MAX_BLOB_REFS_PER_INTENT + 1;
        ctx.charge_work(visits as u64, (visits * size_of_val(item)) as u64)?;
        let prior = union.iter().find(|other| other.cid == item.cid);
        if let Some(prior) = prior {
            if prior != item {
                return Err(PagedActionError::Invalid("Stage S1 conflicting asset"));
            }
        } else {
            union
                .push(*item)
                .map_err(|_| PagedActionError::Invalid("Stage S1 asset union"))?;
        }
    }
    Ok(())
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Holds the physical writer tip and the live CAS lease through private
    /// preparation. No gameplay, spend, ACK or install follows from admission.
    // dark: #8600
    pub(in super::super) fn admit_stage_s1_batch<'a>(
        &mut self,
        writer: &'a QualifiedIntentAppend<'_>,
        authority: &[SessionAuthorityOriginal<'_>],
        wires: &[&'a [u8]],
        assets: &'a VerifiedAssetScope,
        maximum: usize,
    ) -> Result<Admitted<'a>, StageS1AuthorityFailure> {
        let parent = writer.tip();
        let count = wires.len();
        let tick = self.contribute(|ctx| {
            let roots = self.stage_s1_parent_roots;
            ctx.charge_work(
                6,
                (roots.world_id.len() + self.base.chain_resource_manifest.world_id.len()) as u64,
            )?;
            if count == 0
                || count > MAX_ORIGINALS
                || authority.len() > MAX_ORIGINALS - count
                || roots.height != parent.tick()
                || roots.world_id != self.base.chain_resource_manifest.world_id
                || !roots.uses_budget(ctx.memory_budget())
                || paid_wire_id(self.base, ctx)? != parent.world()
            {
                return Err(PagedActionError::Invalid("Stage S1 batch parent or count"));
            }
            parent
                .tick()
                .checked_add(1)
                .ok_or(PagedActionError::Invalid("Stage S1 batch tick exhausted"))
        })?;
        self.ensure_tick_journal_stage()?;
        if self
            .commands
            .stage
            .as_ref()
            .expect("journal")
            .stage_s1_authority_event_cursor()
            .2
            != 0
        {
            return self
                .contribute(|_| Err(PagedActionError::Invalid("late Stage S1 batch")))
                .map_err(Into::into);
        }
        self.contribute_stage_s1_authority_prefix(tick, authority, maximum)?;
        self.stage_s1_batch_started = true;
        let (mut ordered, fee, guard) = self.contribute(|ctx| {
            let bytes = count * (size_of::<Original<'_>>() + 4 * MAX_INTENT_BYTES);
            let guard_bytes = size_of::<Admitted<'_>>() + 3 * size_of::<BlobRefList>();
            ctx.charge_work(count as u64, (bytes + guard_bytes) as u64)?;
            let guard = ctx
                .memory_budget()
                .reserve(guard_bytes, MemoryClass::Ordinary)?;
            let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
            let mut ordered = Vec::<Original<'a>>::new();
            ordered
                .try_reserve_exact(count)
                .map_err(|_| PagedActionError::Invalid("Stage S1 batch allocation"))?;
            if ordered.capacity() != count {
                return Err(PagedActionError::Invalid("Stage S1 batch capacity"));
            }
            Ok((ordered, fee, guard))
        })?;
        let mut union = BlobRefList::default();
        let mut fresh = false;
        for (index, &bytes) in wires.iter().enumerate() {
            let envelope = self.contribute(|ctx| {
                if bytes.len() > MAX_INTENT_BYTES {
                    return Err(PagedActionError::Invalid("Stage S1 intent size"));
                }
                ctx.charge_work(
                    (bytes.len() + index + 4) as u64,
                    (8 * bytes.len() + index * 48) as u64,
                )?;
                let env = IntentEnvelope::decode(bytes)
                    .map_err(|_| PagedActionError::Invalid("Stage S1 canonical intent"))?;
                if let Some(last) = ordered.iter().rev().find(|row| {
                    row.intent.actor_pubkey == env.actor_id
                        && row.intent.session_epoch == env.session_epoch
                }) && last.intent.client_seq.checked_add(1) != Some(env.client_seq)
                {
                    return Err(PagedActionError::Invalid("Stage S1 noncontiguous intent"));
                }
                Ok(env)
            })?;
            let (intent, starting_spend) =
                self.with_paid_session_for_tick(tick, envelope.actor_id, |wire, latest, ctx| {
                    let view = current_view(latest, wire, envelope.actor_id, tick, ctx)?;
                    let intent = VerifiedIntent {
                        world_wire_id: wire,
                        actor_pubkey: envelope.actor_id,
                        session_epoch: envelope.session_epoch,
                        client_seq: envelope.client_seq,
                        max_tick_expiry: envelope.max_tick_expiry,
                        signed_bytes: bytes,
                        delegation: DelegationLimits {
                            session_pubkey: view.session_pubkey,
                            certificate_digest: view.certificate_digest,
                            allowed_scope_mask: view.allowed_scope_mask,
                            max_quota_spend: view.max_quota_spend,
                        },
                    };
                    let refs = authenticated_refs(wire, &intent, view, ctx)?;
                    if intent.max_tick_expiry >= tick {
                        fresh = true;
                        append_fresh(&mut union, &refs, ctx)?;
                    }
                    Ok((intent, view.cumulative_quota_spend))
                })?;
            ordered.push(Original {
                intent,
                envelope,
                starting_spend,
                ordinal: (authority.len() + index) as u32,
            });
        }
        let lease = self.contribute(|ctx| {
            if !fresh {
                return Ok(None);
            }
            let memory = ctx.memory_budget().clone();
            assets
                .lease_assets_for_world_metered(
                    &union,
                    tick,
                    parent.world(),
                    &memory,
                    |visits, bytes| ctx.charge_work(visits, bytes),
                )
                .map(Some)
                .map_err(|e| match e {
                    MeteredAssetLeaseError::Work(e) => e.into(),
                    MeteredAssetLeaseError::Retention(_) => {
                        PagedActionError::Invalid("Stage S1 fresh asset lease")
                    }
                })
        })?;
        Ok(Admitted {
            parent,
            ordered: fee.retain(ordered),
            lease,
            _fee: guard,
        })
    }
}
