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
    let quote = pinned
        .world
        .builtin_recipe_quote(
            &fence.agent_id,
            &proof.request.factory_id,
            &proof.request.recipe_id,
            proof.request.batches,
        )
        .map_err(|_| PrivateError::Forbidden)?;
    let output = TaskRecipeQuoteV1 {
        schema_revision: 1,
        context: context_proof.request.context.clone(),
        read_commit: pinned.commit.clone(),
        current_public_context: captured.current_public_context.clone(),
        quote,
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
