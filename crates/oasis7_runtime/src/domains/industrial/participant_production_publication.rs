//! One private, synchronous publication for one authorized manual start.
//! Journal order is control evidence then recipe. No control-only transition
//! can decode the first entry, and neither entry is installed independently.
use crate::service_admission::participant_handover::{
    Preview,
    production::{FreshStart, ProductionPosition, ProductionPublication, project},
    transaction::ControlPublisher,
};
use crate::state::industry_transition::PreparedIndustryEvent;
use crate::transaction::{
    BorrowedWorldView, PreparedStagedCommit, RootInstallContext, StagedTransition, SubsystemDelta,
    SynchronousEventTransition, TransitionContext, TransitionReject, publish_synchronous_event,
};
use crate::world::capability_authorization::deny;
use crate::world::control_prepare::{HotControlProjection, PreparedControlDelta};
use crate::{
    CapabilityAuthorizationEvent, CapabilityRevocationState, CausedBy, DomainEvent,
    TickConsensusRecord, World, WorldError, WorldEvent, WorldEventBody, WorldEventId,
};
use oasis7_world_state::service_admission::participant_control::{
    ControlOutcomeV1, proof::ProductionProofV1, transaction::transaction_digest,
};

// A CBOR break at offset zero is never a valid legacy ControlTransactionV1.
// A different signing domain alone would not distinguish the journal codecs.
const HEADER: &[u8] = b"\xffoasis7/participant/recipe-start/v1\0";
const MAX_PROOF_BYTES: usize = 4096;

fn evidence(proof: &ProductionProofV1) -> Result<Vec<u8>, WorldError> {
    let mut bytes = HEADER.to_vec();
    serde_cbor::to_writer(&mut bytes, proof).map_err(|e| deny(e.to_string()))?;
    if bytes.len() > HEADER.len() + MAX_PROOF_BYTES {
        return Err(deny("oversized production evidence"));
    }
    Ok(bytes)
}

struct Delta {
    industry: PreparedIndustryEvent,
    authority: CapabilityRevocationState,
    authority_root: String,
    control: PreparedControlDelta,
    journal: Vec<WorldEvent>,
    next_event: WorldEventId,
    next_era: u64,
}

impl SubsystemDelta for Delta {
    fn apply_infallible(self, ctx: &mut RootInstallContext<'_>) {
        self.industry.install(ctx.state_mut());
        ctx.world_mut().capability_revocation_state = self.authority;
        ctx.world_mut().capability_authorization_root = self.authority_root;
        ctx.install_control(self.control);
        // As in the ordinary industrial publication, route only the domain
        // event, after its sparse material, energy and job state is installed.
        if let Some(WorldEvent {
            body: WorldEventBody::Domain(event),
            ..
        }) = self.journal.last()
        {
            ctx.state_mut().route_domain_event(event);
        }
        ctx.install_journal_tail(self.next_event, self.next_era, self.journal, 0);
    }
}

struct Prepared {
    publication: ProductionPublication,
    consensus: TickConsensusRecord,
    delta: Delta,
}

fn prepare(
    world: &World,
    proof: &ProductionProofV1,
) -> Result<(ControlOutcomeV1, Option<Box<Prepared>>), WorldError> {
    world.verify_capability_authorization_root()?;
    let (decision, change) = project(world, proof).map_err(deny)?;
    let (outcome, change) = match (decision, change) {
        (Preview::Replayed(original), None) => return Ok((original, None)),
        (Preview::Proposed(outcome), Some(change)) => (outcome, change),
        _ => return Err(deny("invalid production projection")),
    };
    let prepared = prepare_fresh(world, proof, change)?;
    Ok((outcome, Some(Box::new(prepared))))
}

