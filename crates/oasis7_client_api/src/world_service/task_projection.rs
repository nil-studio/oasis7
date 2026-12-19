//! Shared structural validation for normalized and original task views.
//! This does NOT authenticate service signatures or grant read authority. Call only
//! after verifying the exact original response bytes/domain/request and trusted key.
use super::*;
use oasis7_agent_api::{FeedbackEnvelopeV1, RuntimeBindingV1, RuntimeReceiptLineageV1};
use oasis7_agent_api::{
    game::{GameTaskControlV1, GameTaskFenceV1},
    world_context::WorldServiceAgentContext,
};
use serde::Deserialize;
use serde_json::Value;
/// Typed client read model decoded only after authentication of the complete
/// normalized JSON response. This value cannot be submitted as a World.
#[derive(Debug, Clone)]
pub struct TaskWorldProjection {
    pub state: Value,
    pub feedback_history: Vec<AuthorizedFeedbackRecord>,
    pub native_delegation_authorizations:
        Vec<oasis7_agent_api::world_quote::AgentDelegationAuthorizationV1>,
    pub game_task_control: Option<GameTaskControlV1>,
    pub agent_context: Option<WorldServiceAgentContext>,
    pub runtime_binding: Option<RuntimeBindingV1>,
}
use crate::world_read_observation::{
    ScopedAgentReadReferenceV1 as ScopedAgent, WorldReadObservationV1,
};
#[derive(Deserialize)]
struct History {
    agent_id: String,
    records: Vec<AuthorizedFeedbackRecord>,
}
#[derive(Debug, Clone, serde::Serialize, Deserialize)]
pub struct AuthorizedFeedbackRecord {
    pub feedback: FeedbackEnvelopeV1,
    pub original_envelope_digest: String,
    pub delivery_state: String,
    pub receipt_lineage: Option<RuntimeReceiptLineageV1>,
}
#[derive(Deserialize)]
struct OwnerScope {
    agent_id: String,
    world_id: String,
    reorg_epoch: u64,
    canonical_authority: OwnerAuthority,
}
#[derive(Deserialize)]
struct OwnerAuthority {
    branch_id: String,
    agent_identity_generation: u64,
}
/// Only validation inputs are decoded here. The signed original retains every
/// legacy field and its JSON numeric representation without reserialization.
#[derive(Deserialize)]
struct ProjectionChecks {
    state: Value,
    runtime_binding: Option<RuntimeBindingV1>,
    agent_context: Option<WorldServiceAgentContext>,
    game_task_control: Option<GameTaskControlV1>,
    canonical_agent_owner: Option<OwnerScope>,
    canonical_agent_chat: Option<OwnerScope>,
    #[serde(default)]
    native_delegation_authorizations:
        Vec<oasis7_agent_api::world_quote::AgentDelegationAuthorizationV1>,
    feedback_history: Option<History>,
    scheduler_wakes: Vec<ScopedAgent>,
    continuations: Vec<ScopedAgent>,
    cognition_leases: Vec<ScopedAgent>,
    continuation_contexts: std::collections::BTreeMap<String, Value>,
    events: Vec<Value>,
}
fn invalid(message: impl ToString) -> String {
    message.to_string()
}

/// Validated shape only. Not a signed observation or execution capability.
pub struct ValidatedTaskProjection {
    pub projection: TaskWorldProjection,
    pub task_fence: Option<GameTaskFenceV1>,
}
pub fn validate_task_projection(
    response: &ReadWorldViewResponse<Value>,
    request: &ReadWorldViewRequest,
) -> Result<ValidatedTaskProjection, String> {
    validate_envelope(response, request)?;
    let checks: ProjectionChecks =
        serde_json::from_value(response.view.clone()).map_err(invalid)?;
    let task_fence = validate_fields(
        response,
        request,
        TaskFields {
            tick: checks.state.get("time").and_then(Value::as_u64),
            binding: checks.runtime_binding.as_ref(),
            context: checks.agent_context.as_ref(),
            control: checks.game_task_control.as_ref(),
            references: [
                &checks.scheduler_wakes,
                &checks.continuations,
                &checks.cognition_leases,
            ],
            authorizations: &checks.native_delegation_authorizations,
            owners: [checks.canonical_agent_owner, checks.canonical_agent_chat],
            feedback: checks.feedback_history.as_ref().map(|history| {
                (
                    history.agent_id.as_str(),
                    history.records.iter().map(|record| Feedback {
                        feedback: &record.feedback,
                        original_envelope_digest: &record.original_envelope_digest,
                        delivery_state: &record.delivery_state,
                        receipt_lineage: &record.receipt_lineage,
                    }),
                )
            }),
        },
    )?;
    // Retained in the original signed projection, never interpreted as
    // capabilities or independent proof by this client.
    let _ = (&checks.events, &checks.continuation_contexts);
    Ok(ValidatedTaskProjection {
        projection: TaskWorldProjection {
            state: checks.state,
            feedback_history: checks
                .feedback_history
                .map(|h| h.records)
                .unwrap_or_default(),
            native_delegation_authorizations: checks.native_delegation_authorizations,
            game_task_control: checks.game_task_control,
            agent_context: checks.agent_context,
            runtime_binding: checks.runtime_binding,
        },
        task_fence,
    })
}

