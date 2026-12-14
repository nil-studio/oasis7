//! The exclusive Runtime borrow covers qualification, the external durability
//! decision and all moves. No session-only or journal-only publication escapes.
use super::*;
use crate::stage_s1::{
    anchored_writer::{
        AnchorRecoveryWork, ConfirmedIntentAppend, PreparedAppendError, WalFence, WalScope,
    },
    command_wal::PreparedWalFrame,
};
use crate::{CapabilityAuthorizationEvent, DomainEvent, WorldEventBody};
use oasis7_proto::memory_budget::MemoryReservation;
use std::io;

#[derive(Debug)]
pub(in super::super::super::super::super) enum BatchFailure {
    Prepare(PagedActionError),
    Append(PreparedAppendError),
    History(io::Error),
}
impl From<PagedActionError> for BatchFailure {
    fn from(e: PagedActionError) -> Self {
        Self::Prepare(e)
    }
}
impl From<ControlPageError> for BatchFailure {
    fn from(e: ControlPageError) -> Self {
        Self::Prepare(e.into())
    }
}
type Result<T> = std::result::Result<T, BatchFailure>;
type Seal<'a> = (&'a SealedExecutionBindingV1, &'a RootSetV1);

fn covered(body: &WorldEventBody) -> bool {
    matches!(
        body,
        WorldEventBody::Domain(
            DomainEvent::ActionAccepted { .. }
                | DomainEvent::FactoryBuildStarted { .. }
                | DomainEvent::FactoryBuilt { .. }
                | DomainEvent::FactoryDurabilityChanged { .. }
        ) | WorldEventBody::CapabilityAuthorization(
            CapabilityAuthorizationEvent::SessionDelegationRegistered { .. }
                | CapabilityAuthorizationEvent::SessionDelegationRevoked { .. }
        )
    )
}

struct Cache {
    authorization: String,
    fee: MemoryReservation,
}

fn check_scope<R, C: FnMut() -> bool>(
    owner: &PagedActionWorld<R>,
    append: &QualifiedIntentAppend<'_>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    let manifest = &owner.state().world.chain_resource_manifest;
    let genesis = manifest.genesis_ref.as_deref().ok_or_else(invalid)?;
    ctx.charge_work(4, 2 * (manifest.world_id.len() + genesis.len()) as u64)?;
    let scope = WalScope::new(&manifest.world_id, genesis).map_err(BatchFailure::History)?;
    if append.tip().dedup_binding().scope != scope {
        return Err(invalid().into());
    }
    Ok(())
}

