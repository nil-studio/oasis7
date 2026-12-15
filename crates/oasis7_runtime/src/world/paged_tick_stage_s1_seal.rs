//! Bind original DATA to the actual indexed execution cut. The integrated
//! transfer needs a positive durability decision from the owning caller.
use super::super::super::super::threat_heatmap::PaidThreatHeatmap;
use super::super::super::super::{agents::ActorOutput, stage_s1_authority::BusinessLedger};
use super::*;
use crate::world::capability_authorization_command_stage::IndexedCommandParts;
use crate::world::paged_actions::effects::event_batch_hash;
use oasis7_formal_protocol::incremental_execution::{
    ExecutionError, PreparedGuard, RootSetV1, SealedExecutionBindingV1,
};
use oasis7_proto::orthogonal_intent::BlobRefList;
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, StageS1OriginalExpectation as Identity, StageS1OriginalImage,
    StageS1OriginalLimits as Limits, StageS1OriginalReadError, StageS1OriginalWrite,
    write_effect_owner_metadata,
};
use std::sync::Arc;

#[path = "paged_tick_stage_s1_install.rs"]
mod install;
// dark: #8601
#[path = "paged_tick_stage_s1_host.rs"]
mod host;

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(super) fn write_batch_effects(
        &self,
    ) -> Result<(PreparedGuard, EffectOwnerMetadata), PagedActionError> {
        let stage = self.commands.stage.as_ref().ok_or_else(invalid)?;
        let events = stage.private_batch_events(self.control)?;
        let mut effects = self.control.current_effect_metadata();
        self.control.with_io(|tx, source, sink, ctx| {
            tx.contribute(|tx| {
                ctx.contribute(|ctx| {
                    if self.control.has_failure() {
                        return Err(invalid());
                    }
                    let mut next = self.base.next_event_id;
                    let mut era = self.base.next_event_id_era;
                    for event in events {
                        ctx.charge_work(1, 0)?;
                        let (id, new_next, new_era) =
                            crate::World::preview_next_event_id(next, era);
                        if event.id != id || event.time != self.clock.time() {
                            return Err(invalid());
                        }
                        next = new_next;
                        era = new_era;
                    }
                    if (next, era, events.len()) != stage.stage_s1_authority_event_cursor() {
                        return Err(invalid());
                    }
                    (effects.next_id, effects.era) = stage.effect_allocator();
                    effects.next_event_id = next;
                    effects.next_event_era = era;
                    effects.event_batch_count = events.len() as u64;
                    effects.event_batch_hash = event_batch_hash(&events, ctx)?;
                    write_effect_owner_metadata(tx, source, sink, ctx, effects)?;
                    Ok((tx.guard(), effects))
                })
            })
        })
    }
}

pub(in super::super::super::super) struct BatchCut<'wire> {
    claim_epoch: u64,
    effects: EffectOwnerMetadata,
    allocator: ActionOwnerMetadata,
    threat: Option<PaidThreatHeatmap>,
    actors: Option<ActorOutput>,
    industry: Option<IndustryOutput>,
    guard: PreparedGuard,
    parent: Arc<ReservedValue<RootSetV1>>,
    time: u64,
    batch: Admitted<'wire>,
    ledger: BusinessLedger,
    roots: Commitments,
    parts: IndexedCommandParts,
    consensus: Option<ReservedValue<crate::TickConsensusRecord>>,
    sessions: Option<PreparedStageS1SessionWrite>,
}

