//! Full-event-bound sparse projection for raw starter OC claims.

use serde::ser::SerializeStruct;
use std::collections::BTreeMap;

use super::super::{
    AgentCell, DomainEvent, MainTokenAccountBalance, MainTokenSupplyState, MaterialLedgerId,
    WorldError, WorldState, WorldTime,
};
use super::economy_data_publication::SparseMapProjection;
use crate::gameplay_state::StarterOcClaimState;

/// Checked token effects shared by raw replay and the paid starter producer.
#[derive(Debug)]
pub struct StarterOcTokenPlan {
    pub supply: MainTokenSupplyState,
    pub treasury: Option<u64>,
    pub liquid: u64,
}

#[derive(Debug)]
pub enum StarterOcTokenFailure<'a> {
    TreasuryShort {
        bucket: &'a str,
        current: u64,
        amount: u64,
    },
    TotalSupplyOverflow {
        current: u64,
        amount: u64,
    },
    TotalIssuedOverflow {
        current: u64,
        amount: u64,
    },
    CirculatingOverflow {
        current: u64,
        amount: u64,
    },
    CirculatingExceedsTotal {
        circulating: u64,
        total: u64,
    },
    AccountKeyMismatch {
        key: &'a str,
        account: &'a str,
    },
    LiquidOverflow {
        account: &'a str,
        current: u64,
        amount: u64,
    },
}

impl std::fmt::Display for StarterOcTokenFailure<'_> {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TreasuryShort {
                bucket,
                current,
                amount,
            } => write!(
                out,
                "starter OC treasury insufficient: bucket={bucket} balance={current} amount={amount}"
            ),
            Self::TotalSupplyOverflow { current, amount } => write!(
                out,
                "starter OC total supply overflow: current={current} amount={amount}"
            ),
            Self::TotalIssuedOverflow { current, amount } => write!(
                out,
                "starter OC total issued overflow: current={current} amount={amount}"
            ),
            Self::CirculatingOverflow { current, amount } => write!(
                out,
                "starter OC circulating overflow: current={current} amount={amount}"
            ),
            Self::CirculatingExceedsTotal { circulating, total } => write!(
                out,
                "starter OC circulating exceeds total: circulating={circulating} total={total}"
            ),
            Self::AccountKeyMismatch { key, account } => write!(
                out,
                "starter OC account key mismatch: key={key} value={account}"
            ),
            Self::LiquidOverflow {
                account,
                current,
                amount,
            } => write!(
                out,
                "starter OC liquid balance overflow: account={account} current={current} amount={amount}"
            ),
        }
    }
}

/// Prepare an actual validated starter award from its authoritative monetary
/// inputs. A funded award debits its existing treasury, otherwise replay mints.
pub fn prepare_starter_oc_tokens<'a>(
    agent: &'a str,
    amount: u64,
    treasury: Option<(&'a str, u64)>,
    supply: &MainTokenSupplyState,
    account: Option<&'a MainTokenAccountBalance>,
) -> Result<StarterOcTokenPlan, StarterOcTokenFailure<'a>> {
    use StarterOcTokenFailure::*;
    let mut supply = supply.clone();
    let treasury = if let Some((bucket, current)) = treasury {
        Some(current.checked_sub(amount).ok_or(TreasuryShort {
            bucket,
            current,
            amount,
        })?)
    } else {
        supply.total_supply =
            supply
                .total_supply
                .checked_add(amount)
                .ok_or(TotalSupplyOverflow {
                    current: supply.total_supply,
                    amount,
                })?;
        supply.total_issued =
            supply
                .total_issued
                .checked_add(amount)
                .ok_or(TotalIssuedOverflow {
                    current: supply.total_issued,
                    amount,
                })?;
        None
    };
    supply.circulating_supply =
        supply
            .circulating_supply
            .checked_add(amount)
            .ok_or(CirculatingOverflow {
                current: supply.circulating_supply,
                amount,
            })?;
    if supply.circulating_supply > supply.total_supply {
        return Err(CirculatingExceedsTotal {
            circulating: supply.circulating_supply,
            total: supply.total_supply,
        });
    }
    if let Some(account) = account
        && account.account_id != agent
    {
        return Err(AccountKeyMismatch {
            key: agent,
            account: &account.account_id,
        });
    }
    let current = account.map_or(0, |account| account.liquid_balance);
    let liquid = current.checked_add(amount).ok_or(LiquidOverflow {
        account: agent,
        current,
        amount,
    })?;
    Ok(StarterOcTokenPlan {
        supply,
        treasury,
        liquid,
    })
}

#[derive(Debug)]
pub struct PreparedStarterOcClaimed {
    event: DomainEvent,
    agent: AgentCell,
    account: MainTokenAccountBalance,
    supply: MainTokenSupplyState,
    treasury: BTreeMap<String, u64>,
    claim: StarterOcClaimState,
    world_materials: BTreeMap<String, i64>,
}

