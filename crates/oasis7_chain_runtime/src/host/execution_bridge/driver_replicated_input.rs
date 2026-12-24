// dark: #8598 — no production selection until Stage S1 joint admission cutover.
#[allow(dead_code)]
#[path = "driver_borrowed_catalog.rs"]
pub(super) mod borrowed_catalog;
use oasis7_consensus::replicated_execution_input::validated_replicated_execution_input;
use oasis7_node::NodeExecutionCommitContext;
use oasis7_runtime::Action as RuntimeAction;
use oasis7_runtime::ProviderBackedBootstrapAuthorityV1;
use oasis7_simulator::{Action as SimulatorAction, ActionSubmitter};
use oasis7_world_service::consensus_action_payload::{
    ConsensusActionAuthEnvelope, ConsensusActionPayloadBody,
    decode_consensus_action_payload_envelope, validate_committed_envelope_v1,
};

// Grow only the selected route. The current action is included in remaining,
// so even the last insertion has a slot without reserving for past inputs.
fn reserve_route_slot<T>(route: &mut Vec<T>, remaining: usize) -> Result<(), String> {
    if route.len() == route.capacity() {
        let additional = route.len().max(1).min(remaining);
        route
            .try_reserve_exact(additional)
            .map_err(|_| "execution driver committed action route allocation failed".to_string())?;
    }
    Ok(())
}

type CommittedRoutes = (
    Vec<(
        RuntimeAction,
        Option<oasis7_runtime::CommittedRecipeOrigin>,
        Option<oasis7_runtime::GovernanceAuthorizationV1>,
    )>,
    Vec<(SimulatorAction, ActionSubmitter)>,
    Option<Vec<ProviderBackedBootstrapAuthorityV1>>,
    Vec<(
        u64,
        super::world_service_cleanup_v2::RegisteredServiceIntent,
    )>,
);

pub(super) fn decode_committed_actions(
    context: &NodeExecutionCommitContext,
) -> Result<CommittedRoutes, String> {
    route_committed_actions::<true>(context).map(|(routes, _)| routes)
}

// Package validation must still decode later records after a forbidden mutation:
// their decode errors take precedence over the caller's policy rejection.
pub(super) fn has_simulator_or_bootstrap(
    context: &NodeExecutionCommitContext,
) -> Result<bool, String> {
    route_committed_actions::<false>(context).map(|(_, mutation)| mutation)
}

fn route_committed_actions<const COLLECT: bool>(
    context: &NodeExecutionCommitContext,
) -> Result<(CommittedRoutes, bool), String> {
    route_with_service_profile::<COLLECT>(context, None, false)
}

// Only the detached formal material verifier may select this stricter
// service profile. It has no route into ordinary collection or execution.
#[cfg(unix)]
pub(super) fn check_control_actions(
    context: &NodeExecutionCommitContext,
    parent: &oasis7_distfs::controlled_authority::formal::VerifiedFormalCommitV1,
) -> Result<(), String> {
    let (_, mutation) = route_with_service_profile::<false>(context, Some(parent), false)?;
    if mutation || context.committed_actions.is_empty() {
        return Err("expected only participant control service actions".into());
    }
    Ok(())
}