fn validate_envelope<P>(
    response: &ReadWorldViewResponse<P>,
    request: &ReadWorldViewRequest,
) -> Result<(), String> {
    if response.execution_evidence_scope.is_some() {
        return Err(invalid("task client requires ordinary service evidence"));
    }
    response.validate(request).map_err(invalid)?;
    Ok(())
}

/// Structural task checks on the authenticated original. The observation
/// intentionally omits chat, so only its owner scope is decoded separately.
pub fn validate_original_task_projection<P>(
    response: &ReadWorldViewResponse<P>,
    request: &ReadWorldViewRequest,
    extract: impl FnOnce(&P) -> (&WorldReadObservationV1, Option<&serde_cbor::Value>),
) -> Result<(), String> {
    validate_envelope(response, request)?;
    let (view, chat) = extract(&response.view);
    let chat = match chat {
        Some(value) => serde_cbor::value::from_value(value.clone()).map_err(invalid)?,
        None => None,
    };
    let owner = view.canonical_agent_owner.as_ref().map(|owner| OwnerScope {
        agent_id: owner.agent_id.clone(),
        world_id: owner.world_id.clone(),
        reorg_epoch: owner.reorg_epoch,
        canonical_authority: OwnerAuthority {
            branch_id: owner.canonical_authority.branch_id.clone(),
            agent_identity_generation: owner.canonical_authority.agent_identity_generation,
        },
    });
    validate_fields(
        response,
        request,
        TaskFields {
            tick: Some(view.state.time),
            binding: view.runtime_binding.as_ref(),
            context: view.agent_context.as_ref(),
            control: view.game_task_control.as_ref(),
            references: [
                &view.scheduler_wakes,
                &view.continuations,
                &view.cognition_leases,
            ],
            authorizations: &view.native_delegation_authorizations,
            owners: [owner, chat],
            feedback: view.feedback_history.as_ref().map(|history| {
                (
                    history.agent_id.as_str(),
                    history.records.iter().map(|record| Feedback {
                        feedback: &record.feedback,
                        original_envelope_digest: &record.original_envelope_digest,
                        delivery_state: &record.delivery_state,
                        receipt_lineage: &record.receipt_lineage,
                    }),
                )
            }),
        },
    )?;
    view.validate_bound_contents(&response.version, response.logical_tick, request)
}

