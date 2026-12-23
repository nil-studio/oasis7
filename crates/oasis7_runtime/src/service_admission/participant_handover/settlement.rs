//! Detached verification of one private manual-production cut. The Host
//! independently authenticates the parent, entire journal and snapshot root.
//! An outcome is diagnostic evidence only, never authority to read or write.
use super::{ControlProofV1, ControlPublisher, Preview, World};
use crate::service_admission::participant_handover::production::ProductionPosition;
use crate::{DomainEvent, Journal, WorldEventBody, WorldEventId};
use oasis7_world_state::service_admission::participant_control::{
    ControlChangeV1, ControlOutcomeV1, proof::ProductionProofV1,
};
use std::collections::BTreeMap;

// Bound ordinary tick work independently of the duration in the offered log.
const MAX_SETTLEMENT_TICKS: u64 = 32;

pub struct VerifiedSettlement {
    pub start: ProductionPosition,
    pub debit: ControlOutcomeV1,
    pub handover: Option<ControlOutcomeV1>,
    pub completion_id: WorldEventId,
}

/// Re-execute a fresh start, optionally followed immediately by a signed
/// handover of that same grant. Only ordinary ticks up to the first due tick
/// are supported. No partial World, writer or speculative success escapes.
pub fn verify_settlement(
    parent: &World,
    proof: &ProductionProofV1,
    handover: Option<&ControlProofV1>,
    journal: &Journal,
    after_state_root: &str,
) -> Result<VerifiedSettlement, String> {
    PendingProduction::begin(Box::new(parent.clone()), proof, handover, journal)?
        .verify_terminal(journal, after_state_root)
}

/// A Host-authenticated checkpoint, strictly before the completion tick.
/// Snapshot bytes must use the same encoding as the private artifact store.
pub struct ProductionCheckpoint<'a> {
    pub tick: u64,
    pub journal: &'a Journal,
    pub snapshot_cbor: &'a [u8],
}

/// A replayed, still pending job. The caller may verify settlement, but
/// cannot extract a World, change the signed operation or submit new work.
pub struct PendingProduction<'a> {
    copy: Box<World>,
    proof: &'a ProductionProofV1,
    start: ProductionPosition,
    debit: ControlOutcomeV1,
    handover: Option<ControlOutcomeV1>,
}

impl<'a> PendingProduction<'a> {
    fn begin(
        mut copy: Box<World>,
        proof: &'a ProductionProofV1,
        handover: Option<&ControlProofV1>,
        journal: &Journal,
    ) -> Result<Self, String> {
        let suffix = journal
            .events
            .strip_prefix(copy.journal().events.as_slice())
            .ok_or("production journal prefix changed")?;
        if suffix.len() < 2 + usize::from(handover.is_some())
            || !copy.state().pending_recipe_jobs.is_empty()
        {
            return Err("expected a complete, isolated production cut".into());
        }
        let mut writer = ControlPublisher { world: &mut copy };
        let (debit, publication) = writer
            .commit_production(proof)
            .map_err(|e| format!("{e:?}"))?;
        let publication = publication.ok_or("production already started in parent")?;
        if &suffix[0] != publication.authorization.as_ref()
            || &suffix[1] != publication.recipe.as_ref()
        {
            return Err("production journal start mismatch".into());
        }
        let handover = handover
            .map(|next| {
                let intent = &proof.request.control;
                let (
                    ControlChangeV1::Consume { grant_id, .. },
                    ControlChangeV1::Handover {
                        grant_id: target, ..
                    },
                ) = (&intent.change, &next.signer.request.change)
                else {
                    return Err("expected a production grant handover");
                };
                if grant_id != target || next.signer.request.account_key != intent.account_key {
                    return Err("production grant handover changed scope");
                }
                let (outcome, change) = writer
                    .commit(&intent.account_key, next)
                    .map_err(|_| "invalid production grant handover")?;
                if change.is_none_or(|row| row.event != suffix[2])
                    || outcome.cumulative_batches != debit.cumulative_batches
                    || debit.generation.checked_add(1) != Some(outcome.generation)
                {
                    return Err("production grant handover mismatch");
                }
                Ok(outcome)
            })
            .transpose()?;
        Ok(Self {
            copy,
            proof,
            start: publication.position,
            debit,
            handover,
        })
    }

