use super::World;
use crate::{
    Action, ActionId, DomainEvent, RejectReason, WorldError, WorldEventBody,
    main_token::{main_token_controller_nonce_key, validate_next_main_token_controller_nonce},
};
use oasis7_client_api::runtime_action_auth::{
    extract_inline_agent_claim_auth_proof, verify_main_token_runtime_action_auth,
    verify_main_token_runtime_action_auth_for_chain,
};
pub(super) use oasis7_runtime_paged_domain_steps::world::claim_acquisition_admission::*;
use oasis7_world_state::world_rules::industrial_claim_read::ClaimOccupancy;

struct Wave2AwareHotRead<'a>(HotRead<'a>);
macro_rules! delegate_hot_read {
    ($($m:ident($($a:ident : $t:ty),*) -> $r:ty;)*) => {
        $(fn $m(&mut self, $($a: $t),*) -> Result<$r, Self::Error> { self.0.$m($($a),*) })*
    };
}
impl AcquisitionRead for Wave2AwareHotRead<'_> {
    type Error = <HotRead<'static> as AcquisitionRead>::Error;
    delegate_hot_read! {
        actor_exists(id: &str) -> bool;
        reserved_supplier(id: &str) -> bool;
        has_claim(id: &str) -> bool;
        manufactured(id: &str) -> bool;
        bound(id: &str) -> bool;
        bound_owner_account(id: &str) -> Result<Option<CanonicalOwnerAccountBuf>, &'static str>;
        owned(id: &str) -> usize;
        occupancy(claimer: &str, target: &str) -> Result<ClaimOccupancy, &'static str>;
        funding(id: &str) -> ClaimFunding;
    }
    fn reputation(&mut self, id: &str) -> Result<i64, Self::Error> {
        crate::domains::industrial::phase4_wave2_adapter::resolve_phase4_wave2_acquisition_reputation(
            self.0.0, id,
        )
        .map_or_else(|| self.0.reputation(id), Ok)
    }
}

#[derive(Debug, Clone)]
pub(super) struct VerifiedInlineAgentClaimAuth {
    pub(super) owner_account: CanonicalOwnerAccountBuf,
    pub(super) nonce_key: String,
    pub(super) nonce: u64,
}

pub(super) fn verify_inline_claim_or_release_auth(
    action: &Action,
    expected_chain_id: Option<&str>,
    require_auth: bool,
    lookup_last_nonce: impl FnOnce(&str) -> Result<Option<u64>, String>,
) -> Result<Option<VerifiedInlineAgentClaimAuth>, String> {
    let has_any_inline_auth = matches!(
        action,
        Action::ClaimAgent {
            owner_account_id,
            chain_id,
            nonce,
            public_key,
            signature,
            ..
        }
        | Action::ReleaseAgentClaim {
            owner_account_id,
            chain_id,
            nonce,
            public_key,
            signature,
            ..
        } if owner_account_id.is_some()
            || chain_id.is_some()
            || nonce.is_some()
            || public_key.is_some()
            || signature.is_some()
    );
    if !has_any_inline_auth {
        if !require_auth {
            return Ok(None);
        }
        return Err("agent claim owner signature proof is required".to_string());
    }
    let Some(proof) =
        extract_inline_agent_claim_auth_proof(action).map_err(|err| err.to_string())?
    else {
        if !require_auth {
            return Ok(None);
        }
        return Err("agent claim owner signature proof is required".to_string());
    };
    let verified = match expected_chain_id {
        Some(chain_id) => verify_main_token_runtime_action_auth_for_chain(action, &proof, chain_id),
        None => verify_main_token_runtime_action_auth(action, &proof),
    }
    .map_err(|err| err.to_string())?;
    let owner_account =
        CanonicalOwnerAccountBuf::from_account_id(&verified.account_id).map_err(str::to_owned)?;
    let nonce_key = main_token_controller_nonce_key(owner_account.as_str())?;
    let last_nonce = lookup_last_nonce(&nonce_key)?;
    let incoming_nonce = proof.controller_nonce.unwrap_or(0);
    let accepted_nonce = validate_next_main_token_controller_nonce(
        last_nonce,
        incoming_nonce,
        owner_account.as_str(),
    )?;
    Ok(Some(VerifiedInlineAgentClaimAuth {
        owner_account,
        nonce_key,
        nonce: accepted_nonce,
    }))
}