struct Feedback<'a> {
    feedback: &'a FeedbackEnvelopeV1,
    original_envelope_digest: &'a String,
    delivery_state: &'a str,
    receipt_lineage: &'a Option<RuntimeReceiptLineageV1>,
}
struct TaskFields<'a, I> {
    tick: Option<u64>,
    binding: Option<&'a RuntimeBindingV1>,
    context: Option<&'a WorldServiceAgentContext>,
    control: Option<&'a GameTaskControlV1>,
    references: [&'a [ScopedAgent]; 3],
    authorizations: &'a [oasis7_agent_api::world_quote::AgentDelegationAuthorizationV1],
    owners: [Option<OwnerScope>; 2],
    feedback: Option<(&'a str, I)>,
}

fn validate_fields<'a, P>(
    response: &ReadWorldViewResponse<P>,
    request: &ReadWorldViewRequest,
    checks: TaskFields<'a, impl ExactSizeIterator<Item = Feedback<'a>>>,
) -> Result<Option<GameTaskFenceV1>, String> {
    if checks.tick != Some(response.logical_tick) {
        return Err(invalid(
            "projection tick differs from declared logical tick",
        ));
    }
    if let Some(binding) = checks.binding {
        binding.validate().map_err(invalid)?;
        let expected = &response.version.commit.binding;
        if binding.world_id != expected.provider_world_id
            || binding.branch_id != expected.branch_id
            || binding.reorg_epoch != expected.reorg_generation
            || binding.base_tick != response.logical_tick
            || binding.runtime_manifest_hash.to_string() != expected.governing_manifest_ref
            || request_digest(
                "finality",
                &(
                    binding.finality_epoch,
                    &binding.finality_status,
                    &binding.finality_block_hash,
                ),
            )
            .map_err(invalid)?
                != expected.finality_ref
        {
            return Err(invalid(
                "projection runtime binding differs from committed view",
            ));
        }
    }
    let agent = request.scope_id.strip_prefix("agent:");
    let scoped = |id: &str| Some(id) == agent;
    if checks.context.is_some_and(|v| !scoped(&v.agent_id))
        || checks
            .references
            .into_iter()
            .flatten()
            .any(|v| !scoped(&v.agent_id))
        || checks
            .authorizations
            .iter()
            .any(|v| !scoped(&v.grant.agent_id))
    {
        return Err(invalid(
            "Agent observation differs from authorized visibility scope",
        ));
    }
    for owner in checks.owners.into_iter().flatten() {
        if !scoped(&owner.agent_id)
            || owner.world_id != request.world.world_id
            || owner.reorg_epoch != response.version.commit.binding.reorg_generation
            || owner.canonical_authority.branch_id != response.version.commit.binding.branch_id
            || owner.canonical_authority.agent_identity_generation == 0
        {
            return Err(invalid(
                "owner observation differs from authorized visibility scope",
            ));
        }
    }
    if let Some((agent_id, records)) = checks.feedback {
        if !scoped(agent_id) || records.len() > 16384 {
            return Err(invalid("scoped feedback history audience or bound invalid"));
        }
        let mut identities = std::collections::BTreeMap::new();
        let mut sequences = std::collections::BTreeMap::new();
        for record in records {
            let identity = crate::world_service::request_digest(
                "scoped-feedback-identity",
                &(
                    record.feedback,
                    record.original_envelope_digest,
                    record.receipt_lineage,
                ),
            )
            .map_err(invalid)?;
            let f = record.feedback;
            if identities
                .insert(&f.feedback_id, identity.clone())
                .is_some_and(|v| v != identity)
                || sequences
                    .insert((&f.agent_session_id, f.feedback_seq), identity.clone())
                    .is_some_and(|v| v != identity)
            {
                return Err(invalid("scoped feedback identity collision"));
            }
            record.feedback.validate().map_err(invalid)?;
            if !scoped(&record.feedback.agent_subject)
                || !oasis7_agent_api::Digest32(record.original_envelope_digest.clone())
                    .is_canonical_blake3()
                || !matches!(record.delivery_state, "pending" | "in_flight" | "acked")
            {
                return Err(invalid("scoped feedback history metadata invalid"));
            }
            if let Some(lineage) = record.receipt_lineage {
                lineage.validate().map_err(invalid)?;
                if lineage.agent_id != record.feedback.agent_subject
                    || lineage.feedback_id != record.feedback.feedback_id
                    || lineage.agent_session_id != record.feedback.agent_session_id
                    || lineage.agent_turn_id != record.feedback.agent_turn_id
                    || lineage.decision_request_id != record.feedback.decision_request_id
                    || lineage.request_digest != record.feedback.request_digest.to_string()
                    || Some(lineage.receipt_id.as_str())
                        != record.feedback.runtime_receipt_id.as_deref()
                    || record
                        .feedback
                        .candidate_action_id
                        .is_none_or(|id| lineage.action_id != format!("action:{id}"))
                    || record.feedback.status != "committed"
                {
                    return Err(invalid("scoped feedback receipt lineage mismatch"));
                }
            } else if record.feedback.status == "committed" {
                return Err(invalid("committed feedback receipt missing"));
            }
        }
    }
    let task_fence = checks.control.map(GameTaskFenceV1::from_control);
    if let Some(fence) = &task_fence {
        fence.validate().map_err(invalid)?;
        if !scoped(&fence.agent_id)
            || fence.world_id != request.world.world_id
            || fence.genesis_digest != request.world.genesis_digest
            || fence.branch_id != response.version.commit.binding.branch_id
            || fence.reorg_epoch.0 != response.version.commit.binding.reorg_generation
        {
            return Err(invalid("task fence differs from authorized world or scope"));
        }
    }
    Ok(task_fence)
}
