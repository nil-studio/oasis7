//! #10349. A manual production proposal over a single immutable parent.
//! This does not install a row, enqueue an action, publish a receipt, or
//! authorize the Executor to submit work. The isolated writer re-evaluates
//! the original proof at commit. Durable publication remains separate.
use super::{
    ControlChangeV1, ControlRequestV1, ControlSimulation, Preview, World, device_fingerprint,
    public_key, signing_bytes, verify_owner_signature_strict,
};
use crate::service_admission::game_task;
use crate::{Action, DomainEvent, WorldEventBody};
use oasis7_agent_api::game::{GameTaskFenceV1, GameTaskStatusV1};
use oasis7_world_state::service_admission::participant_control::{
    Fingerprint, ParticipantControlV1,
    proof::{DEVICE_PRODUCTION, DEVICE_PRODUCTION_QUOTE, ProductionIntentV1, ProductionProofV1},
    transaction::history_digest,
};

/// An authenticated retry carries no proposed effects. A historical outcome
/// is internal evidence only. Readers still need current authorization.
pub struct ProductionPreview {
    decision: Preview,
    change: Option<(Box<WorldEventBody>, Fingerprint)>,
}

impl ProductionPreview {
    pub fn decision(&self) -> Preview {
        self.decision
    }

    /// The prospective start and digest of the corresponding next control
    /// history. Neither can independently be used as an install token.
    pub fn proposed_change(&self) -> Option<(&WorldEventBody, Fingerprint)> {
        self.change
            .as_ref()
            .map(|(body, next)| (body.as_ref(), *next))
    }
}

/// Constructible only here, after the control and task checks. The caller
/// cannot substitute a different parent, action, module or power source.
pub(crate) struct VerifiedRecipe<'a> {
    world: &'a World,
    action: Action,
}

impl<'a> VerifiedRecipe<'a> {
    pub(crate) fn into_parts(self) -> (&'a World, Action) {
        (self.world, self.action)
    }
}

pub fn task_fence_digest(fence: &GameTaskFenceV1) -> Result<Fingerprint, String> {
    Ok(*blake3::hash(&signing_bytes("participant_production_task_v1", fence)?).as_bytes())
}

pub fn quote_digest(start: &WorldEventBody) -> Result<Fingerprint, String> {
    if !matches!(
        start,
        WorldEventBody::Domain(DomainEvent::RecipeStarted { .. })
    ) {
        return Err("participant production requires an accepted recipe".into());
    }
    Ok(*blake3::hash(&signing_bytes("participant_production_quote_v1", start)?).as_bytes())
}

/// Price a fresh operation on the current parent. This branch never reaches
/// record(), even if the caller requests the entire remaining allowance.
pub(crate) fn quote(
    world: &World,
    proof: &ProductionProofV1,
) -> Result<(WorldEventBody, Fingerprint), String> {
    let trial = ControlSimulation::new(world, &proof.request.control.account_key)?;
    let result = trial.inspect_quote(proof, |intent, task_id, batches| {
        evaluate(world, intent, task_id, batches)
    })?;
    Ok((result.start, result.quote))
}

pub(crate) fn preview(
    world: &World,
    proof: &ProductionProofV1,
) -> Result<ProductionPreview, String> {
    let (decision, proposal) = project(world, proof)?;
    let change = match proposal {
        None => None,
        Some(FreshStart { body, row }) => Some((body, history_digest(Some(&row))?)),
    };
    Ok(ProductionPreview { decision, change })
}

pub(crate) struct FreshStart {
    pub(crate) body: Box<WorldEventBody>,
    pub(crate) row: ParticipantControlV1,
}

/// A production projection can yield both effects or neither. The private
/// publisher repeats this against its own parent before installation.
pub(crate) fn project(
    world: &World,
    proof: &ProductionProofV1,
) -> Result<(Preview, Option<FreshStart>), String> {
    let mut trial = ControlSimulation::new(world, &proof.request.control.account_key)?;
    let (decision, start) = trial.project_start(proof, |intent, task_id, batches| {
        evaluate(world, intent, task_id, batches)
    })?;
    match (decision, start, trial.row) {
        (Preview::Replayed(_), None, Some(std::borrow::Cow::Borrowed(_))) => Ok((decision, None)),
        (Preview::Proposed(_), Some(body), Some(std::borrow::Cow::Owned(row))) => Ok((
            decision,
            Some(FreshStart {
                body: Box::new(body),
                row,
            }),
        )),
        _ => Err("inconsistent production projection".into()),
    }
}