impl BatchCut<'_> {
    // The general FIFO can produce more changes than this factory owner can
    // currently install. Refuse them before handing any bytes to the writer.
    fn admit_output<R, C: FnMut() -> bool>(
        &self,
        owner: &PagedActionWorld<R>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> std::result::Result<Cache, PagedActionError> {
        let state = owner.state();
        let advances = self.consensus.is_some();
        if !Arc::ptr_eq(&state.roots, &self.parent)
            || self.actors.is_some() != advances
            || self.industry.is_some() != advances
            || self.threat.is_some() != advances
            || !self.roots.authorization.uses_budget(ctx.memory_budget())
            || !state.memory.same_pool(ctx.memory_budget())
        {
            return Err(invalid());
        }
        ctx.charge_work(self.parts.events.len() as u64 + 1, 0)?;
        if self.parts.events.iter().any(|event| !covered(&event.body)) {
            return Err(PagedActionError::Unsupported(
                "unbound Stage S1 business output",
            ));
        }
        // The retained root is a plain String in World. Its replacement must
        // outlive the temporary hash which also feeds the original image.
        let digest = &self.roots.authorization;
        ctx.charge_work(1, digest.len() as u64)?;
        let fee = ctx
            .memory_budget()
            .reserve(digest.len(), MemoryClass::Ordinary)?;
        let authorization = digest.to_string();
        if authorization.capacity() > fee.bytes() {
            return Err(invalid());
        }
        if let Some(threat) = &self.threat {
            threat.prepay_replacement(&state.world.threat_heatmap, ctx)?;
        }
        Ok(Cache { authorization, fee })
    }

    /// The only fallible external operation is the caller's durable append.
    /// Recovery instead presents the selected physical record; sealed_image
    /// compares that exact ledger with the independently derived transition.
    // dark: #8600
    pub(in super::super::super::super::super) fn commit_factory_batch<
        'w,
        'ctx,
        R,
        C: FnMut() -> bool,
        T,
    >(
        self,
        owner: &mut PagedActionWorld<R>,
        original: (Identity, Limits),
        seal: Seal<'_>,
        ctx: &mut ControlPageContext<'ctx, C>,
        append: QualifiedIntentAppend<'w>,
        persist: impl FnOnce(
            QualifiedIntentAppend<'w>,
            PreparedWalFrame,
            [u8; 32],
            &mut ControlPageContext<'ctx, C>,
        )
            -> std::result::Result<(ConfirmedIntentAppend, T), PreparedAppendError>,
    ) -> Result<T> {
        let (identity, limits) = original;
        check_scope(owner, &append, ctx)?;
        if !matches!(self.batch.source,BatchSource::Live{parent,..} if parent == *append.tip()) {
            return Err(invalid().into());
        }
        self.transfer(owner, identity, seal, limits, ctx, move |ready, ctx| {
            let memory = ctx.memory_budget().clone();
            let ledger = ready.image.ledger();
            let rejected = |e| BatchFailure::Append(PreparedAppendError::Rejected(e));
            let frame = PreparedWalFrame::prepare_with_work(
                identity.tick,
                identity.leader_epoch,
                ready.image.payload(),
                &memory,
                |v, b| ctx.charge_work(v, b).map_err(io::Error::other),
            )
            .map_err(rejected)?;
            let expected = append
                .prepared_identity(&frame, ledger, |v, b| {
                    ctx.charge_work(v, b).map_err(io::Error::other)
                })
                .map_err(rejected)?;
            let outcome = persist(append, frame, ledger, ctx);
            let failure = match outcome {
                Ok((actual, value)) if actual.matches(&expected) => return Ok(value),
                Ok(_) => io::Error::other("Stage S1 confirmation differs from prepared batch"),
                Err(PreparedAppendError::Rejected(e)) => return Err(rejected(e)),
                Err(PreparedAppendError::RecoveryRequired(e)) => e,
            };
            if let Some(lease) = &ready._batch.lease {
                lease.require_recovery();
            }
            Err(BatchFailure::Append(PreparedAppendError::RecoveryRequired(
                failure,
            )))
        })
    }

    // Recovery only installs a re-executed frame after a complete physical
    // scan. A syntactically valid in-memory original is never sufficient.
    // dark: #8600
    pub(in super::super::super::super::super) fn install_factory_replay<R, C: FnMut() -> bool>(
        self,
        owner: &mut PagedActionWorld<R>,
        identity: Identity,
        seal: Seal<'_>,
        limits: Limits,
        ctx: &mut ControlPageContext<'_, C>,
        physical: (
            QualifiedIntentAppend<'_>,
            WalFence<'_>,
            &mut AnchorRecoveryWork,
        ),
    ) -> Result<()> {
        let (reader, fence, work) = physical;
        if !matches!(self.batch.source, BatchSource::Replay(_))
            || reader.tip().tick() < identity.tick
        {
            return Err(invalid().into());
        }
        check_scope(owner, &reader, ctx)?;
        self.transfer(owner, identity, seal, limits, ctx, |ready, ctx| {
            let memory = ctx.memory_budget().clone();
            let mut selected = false;
            reader
                .scan_committed_linked(&memory, work, fence, |frame, parent_ledger| {
                    let expected = Identity {
                        tick: frame.tick,
                        leader_epoch: frame.epoch,
                        parent_ledger,
                    };
                    if frame.tick == identity.tick {
                        ctx.charge_work(1, frame.payload.len() as u64)
                            .map_err(io::Error::other)?;
                        if selected
                            || frame.epoch != identity.leader_epoch
                            || parent_ledger != identity.parent_ledger
                            || frame.payload.as_slice() != ready.image.payload()
                        {
                            return Err(io::Error::other("unmatched Stage S1 recovery frame"));
                        }
                        selected = true;
                        Ok(ready.image.ledger())
                    } else {
                        let row = ctx
                            .decode_stage_s1_original_record(&frame.payload, expected, limits)
                            .map_err(io::Error::other)?;
                        Ok(row.metadata().ledger)
                    }
                })
                .map_err(BatchFailure::History)?;
            if !selected {
                return Err(invalid().into());
            }
            Ok(())
        })
    }

    pub(super) fn transfer<'ctx, R, C: FnMut() -> bool, T>(
        self,
        owner: &mut PagedActionWorld<R>,
        identity: Identity,
        seal: Seal<'_>,
        limits: Limits,
        ctx: &mut ControlPageContext<'ctx, C>,
        confirm: impl FnOnce(
            &PreparedBatchJournal<'_, '_>,
            &mut ControlPageContext<'ctx, C>,
        ) -> Result<T>,
    ) -> Result<T> {
        let cache = ctx.contribute(|ctx| self.admit_output(owner, ctx))?;
        let claim_epoch = self.claim_epoch;
        let ready = self.prepare_journal(owner, identity, seal.0, seal.1, limits, ctx)?;
        // Last cancellation point. Never poll cancellation after confirmation.
        ctx.contribute(|ctx| ctx.charge_work(1, 0))?;
        let confirmed = confirm(&ready, ctx)?;
        let PreparedBatchJournal {
            effects,
            allocator,
            threat,
            after,
            originals: _,
            image: _,
            journal,
            sessions,
            _commands: commands,
            _actors: actors,
            _industry: industry,
            _batch: batch,
            _routing: _,
        } = ready;
        if let Some(sessions) = sessions {
            sessions.install();
        }
        let state = owner.state_mut();
        let world = &mut state.world;
        if let Some(fields) = commands {
            fields.install(world, &mut state.command_fields);
        }
        if let Some(actors) = actors {
            actors.install(world, &mut state.actor_bank, &mut state.command_fields);
        }
        if let Some(industry) = industry {
            industry.install(&mut world.state, &mut state.industry_bank);
        }
        if let Some(threat) = threat {
            threat.install(&mut world.threat_heatmap, &mut state.batch_threat);
        }
        if let Some(journal) = journal {
            journal.install(world, &mut state.event_allocations);
        }
        world.state.time = after.simulation_tick;
        world.state.agent_claim_last_processed_epoch = claim_epoch;
        world.capability_authorization_root = cache.authorization;
        state.batch_authorization = Some(cache.fee);
        world.next_action_id = allocator.next_id;
        world.next_action_id_era = allocator.era;
        world.runtime_backpressure_stats.pending_actions_evicted = allocator.evicted;
        world.next_intent_id = effects.next_id;
        world.next_intent_id_era = effects.era;
        world.runtime_backpressure_stats.pending_effects_evicted = effects.pending_evicted;
        world.runtime_backpressure_stats.inflight_effects_evicted = effects.inflight_evicted;
        world
            .runtime_backpressure_stats
            .inflight_effect_dispatch_blocked = effects.dispatch_blocked;
        state.effects = Some(effects);
        state.roots = after;
        drop(batch);
        Ok(confirmed)
    }
}