impl<'wire, R, W, C> Executed<'wire, '_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    // dark: #8600
    pub(in super::super::super::super) fn detach_original(
        self,
    ) -> Result<BatchCut<'wire>, PagedActionError> {
        let mut frame = self.frame;
        frame.stage_s1_batch_operations(&self.batch)?;
        let stage = frame.commands.stage.take().ok_or_else(invalid)?;
        let parts = stage
            .into_indexed_parts()
            .map_err(|fallback| -> PagedActionError {
                if let Some((error, fee)) = frame.control.take_owned_failure() {
                    return crate::world::effect_event_stage::StageError::PaidWorld {
                        error,
                        _fee: fee,
                    }
                    .into();
                }
                frame
                    .control
                    .take_failure()
                    .map_or_else(|| fallback.into(), Into::into)
            });
        let control = frame.control;
        control.with_io(|tx, _, _, ctx| {
            tx.contribute(|tx| {
                ctx.contribute(|ctx| {
                    let mut parts = parts?;
                    if frame.accepted_threat(ctx)?.is_some() != self.consensus.is_some() {
                        return Err(invalid());
                    }
                    let actors = if self.consensus.is_some() {
                        let recipes = &frame.factories.recipes;
                        let output = frame.agents.prepare_output(
                            frame.actor_bank,
                            &mut parts.agent_resource_updates,
                            recipes.has_activities().then_some(recipes),
                            self.maximum,
                            ctx,
                        )?;
                        ctx.charge_work(24, 384)?;
                        for (kind, balance) in
                            frame.contracts.treasury_updates().into_iter().flatten()
                        {
                            if parts.resource_updates.insert(kind, balance).is_some() {
                                return Err(invalid());
                            }
                        }
                        Some(output)
                    } else {
                        None
                    };
                    ctx.charge_work(4, 0)?;
                    if !self.guard.same_cut(&tx.guard()) || control.has_failure() {
                        return Err(invalid());
                    }
                    Ok(BatchCut {
                        claim_epoch: frame.claims.last_epoch(ctx)?,
                        effects: self.effects,
                        allocator: self.allocator,
                        threat: frame.threat,
                        actors,
                        industry: self.industry,
                        guard: self.guard,
                        parent: frame.stage_s1_parent_roots.clone(),
                        time: frame.clock.time(),
                        batch: self.batch,
                        ledger: frame.stage_s1_batch.take().ok_or_else(invalid)?,
                        roots: self.roots,
                        parts,
                        consensus: self.consensus,
                        sessions: self.sessions,
                    })
                })
            })
        })
    }
}

