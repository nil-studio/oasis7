//! Shared authenticated pin, base/delivery drift, and non-revoked delegation
//! pipeline for private World-Service task quotes.
use super::*;
use crate::task_read::{Delivery, Evidence, PinnedQuery, Selection};

pub(super) fn process_private_quote(
    service: &Service<'_>,
    store: &PrivateGoalStore,
    proof: &dyn Selection,
    before_delivery: impl FnOnce(),
) -> Result<Value, PrivateError> {
    let binding = proof.binding();
    let context_proof = binding.context;
    let fence = &context_proof.request.context.fence;
    let pin_begin = crate::cognition_authority_diagnostic::timestamp();
    let pinned = service.pin(None)?;
    let pin_end = crate::cognition_authority_diagnostic::timestamp();
    let task = validate_pinned_task(service, &pinned, fence, binding.subject, true)?;
    let pinned = task.pinned;
    let captured = load_captured(service, store, context_proof, &task)?;
    let current_base_binding = captured
        .current_public_context
        .captured_base_binding
        .clone();
    if !oasis7_client_api::world_service::task_context::task_fenced_base_binding_compatible(
        binding.base,
        &current_base_binding,
        context_proof.request.context.valid_until_tick.0,
    ) {
        return Err(PrivateError::QuoteBaseDrift);
    }
    let outcome = binding
        .target
        .ordinary(&pinned.world, &fence.agent_id)
        .map_err(|_| PrivateError::Forbidden)?;
    let output = proof
        .render(Evidence {
            delivery: Delivery::Ordinary,
            commit: &pinned.commit,
            public: captured.current_public_context,
            outcome,
        })
        .map_err(|_| PrivateError::Recovery)?;
    before_delivery();
    let fresh = service.pin(None)?;
    let fresh_task = validate_pinned_task(service, &fresh, fence, binding.subject, true)?;
    fresh_task
        .history
        .validate_prefix_capture(&context_proof.request.context, binding.subject)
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
    crate::cognition_authority_diagnostic::observe(
        "quote_delivery",
        &captured.prepared.identity.request_commitment,
        &current_base_binding,
        &fresh_task.pinned.world,
        None,
        pin_begin.zip(pin_end),
    );
    service
        .signed(binding.target.path(), &proof, output)
        .map_err(PrivateError::from)
}

#[cfg(test)]
mod tests {
    use crate::world_service_task_scope::is_active_object_delegation;

    #[test]
    fn active_object_delegation_rejects_revoked_grants_for_factory_and_recipe_quotes() {
        use oasis7_agent_api::world_quote::{
            AgentDelegationAuthorizationV1, AgentDelegationGrantV1,
        };
        let mut entry = AgentDelegationAuthorizationV1 {
            grant: AgentDelegationGrantV1 {
                grant_id: "grant-1".into(),
                source_id: "source-1".into(),
                issuer_id: "owner-1".into(),
                owner_id: "owner-1".into(),
                organization_id: None,
                agent_id: "agent-1".into(),
                object_id: "factory-1".into(),
                action_kinds: vec!["BuildFactory".into(), "ScheduleRecipe".into()],
                revision: 1,
                period_id: "period-1".into(),
                valid_from_tick: 0,
                valid_until_tick: 100,
                limit_units: 100,
                resource_kind: "electricity".into(),
                revoked: false,
            },
            cost_units: 1,
            spent_units: 0,
            remaining_units: 100,
        };
        for kind in ["BuildFactory", "ScheduleRecipe"] {
            assert!(is_active_object_delegation(&entry, "factory-1", kind));
            assert!(!is_active_object_delegation(&entry, "factory-2", kind));
        }
        assert!(!is_active_object_delegation(
            &entry,
            "factory-1",
            "TransferMaterial"
        ));
        entry.grant.revoked = true;
        for kind in ["BuildFactory", "ScheduleRecipe"] {
            assert!(!is_active_object_delegation(&entry, "factory-1", kind));
        }
    }
}
