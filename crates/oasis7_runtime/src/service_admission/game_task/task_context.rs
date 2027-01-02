//! Public task context capture and action metadata. Private input stays off-ledger.
use super::*;
/// Validates the public deadline against the live canonical capability catalog.
pub fn validate_task_context_identity(
    world: &World,
    context: &oasis7_agent_api::game::TaskContextIdentityV1,
    subject: &str,
    generation: u64,
    staged: &[CanonicalIntentResultV1],
) -> Result<(), String> {
    validate_task_context_identity_inner(world, context, subject, generation, staged, None)
}

fn validate_task_context_identity_inner(
    world: &World,
    context: &oasis7_agent_api::game::TaskContextIdentityV1,
    subject: &str,
    generation: u64,
    staged: &[CanonicalIntentResultV1],
    history: Option<&super::ValidatedRetentionHistory<'_>>,
) -> Result<(), String> {
    context.validate()?;
    if let Some(history) = history {
        history.validate_cognition_fence(
            &context.fence.agent_id,
            Some(&context.fence),
            subject,
            generation,
        )?;
    } else {
        validate_cognition_fence_staged(
            world,
            &context.fence.agent_id,
            Some(&context.fence),
            subject,
            generation,
            staged,
        )?;
    }
    validate_context_expiry(world, context)
}

fn validate_context_expiry(
    world: &World,
    context: &oasis7_agent_api::game::TaskContextIdentityV1,
) -> Result<(), String> {
    let grant_until = match context.authority_mode {
        None => {
            world
                .canonical_agent_service_context(&context.fence.agent_id)?
                .capability_catalog
                .valid_until_tick
        }
        Some(_) => {
            let native = world.canonical_native_task_authority(&context.fence)?;
            if context.native_authorization_root.as_ref() != Some(&native.native_authorization_root)
            {
                return Err("native task authority definition changed".into());
            }
            native.valid_until_tick
        }
    };
    if world.state().time > context.valid_until_tick.0 || context.valid_until_tick.0 > grant_until {
        return Err("task context expired or exceeds canonical grant expiry".into());
    }
    Ok(())
}

fn validate_context_capture_staged(
    world: &World,
    context: &oasis7_agent_api::game::TaskContextIdentityV1,
    subject: &str,
    staged: &[CanonicalIntentResultV1],
) -> Result<(), String> {
    validate_context_capture_inner(world, context, subject, staged, false, None, None)
}
fn validate_context_capture_inner(
    world: &World,
    context: &oasis7_agent_api::game::TaskContextIdentityV1,
    subject: &str,
    staged: &[CanonicalIntentResultV1],
    allow_expired: bool,
    history: Option<&super::ValidatedRetentionHistory<'_>>,
    committed_receipt: Option<&str>,
) -> Result<(), String> {
    let generation = context
        .fence
        .executor_binding
        .as_ref()
        .ok_or("task executor unavailable")?
        .delegation_generation
        .0;
    if allow_expired {
        context.validate()?;
        if let Some(history) = history {
            history.validate_cognition_fence(
                &context.fence.agent_id,
                Some(&context.fence),
                subject,
                generation,
            )?;
        } else {
            validate_cognition_fence_staged(
                world,
                &context.fence.agent_id,
                Some(&context.fence),
                subject,
                generation,
                staged,
            )?;
        }
    } else {
        validate_task_context_identity_inner(world, context, subject, generation, staged, history)?;
    }
    let matched = if let Some(history) = history {
        history.contains_prefix(context, subject)?
    } else {
        let mut matched = false;
        for (key, value) in &world.capability_revocation_state().world_service_results {
            let result = correlation::validate_result_record(key, value)?;
            matched |= matches_task_prefix(&result, context, subject);
        }
        for result in staged {
            correlation::validate_result(
                &correlation::key_digest(&result.request.correlation.key)?,
                &serde_json::to_value(result).map_err(|e| e.to_string())?,
            )?;
            matched |= matches_task_prefix(result, context, subject);
        }
        matched
    };
    if !matched {
        return Err("task context has no canonical prefix".into());
    }
    world
        .validate_dispatched_cognition_context(
            (
                &context.fence.agent_id,
                &context.agent_session_id,
                &context.agent_turn_id,
                &context.decision_request_id,
                &context.request_commitment,
            ),
            &context.context_commitment,
            &crate::AgentDecisionEnvelopeV1::provider_invocation_key_for_request(
                &context.request_commitment,
            ),
            committed_receipt,
        )
        .map_err(|_| "task context is not active".to_string())
}
fn matches_task_prefix(
    result: &CanonicalIntentResultV1,
    context: &oasis7_agent_api::game::TaskContextIdentityV1,
    subject: &str,
) -> bool {
    if result.rejected.is_some() {
        return false;
    }
    matches!(&result.request.signed_payload, WorldServicePayloadV1::Scheduler(signed)
        if signed.subject_public_key == subject && matches!(&signed.request.operation,
            SchedulerOperationV1::TaskProviderPrefix { context: captured } if captured == context))
}
pub fn validate_task_context_capture(
    world: &World,
    context: &oasis7_agent_api::game::TaskContextIdentityV1,
    subject: &str,
) -> Result<(), String> {
    validate_context_capture_staged(world, context, subject, &[])
}

