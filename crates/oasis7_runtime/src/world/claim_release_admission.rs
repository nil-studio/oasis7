use super::World;
use super::claim_acquisition_admission::verify_inline_claim_or_release_auth;
use crate::{Action, ActionId, DomainEvent, RejectReason, WorldError, WorldEventBody};
pub(super) use oasis7_runtime_paged_domain_steps::world::claim_release_admission::*;

pub(super) fn hot_release(world: &World, action_id: ActionId, action: &Action) -> WorldEventBody {
    let Action::ReleaseAgentClaim {
        claimer_agent_id: claimer,
        target_agent_id: target,
        ..
    } = action
    else {
        unreachable!("hot_release requires Action::ReleaseAgentClaim");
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
            return WorldEventBody::Domain(DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!("release agent claim auth rejected: {reason}")],
                },
            });
        }
    };
    let decision = if world.state.agents.contains_key(claimer) {
        decide_release(
            claimer,
            target,
            world.state.agent_claims.get(target),
            world.current_governance_epoch(),
        )
    } else {
        Err(ReleaseDenial::MissingAgent(claimer))
    };
    let body = match decision {
        Ok(request) => {
            if let Some(auth) = &verified_auth {
                let expected_owner = match request.claim.owner_account_id.as_deref() {
                    Some(acct) => Some(acct.to_owned()),
                    None => match world.state.resolve_bound_starter_owner_account_id(claimer) {
                        Ok(bound) => bound,
                        Err(reason) => {
                            return WorldEventBody::Domain(DomainEvent::ActionRejected {
                                action_id,
                                reason: RejectReason::RuleDenied {
                                    notes: vec![format!(
                                        "release agent claim auth rejected: {reason}"
                                    )],
                                },
                            });
                        }
                    },
                };
                if let Some(expected) = expected_owner
                    && expected != auth.owner_account.as_str()
                {
                    return WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied {
                            notes: vec![format!(
                                "release agent claim auth rejected: owner_account_id mismatch for target={target} expected={expected} got={}",
                                auth.owner_account.as_str()
                            )],
                        },
                    });
                }
            }
            DomainEvent::AgentClaimReleaseRequested {
                claimer_agent_id: request.claimer.into(),
                target_agent_id: request.target.into(),
                requested_at_epoch: request.dates.requested_at_epoch,
                ready_at_epoch: request.dates.ready_at_epoch,
                owner_account_id: verified_auth
                    .as_ref()
                    .map(|a| a.owner_account.as_str().to_owned()),
                owner_auth_nonce: verified_auth.as_ref().map(|a| a.nonce),
            }
        }
        Err(denial) => DomainEvent::ActionRejected {
            action_id,
            reason: match denial {
                ReleaseDenial::MissingAgent(agent_id) => RejectReason::AgentNotFound {
                    agent_id: agent_id.into(),
                },
                ReleaseDenial::Rule(rule) => RejectReason::RuleDenied {
                    notes: vec![rule.to_string()],
                },
                ReleaseDenial::Replay(reason) => {
                    let error = WorldError::ResourceBalanceInvalid {
                        reason: reason.to_string(),
                    };
                    RejectReason::RuleDenied {
                        notes: vec![format!("release agent claim rejected: {error:?}")],
                    }
                }
            },
        },
    };
    WorldEventBody::Domain(body)
}
