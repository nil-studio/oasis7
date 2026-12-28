use oasis7_proto::player_auth::{
    verify_collect_data_auth_proof, verify_gameplay_action_auth_proof,
};
use oasis7_proto::viewer::{CollectDataCommand, GameplayActionError, GameplayActionRequest};
use oasis7_runtime::{Action, World, WorldState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollectDataQualificationError {
    OwnerClaimMissing,
    OwnerClaimAmbiguous,
}

impl CollectDataQualificationError {
    pub fn code(self) -> &'static str {
        match self {
            Self::OwnerClaimMissing => "collect_data_owner_claim_missing",
            Self::OwnerClaimAmbiguous => "collect_data_owner_claim_ambiguous",
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            Self::OwnerClaimMissing => "canonical Agent owner claim unavailable",
            Self::OwnerClaimAmbiguous => "ambiguous Agent owner claim",
        }
    }
}

/// Resolve the same canonical player/key qualification for a read-only quote,
/// submission admission and execution. This does not consume an auth nonce or
/// mutate the world; each caller retains its existing authentication rules.
pub fn resolve_collect_data_collector<'a>(
    state: &'a WorldState,
    player_id: &str,
    public_key: &str,
) -> Result<&'a str, CollectDataQualificationError> {
    let mut claims = state.starter_oc_claims.values().filter(|claim| {
        claim.player_id == player_id && claim.public_key.as_deref() == Some(public_key)
    });
    let claim = claims
        .next()
        .ok_or(CollectDataQualificationError::OwnerClaimMissing)?;
    if claims.next().is_some() {
        return Err(CollectDataQualificationError::OwnerClaimAmbiguous);
    }
    Ok(claim.agent_id.as_str())
}

/// A consumed legacy nonce alone does not identify the historical effect or
/// receipt. Callers must prefer a real service correlation record, if present.
pub fn consumed_collect_data_nonce(world: &World, bytes: &[u8]) -> Result<bool, String> {
    // Generic gameplay has a different nonce authority; do not infer its
    // outcome from the durable CollectData player/key high-water mark.
    if serde_json::from_slice::<GameplayActionRequest>(bytes).is_ok() {
        return Ok(false);
    }
    let command: CollectDataCommand = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    let CollectDataCommand::Submit { request } = &command else {
        return Err("unsupported collect_data".into());
    };
    let proof = request
        .auth
        .as_ref()
        .ok_or("missing collect_data signature")?;
    let verified = verify_collect_data_auth_proof(&command, proof)?;
    Ok(world
        .state()
        .authenticated_collect_data_last_nonces
        .get(&verified.player_id)
        .and_then(|nonces| nonces.get(&verified.public_key))
        .is_some_and(|last| verified.nonce <= *last))
}

/// Match only *fresh* service writes to the participant they actually act
/// for. The caller authenticates the original independently. Lookups must
/// retain their own authorization and cannot use a successful read to write.
/// The same check runs again after deduplication at canonical execution.
pub fn check_fresh_participant_write(
    world: &World,
    payload: &crate::WorldServicePayloadV1,
    authenticated_gameplay: impl FnOnce(&World, &[u8]) -> Result<Action, String>,
) -> Result<(), String> {
    use crate::WorldServicePayloadV1 as Payload;
    use oasis7_agent_api::game::{GameExecutorOperationV1, GameNativeDelegationOperationV1};
    use oasis7_runtime::service_admission::participant_write::{
        check_unversioned_action, check_unversioned_agent,
    };
    if world
        .capability_revocation_state()
        .participant_controls
        .is_empty()
    {
        return Ok(());
    }
    // These paths grant no control: registration checks its own permanent
    // binding, and signed stops and revocations may only remove authority.
    let agent = match payload {
        Payload::GameParticipantRegister { .. } => return Ok(()),
        Payload::GameStarterClaim(signed) => &signed.request.agent_id,
        Payload::GameTaskCreate(signed) => &signed.request.agent_id,
        Payload::GameGoalPublish(signed) => &signed.request.agent_id,
        Payload::GameExecutorControl(signed) => match &signed.request.operation {
            GameExecutorOperationV1::Stop => return Ok(()),
            GameExecutorOperationV1::Bind { .. } => &signed.request.fence.agent_id,
        },
        Payload::GameNativeDelegation(signed) => match &signed.request.operation {
            GameNativeDelegationOperationV1::Revoke { .. } => return Ok(()),
            GameNativeDelegationOperationV1::Install { .. } => &signed.request.fence.agent_id,
        },
        Payload::AgentChat(chat) => &chat.agent_id,
        Payload::Cognition(signed) => {
            // Reject a stale actor even before checking its task/authority
            // relationship to the signed decision's Agent.
            check_unversioned_action(world, &signed.request.action)?;
            &signed.request.request.agent_id
        }
        Payload::SafeAlternative(signed) => match &signed.request.operation {
            oasis7_client_api::safe_alternative::SafeAlternativeOperationV1::Read { .. } => {
                return Ok(());
            }
            _ => &signed.request.agent_id,
        },
        Payload::FeedbackAck(signed) => &signed.request.agent_id,
        Payload::Delegation(signed) if signed.request.revoked => return Ok(()),
        Payload::Delegation(signed) => &signed.request.agent_id,
        Payload::Scheduler(signed) => &signed.request.agent_id,
        Payload::GameplayJson(bytes) => {
            let action = authenticated_gameplay(world, bytes)?;
            return check_unversioned_action(world, &action).map_err(str::to_owned);
        }
    };
    check_unversioned_agent(world, agent).map_err(str::to_owned)
}

