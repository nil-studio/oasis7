//! Sparse preparation for lightweight agent-claim lifecycle events.

use serde::ser::SerializeStruct;
use std::{collections::BTreeMap, fmt};

use super::super::{AgentCell, DomainEvent, MaterialLedgerId, WorldError, WorldTime};
use super::economy_data_publication::{
    invalid_resource_balance as invalid, serialize_sparse_map, serialize_world_materials,
};
use crate::gameplay_state::AgentClaimState;

/// Borrowed rejection from the native light claim replay.
#[derive(Debug, PartialEq, Eq)]
pub enum ClaimReleaseFailure<'a> {
    OwnerMismatch {
        target: &'a str,
        owner: &'a str,
        claimer: &'a str,
    },
    AlreadyRequested {
        target: &'a str,
    },
    EpochMismatch {
        target: &'a str,
        requested: u64,
        ready: u64,
    },
}

impl fmt::Display for ClaimReleaseFailure<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OwnerMismatch {
                target,
                owner,
                claimer,
            } => write!(
                out,
                "agent claim release owner mismatch: target={target} owner={owner} claimer={claimer}"
            ),
            Self::AlreadyRequested { target } => write!(
                out,
                "agent claim release already requested: target={target}"
            ),
            Self::EpochMismatch {
                target,
                requested,
                ready,
            } => write!(
                out,
                "agent claim release epoch mismatch: target={target} requested={requested} ready={ready}"
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClaimReleaseDates {
    pub requested_at_epoch: u64,
    pub ready_at_epoch: u64,
}

impl ClaimReleaseDates {
    pub fn apply(self, claim: &mut AgentClaimState) {
        claim.release_requested_at_epoch = Some(self.requested_at_epoch);
        claim.release_ready_at_epoch = Some(self.ready_at_epoch);
    }
}

/// Select the two exact writes shared by recorded replay and paid preparation.
pub fn prepare_claim_release<'a>(
    claim: &'a AgentClaimState,
    claimer: &'a str,
    target: &'a str,
    requested_at_epoch: u64,
    ready_at_epoch: u64,
) -> Result<ClaimReleaseDates, ClaimReleaseFailure<'a>> {
    if claim.claim_owner_id != claimer {
        return Err(ClaimReleaseFailure::OwnerMismatch {
            target,
            owner: &claim.claim_owner_id,
            claimer,
        });
    }
    if claim.release_requested_at_epoch.is_some() {
        return Err(ClaimReleaseFailure::AlreadyRequested { target });
    }
    if ready_at_epoch < requested_at_epoch {
        return Err(ClaimReleaseFailure::EpochMismatch {
            target,
            requested: requested_at_epoch,
            ready: ready_at_epoch,
        });
    }
    Ok(ClaimReleaseDates {
        requested_at_epoch,
        ready_at_epoch,
    })
}

#[derive(Debug)]
pub struct PreparedAgentClaimLightLifecycle {
    event: DomainEvent,
    claimer_agent_id: String,
    claim: AgentClaimState,
    nonce_update: Option<(String, u64)>,
    activity: Option<AgentCell>,
    world_materials: BTreeMap<String, i64>,
}

