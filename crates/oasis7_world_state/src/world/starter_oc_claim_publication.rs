//! Full-event-bound sparse projection for raw starter OC claims.

use serde::ser::SerializeStruct;
use std::collections::BTreeMap;

use super::super::{
    AgentCell, DomainEvent, MainTokenAccountBalance, MainTokenSupplyState, MaterialLedgerId,
    WorldError, WorldState, WorldTime,
};
use super::economy_data_publication::serialize_sparse_map;
use crate::gameplay_state::StarterOcClaimState;

#[inline]
fn into_u128<T: Into<u128>>(v: T) -> u128 {
    v.into()
}

/// Checked token effects shared by raw replay and the paid starter producer.
#[derive(Debug)]
pub struct StarterOcTokenPlan {
    pub supply: MainTokenSupplyState,
    pub treasury: Option<u128>,
    pub liquid: u128,
}

#[derive(Debug)]
pub enum StarterOcTokenFailure<'a> {
    TreasuryShort {
        bucket: &'a str,
        current: u128,
        amount: u128,
    },
    TotalSupplyOverflow {
        current: u128,
        amount: u128,
    },
    TotalIssuedOverflow {
        current: u128,
        amount: u128,
    },
    CirculatingOverflow {
        current: u128,
        amount: u128,
    },
    CirculatingExceedsTotal {
        circulating: u128,
        total: u128,
    },
    AccountKeyMismatch {
        key: &'a str,
        account: &'a str,
    },
    LiquidOverflow {
        account: &'a str,
        current: u128,
        amount: u128,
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
    amount: u128,
    treasury: Option<(&'a str, u128)>,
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
    treasury: BTreeMap<String, u128>,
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
        let raw_pk = public_key
            .as_deref()
            .map(str::trim)
            .filter(|pk| !pk.is_empty())
            .ok_or_else(|| invalid("starter OC public_key is required"))?;
        let normalized_pk = oasis7_world_state_records::normalize_ed25519_public_key_hex(raw_pk)
            .map_err(invalid)?;
        let account_key =
            oasis7_world_state_records::canonical_main_token_user_account_id_from_public_key(
                &normalized_pk,
            )
            .map_err(invalid)?;
        let amount = into_u128(*amount);
        if amount == 0 {
            return Err(invalid("starter OC amount must be > 0"));
        }
        let prior = state.main_token_balances.get(&account_key);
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
        let tokens = prepare_starter_oc_tokens(
            &account_key,
            amount,
            treasury,
            &state.main_token_supply,
            prior,
        )
        .map_err(|reason| invalid(reason.to_string()))?;
        let mut account = prior.cloned().unwrap_or_else(|| MainTokenAccountBalance {
            account_id: account_key.clone(),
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
                public_key: Some(normalized_pk),
                amount,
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
        let account_key = self.account.account_id.clone();
        state.agents.insert(agent_id.clone(), self.agent);
        state.main_token_balances.insert(account_key, self.account);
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
        serialize_sparse_map(out, "agents", &state.agents, &updates)
    }

    pub fn serialize_materials<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field("materials", &self.world_materials)?;
        let updates = BTreeMap::from([(MaterialLedgerId::world(), self.world_materials.clone())]);
        serialize_sparse_map(out, "material_ledgers", &state.material_ledgers, &updates)
    }
    pub fn serialize_supply_balances<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field("main_token_supply", &self.supply)?;
        let updates = BTreeMap::from([(self.account.account_id.clone(), self.account.clone())]);
        serialize_sparse_map(
            out,
            "main_token_balances",
            &state.main_token_balances,
            &updates,
        )
    }
    pub fn serialize_claims<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let updates = BTreeMap::from([(self.claim.agent_id.clone(), self.claim.clone())]);
        serialize_sparse_map(out, "starter_oc_claims", &state.starter_oc_claims, &updates)
    }
    pub fn serialize_treasury<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        crate::world::economy_data_publication::serialize_sparse_decimal_u128_map(
            out,
            "main_token_treasury_balances",
            &state.main_token_treasury_balances,
            &self.treasury,
        )
    }
}

fn invalid(reason: impl Into<String>) -> WorldError {
    WorldError::ResourceBalanceInvalid {
        reason: reason.into(),
    }
}

impl WorldState {
    // dark: #11199
    pub fn resolve_agent_owner_account_id(&self, agent_id: &str) -> Result<Option<String>, String> {
        if let Some(account_id) = self.resolve_bound_starter_owner_account_id(agent_id)? {
            return Ok(Some(account_id));
        }
        for claim in self.agent_claims.values() {
            if claim.claim_owner_id == agent_id
                && let Some(account_id) = claim.canonical_owner_account_id()?
            {
                return Ok(Some(account_id.to_string()));
            }
        }
        Ok(None)
    }

    // dark: #11199
    pub fn resolve_industrial_funding_account_key(
        &self,
        owner_agent_id: &str,
    ) -> Result<String, WorldError> {
        if let Some(account_id) = self
            .resolve_agent_owner_account_id(owner_agent_id)
            .map_err(|reason| WorldError::ResourceBalanceInvalid { reason })?
        {
            return Ok(account_id);
        }
        if self
            .main_token_genesis_buckets
            .contains_key("dev_local_w3_starter_vesting")
        {
            let devlocal_key = format!("protocol:devlocal.{}", owner_agent_id.trim());
            if self.main_token_balances.contains_key(&devlocal_key) {
                return Ok(devlocal_key);
            }
        }
        Ok(owner_agent_id.to_string())
    }
}
