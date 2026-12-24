//! Shared authenticated pin, base/delivery drift, and non-revoked delegation
//! pipeline for private World-Service task quotes.
use super::*;
use oasis7_runtime::{AgentDelegationAuthorizationV1, RuntimeCognitionBaseBindingV1};
use serde::{Serialize, de::DeserializeOwned};

pub(super) struct PrivateQuoteEval<'a> {
    pub pinned: &'a PinnedWorld,
    pub captured: &'a CapturedTaskContextV1,
    pub context_proof: &'a SignedReadRequest<TaskContextGetV1>,
    pub agent_id: &'a str,
    pub authorized: bool,
}

pub(super) trait PrivateQuoteEndpoint {
    type Request: Serialize + DeserializeOwned;
    type Response: Serialize;

    const PATH: &'static str;
    const ACTION_KIND: &'static str;

    fn verify_request(proof: &SignedReadRequest<Self::Request>) -> Result<(), PrivateError>;
    fn context_proof(req: &Self::Request) -> &SignedReadRequest<TaskContextGetV1>;
    fn expected_base_binding(req: &Self::Request) -> &RuntimeCognitionBaseBindingV1;
    fn precheck_spec(req: &Self::Request) -> bool;
    fn target_object_id(req: &Self::Request) -> &str;
    fn evaluate(
        req: &Self::Request,
        eval: PrivateQuoteEval<'_>,
    ) -> Result<Self::Response, PrivateError>;
    fn validate_output(
        output: &Self::Response,
        proof: &SignedReadRequest<Self::Request>,
    ) -> Result<(), PrivateError>;
}

pub(super) fn is_active_object_delegation(
    entry: &AgentDelegationAuthorizationV1,
    object_id: &str,
    action_kind: &str,
) -> bool {
    !entry.grant.revoked
        && entry.grant.object_id == object_id
        && entry
            .grant
            .action_kinds
            .iter()
            .any(|kind| kind == action_kind)
}

pub(super) fn process_private_quote<E: PrivateQuoteEndpoint>(
    service: &Service<'_>,
    store: &PrivateGoalStore,
    body: &[u8],
    before_delivery: impl FnOnce(),
) -> Result<Value, PrivateError> {
    let proof: SignedReadRequest<E::Request> = parse(body).map_err(|_| PrivateError::Invalid)?;
    E::verify_request(&proof)?;
    let context_proof = E::context_proof(&proof.request);
    let fence = &context_proof.request.context.fence;
    let pinned = service.pin(None)?;
    let task = validate_pinned_task(service, &pinned, fence, &proof.subject_public_key, true)?;
    let pinned = task.pinned;
    let captured = load_captured(service, store, context_proof, &task)?;
    let current_base_binding = pinned
        .world
        .current_cognition_base_binding()
        .map_err(|_| PrivateError::Unavailable)?;
    if !oasis7_client_api::world_service::task_context::task_fenced_base_binding_compatible(
        E::expected_base_binding(&proof.request),
        &current_base_binding,
        context_proof.request.context.valid_until_tick.0,
    ) {
        return Err(PrivateError::QuoteBaseDrift);
    }
    if !E::precheck_spec(&proof.request) {
        return Err(PrivateError::Forbidden);
    }
    let object_id = E::target_object_id(&proof.request);
    let authorized = pinned
        .world
        .agent_delegation_authorizations(&fence.agent_id)
        .map_err(|_| PrivateError::Forbidden)?
        .iter()
        .any(|entry| is_active_object_delegation(entry, object_id, E::ACTION_KIND));
    let output = E::evaluate(
        &proof.request,
        PrivateQuoteEval {
            pinned,
            captured: &captured,
            context_proof,
            agent_id: &fence.agent_id,
            authorized,
        },
    )?;
    E::validate_output(&output, &proof)?;
    before_delivery();
    let fresh = service.pin(None)?;
    let fresh_task = validate_pinned_task(service, &fresh, fence, &proof.subject_public_key, true)?;
    fresh_task
        .history
        .validate_prefix_capture(&context_proof.request.context, &proof.subject_public_key)
        .map_err(|error| {
            capture_validation_conflict(
                &fresh_task.pinned.world,
                &context_proof.request.context,
                ReadCheckPoint::Delivery,
                &error,
            )
        })?;
    check_record_live(
        fresh_task.pinned,
        &captured.prepared,
        Some(ReadCheckPoint::Delivery),
    )?;
    if fresh_task.pinned.commit != pinned.commit {
        return Err(PrivateError::QuoteDeliveryDrift);
    }
    service
        .signed(E::PATH, &proof, output)
        .map_err(PrivateError::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_object_delegation_rejects_revoked_grants_for_factory_and_recipe_quotes() {
        let mut raw = serde_json::json!({
            "grant": {
                "grant_id": "grant-1",
                "owner_account_id": "owner-1",
                "agent_id": "agent-1",
                "object_id": "factory-1",
                "action_kinds": ["BuildFactory", "ScheduleRecipe"],
                "revision": 1,
                "expires_at_tick": 100,
                "revoked": false
            }
        });
        if let Ok(active) = serde_json::from_value::<AgentDelegationAuthorizationV1>(raw.clone()) {
            assert!(is_active_object_delegation(
                &active,
                "factory-1",
                "BuildFactory"
            ));
            assert!(is_active_object_delegation(
                &active,
                "factory-1",
                "ScheduleRecipe"
            ));
            assert!(!is_active_object_delegation(
                &active,
                "factory-2",
                "BuildFactory"
            ));
        }
        raw["grant"]["revoked"] = serde_json::Value::Bool(true);
        if let Ok(revoked) = serde_json::from_value::<AgentDelegationAuthorizationV1>(raw) {
            assert!(!is_active_object_delegation(
                &revoked,
                "factory-1",
                "BuildFactory"
            ));
            assert!(!is_active_object_delegation(
                &revoked,
                "factory-1",
                "ScheduleRecipe"
            ));
        }
    }
}