impl PreparedStarterOcClaimed {
    pub fn prepare(
        state: &WorldState,
        event: &DomainEvent,
        now: WorldTime,
    ) -> Result<Self, WorldError> {
        let DomainEvent::StarterOcClaimed {
            agent_id,
            player_id,
            public_key,
            amount,
            claimed_at,
            source_treasury_bucket_id,
        } = event
        else {
            return Err(invalid("starter OC preparation requires StarterOcClaimed"));
        };
        if state.is_ordinary_starter_supplier(agent_id) {
            return Err(invalid("ordinary_starter_supplier_reserved"));
        }
        let mut agent =
            state
                .agents
                .get(agent_id)
                .cloned()
                .ok_or_else(|| WorldError::AgentNotFound {
                    agent_id: agent_id.clone(),
                })?;
        if state.is_manufactured_agent(agent_id) {
            return Err(invalid("manufactured_agent_cannot_claim_starter_support"));
        }
        if state.starter_oc_claims.contains_key(agent_id) {
            return Err(invalid(format!(
                "starter OC already claimed for agent: {agent_id}"
            )));
        }
        if player_id.trim().is_empty() {
            return Err(invalid("starter OC player_id cannot be empty"));
        }
        if *amount == 0 {
            return Err(invalid("starter OC amount must be > 0"));
        }
        let prior = state.main_token_balances.get(agent_id);
        let treasury = source_treasury_bucket_id.as_deref().map(|bucket| {
            (
                bucket,
                state
                    .main_token_treasury_balances
                    .get(bucket)
                    .copied()
                    .unwrap_or(0),
            )
        });
        let tokens =
            prepare_starter_oc_tokens(agent_id, *amount, treasury, &state.main_token_supply, prior)
                .map_err(|reason| invalid(reason.to_string()))?;
        let mut account = prior.cloned().unwrap_or_else(|| MainTokenAccountBalance {
            account_id: agent_id.clone(),
            ..Default::default()
        });
        account.liquid_balance = tokens.liquid;
        let treasury = source_treasury_bucket_id
            .clone()
            .zip(tokens.treasury)
            .into_iter()
            .collect();
        agent.last_active = now;
        Ok(Self {
            event: event.clone(),
            agent,
            account,
            supply: tokens.supply,
            treasury,
            claim: StarterOcClaimState {
                agent_id: agent_id.clone(),
                player_id: player_id.clone(),
                public_key: public_key.clone(),
                amount: *amount,
                claimed_at: *claimed_at,
                source_treasury_bucket_id: source_treasury_bucket_id.clone(),
            },
            world_materials: state
                .material_ledgers
                .get(&MaterialLedgerId::world())
                .filter(|ledger| !ledger.is_empty())
                .unwrap_or(&state.materials)
                .clone(),
        })
    }

    pub fn matches_event(&self, event: &DomainEvent) -> bool {
        &self.event == event
    }

    pub fn install_infallible(self, state: &mut WorldState) {
        let agent_id = self.claim.agent_id.clone();
        state.agents.insert(agent_id.clone(), self.agent);
        state
            .main_token_balances
            .insert(agent_id.clone(), self.account);
        state.main_token_supply = self.supply;
        state.main_token_treasury_balances.extend(self.treasury);
        state.starter_oc_claims.insert(agent_id, self.claim);
        state.materials = self.world_materials.clone();
        state
            .material_ledgers
            .insert(MaterialLedgerId::world(), self.world_materials);
    }

    pub fn serialize_agents<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let mut agent = self.agent.clone();
        agent.mailbox.push_back(self.event.clone());
        let updates = BTreeMap::from([(self.claim.agent_id.clone(), agent)]);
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
        out.serialize_field("materials", &self.world_materials)?;
        let updates = BTreeMap::from([(MaterialLedgerId::world(), self.world_materials.clone())]);
        out.serialize_field(
            "material_ledgers",
            &SparseMapProjection {
                base: &state.material_ledgers,
                updates: &updates,
                deletion: None,
            },
        )
    }
    pub fn serialize_supply_balances<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field("main_token_supply", &self.supply)?;
        let updates = BTreeMap::from([(self.claim.agent_id.clone(), self.account.clone())]);
        out.serialize_field(
            "main_token_balances",
            &SparseMapProjection {
                base: &state.main_token_balances,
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
        let updates = BTreeMap::from([(self.claim.agent_id.clone(), self.claim.clone())]);
        out.serialize_field(
            "starter_oc_claims",
            &SparseMapProjection {
                base: &state.starter_oc_claims,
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

fn invalid(reason: impl Into<String>) -> WorldError {
    WorldError::ResourceBalanceInvalid {
        reason: reason.into(),
    }
}