/// Private metadata authenticated independently by the journal owner.
/// Never accept a position derived from the offered events themselves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProductionPosition {
    pub tick: u64,
    pub event_era: u64,
    pub authorization_id: crate::WorldEventId,
    pub recipe_id: crate::WorldEventId,
    pub action_era: u64,
    pub action_id: crate::ActionId,
    pub parent_journal: String,
    pub previous_state: String,
    pub next_state: String,
    pub previous_authority: String,
    pub next_authority: String,
    pub transaction_digest: Fingerprint,
}

#[derive(Clone)]
pub struct ProductionPublication {
    pub authorization: Box<crate::WorldEvent>,
    pub recipe: Box<crate::WorldEvent>,
    pub position: ProductionPosition,
}

struct Evaluated<T> {
    task: Fingerprint,
    quote: Fingerprint,
    accepted: u32,
    start: T,
}

/// Bind the allocated job, duration and complete economic terms.
/// The actual deadline is derived from the execution Tick, which the
/// submitter cannot know until the operation has been frozen.
pub fn retained_quote(start: &WorldEventBody, tick: u64) -> Result<Fingerprint, String> {
    let mut terms = start.clone();
    let WorldEventBody::Domain(DomainEvent::RecipeStarted {
        duration_ticks,
        ready_at,
        ..
    }) = &mut terms
    else {
        return Err("participant production requires an accepted recipe".into());
    };
    if tick.checked_add(u64::from(*duration_ticks)) != Some(*ready_at) {
        return Err("participant production deadline overflow".into());
    }
    *ready_at = 0;
    Ok(*blake3::hash(&signing_bytes(
        "participant_retained_production_terms_v1",
        &terms,
    )?)
    .as_bytes())
}

fn evaluate(
    world: &World,
    intent: &ProductionIntentV1,
    task_id: &str,
    batches: u32,
) -> Result<Evaluated<WorldEventBody>, String> {
    let control = game_task::current_control(world, &intent.agent_id)?
        .ok_or("participant production task unavailable")?;
    let fence = GameTaskFenceV1::from_control(&control);
    fence.validate()?;
    let task = task_fence_digest(&fence)?;
    if fence.task_id != task_id
        || fence.agent_id != intent.agent_id
        || fence.task_status != GameTaskStatusV1::Active
        || fence.active_goal_reference.is_none()
        || task != intent.task_fence_digest
    {
        return Err("participant production task changed or inactive".into());
    }
    // This is a manual operation. Do not mint a new executor or reactivate
    // the existing one. A revoked delegation also invalidates its task fence.
    let executor = fence
        .executor_binding
        .as_ref()
        .ok_or("task executor unavailable")?;
    crate::service_admission::agent_authority::validate_agent_signer(
        world,
        &intent.agent_id,
        &executor.executor_public_key,
        executor.delegation_generation.0,
    )?;
    let plan = crate::builtin_or_progression_recipe_plan(&intent.recipe_id, batches)
        .ok_or("unsupported participant production selection")?;
    let action = Action::ScheduleRecipe {
        requester_agent_id: intent.agent_id.clone(),
        factory_id: intent.factory_id.clone(),
        recipe_id: intent.recipe_id.clone(),
        plan,
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    };
    let start = World::preview_verified_recipe(VerifiedRecipe { world, action })
        .map_err(|e| format!("{e:?}"))?;
    let WorldEventBody::Domain(DomainEvent::RecipeStarted {
        requester_agent_id,
        factory_id,
        recipe_id,
        accepted_batches,
        emergency_power_obligation: None,
        committed_recipe_origin: None,
        ..
    }) = &start
    else {
        return Err("participant production did not start".into());
    };
    if requester_agent_id != &intent.agent_id
        || factory_id != &intent.factory_id
        || recipe_id != &intent.recipe_id
    {
        return Err("participant production selection changed".into());
    }
    Ok(Evaluated {
        task,
        quote: if world.verified_participant_parent().is_some() {
            retained_quote(&start, world.state().time)?
        } else {
            quote_digest(&start)?
        },
        accepted: *accepted_batches,
        start,
    })
}

#[derive(Clone, Copy)]
enum Purpose {
    Quote,
    Start,
}

enum Evaluation<T> {
    Original(super::ControlOutcomeV1),
    Fresh(Box<(ControlRequestV1, Evaluated<T>)>),
}