pub(super) fn hot_claim(
    world: &World,
    action_id: ActionId,
    action: &Action,
) -> Result<WorldEventBody, WorldError> {
    let Action::ClaimAgent {
        claimer_agent_id: claimer,
        target_agent_id: target,
        max_fee,
        ..
    } = action
    else {
        unreachable!("hot_claim requires Action::ClaimAgent");
    };
    let verified_auth = match verify_inline_claim_or_release_auth(
        action,
        world.bound_main_token_chain_id(),
        world.bft_governance_parent.is_some()
            || world.release_security_policy().is_production_hardened(),
        |nonce_key| {
            Ok(world
                .state
                .main_token_transfer_nonces
                .get(nonce_key)
                .copied())
        },
    ) {
        Ok(auth) => auth,
        Err(reason) => {
            return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!("claim agent auth rejected: {reason}")],
                },
            }));
        }
    };
    if let Some(auth) = &verified_auth
        && world.state.agent_claims.values().any(|c| {
            c.claim_owner_id == *claimer
                && c.owner_account_id
                    .as_deref()
                    .is_some_and(|existing| existing != auth.owner_account.as_str())
        })
    {
        return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
            action_id,
            reason: RejectReason::RuleDenied {
                notes: vec![
                    "claim agent auth rejected: owner_account_id mismatch with existing owned claims"
                        .to_string(),
                ],
            },
        }));
    }
    let explicit_owner = verified_auth.as_ref().map(|a| a.owner_account);
    let auth_nonce = verified_auth.as_ref().map(|a| a.nonce);
    let decision = decide_acquisition(
        claimer,
        target,
        explicit_owner,
        &mut Wave2AwareHotRead(HotRead(&world.state)),
    )
    .map_err(|error| resource_error(error.to_string()))?;
    let reason = match decision {
        Ok(input) => {
            if let Some(limit) = *max_fee
                && (limit == 0 || limit < input.quote.activation_fee_amount)
            {
                return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::RuleDenied {
                        notes: vec![format!(
                            "claim agent rejected: max_fee below activation_fee_amount: max_fee={limit} activation_fee_amount={}",
                            input.quote.activation_fee_amount
                        )],
                    },
                }));
            }
            let event = input.hot_event(world.current_governance_epoch(), auth_nonce);
            match super::agent_claim_economic_publication::PreparedAgentClaimEconomic::prepare(
                &world.state,
                &event,
                world.state.time,
            ) {
                Ok(_) => return Ok(WorldEventBody::Domain(event)),
                Err(error) => format!("claim agent rejected: {error:?}"),
            }
        }
        Err(denial) => match denial {
            Denial::MissingAgent(agent_id) => {
                return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::AgentNotFound {
                        agent_id: agent_id.into(),
                    },
                }));
            }
            Denial::Fixed(reason) => reason.into(),
            Denial::AlreadyClaimed(target) => {
                format!("agent already claimed: target_agent_id={target}")
            }
            Denial::Industrial(reason) => format!("{:?}", resource_error(reason)),
            Denial::Quote { agent, reason } => format!(
                "claim agent rejected: {:?}",
                resource_error(format!(
                    "agent claim quote unavailable: claimer={agent} reason={reason}"
                ))
            ),
            Denial::Funding(reason) => {
                format!("claim agent rejected: restricted/liquid funding unavailable: {reason}")
            }
        },
    };
    Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
        action_id,
        reason: RejectReason::RuleDenied {
            notes: vec![reason],
        },
    }))
}