pub(super) fn has_participant_batch(context: &NodeExecutionCommitContext) -> Result<bool, String> {
    use oasis7_runtime::service_admission::participant_handover::transaction::retained;
    for action in &context.committed_actions {
        if retained::recognizes(action.action_id, &action.payload_cbor)? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn validate_profile(
    context: &NodeExecutionCommitContext,
    retained: bool,
) -> Result<bool, String> {
    if !retained {
        return has_simulator_or_bootstrap(context);
    }
    route_with_service_profile::<false>(context, None, true).map(|(_, mutation)| mutation)
}

pub(super) fn decode_for_driver(
    context: &NodeExecutionCommitContext,
    participant_batch: bool,
) -> Result<CommittedRoutes, String> {
    if !participant_batch {
        return decode_committed_actions(context);
    }
    route_with_service_profile::<true>(context, None, true).map(|(routes, _)| routes)
}

fn route_with_service_profile<const COLLECT: bool>(
    context: &NodeExecutionCommitContext,
    control_parent: Option<&oasis7_distfs::controlled_authority::formal::VerifiedFormalCommitV1>,
    retained: bool,
) -> Result<(CommittedRoutes, bool), String> {
    let mut reserved = validated_replicated_execution_input(
        context.committed_actions.as_slice(),
        context.height,
    )
    .map_err(|err| {
        format!(
            "execution driver replicated execution input validation failed at height {}: {}",
            context.height, err
        )
    })?;

    let mut decoded_runtime_actions = Vec::new();
    let mut decoded_simulator_actions = Vec::new();
    let mut saw_bootstrap = false;
    let mut saw_simulator = false;
    let mut replicated_provider_backed_bootstrap = None;
    let mut service_intents = Vec::new();
    for (index, action) in context.committed_actions.iter().enumerate() {
        let remaining = context.committed_actions.len() - index;
        if let Some((_, input)) = reserved.take_if(|(position, _)| *position == index) {
            if input.target_height != context.height {
                return Err(format!(
                    "execution driver replicated execution input height mismatch: action_height={} context_height={}",
                    input.target_height, context.height
                ));
            }
            let bootstrap =
                super::provider_bootstrap::decode_provider_backed_bootstrap_execution_input(
                    &input,
                )?;
            saw_bootstrap = true;
            if COLLECT {
                replicated_provider_backed_bootstrap = Some(bootstrap);
            }
            continue;
        }
        match decode_consensus_action_payload_envelope(action.payload_cbor.as_slice()) {
            Ok(envelope) => {
                validate_committed_envelope_v1(&envelope)?;
                if let Some(parent) = control_parent {
                    if COLLECT {
                        return Err("control input is not a live execution route".into());
                    }
                    // Includes exact canonical frame, parent and correlation.
                    // The writer separately verifies all signatures and state.
                    oasis7_world_service::correlation::participant_control::decode(
                        parent,
                        action.action_id,
                        &action.payload_cbor,
                    )?;
                    continue;
                }
                let governance_authorization = match envelope.auth {
                    Some(ConsensusActionAuthEnvelope::GovernanceAction(proof)) => Some(proof),
                    _ => None,
                };
                match envelope.body {
                    ConsensusActionPayloadBody::WorldCleanupV2 { request } => {
                        if !COLLECT {
                            continue;
                        }
                        reserve_route_slot(&mut service_intents, remaining)?;
                        service_intents.push((
                            action.action_id,
                            super::world_service_cleanup_v2::RegisteredServiceIntent::CleanupV2(
                                Box::new(request),
                            ),
                        ));
                    }
                    ConsensusActionPayloadBody::WorldServiceIntent { request } => {
                        if !COLLECT {
                            continue;
                        }
                        reserve_route_slot(&mut service_intents, remaining)?;
                        service_intents.push((
                            action.action_id,
                            super::world_service_cleanup_v2::RegisteredServiceIntent::LegacyV1(
                                Box::new(request),
                            ),
                        ));
                    }
                    ConsensusActionPayloadBody::RuntimeAction { action: decoded } => {
                        if let RuntimeAction::WorldServiceIntent { request } = decoded {
                            if retained && oasis7_runtime::service_admission::participant_handover::transaction::retained::recognizes(action.action_id, &action.payload_cbor)? {
                                // The verified batch consumes this exact action during
                                // successor opening, before legacy writes can execute.
                                continue;
                            }
                            let request = serde_json::from_value(request).map_err(|error| {
                                format!("invalid registered world-service intent: {error}")
                            })?;
                            if !COLLECT {
                                continue;
                            }
                            reserve_route_slot(&mut service_intents, remaining)?;
                            service_intents.push((
                                action.action_id,
                                super::world_service_cleanup_v2::RegisteredServiceIntent::LegacyV1(
                                    Box::new(request),
                                ),
                            ));
                        } else {
                            if !COLLECT {
                                continue;
                            }
                            let origin = envelope.gameplay_submission_origin.map(|submission| {
                                oasis7_runtime::CommittedRecipeOrigin {
                                    submission,
                                    consensus_action_id: action.action_id,
                                    consensus_submitter_player_id: action
                                        .submitter_player_id
                                        .clone(),
                                    action_payload_hash: action.payload_hash.clone(),
                                    committed_height: context.height,
                                    action_root: context.action_root.clone(),
                                }
                            });
                            reserve_route_slot(&mut decoded_runtime_actions, remaining)?;
                            decoded_runtime_actions.push((
                                decoded,
                                origin,
                                governance_authorization,
                            ));
                        }
                    }
                    ConsensusActionPayloadBody::SimulatorAction { action, submitter } => {
                        saw_simulator = true;
                        if !COLLECT {
                            continue;
                        }
                        reserve_route_slot(&mut decoded_simulator_actions, remaining)?;
                        decoded_simulator_actions.push((action, submitter));
                    }
                }
            }
            Err(err) => {
                return Err(format!(
                    "execution driver decode committed action failed action_id={} err={}",
                    action.action_id, err
                ));
            }
        }
    }

    Ok((
        (
            decoded_runtime_actions,
            decoded_simulator_actions,
            replicated_provider_backed_bootstrap,
            service_intents,
        ),
        saw_simulator || saw_bootstrap,
    ))
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "driver_replicated_input_tests.rs"]
mod tests;