impl ControlSimulation<'_> {
    /// The only production evaluator is the real recipe decision above.
    /// Check the signed original before consulting mutable task/quote state.
    fn inspect<T>(
        &self,
        purpose: Purpose,
        proof: &ProductionProofV1,
        evaluate: impl FnOnce(&ProductionIntentV1, &str, u32) -> Result<Evaluated<T>, String>,
    ) -> Result<Evaluation<T>, String> {
        let mut scratch = [0_u8; 4096];
        serde_cbor::to_writer(&mut scratch[..], proof)
            .map_err(|_| "participant production proof exceeds encoding budget")?;
        let intent = &proof.request;
        let scope = &intent.control;
        self.check_scope(scope)?;
        let ControlChangeV1::Consume {
            grant_id,
            device,
            task_id,
            batches,
        } = &scope.change
        else {
            return Err("participant production requires a consumption request".into());
        };
        let key = public_key(&proof.subject_public_key)?;
        if *device != device_fingerprint(&key)
            || key == public_key(&self.receipt.owner_public_key)?
            || key == public_key(&self.policy.issuer_public_key)?
            || intent.agent_id != self.receipt.agent_id
            || [&intent.factory_id, &intent.recipe_id, &scope.operation_id]
                .iter()
                .any(|id| {
                    id.is_empty()
                        || id.len() > 256
                        || id.trim() != id.as_str()
                        || id.chars().any(char::is_control)
                })
        {
            return Err("participant production device or selection mismatch".into());
        }
        let domain = match (purpose, intent.quote_digest == [0; 32]) {
            (Purpose::Quote, true) => DEVICE_PRODUCTION_QUOTE,
            (Purpose::Start, false) => DEVICE_PRODUCTION,
            _ => return Err("participant production quote commitment mismatch".into()),
        };
        verify_owner_signature_strict(
            domain,
            intent,
            &proof.subject_public_key,
            &proof.signature_hex,
        )?;
        let request = ControlRequestV1 {
            operation_id: scope.operation_id.clone(),
            expected_generation: scope.expected_generation,
            change: scope.change.clone(),
            evidence_digest: *blake3::hash(&signing_bytes(
                "participant_production_verified_intent_v1",
                intent,
            )?)
            .as_bytes(),
        };
        let existing = self.row.as_ref().ok_or("participant control unavailable")?;
        if let Some(original) = existing.recorded(&request)? {
            return Ok(Evaluation::Original(original));
        }
        self.check_window(scope)?;
        self.projected_production_spend(
            &intent.agent_id,
            scope.expected_generation,
            &key,
            grant_id,
            task_id,
            *batches,
        )?;
        let count =
            u32::try_from(*batches).map_err(|_| "participant production quantity overflow")?;
        let result = evaluate(intent, task_id, count)?;
        if result.task != intent.task_fence_digest
            || (matches!(purpose, Purpose::Start) && result.quote != intent.quote_digest)
            || result.accepted != count
        {
            return Err("participant production task, quote or actual quantity changed".into());
        }
        Ok(Evaluation::Fresh(Box::new((request, result))))
    }

    fn inspect_quote<T>(
        &self,
        proof: &ProductionProofV1,
        evaluate: impl FnOnce(&ProductionIntentV1, &str, u32) -> Result<Evaluated<T>, String>,
    ) -> Result<Evaluated<T>, String> {
        match self.inspect(Purpose::Quote, proof, evaluate)? {
            Evaluation::Original(_) => Err("participant production already recorded".into()),
            Evaluation::Fresh(change) => Ok(change.1),
        }
    }

    fn project_start<T>(
        &mut self,
        proof: &ProductionProofV1,
        evaluate: impl FnOnce(&ProductionIntentV1, &str, u32) -> Result<Evaluated<T>, String>,
    ) -> Result<(Preview, Option<T>), String> {
        let (request, result) = match self.inspect(Purpose::Start, proof, evaluate)? {
            Evaluation::Original(original) => return Ok((Preview::Replayed(original), None)),
            Evaluation::Fresh(change) => *change,
        };
        // A partial fill never silently spends the requested quantity.
        // Only now copy the history and stage both effects, or neither.
        let row = self.row.as_mut().ok_or("participant control unavailable")?;
        let outcome = row.to_mut().record(request, self.tick)?;
        Ok((Preview::Proposed(outcome), Some(result.start)))
    }

    #[cfg(test)]
    pub(crate) fn fixture_quote(
        &self,
        proof: &ProductionProofV1,
        task: Fingerprint,
        quote: Fingerprint,
    ) -> Result<Fingerprint, String> {
        self.inspect_quote(proof, |_, _, accepted| {
            Ok(Evaluated {
                task,
                quote,
                accepted,
                start: (),
            })
        })
        .map(|result| result.quote)
    }

    /// Isolate signed consumption and retries from the domain fixture.
    #[cfg(test)]
    pub(crate) fn project_fixture_start(
        &mut self,
        proof: &ProductionProofV1,
        decide: impl FnOnce() -> Result<(Fingerprint, Fingerprint, u32), String>,
    ) -> Result<(Preview, bool), String> {
        self.project_start(proof, |_, _, _| {
            let (task, quote, accepted) = decide()?;
            Ok(Evaluated {
                task,
                quote,
                accepted,
                start: (),
            })
        })
        .map(|(decision, effect)| (decision, effect.is_some()))
    }
}