pub fn authenticated_action(
    world: &World,
    bytes: &[u8],
    build_action: impl FnOnce(&GameplayActionRequest) -> Result<Action, GameplayActionError>,
) -> Result<Action, String> {
    authenticated_action_with_origin(world, bytes, build_action).map(|(action, _)| action)
}

/// Only scheduled recipes carry a separate origin in the committed envelope.
/// The verified signer and the normalized action supply distinct fields.
fn submission_origin(
    action: &Action,
    verified: oasis7_proto::player_auth::VerifiedPlayerAuth,
) -> Option<oasis7_runtime::GameplaySubmissionOrigin> {
    let Action::ScheduleRecipe {
        requester_agent_id,
        factory_id,
        recipe_id,
        ..
    } = action
    else {
        return None;
    };
    Some(oasis7_runtime::GameplaySubmissionOrigin {
        verified_player_id: verified.player_id,
        public_key: verified.public_key,
        auth_nonce: verified.nonce,
        hosted_registration_nonce: verified.hosted_registration_nonce,
        requester_agent_id: requester_agent_id.clone(),
        factory_id: factory_id.clone(),
        recipe_id: recipe_id.clone(),
    })
}

/// Preserve verified browser provenance for committed recipe submission.
pub fn authenticated_action_with_origin(
    world: &World,
    bytes: &[u8],
    build_action: impl FnOnce(&GameplayActionRequest) -> Result<Action, GameplayActionError>,
) -> Result<(Action, Option<oasis7_runtime::GameplaySubmissionOrigin>), String> {
    if let Ok(request) = serde_json::from_slice::<GameplayActionRequest>(bytes) {
        let proof = request.auth.as_ref().ok_or("missing gameplay signature")?;
        let verified = verify_gameplay_action_auth_proof(&request, proof)?;
        let action = build_action(&request).map_err(|e| e.message)?;
        let origin = submission_origin(&action, verified);
        return Ok((action, origin));
    }
    let command: CollectDataCommand = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    let CollectDataCommand::Submit { request } = &command else {
        return Err("unsupported collect_data".into());
    };
    let proof = request
        .auth
        .as_ref()
        .ok_or("missing collect_data signature")?;
    let verified = verify_collect_data_auth_proof(&command, proof)?;
    let collector_agent_id =
        resolve_collect_data_collector(world.state(), &verified.player_id, &verified.public_key)
            .map_err(|error| error.message().to_owned())?;
    Ok((
        Action::CollectDataAuthenticated {
            collector_agent_id: collector_agent_id.to_owned(),
            electricity_cost: request.electricity_cost,
            data_amount: request.data_amount,
            player_id: verified.player_id,
            public_key: verified.public_key,
            nonce: verified.nonce,
            signature: proof.signature.clone(),
        },
        None,
    ))
}

#[cfg(test)]
mod qualification_tests {
    use super::*;

    #[test]
    fn collect_data_qualification_is_unique_subject_bound_and_read_only() {
        let mut state = WorldState::default();
        assert_eq!(
            resolve_collect_data_collector(&state, "player-a", "key-a"),
            Err(CollectDataQualificationError::OwnerClaimMissing)
        );
        state.starter_oc_claims.insert("agent-a".into(), serde_json::from_value(serde_json::json!({
            "agent_id":"agent-a", "player_id":"player-a", "public_key":"key-a", "amount":0, "claimed_at":0
        })).unwrap());
        let claim = state.starter_oc_claims["agent-a"].clone();
        let before = serde_json::to_value(&state).unwrap();
        for _ in 0..2 {
            assert_eq!(
                resolve_collect_data_collector(&state, "player-a", "key-a"),
                Ok("agent-a")
            );
        }
        assert_eq!(serde_json::to_value(&state).unwrap(), before);
        assert_eq!(
            resolve_collect_data_collector(&state, "player-a", "other-key"),
            Err(CollectDataQualificationError::OwnerClaimMissing)
        );
        assert_eq!(
            resolve_collect_data_collector(&state, "other-player", "key-a"),
            Err(CollectDataQualificationError::OwnerClaimMissing)
        );
        state.starter_oc_claims.insert("duplicate".into(), claim);
        assert_eq!(
            resolve_collect_data_collector(&state, "player-a", "key-a"),
            Err(CollectDataQualificationError::OwnerClaimAmbiguous)
        );
    }

    #[test]
    fn only_a_scheduled_recipe_uses_the_verified_submission_origin() {
        let signer = oasis7_proto::player_auth::VerifiedPlayerAuth {
            player_id: "player-a".into(),
            public_key: "a".repeat(64),
            nonce: 7,
            hosted_registration_nonce: Some("registration".into()),
        };
        let schedule = Action::ScheduleRecipe {
            requester_agent_id: "builder".into(),
            factory_id: "factory.test".into(),
            recipe_id: "recipe.test".into(),
            plan: oasis7_agent_api::RecipeExecutionPlan::accepted(1, vec![], vec![], vec![], 0, 1),
            logistics_route_ids: vec![],
            logistics_path_ids: vec![],
        };
        let origin = submission_origin(&schedule, signer.clone()).unwrap();
        assert_eq!(origin.verified_player_id, signer.player_id);
        assert_eq!(origin.public_key, signer.public_key);
        assert_eq!(origin.auth_nonce, signer.nonce);
        assert_eq!(
            origin.hosted_registration_nonce,
            signer.hosted_registration_nonce
        );
        assert_eq!(origin.requester_agent_id, "builder");
        assert_eq!(origin.factory_id, "factory.test");
        assert_eq!(origin.recipe_id, "recipe.test");
        let register = Action::RegisterAgent {
            agent_id: "builder".into(),
            pos: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
        };
        assert!(submission_origin(&register, signer).is_none());
    }
}