pub(super) fn validate_context_capture_for_retention(
    history: &super::ValidatedRetentionHistory<'_>,
    context: &oasis7_agent_api::game::TaskContextIdentityV1,
    subject: &str,
) -> Result<(), String> {
    validate_context_capture_inner(
        history.world,
        context,
        subject,
        &[],
        false,
        Some(history),
        None,
    )
}
/// Pure public action envelope. No provider prompt, private goal digest or reasoning.
pub fn task_cognition_intent(
    world: &World,
    context: &oasis7_agent_api::game::TaskContextIdentityV1,
    action: crate::Action,
    subject: &str,
) -> Result<CognitionIntentV1, String> {
    validate_task_context_capture(world, context, subject)?;
    let provider = if context.authority_mode.is_none() {
        Some(world.canonical_agent_service_context(&context.fence.agent_id)?)
    } else {
        None
    };
    let native = if context.authority_mode.is_some() {
        Some(world.canonical_native_task_authority(&context.fence)?)
    } else {
        None
    };
    let authority = oasis7_client_api::world_service::task_context::TaskAuthorityRef::select(
        provider.as_ref(),
        native.as_ref(),
    )?;
    let actor = world
        .state()
        .agents
        .get(&context.fence.agent_id)
        .ok_or("task actor unavailable")?;
    let actor = serde_json::to_value(actor).map_err(|e| e.to_string())?;
    task_cognition_intent_from_public_context(
        context,
        world
            .current_cognition_base_binding()
            .map_err(|e| format!("{e:?}"))?,
        authority,
        &actor,
        action,
    )
}

pub use oasis7_client_api::world_service::task_context::task_cognition_intent_from_public_context;

pub fn validate_task_commit_context(
    world: &World,
    request: &crate::RuntimeCognitionCommitRequestV1,
    fence: &oasis7_agent_api::game::GameTaskFenceV1,
    subject: &str,
    staged: &[CanonicalIntentResultV1],
) -> Result<oasis7_agent_api::game::TaskContextIdentityV1, String> {
    checked_task_commit(world, request, fence, subject, staged, None).map(|(context, _)| context)
}

pub(in crate::service_admission) fn admit_task_commit(
    world: &World,
    signed: &SignedReadRequest<CognitionIntentV1>,
    fence: &oasis7_agent_api::game::GameTaskFenceV1,
    staged: &[CanonicalIntentResultV1],
) -> Result<Option<serde_json::Value>, String> {
    checked_task_commit(
        world,
        &signed.request.request,
        fence,
        &signed.subject_public_key,
        staged,
        Some(signed),
    )
    .map(|(_, receipt)| receipt)
}

fn checked_task_commit(
    world: &World,
    request: &crate::RuntimeCognitionCommitRequestV1,
    fence: &oasis7_agent_api::game::GameTaskFenceV1,
    subject: &str,
    staged: &[CanonicalIntentResultV1],
    original: Option<&SignedReadRequest<CognitionIntentV1>>,
) -> Result<
    (
        oasis7_agent_api::game::TaskContextIdentityV1,
        Option<serde_json::Value>,
    ),
    String,