fn prepare_fresh(
    world: &World,
    proof: &ProductionProofV1,
    FreshStart { body, row }: FreshStart,
) -> Result<Prepared, WorldError> {
    // This isolated lane cannot leapfrog a pending FIFO, consume an Agent's
    // active delegated decision or prune the evidence for its own parent.
    if world.pending_actions_len() != 0
        || world
            .cognition
            .get("agent_delegation_active_decision")
            .is_some_and(|v| !v.is_null())
        || world.journal.len().saturating_add(2) > world.runtime_memory_limits.max_journal_events
        || world.runtime_backpressure_stats.journal_events_evicted != 0
        || world.next_event_id >= u64::MAX - 1
        || world.next_action_id == u64::MAX
    {
        return Err(deny(
            "production requires an idle, unpruned journal with capacity",
        ));
    }
    let tick = world.state.time;
    let mut control = HotControlProjection::new(world);
    let job = control.allocate_action();
    let WorldEventBody::Domain(start @ DomainEvent::RecipeStarted { job_id, .. }) = body.as_ref()
    else {
        return Err(deny("missing production start"));
    };
    if job != *job_id {
        return Err(deny("production action allocation mismatch"));
    }
    let (auth_id, next_id, next_era) =
        World::preview_next_event_id(world.next_event_id, world.next_event_id_era);
    let (start_id, next_event, next_era) = World::preview_next_event_id(next_id, next_era);
    world.validate_agent_intent_receipt_reference(start, Some(start_id))?;
    let industry = PreparedIndustryEvent::prepare(&world.state, start, tick)?;
    let next_state =
        world.state_root_hash_for_state_with_industry_overlay(&world.state, &industry)?;
    let key = &proof.request.control.account_key;
    let mut authority = world.capability_revocation_state.clone();
    if authority
        .participant_controls
        .insert(key.clone(), row)
        .is_none()
    {
        return Err(deny("production requires an existing controller"));
    }
    let authority_root = world.compute_capability_authorization_root_with_projection(
        world.capability_grants_v2(),
        &authority,
        world.capability_invocation_contexts(),
        world.capability_budget_accounts(),
    )?;
    let bytes = evidence(proof)?;
    let position = ProductionPosition {
        tick,
        event_era: world.next_event_id_era,
        authorization_id: auth_id,
        recipe_id: start_id,
        action_era: world.next_action_id_era,
        action_id: job,
        parent_journal: crate::util::hash_json(&(
            world.journal.commitment()?,
            world.journal.len(),
        ))?,
        previous_state: world.current_state_root_hash()?,
        next_state: next_state.clone(),
        previous_authority: world.capability_authorization_root.clone(),
        next_authority: authority_root.clone(),
        transaction_digest: transaction_digest(&bytes),
    };
    let authorization = WorldEvent {
        id: auth_id,
        time: tick,
        caused_by: None,
        body: WorldEventBody::CapabilityAuthorization(
            CapabilityAuthorizationEvent::ParticipantControlCommittedV1 {
                account_key: key.clone(),
                transaction_bytes: bytes,
            },
        ),
    };
    let recipe = WorldEvent {
        id: start_id,
        time: tick,
        caused_by: Some(CausedBy::Action(job)),
        body: *body,
    };
    let mut journal = world.journal.events.clone();
    journal.extend([authorization.clone(), recipe.clone()]);
    let tick_events: Vec<_> = journal.iter().filter(|e| e.time == tick).cloned().collect();
    let consensus = world.build_tick_consensus_record_for_prepared_events(
        tick,
        &tick_events,
        next_state.clone(),
    )?;
    world.validate_tick_consensus_candidate_for_prepared_publication(
        &consensus,
        &tick_events,
        &next_state,
    )?;
    Ok(Prepared {
        publication: ProductionPublication {
            authorization: Box::new(authorization),
            recipe: Box::new(recipe),
            position,
        },
        consensus,
        delta: Delta {
            industry,
            authority,
            authority_root,
            control: control.finish(),
            journal,
            next_event,
            next_era,
        },
    })
}

struct Replay<'a> {
    authorization: &'a WorldEvent,
    recipe: &'a WorldEvent,
    expected: &'a ProductionPosition,
}

