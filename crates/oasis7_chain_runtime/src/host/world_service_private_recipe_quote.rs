//! Pure quote over the same authenticated canonical pin as the captured task.
use super::*;
use oasis7_world_service::task_recipe_quote::*;

pub(super) fn process(
    service: &Service<'_>,
    store: &PrivateGoalStore,
    body: &[u8],
    before_delivery: impl FnOnce(),
) -> Result<Value, PrivateError> {
    let proof: SignedReadRequest<TaskRecipeQuoteRequestV1> =
        parse(body).map_err(|_| PrivateError::Invalid)?;
    verify_recipe_quote_request(&proof).map_err(|_| PrivateError::Invalid)?;
    let context_proof = &proof.request.context_proof;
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
        &proof.request.expected_base_binding,
        &current_base_binding,
        context_proof.request.context.valid_until_tick.0,
    ) {
        return Err(PrivateError::QuoteBaseDrift);
    }
    if oasis7_runtime::builtin_or_progression_recipe_plan(
        &proof.request.recipe_id,
        proof.request.batches,
    )
    .is_none()
    {
        return Err(PrivateError::Forbidden);
    }
    // Classify only missing/ineligible object delegation after authenticating the full task.
    // Never expose another owner's factory existence or the private grant set.
    let authorized = pinned
        .world
        .agent_delegation_authorizations(&fence.agent_id)
        .map_err(|_| PrivateError::Forbidden)?
        .iter()
        .any(|a| {
            !a.grant.revoked
                && a.grant.object_id == proof.request.factory_id
                && a.grant
                    .action_kinds
                    .iter()
                    .any(|kind| kind == "ScheduleRecipe")
        });
    let denied_response = || {
        TaskRecipeQuoteResponseV1::Denied(Box::new(TaskRecipeQuoteDeniedV1 {
            schema_revision: 1,
            context: context_proof.request.context.clone(),
            read_commit: pinned.commit.clone(),
            current_public_context: captured.current_public_context.clone(),
            reason: RecipeQuoteDenialV1::RecipeNotAuthorized,
            no_action_submitted: true,
        }))
    };
    let output = if authorized {
        match pinned.world.builtin_recipe_quote(
            &fence.agent_id,
            &proof.request.factory_id,
            &proof.request.recipe_id,
            proof.request.batches,
        ) {
            Ok(quote) => TaskRecipeQuoteResponseV1::Quote(Box::new(TaskRecipeQuoteV1 {
                schema_revision: 1,
                context: context_proof.request.context.clone(),
                read_commit: pinned.commit.clone(),
                current_public_context: captured.current_public_context.clone(),
                quote,
            })),
            Err(error) if is_recipe_delegation_denial(&error) => denied_response(),
            Err(_) => return Err(PrivateError::Forbidden),
        }
    } else {
        denied_response()
    };
    output
        .validate_against(&proof)
        .map_err(|_| PrivateError::Recovery)?;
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
        .signed(TASK_RECIPE_QUOTE_PATH, &proof, output)
        .map_err(PrivateError::from)
}

fn is_recipe_delegation_denial(error: &oasis7_runtime::WorldError) -> bool {
    match error {
        oasis7_runtime::WorldError::DistributedValidationFailed { reason } => {
            reason == "native recipe grant required"
        }
        oasis7_runtime::WorldError::ResourceBalanceInvalid { reason } => matches!(
            reason.as_str(),
            "agent_delegation:grant_binding_required"
                | "agent_delegation:grant_missing"
                | "agent_delegation:grant_revoked"
                | "agent_delegation:grant_revision_stale"
                | "agent_delegation:grant_or_quote_expired"
                | "agent_delegation:grant_scope_mismatch"
                | "agent_delegation:budget_exhausted"
        ),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recipe_delegation_denial_classifies_only_missing_or_ineligible_grant_errors() {
        assert!(is_recipe_delegation_denial(
            &oasis7_runtime::WorldError::DistributedValidationFailed {
                reason: "native recipe grant required".into(),
            }
        ));
        for code in [
            "agent_delegation:grant_binding_required",
            "agent_delegation:grant_missing",
            "agent_delegation:grant_revoked",
            "agent_delegation:grant_revision_stale",
            "agent_delegation:grant_or_quote_expired",
            "agent_delegation:grant_scope_mismatch",
            "agent_delegation:budget_exhausted",
        ] {
            assert!(
                is_recipe_delegation_denial(&oasis7_runtime::WorldError::ResourceBalanceInvalid {
                    reason: code.into(),
                }),
                "{code} must classify as recipe delegation denial"
            );
        }
        assert!(!is_recipe_delegation_denial(
            &oasis7_runtime::WorldError::DistributedValidationFailed {
                reason: "unsupported builtin recipe selection".into(),
            }
        ));
        assert!(!is_recipe_delegation_denial(
            &oasis7_runtime::WorldError::ResourceBalanceInvalid {
                reason: "agent_delegation:domain_quote_plan_mismatch".into(),
            }
        ));
    }
}