fn encode<C: FnMut() -> bool>(
    roots: &RootSetV1,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<Vec<u8>>, PagedActionError> {
    let memory = ctx.memory_budget().clone();
    let mut stop = None;
    let data =
        roots.canonical_bytes_bounded_with_work(&memory, MemoryClass::Ordinary, &mut |v, b| {
            ctx.charge_work(v, b).map_err(|e| {
                stop = Some(e);
                ExecutionError::Aborted
            })
        });
    if let Some(e) = stop {
        return Err(e.into());
    }
    Ok(data?)
}
impl BatchCut<'_> {
    // dark: #8600
    pub(in super::super::super::super) fn sealed_image<C: FnMut() -> bool>(
        &self,
        identity: Identity,
        binding: &SealedExecutionBindingV1,
        after: &RootSetV1,
        limits: Limits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<StageS1OriginalImage, PagedActionError> {
        ctx.contribute(|ctx| {
            ctx.charge_work(12, 4096)?;
            binding.validate_source_guard(&self.guard, ctx.memory_budget())?;
            binding.validate_after_roots(after, ctx.memory_budget())?;
            if identity.tick != self.roots.tick
                || after.height != identity.tick
                || after.simulation_tick != self.time
                || !self.parent.uses_budget(ctx.memory_budget())
            {
                return Err(invalid());
            }
            let expected = match self.batch.source {
                BatchSource::Live { parent, .. } => {
                    if identity.parent_ledger != parent.ledger()
                        || identity.leader_epoch < parent.committed_epoch()
                        || parent
                            .fence_epoch()
                            .is_some_and(|e| e != identity.leader_epoch)
                    {
                        return Err(invalid());
                    }
                    None
                }
                BatchSource::Replay(original) => Some(original.metadata().ledger),
            };
            let parent = encode(&self.parent, ctx)?;
            let next = encode(after, ctx)?;
            let image = ctx
                .encode_stage_s1_original_record(
                    &StageS1OriginalWrite {
                        identity,
                        deterministic_time_ms: self.time.saturating_mul(1000),
                        parent_roots: &parent,
                        next_roots: &next,
                        state_root: &self.roots.state,
                        authorization_root: &self.roots.authorization,
                        receipts_root: &self.roots.receipts,
                        operations: self.ledger.originals(),
                        events: &self.parts.events,
                        tail: self.roots.tail.clone(),
                        consumed: &BlobRefList::default(),
                    },
                    limits,
                )
                .map_err(|e| match e {
                    StageS1OriginalReadError::Control(c) => PagedActionError::from(c),
                    _ => invalid(),
                })?;
            if expected.is_some_and(|digest| digest != image.ledger()) {
                return Err(invalid());
            }
            Ok(image)
        })
    }
}

use crate::world::{
    effect_event_stage::{EffectEventStage, ReadyEffectEventStage},
    paged_actions::{
        commands::fields::ReadyCommandFields, stage_s1_session_owner::ReadyStageS1SessionWrite,
    },
    step_staged_clock::TickClockDelta,
};

// This loan has no install method: the full business projection and durable
// append still belong to the integrated Runtime publisher. Drop is rollback.
pub(in super::super::super::super) struct PreparedBatchJournal<'owner, 'wire> {
    effects: EffectOwnerMetadata,
    allocator: ActionOwnerMetadata,
    threat: Option<PaidThreatHeatmap>,
    after: Arc<ReservedValue<RootSetV1>>,
    originals: BusinessLedger,
    image: StageS1OriginalImage,
    journal: Option<ReadyEffectEventStage>,
    sessions: Option<ReadyStageS1SessionWrite<'owner>>,
    _batch: Admitted<'wire>,
    _industry: Option<IndustryOutput>,
    _actors: Option<ActorOutput>,
    _commands: Option<ReadyCommandFields>,
    _routing: Option<
        crate::world::capability_authorization_command_stage::PreparedModuleTickRoutingSample,
    >,
}
impl PreparedBatchJournal<'_, '_> {
    #[cfg(test)]
    pub(in super::super::super::super) fn check_cut(&self, after: &RootSetV1, count: usize) {
        assert_eq!(&**self.after, after);
        assert_eq!(self.originals.originals().len(), count);
    }
    #[cfg(test)]
    pub(in super::super::super::super) fn compare_output(
        self,
        source: &crate::World,
        expected: &crate::World,
    ) {
        let mut actor_bank = Default::default();
        let mut industry_bank = Default::default();
        let mut commands = Default::default();
        let mut actual = source.clone();
        if let Some(fields) = self._commands {
            fields.install(&mut actual, &mut commands)
        }
        if let Some(actors) = self._actors {
            actors.install(&mut actual, &mut actor_bank, &mut commands)
        }
        assert_eq!(self._industry.is_some(), self.journal.is_some());
        if let Some(industry) = self._industry {
            industry.install(&mut actual.state, &mut industry_bank);
        }
        if let Some(journal) = self.journal {
            journal.install(&mut actual, &mut Default::default());
        }
        assert_eq!(actual.journal, expected.journal);
        assert_eq!(
            actual.tick_consensus_records,
            expected.tick_consensus_records
        );
        assert_eq!(self.allocator.next_id, expected.next_action_id);
        assert_eq!(self.effects.next_event_id, expected.next_event_id);
        if let Some(map) = self.threat {
            assert_eq!(map.rows(), &expected.threat_heatmap);
        }
        assert_eq!(actual.state.agents, expected.state.agents);
        assert_eq!(actual.state.resources, expected.state.resources);
        assert_eq!(
            actual.state.pending_factory_builds,
            expected.state.pending_factory_builds
        );
        assert_eq!(
            actual.state.material_ledgers,
            expected.state.material_ledgers
        );
        assert_eq!(actual.state.materials, expected.state.materials);
        assert_eq!(actual.state.factories, expected.state.factories);
        assert_eq!(
            actual.state.factory_construction_receipts,
            expected.state.factory_construction_receipts
        );
        assert_eq!(
            actual.state.factory_recycle_receipts,
            expected.state.factory_recycle_receipts
        );
        assert_eq!(
            actual.state.retired_factory_ids,
            expected.state.retired_factory_ids
        );
        assert_eq!(
            actual.state.industry_progress.stage,
            expected.state.industry_progress.stage
        );
        assert_eq!(
            actual.state.industry_progress.stage_updated_at,
            expected.state.industry_progress.stage_updated_at
        );
    }
    pub(in super::super::super::super) fn image(&self) -> &StageS1OriginalImage {
        &self.image
    }
    #[cfg(test)]
    pub(in super::super::super::super) fn events(
        &self,
    ) -> impl Iterator<Item = &crate::WorldEvent> {
        self.journal.iter().flat_map(|j| j.events())
    }
    #[cfg(test)]
    pub(in super::super::super::super) fn has_sessions(&self) -> bool {
        self.sessions.is_some()
    }
}
impl<'wire> BatchCut<'wire> {
    // dark: #8600
    pub(in super::super::super::super) fn prepare_journal<'owner, R, C: FnMut() -> bool>(
        mut self,
        owner: &'owner mut PagedActionWorld<R>,
        identity: Identity,
        binding: &SealedExecutionBindingV1,
        after: &RootSetV1,
        limits: Limits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedBatchJournal<'owner, 'wire>, PagedActionError> {
        let image = self.sealed_image(identity, binding, after, limits, ctx)?;
        let journal = ctx.contribute(|ctx| {
            let state = owner.state();
            if !Arc::ptr_eq(&state.roots, &self.parent)
                || !state.memory.same_pool(ctx.memory_budget())
            {
                return Err(invalid());
            }
            let events = ReadyCommandFields::detach_tick_events(&mut self.parts, ctx)?;
            match (events, self.consensus.take()) {
                (None, None) if self.time == state.world.state.time && self.sessions.is_none() => {
                    Ok(None)
                }
                (Some(events), None)
                    if self.time == state.world.state.time
                        && self.sessions.is_some()
                        && self.batch.ordered.is_empty() =>
                {
                    let stage = EffectEventStage::from_owned_authority(&state.world, events, ctx)?;
                    ctx.charge_work(1, self.roots.state.len() as u64)?;
                    let _root = ctx
                        .memory_budget()
                        .reserve(self.roots.state.len(), MemoryClass::Ordinary)?;
                    Ok(Some(stage.finish(
                        &state.world,
                        &state.event_allocations,
                        self.roots.state.to_string(),
                        ctx,
                    )?))
                }
                (Some(events), Some(expected)) => {
                    let clock = TickClockDelta::ordinary_after(state.world.state.time);
                    if !expected.uses_budget(ctx.memory_budget()) || self.time != clock.time() {
                        return Err(invalid());
                    }
                    let stage =
                        EffectEventStage::from_owned_next_tick(&state.world, clock, events, ctx)?;
                    ctx.charge_work(1, self.roots.state.len() as u64)?;
                    let _root = ctx
                        .memory_budget()
                        .reserve(self.roots.state.len(), MemoryClass::Ordinary)?;
                    let ready = stage.finish(
                        &state.world,
                        &state.event_allocations,
                        self.roots.state.to_string(),
                        ctx,
                    )?;
                    let digest = ctx.canonical_sha256(&*expected)?;
                    if digest.as_str() != ctx.canonical_sha256(ready.consensus_record())?.as_str() {
                        return Err(invalid());
                    }
                    Ok(Some(ready))
                }
                _ => Err(invalid()),
            }
        })?;
        let routing = self.parts.module_tick_routing_sample.take();
        let commands = if journal.is_some() {
            let state = owner.state();
            let parts = self.parts;
            Some(ctx.contribute(|ctx| {
                if !parts.events.is_empty() {
                    return Err(invalid());
                }
                let (fields, empty) =
                    ReadyCommandFields::prepare(&state.world, &state.command_fields, parts, ctx)?;
                if !empty.events().is_empty() {
                    return Err(invalid());
                }
                Ok(fields)
            })?)
        } else {
            None
        };
        let after = ctx.contribute(|ctx| {
            let size = 8192usize
                .checked_add(after.world_id.len())
                .ok_or_else(invalid)?;
            ctx.charge_work(1, size as u64)?;
            Ok::<_, PagedActionError>(Arc::new(
                ctx.memory_budget()
                    .reserve(size, MemoryClass::Ordinary)?
                    .retain(after.clone()),
            ))
        })?;
        let sessions = match self.sessions.take() {
            Some(write) => Some(owner.bind_stage_s1_session_write(write, ctx)?),
            None => None,
        };
        Ok(PreparedBatchJournal {
            after,
            originals: self.ledger,
            effects: self.effects,
            allocator: self.allocator,
            threat: self.threat,
            image,
            journal,
            sessions,
            _routing: routing,
            _commands: commands,
            _batch: self.batch,
            _industry: self.industry,
            _actors: self.actors,
        })
    }
}