impl Replay<'_> {
    fn stage(&self, world: &World) -> Result<(TickConsensusRecord, Delta), WorldError> {
        let WorldEventBody::CapabilityAuthorization(
            CapabilityAuthorizationEvent::ParticipantControlCommittedV1 {
                transaction_bytes, ..
            },
        ) = &self.authorization.body
        else {
            return Err(deny("missing production authorization"));
        };
        if transaction_bytes.len() > HEADER.len() + MAX_PROOF_BYTES
            || !transaction_bytes.starts_with(HEADER)
            || transaction_digest(transaction_bytes) != self.expected.transaction_digest
        {
            return Err(deny("production evidence or commitment mismatch"));
        }
        let proof = serde_cbor::from_slice::<ProductionProofV1>(&transaction_bytes[HEADER.len()..])
            .map_err(|e| deny(e.to_string()))?;
        let (_, candidate) = prepare(world, &proof)?;
        let Prepared {
            publication,
            consensus,
            delta,
        } = *candidate.ok_or_else(|| deny("production journal replay needs a new operation"))?;
        // Recreate the entire pair, including canonical evidence encoding,
        // action causality, exact journal positions and both prospective roots.
        if &publication.position != self.expected
            || publication.authorization.as_ref() != self.authorization
            || publication.recipe.as_ref() != self.recipe
        {
            return Err(deny("production journal projection mismatch"));
        }
        Ok((consensus, delta))
    }
}

impl StagedTransition for Replay<'_> {
    type Delta = Delta;

    fn prepare(
        &self,
        view: &BorrowedWorldView<'_>,
        _: &TransitionContext,
    ) -> Result<PreparedStagedCommit<Delta>, TransitionReject> {
        let (consensus, delta) = self.stage(view.world())?;
        Ok(PreparedStagedCommit::new(
            view.base_head().clone(),
            Some(consensus),
            delta,
        ))
    }
}

impl SynchronousEventTransition for Replay<'_> {
    fn prepare_event(
        &self,
        world: &World,
        _: &TransitionContext,
    ) -> Result<(WorldEventId, TickConsensusRecord, Delta), TransitionReject> {
        let (consensus, delta) = self.stage(world)?;
        Ok((self.recipe.id, consensus, delta))
    }
}

impl World {
    /// Check a complete private pair without authorizing recovery or a write.
    pub fn verify_participant_production_events(
        &self,
        authorization: &WorldEvent,
        recipe: &WorldEvent,
        expected: &ProductionPosition,
    ) -> Result<(), WorldError> {
        Replay {
            authorization,
            recipe,
            expected,
        }
        .stage(self)
        .map(|_| ())
    }
}

impl ControlPublisher<'_> {
    /// Isolated writer only. An authenticated retry produces no events.
    /// Host durability must precede any externally visible acknowledgement.
    pub fn commit_production(
        &mut self,
        proof: &ProductionProofV1,
    ) -> Result<(ControlOutcomeV1, Option<ProductionPublication>), WorldError> {
        let (outcome, proposal) = prepare(self.target(), proof)?;
        let Some(proposal) = proposal else {
            return Ok((outcome, None));
        };
        let Prepared { publication, .. } = *proposal;
        self.replay_production(
            &publication.authorization,
            &publication.recipe,
            &publication.position,
        )?;
        Ok((outcome, Some(publication)))
    }

    /// Only for a position authenticated independently by a private writer.
    pub fn replay_production(
        &mut self,
        authorization: &WorldEvent,
        recipe: &WorldEvent,
        expected: &ProductionPosition,
    ) -> Result<(), WorldError> {
        let world = self.target();
        let ctx = TransitionContext::new(world.state.time, None);
        publish_synchronous_event(
            world,
            &Replay {
                authorization,
                recipe,
                expected,
            },
            &ctx,
        )?;
        Ok(())
    }
}
