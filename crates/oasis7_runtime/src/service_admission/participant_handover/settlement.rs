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
    let suffix = journal
        .events
        .strip_prefix(parent.journal().events.as_slice())
        .ok_or("production journal prefix changed")?;
    if suffix.len() < 3 || !parent.state().pending_recipe_jobs.is_empty() {
        return Err("expected a complete, isolated production cut".into());
    }
    let mut copy = parent.clone();
    let mut writer = ControlPublisher { world: &mut copy };
    let (debit, publication) = writer
        .commit_production(proof)
        .map_err(|e| format!("{e:?}"))?;
    let publication = publication.ok_or("production already started in parent")?;
    if &suffix[0] != publication.authorization.as_ref() || &suffix[1] != publication.recipe.as_ref()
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
    let start = publication.position;
    let completion_id = complete(&mut copy, start.action_id)?;
    if copy.journal() != journal || copy.runtime_backpressure_stats().journal_events_evicted != 0 {
        return Err("production journal differs from execution".into());
    }
    let bytes =
        oasis7_world_state::codec::snapshot_cbor(&copy.snapshot()).map_err(|e| e.to_string())?;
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

fn complete(world: &mut World, id: crate::ActionId) -> Result<WorldEventId, String> {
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
    Ok(event.id)
}