impl PreparedAgentClaimLightLifecycle {
    pub fn prepare(
        state: &impl crate::AsPublicationWorldView,
        event: &DomainEvent,
        now: WorldTime,
    ) -> Result<Self, WorldError> {
        let state = &state.as_publication_world_view();
        let (claimer_agent_id, target_agent_id) = match event {
            DomainEvent::AgentClaimReleaseRequested {
                claimer_agent_id,
                target_agent_id,
                ..
            }
            | DomainEvent::AgentClaimEnteredGrace {
                claimer_agent_id,
                target_agent_id,
                ..
            }
            | DomainEvent::AgentClaimIdleWarning {
                claimer_agent_id,
                target_agent_id,
                ..
            } => (claimer_agent_id, target_agent_id),
            _ => {
                return Err(invalid(
                    "light claim preparation requires a supported event",
                ));
            }
        };
        let mut activity = state.agents.get(claimer_agent_id).cloned().ok_or_else(|| {
            WorldError::AgentNotFound {
                agent_id: claimer_agent_id.clone(),
            }
        })?;
        let mut claim = state
            .agent_claims
            .get(target_agent_id)
            .cloned()
            .ok_or_else(|| invalid(format!("agent claim not found: target={target_agent_id}")))?;

        let mut nonce_update = None;
        match event {
            DomainEvent::AgentClaimReleaseRequested {
                requested_at_epoch,
                ready_at_epoch,
                owner_account_id,
                owner_auth_nonce,
                ..
            } => {
                if let Some(acct) = owner_account_id.as_deref() {
                    oasis7_world_state_records::parse_canonical_main_token_user_account_pubkey(
                        acct,
                    )
                    .map_err(invalid)?;
                    let expected_acct = match claim.owner_account_id.as_deref() {
                        Some(claim_acct) => Some(claim_acct.to_string()),
                        None => state
                            .resolve_bound_starter_owner_account_id(claimer_agent_id)
                            .map_err(invalid)?,
                    };
                    if let Some(expected_acct) = expected_acct
                        && expected_acct != acct
                    {
                        return Err(invalid(format!(
                            "agent claim release owner_account_id mismatch for target {target_agent_id}: expected {expected_acct}, got {acct}"
                        )));
                    }
                } else if owner_auth_nonce.is_some() {
                    return Err(invalid(
                        "agent claim release owner_auth_nonce requires canonical owner_account_id",
                    ));
                }
                if let (Some(acct), Some(nonce)) = (owner_account_id.as_deref(), *owner_auth_nonce)
                {
                    let key = oasis7_world_state_records::main_token_controller_nonce_key(acct)
                        .map_err(invalid)?;
                    let accepted =
                        oasis7_world_state_records::validate_next_main_token_controller_nonce(
                            state.main_token_transfer_nonces.get(&key).copied(),
                            nonce,
                            acct,
                        )
                        .map_err(invalid)?;
                    nonce_update = Some((key, accepted));
                }
                prepare_claim_release(
                    &claim,
                    claimer_agent_id,
                    target_agent_id,
                    *requested_at_epoch,
                    *ready_at_epoch,
                )
                .map_err(|reason| invalid(reason.to_string()))?
                .apply(&mut claim);
                activity.last_active = now;
            }
            DomainEvent::AgentClaimEnteredGrace { .. }
            | DomainEvent::AgentClaimIdleWarning { .. } => {
                super::agent_claim_nonterminal_replay::prepare_claim_grace_or_warning(
                    event, &claim,
                )
                .map_err(|reason| invalid(reason.to_string()))?
                .apply(&mut claim);
            }
            _ => unreachable!("event kind checked above"),
        }

        Ok(Self {
            event: event.clone(),
            claimer_agent_id: claimer_agent_id.clone(),
            claim,
            nonce_update,
            activity: matches!(event, DomainEvent::AgentClaimReleaseRequested { .. })
                .then_some(activity),
            world_materials: state
                .material_ledgers
                .get(&MaterialLedgerId::world())
                .filter(|ledger| !ledger.is_empty())
                .unwrap_or(state.materials)
                .clone(),
        })
    }

    pub fn matches_event(&self, event: &DomainEvent) -> bool {
        &self.event == event
    }

    pub fn install_infallible(self, state: &mut impl crate::AsPublicationWorldMut) {
        let state = state.as_publication_world_mut();
        if let Some((key, nonce)) = self.nonce_update {
            state.main_token_transfer_nonces.insert(key, nonce);
        }
        if let Some(activity) = self.activity {
            state.agents.insert(self.claimer_agent_id, activity);
        }
        state
            .agent_claims
            .insert(self.claim.target_agent_id.clone(), self.claim);
        *state.materials = self.world_materials.clone();
        state
            .material_ledgers
            .insert(MaterialLedgerId::world(), self.world_materials);
    }

    pub fn serialize_agents<S: SerializeStruct>(
        &self,
        state: &impl crate::AsPublicationWorldView,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let state = &state.as_publication_world_view();
        let mut agent = self
            .activity
            .clone()
            .unwrap_or_else(|| state.agents[&self.claimer_agent_id].clone());
        agent.mailbox.push_back(self.event.clone());
        let updates = BTreeMap::from([(self.claimer_agent_id.clone(), agent)]);
        serialize_sparse_map(out, "agents", state.agents, &updates)
    }

    pub fn serialize_materials<S: SerializeStruct>(
        &self,
        state: &impl crate::AsPublicationWorldView,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let state = &state.as_publication_world_view();
        serialize_world_materials(out, state, &self.world_materials)
    }

    pub fn serialize_claims<S: SerializeStruct>(
        &self,
        state: &impl crate::AsPublicationWorldView,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let state = &state.as_publication_world_view();
        let updates = BTreeMap::from([(self.claim.target_agent_id.clone(), self.claim.clone())]);
        serialize_sparse_map(out, "agent_claims", state.agent_claims, &updates)
    }

    pub fn serialize_nonces<S: SerializeStruct>(
        &self,
        state: &impl crate::AsPublicationWorldView,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let state = &state.as_publication_world_view();
        out.serialize_field("main_token_claim_nonces", &state.main_token_claim_nonces)?;
        if let Some((key, nonce)) = &self.nonce_update {
            let updates = BTreeMap::from([(key.clone(), *nonce)]);
            serialize_sparse_map(
                out,
                "main_token_transfer_nonces",
                state.main_token_transfer_nonces,
                &updates,
            )
        } else {
            out.serialize_field(
                "main_token_transfer_nonces",
                &state.main_token_transfer_nonces,
            )
        }
    }
}
