//! Sparse atomic projection for terminal agent-claim outcomes.

use serde::ser::SerializeStruct;
use std::collections::BTreeMap;

use super::super::{
    AgentCell, DomainEvent, MainTokenAccountBalance, MainTokenSupplyState, MaterialLedgerId,
    WorldError, WorldState, WorldTime,
};
use super::agent_claim_terminal_replay::{
    AgentClaimTerminalEvent, AgentClaimTerminalReplayError, ClaimTerminalRead,
};
use super::economy_data_publication::SparseMapProjection;

#[derive(Debug)]
pub struct PreparedAgentClaimTerminal {
    event: DomainEvent,
    actor: String,
    target: String,
    account: Option<MainTokenAccountBalance>,
    supply: MainTokenSupplyState,
    treasury: BTreeMap<String, u64>,
    last_epoch: u64,
    agent: AgentCell,
    materials: BTreeMap<String, i64>,
}

impl PreparedAgentClaimTerminal {
    pub fn prepare(
        state: &WorldState,
        event: &DomainEvent,
        now: WorldTime,
    ) -> Result<Self, WorldError> {
        let terminal = AgentClaimTerminalEvent::from_domain_event(event)
            .map_err(|reason| invalid(reason.to_string()))?;
        let (actor, target, epoch) = terminal.publication();
        let mut agent =
            state
                .agents
                .get(actor)
                .cloned()
                .ok_or_else(|| WorldError::AgentNotFound {
                    agent_id: actor.to_owned(),
                })?;
        let plan = terminal
            .prepare(
                ClaimTerminalRead {
                    claim: state.agent_claims.get(target),
                    account: state.main_token_balances.get(actor),
                    supply: &state.main_token_supply,
                    grant: state.restricted_starter_claim_grants.get(actor),
                },
                |bucket| {
                    Ok::<_, std::convert::Infallible>(
                        state
                            .main_token_treasury_balances
                            .get(bucket)
                            .copied()
                            .unwrap_or_default(),
                    )
                },
            )
            .map_err(|error| match error {
                AgentClaimTerminalReplayError::Rule(reason) => invalid(reason.to_string()),
                AgentClaimTerminalReplayError::Source(never) => match never {},
            })?;
        agent.last_active = now;
        Ok(Self {
            event: event.clone(),
            actor: actor.to_owned(),
            target: target.to_owned(),
            account: plan.account.map(|row| MainTokenAccountBalance {
                account_id: row.account_id.to_owned(),
                liquid_balance: row.liquid,
                vested_balance: row.vested,
                restricted_starter_claim_balance: row.restricted,
            }),
            supply: plan.supply,
            treasury: plan
                .treasury
                .into_iter()
                .flatten()
                .map(|(key, value)| (key.to_owned(), value))
                .collect(),
            last_epoch: state.agent_claim_last_processed_epoch.max(epoch),
            agent,
            materials: state
                .material_ledgers
                .get(&MaterialLedgerId::world())
                .filter(|materials| !materials.is_empty())
                .unwrap_or(&state.materials)
                .clone(),
        })
    }

    pub fn matches_event(&self, event: &DomainEvent) -> bool {
        &self.event == event
    }

    pub fn install_infallible(self, state: &mut WorldState) {
        state.agent_claims.remove(&self.target);
        state.agents.insert(self.actor.clone(), self.agent);
        if let Some(account) = self.account {
            state.main_token_balances.insert(self.actor, account);
        }
        state.main_token_supply = self.supply;
        state.main_token_treasury_balances.extend(self.treasury);
        state.agent_claim_last_processed_epoch = self.last_epoch;
        state.materials = self.materials.clone();
        state
            .material_ledgers
            .insert(MaterialLedgerId::world(), self.materials);
    }

    pub fn serialize_agents<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let mut agent = self.agent.clone();
        agent.mailbox.push_back(self.event.clone());
        let updates = BTreeMap::from([(self.actor.clone(), agent)]);
        out.serialize_field(
            "agents",
            &SparseMapProjection {
                base: &state.agents,
                updates: &updates,
                deletion: None,
            },
        )
    }

    pub fn serialize_materials<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field("materials", &self.materials)?;
        let updates = BTreeMap::from([(MaterialLedgerId::world(), self.materials.clone())]);
        out.serialize_field(
            "material_ledgers",
            &SparseMapProjection {
                base: &state.material_ledgers,
                updates: &updates,
                deletion: None,
            },
        )
    }

    pub fn serialize_claims<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let updates: BTreeMap<String, super::super::AgentClaimState> = BTreeMap::new();
        out.serialize_field(
            "agent_claims",
            &SparseMapProjection {
                base: &state.agent_claims,
                updates: &updates,
                deletion: Some(&self.target),
            },
        )
    }

    pub fn serialize_last_epoch<S: SerializeStruct>(&self, out: &mut S) -> Result<(), S::Error> {
        out.serialize_field("agent_claim_last_processed_epoch", &self.last_epoch)
    }

    pub fn serialize_token<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field("main_token_supply", &self.supply)?;
        let updates = self
            .account
            .clone()
            .map(|account| BTreeMap::from([(self.actor.clone(), account)]))
            .unwrap_or_default();
        out.serialize_field(
            "main_token_balances",
            &SparseMapProjection {
                base: &state.main_token_balances,
                updates: &updates,
                deletion: None,
            },
        )
    }

    pub fn serialize_treasury<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field(
            "main_token_treasury_balances",
            &SparseMapProjection {
                base: &state.main_token_treasury_balances,
                updates: &self.treasury,
                deletion: None,
            },
        )
    }
}

fn invalid(reason: String) -> WorldError {
    WorldError::ResourceBalanceInvalid { reason }
}