> {
    fn matching_prefix<'a>(
        result: &'a CanonicalIntentResultV1,
        request: &crate::RuntimeCognitionCommitRequestV1,
        fence: &oasis7_agent_api::game::GameTaskFenceV1,
        subject: &str,
    ) -> Option<&'a oasis7_agent_api::game::TaskContextIdentityV1> {
        if result.rejected.is_some() {
            return None;
        }
        let WorldServicePayloadV1::Scheduler(signed) = &result.request.signed_payload else {
            return None;
        };
        let SchedulerOperationV1::TaskProviderPrefix { context } = &signed.request.operation else {
            return None;
        };
        (signed.subject_public_key == subject
            && context.fence == *fence
            && context.agent_session_id == request.agent_session_id
            && context.agent_turn_id == request.agent_turn_id
            && context.decision_request_id == request.decision_request_id
            && context.request_commitment == request.request_digest
            && context.context_commitment == request.context_digest
            && context.retry_seq == request.retry_seq
            && context.transport_attempt == request.transport_attempt)
            .then_some(context)
    }
    // Keep the first match, but validate every stored result before acting on it.
    // A corrupt later record must still take precedence over a matching prefix.
    let mut matched = None;
    let mut replay = None;
    for (key, value) in &world.capability_revocation_state().world_service_results {
        let result = correlation::validate_result_record(key, value)?;
        if matched.is_none() {
            matched = matching_prefix(&result, request, fence, subject).cloned();
        }
        // Only durable successes can prove a prior execution. A caller-supplied
        // staged row cannot authenticate a re-signed request with a different base.
        if let Some(signed) = original
            && matches!(&result.request.signed_payload, WorldServicePayloadV1::Cognition(saved) if saved == signed)
        {
            let domain = &result.request.correlation.key.world;
            if domain.world_id != fence.world_id
                || domain.genesis_digest != fence.genesis_digest
                || result.rejected.is_some()
                || replay.is_some()
            {
                return Err("ambiguous or rejected task cognition result".into());
            }
            replay = Some(result.receipt);
        }
    }
    // Same-block prefixes can admit new work, but they cannot establish
    // the original lease of an already durable cognition result.
    if replay.is_some() && matched.is_none() {
        return Err("task replay has no durable prefix".into());
    }
    let context = matched
        .as_ref()
        .or_else(|| {
            staged
                .iter()
                .find_map(|result| matching_prefix(result, request, fence, subject))
        })
        .ok_or("task action has no matching canonical context")?;
    if context.authority_mode.is_some() {
        let current = world.canonical_native_task_authority(&context.fence)?;
        if request.capability_snapshot_hash != current.capability_snapshot_hash
            || request.authority_context_hash != current.authority_context_hash
        {
            return Err("native task action authority root changed".into());
        }
    }
    let receipt_id = match (original, replay.as_ref()) {
        (Some(signed), Some(receipt)) => Some(world.verify_task_replay_receipt(
            &signed.request,
            receipt,
            context.valid_until_tick.0,
        )?),
        _ => None,
    };
    validate_context_capture_inner(
        world,
        context,
        subject,
        staged,
        false,
        None,
        receipt_id.as_deref(),
    )?;
    Ok((context.clone(), replay))
}

/// Shared task gate for the core commit path, including legacy no-fence calls.
pub fn validate_task_cognition_admission(
    world: &World,
    request: &crate::RuntimeCognitionCommitRequestV1,
    authority: Option<(&oasis7_agent_api::game::GameTaskFenceV1, &str, u64)>,
    staged: &[CanonicalIntentResultV1],
) -> Result<Option<oasis7_agent_api::game::TaskContextIdentityV1>, String> {
    let (fence, subject, generation) = match authority {
        Some((fence, subject, generation)) => (Some(fence), subject, generation),
        None => (None, "", 0),
    };
    validate_cognition_fence_staged(world, &request.agent_id, fence, subject, generation, staged)?;
    if let Some(fence) = fence {
        return validate_task_commit_context(world, request, fence, subject, staged).map(Some);
    }
    Ok(None)
}

pub fn validate_task_failure_context(
    world: &World,
    context: &oasis7_agent_api::game::TaskContextIdentityV1,
    subject: &str,
    generation: u64,
    reason: &str,
    staged: &[CanonicalIntentResultV1],
) -> Result<(), String> {
    if !matches!(
        reason,
        "provider_failed" | "transport_exhausted" | "context_expired" | "executor_aborted"
    ) {
        return Err("task failure requires bounded public code".into());
    }
    let expired = reason == "context_expired";
    if expired && world.state().time <= context.valid_until_tick.0 {
        return Err("task context has not expired".into());
    }
    if !expired && world.state().time > context.valid_until_tick.0 {
        return Err("task context expired or exceeds canonical grant expiry".into());
    }
    if context
        .fence
        .executor_binding
        .as_ref()
        .is_none_or(|b| b.delegation_generation.0 != generation)
    {
        return Err("task failure delegation generation mismatch".into());
    }
    // Terminal failure closure retires an already-committed prefix slot without
    // executing any game action; post-capture native delegation grant or provider
    // catalog drift must not deadlock early closure while the fence and lease hold.
    validate_context_capture_inner(world, context, subject, staged, true, None, None)
}