    pub(super) fn recover(
        copy: Box<World>,
        proof: &'a ProductionProofV1,
        handover: Option<&ControlProofV1>,
        checkpoint: ProductionCheckpoint<'_>,
    ) -> Result<Self, String> {
        let mut run = Self::begin(copy, proof, handover, checkpoint.journal)?;
        let id = run.start.action_id;
        let world = &mut run.copy;
        let from = world.state().time;
        let job = world
            .state()
            .pending_recipe_jobs
            .get(&id)
            .cloned()
            .ok_or("missing interrupted production")?;
        if !(from..job.ready_at).contains(&checkpoint.tick)
            || job.ready_at - from > MAX_SETTLEMENT_TICKS
        {
            return Err("checkpoint outside pending production interval".into());
        }
        // Re-execute only the bounded prefix. Never install an offered
        // snapshot or advance a clock from untrusted checkpoint fields.
        let balances = |world: &World| {
            let ledger = world.state().material_ledgers.get(&job.output_ledger);
            job.produce
                .iter()
                .chain(&job.byproducts)
                .map(|stack| ledger.and_then(|row| row.get(&stack.kind)).copied())
                .collect::<Vec<_>>()
        };
        let before = balances(world);
        for _ in from..checkpoint.tick {
            world.step().map_err(|e| format!("{e:?}"))?;
        }
        if world.state().time != checkpoint.tick
            || world.state().pending_recipe_jobs.get(&id) != Some(&job)
            || world.state().settled_recipe_job_ids.contains(&id)
            || world.state().recipe_completion_receipts.contains_key(&id)
            || world.runtime_backpressure_stats().journal_events_evicted != 0
            || balances(world) != before
        {
            return Err("pending production changed before completion".into());
        }
        // Authenticate the signed retry against the reconstructed history,
        // including when the original device no longer controls the Agent.
        let (original, duplicate) = ControlPublisher { world }
            .commit_production(proof)
            .map_err(|e| format!("{e:?}"))?;
        if original != run.debit
            || duplicate.is_some()
            || world.journal() != checkpoint.journal
            || oasis7_world_state::codec::snapshot_cbor(&world.snapshot())
                .map_err(|e| e.to_string())?
                != checkpoint.snapshot_cbor
        {
            return Err("production checkpoint or original debit mismatch".into());
        }
        Ok(run)
    }

    /// Internal evidence only. Disclosure still needs current read authority.
    pub fn original_debit(&self) -> ControlOutcomeV1 {
        self.debit
    }

    /// Consume the private continuation on success or failure. The Host
    /// independently authenticates the terminal journal and state root.
    pub fn verify_terminal(
        self,
        journal: &Journal,
        after_state_root: &str,
    ) -> Result<VerifiedSettlement, String> {
        let Self {
            mut copy,
            proof,
            start,
            debit,
            handover,
        } = self;
        let completion_id = complete(&mut copy, start.action_id)?;
        if copy.journal() != journal
            || copy.runtime_backpressure_stats().journal_events_evicted != 0
        {
            return Err("production journal differs from execution".into());
        }
        let bytes = oasis7_world_state::codec::snapshot_cbor(&copy.snapshot())
            .map_err(|e| e.to_string())?;
        if crate::blake3_hex(&bytes) != after_state_root
            || copy.preview_participant_production(proof)?.decision() != Preview::Replayed(debit)
        {
            return Err("production terminal state or original debit mismatch".into());
        }
        Ok(VerifiedSettlement {
            start,
            debit,
            handover,
            completion_id,
        })
    }
}

