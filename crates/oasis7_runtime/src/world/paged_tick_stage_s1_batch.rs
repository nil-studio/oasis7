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
    fee: std::sync::Arc<MemoryReservation>,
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

        let (mut ordered, ordered_fee, guard) = self.contribute(|ctx| {
            let bytes = count * (size_of::<Original<'_>>() + 4 * MAX_INTENT_BYTES);
            let guard_bytes = size_of::<Admitted<'_>>()
                + 3 * size_of::<BlobRefList>()
                + BusinessLedger::bytes(count + authority.len());
            if bytes + guard_bytes > maximum {
                return Err(PagedActionError::Invalid("Stage S1 admission byte limit"));
            }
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
            if intent.max_tick_expiry >= tick {
                self.check_batch_owner(&envelope, maximum)?;
            }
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
        let fee = std::sync::Arc::new(guard);
        self.stage_s1_batch = Some(self.contribute(|ctx| {
            BusinessLedger::new(
                tick,
                count + authority.len(),
                fee.clone(),
                self.stage_s1_authority.as_ref(),
                ctx,
            )
        })?);
        Ok(Admitted {
            parent,
            ordered: ordered_fee.retain(ordered),
            lease,
            fee,
        })
    }

    // Resolve both sides through the paid participant / claim paths. The
    // optional viewer player key is never authority for a signed original.
    fn check_batch_owner(
        &self,
        envelope: &IntentEnvelope,
        maximum: usize,
    ) -> Result<(), PagedActionError> {
        let request = &envelope.action;
        let actor = request.target_agent_id.trim();
        let identity = self.safe_retained_identity(actor, maximum)?;
        let owner = self.safe_retained_owner(actor, maximum)?;
        self.contribute(|ctx| {
            let (Some(identity), Some(owner)) = (identity, owner) else {
                return Err(denied(ctx, "gameplay Agent has no current owner")?);
            };
            ctx.charge_work(
                6,
                (request.player_id.len()
                    + owner.player_id.len()
                    + identity.owner_binding.len()
                    + 192) as u64,
            )?;
            let mut key = [0u8; 64];
            hex::encode_to_slice(envelope.actor_id, &mut key).expect("fixed owner key");
            if owner.player_id != identity.owner_binding
                || owner.player_id != request.player_id
                || owner.public_key.as_deref().map(str::as_bytes) != Some(key.as_slice())
            {
                return Err(denied(
                    ctx,
                    "gameplay player or signer differs from Agent owner",
                )?);
            }
            Ok(())
        })
    }
}

#[path = "paged_tick_stage_s1_business.rs"]
mod business;
pub(in super::super) use business::BusinessLedger;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::paged_actions::tests::{quota, work};
    use oasis7_proto::{
        memory_budget::MemoryBudget,
        orthogonal_intent::{BlobKind, BlobRef},
    };

    #[test]
    fn ordered_union_keeps_first_reference_and_rejects_conflicting_or_excess_assets() {
        let budget = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&budget, &mut io, work(), 1_000_000, || false).unwrap();
        let item = |key: u8| BlobRef {
            cid: [key; 32],
            byte_len: 11,
            kind: BlobKind::Blueprint,
        };
        let refs = |items: &[BlobRef]| {
            let mut list = BlobRefList::default();
            for &row in items {
                list.push(row).unwrap();
            }
            list
        };
        let mut union = BlobRefList::default();
        append_fresh(&mut union, &refs(&[item(2), item(1)]), &mut ctx).unwrap();
        append_fresh(&mut union, &refs(&[item(1), item(3)]), &mut ctx).unwrap();
        assert_eq!(union, refs(&[item(2), item(1), item(3)]));
        for conflict in [
            BlobRef {
                byte_len: 12,
                ..item(1)
            },
            BlobRef {
                kind: BlobKind::WasmModule,
                ..item(2)
            },
        ] {
            assert!(append_fresh(&mut union, &refs(&[conflict]), &mut ctx).is_err());
        }
        for i in 4..=MAX_BLOB_REFS_PER_INTENT {
            append_fresh(&mut union, &refs(&[item(i as u8)]), &mut ctx).unwrap();
        }
        assert!(append_fresh(&mut union, &refs(&[item(99)]), &mut ctx).is_err());
    }
}
