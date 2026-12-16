use oasis7_node::{
    NodeExecutionCommitContext, decode_replicated_execution_input_action,
    validate_replicated_execution_input_actions,
};
use oasis7_runtime::Action as RuntimeAction;
use oasis7_runtime::ProviderBackedBootstrapAuthorityV1;
use oasis7_simulator::{Action as SimulatorAction, ActionSubmitter};
use oasis7_world_service::consensus_action_payload::{
    ConsensusActionAuthEnvelope, ConsensusActionPayloadBody,
    decode_consensus_action_payload_envelope,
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
    validate_replicated_execution_input_actions(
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
        if let Some(input) = decode_replicated_execution_input_action(action).map_err(|err| {
            format!(
                "execution driver decode replicated execution input failed action_id={} err={err}",
                action.action_id
            )
        })? {
            if input.target_height != context.height {
                return Err(format!(
                    "execution driver replicated execution input height mismatch: action_height={} context_height={}",
                    input.target_height, context.height
                ));
            }
            if saw_bootstrap {
                return Err(format!(
                    "execution driver received duplicate replicated ProviderBacked bootstrap inputs at height {}",
                    context.height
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
                oasis7_client_api::consensus_action_wire::validate_committed_payload_metadata_v1(
                    &envelope,
                )?;
                let governance_authorization = match envelope.auth {
                    Some(ConsensusActionAuthEnvelope::GovernanceAction(proof)) => Some(proof),
                    _ => None,
                };
                match envelope.body {
                    ConsensusActionPayloadBody::WorldCleanupV2 { request } => {
                        request.validate()?;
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

#[cfg(test)]
#[path = "driver_replicated_input_tests.rs"]
mod tests;