/// Require space in the bounded replay chain for the start and every
/// remaining ordinary tick. No job may strand a debit at the last cut.
/// This first adapter serializes one job with empty intermediate Node blocks.
pub(crate) fn check_next(
    world: &mut World,
    id: crate::ActionId,
    position: u64,
    start: bool,
    execute: bool,
) -> Result<(), String> {
    let state = world.state();
    let job = state
        .pending_recipe_jobs
        .get(&id)
        .cloned()
        .ok_or("missing isolated job")?;
    let remaining = job
        .ready_at
        .checked_sub(state.time)
        .ok_or("overdue isolated job")?;
    let terminal = position
        .checked_add(u64::from(start))
        .and_then(|pos| pos.checked_add(remaining))
        .ok_or("production position overflow")?;
    if position == 0
        || terminal > 1 + super::MAX_OPERATIONS as u64
        || state.pending_recipe_jobs.len() != 1
    {
        return Err("production exceeds isolated publication window".into());
    }
    settlement_plan(world, id)?;
    if start || !execute {
        return Ok(());
    }
    if remaining == 1 {
        complete(world, id)?;
    } else {
        let before = world
            .state()
            .material_ledgers
            .get(&job.output_ledger)
            .cloned();
        let next = world.state().time + 1;
        world.step().map_err(|e| format!("{e:?}"))?;
        let after = world.state();
        if after.time != next
            || after.pending_recipe_jobs.len() != 1
            || after.pending_recipe_jobs.get(&id) != Some(&job)
            || after.settled_recipe_job_ids.contains(&id)
            || after.recipe_completion_receipts.contains_key(&id)
            || after.material_ledgers.get(&job.output_ledger) != before.as_ref()
        {
            return Err("intermediate production tick mismatch".into());
        }
    }
    Ok(())
}

fn complete(world: &mut World, id: crate::ActionId) -> Result<WorldEventId, String> {
    settlement(world, id, true)?.ok_or("production settlement missing".into())
}

fn settlement_plan(world: &mut World, id: crate::ActionId) -> Result<(), String> {
    settlement(world, id, false).map(|_| ())
}

fn settlement(
    world: &mut World,
    id: crate::ActionId,
    execute: bool,
) -> Result<Option<WorldEventId>, String> {
    let state = world.state();
    let job = state
        .pending_recipe_jobs
        .get(&id)
        .cloned()
        .ok_or("production job missing")?;
    let ticks = job
        .ready_at
        .checked_sub(state.time)
        .ok_or("production job overdue")?;
    // A completion can park goods outside the ledger. Restrict this check
    // to direct delivery and account for repeated output kinds exactly once.
    if !(1..=MAX_SETTLEMENT_TICKS).contains(&ticks)
        || state.has_factory_output_container_spec(&job.factory_id)
        || job.produce.is_empty()
        || state.settled_recipe_job_ids.contains(&id)
        || state.recipe_completion_receipts.contains_key(&id)
    {
        return Err("unsupported production settlement".into());
    }
    let ledger = job.output_ledger;
    let mut expected = BTreeMap::new();
    for stack in job.produce.iter().chain(&job.byproducts) {
        let amount = expected.entry(stack.kind.clone()).or_insert_with(|| {
            state
                .material_ledgers
                .get(&ledger)
                .and_then(|row| row.get(&stack.kind))
                .copied()
                .unwrap_or(0)
        });
        if stack.amount <= 0 {
            return Err("invalid production credit".into());
        }
        *amount = amount
            .checked_add(stack.amount)
            .ok_or("production credit overflow")?;
    }
    if !execute {
        return Ok(None);
    }
    // Never synthesize completion events, advance the clock by assignment,
    // or write a material balance here. The normal tick owns all effects.
    for _ in 0..ticks {
        world.step().map_err(|e| format!("{e:?}"))?;
    }
    let state = world.state();
    let receipt = state
        .recipe_completion_receipts
        .get(&id)
        .ok_or("production receipt missing")?;
    let actual = state
        .material_ledgers
        .get(&ledger)
        .ok_or("production ledger missing")?;
    if state.pending_recipe_jobs.contains_key(&id)
        || !state.settled_recipe_job_ids.contains(&id)
        || receipt.job_id != id
        || receipt.requester_agent_id != job.requester_agent_id
        || receipt.factory_id != job.factory_id
        || receipt.recipe_id != job.recipe_id
        || receipt.accepted_batches != job.accepted_batches
        || receipt.produce != job.produce
        || receipt.byproducts != job.byproducts
        || receipt.output_ledger != ledger
        || expected
            .iter()
            .any(|(kind, value)| actual.get(kind) != Some(value))
    {
        return Err("production credit mismatch".into());
    }
    let mut events = world.journal().events.iter().filter(|row| {
        matches!(&row.body, WorldEventBody::Domain(DomainEvent::RecipeCompleted { job_id, .. }) if *job_id == id)
    });
    let event = events.next().ok_or("production completion missing")?;
    if event.time != job.ready_at || state.time != job.ready_at || events.next().is_some() {
        return Err("ambiguous production completion".into());
    }
    Ok(Some(event.id))
}
