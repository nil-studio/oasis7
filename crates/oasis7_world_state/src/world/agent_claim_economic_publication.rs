//! Sparse atomic projection for claim creation and upkeep settlement.

use serde::ser::SerializeStruct;
use std::collections::BTreeMap;

use super::super::agent_claims::{agent_claim_quote, split_agent_claim_spend};
use super::super::gameplay_state::{
    AgentClaimControlSourceV1, AgentClaimState, StarterOcClaimState,
};
use super::super::main_token::{
    MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL,
    MAIN_TOKEN_TREASURY_BUCKET_RESTRICTED_STARTER_CLAIM_LIVEOPS_POOL,
    RestrictedStarterClaimGrantStatus,
};
use super::super::{
    AgentCell, DomainEvent, MainTokenAccountBalance, MainTokenSupplyState, MaterialLedgerId,
    WorldError, WorldState, WorldTime,
};
use super::agent_claim_monetary_replay::{ClaimMonetaryRead, prepare_agent_claim_monetary_replay};
use super::economy_data_publication::SparseMapProjection;

#[derive(Debug)]
pub struct PreparedAgentClaimEconomic {
    event: DomainEvent,
    manufactured: Option<(String, AgentCell)>,
    acquisition_sequence_update: Option<(String, u64)>,
    actor: String,
    claim: AgentClaimState,
    account: MainTokenAccountBalance,
    supply: MainTokenSupplyState,
    treasury: BTreeMap<String, u64>,
    last_epoch: u64,
    agent: AgentCell,
    materials: BTreeMap<String, i64>,
}

impl PreparedAgentClaimEconomic {
    pub fn prepare(
        state: &WorldState,
        event: &DomainEvent,
        now: WorldTime,
    ) -> Result<Self, WorldError> {
        Self::prepare_with_manufactured(state, event, now, None)
    }

    pub fn prepare_with_manufactured(
        state: &WorldState,
        event: &DomainEvent,
        now: WorldTime,
        manufactured: Option<(String, AgentCell)>,
    ) -> Result<Self, WorldError> {
        if let DomainEvent::AgentClaimed {
            target_agent_id, ..
        } = event
            && state.is_ordinary_starter_supplier(target_agent_id)
        {
            return Err(invalid("ordinary_starter_supplier_reserved"));
        }
        let actor = match event {
            DomainEvent::AgentClaimed {
                claimer_agent_id, ..
            }
            | DomainEvent::AgentClaimUpkeepSettled {
                claimer_agent_id, ..
            } => claimer_agent_id,
            _ => {
                return Err(invalid(
                    "claim economic preparation requires a supported event",
                ));
            }
        };
        let mut agent =
            state
                .agents
                .get(actor)
                .cloned()
                .ok_or_else(|| WorldError::AgentNotFound {
                    agent_id: actor.clone(),
                })?;
        let mut account = state.main_token_balances.get(actor).cloned();
        let mut supply = state.main_token_supply.clone();
        let mut treasury = BTreeMap::new();
        let mut acquisition_sequence_update = None;
        let (claim, last_epoch) = match event {
            DomainEvent::AgentClaimed {
                acquisition_contract_version,
                target_agent_id,
                reputation_tier,
                slot_index,
                activation_fee_amount,
                activation_fee_burn_amount,
                activation_fee_treasury_amount,
                claim_bond_amount,
                upkeep_per_epoch,
                claimed_at_epoch,
                release_cooldown_epochs,
                grace_epochs,
                idle_warning_epochs,
                forced_idle_reclaim_epochs,
                forced_reclaim_penalty_bps,
                ..
            } => {
                if !state.agents.contains_key(target_agent_id)
                    && manufactured
                        .as_ref()
                        .is_none_or(|(id, _)| id != target_agent_id)
                {
                    return Err(WorldError::AgentNotFound {
                        agent_id: target_agent_id.clone(),
                    });
                }
                if state.agent_claims.contains_key(target_agent_id) {
                    return Err(invalid(format!(
                        "agent claim already exists: target={target_agent_id}"
                    )));
                }
                let owned = state
                    .agent_claims
                    .values()
                    .filter(|c| c.claim_owner_id == *actor)
                    .count();
                if *acquisition_contract_version > 1 {
                    return Err(invalid("unsupported_agent_acquisition_contract"));
                }
                if *acquisition_contract_version == 1 && state.is_manufactured_agent(actor) {
                    return Err(invalid("manufactured_actor_cannot_acquire_agent"));
                }
                let industrial_origin = manufactured
                    .as_ref()
                    .is_some_and(|(id, _)| id == target_agent_id)
                    || state.world_rules.as_ref().is_some_and(|r| {
                        r.agent_orders.values().any(|o| {
                            o.target_agent_id == *target_agent_id && o.delivered_at.is_some()
                        })
                    });
                if *acquisition_contract_version == 1
                    && (owned > 0
                        || state.starter_oc_claims.contains_key(actor) && target_agent_id != actor)
                    && !industrial_origin
                {
                    return Err(invalid("additional_agent_requires_industrial_delivery"));
                }
                if *acquisition_contract_version == 1 && state.starter_oc_claims.contains_key(actor)
                {
                    crate::world_rules::manufacturing_capacity_guard(
                        state,
                        actor,
                        Some(target_agent_id),
                        false,
                    )?;
                }
                if *acquisition_contract_version == 1 {
                    let previous = state
                        .agent_claim_acquisition_sequences
                        .get(target_agent_id)
                        .copied()
                        .unwrap_or(0);
                    let next = previous
                        .checked_add(1)
                        .ok_or_else(|| invalid("agent_claim_acquisition_sequence_overflow"))?;
                    acquisition_sequence_update = Some((target_agent_id.clone(), next));
                }
                let quote = if manufactured.is_some() {
                    state.world_rules.as_ref().and_then(|r|r.agent_orders.values().find(|o| o.target_agent_id==*target_agent_id && o.phase==crate::world_rules::AgentIndustrialPhaseV1::AwaitingDelivery))
                        .ok_or_else(||invalid("manufacturing_delivery_order_missing"))?.quote.claim_cost.clone()
                } else {
                    let scale = if *acquisition_contract_version == 1
                        && state.starter_oc_claims.contains_key(actor)
                    {
                        let mut targets =
                            crate::world_rules::manufacturing_existing_targets(state, actor)?;
                        targets.extend(crate::world_rules::manufacturing_reserved_targets(
                            state, actor,
                        ));
                        targets.len()
                    } else {
                        owned
                    };
                    agent_claim_quote(
                        state.reputation_scores.get(actor).copied().unwrap_or(0),
                        scale,
                    )
                    .map_err(|reason| {
                        invalid(format!(
                            "agent claim quote mismatch: owner={actor} reason={reason}"
                        ))
                    })?
                };
                if quote.reputation_tier != *reputation_tier
                    || quote.slot_index != *slot_index
                    || quote.activation_fee_amount != *activation_fee_amount
                    || quote.activation_fee_burn_amount != *activation_fee_burn_amount
                    || quote.activation_fee_treasury_amount != *activation_fee_treasury_amount
                    || quote.claim_bond_amount != *claim_bond_amount
                    || quote.upkeep_per_epoch != *upkeep_per_epoch
                    || quote.release_cooldown_epochs != *release_cooldown_epochs
                    || quote.grace_epochs != *grace_epochs
                    || quote.idle_warning_epochs != *idle_warning_epochs
                    || quote.forced_idle_reclaim_epochs != *forced_idle_reclaim_epochs
                    || quote.forced_reclaim_penalty_bps != *forced_reclaim_penalty_bps
                {
                    return Err(invalid(format!(
                        "agent claim quote fields diverged: owner={actor} target={target_agent_id}"
                    )));
                }
                let tokens = prepare_agent_claim_monetary_replay(
                    event,
                    ClaimMonetaryRead {
                        account: state.main_token_balances.get(actor),
                        supply: &state.main_token_supply,
                        liveops: value(
                            state,
                            &treasury,
                            MAIN_TOKEN_TREASURY_BUCKET_RESTRICTED_STARTER_CLAIM_LIVEOPS_POOL,
                        ),
                        ecosystem: value(
                            state,
                            &treasury,
                            MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL,
                        ),
                        active_restricted_grant: state
                            .restricted_starter_claim_grants
                            .get(actor)
                            .is_some_and(|grant| {
                                grant.status == RestrictedStarterClaimGrantStatus::Issued
                            }),
                    },
                )
                .map_err(|reason| invalid(reason.to_string()))?;
                let mut next_account = account.unwrap_or_else(|| MainTokenAccountBalance {
                    account_id: tokens.account_id.into(),
                    ..Default::default()
                });
                next_account.liquid_balance = tokens.liquid;
                next_account.vested_balance = tokens.vested;
                next_account.restricted_starter_claim_balance = tokens.restricted;
                account = Some(next_account);
                supply = tokens.supply;
                if let Some(next) = tokens.liveops_after {
                    treasury.insert(
                        MAIN_TOKEN_TREASURY_BUCKET_RESTRICTED_STARTER_CLAIM_LIVEOPS_POOL.into(),
                        next,
                    );
                }
                treasury.insert(
                    MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL.into(),
                    tokens.ecosystem_after,
                );
                let control_source = if *acquisition_contract_version == 1 && industrial_origin {
                    let root = acquisition_control_root(actor, state.starter_oc_claims.get(actor))
                        .map_err(invalid)?;
                    let sequence = acquisition_sequence_update
                        .as_ref()
                        .expect("v1 acquisition")
                        .1;
                    Some(AgentClaimControlSourceV1 {
                        acquisition_sequence: sequence,
                        root_agent_id: actor.clone(),
                        player_id: root.player_id.clone(),
                        root_claimed_at: root.claimed_at,
                        acquired_event_digest: crate::util::hash_json(
                            &acquisition_digest_preimage(event, sequence),
                        )?,
                    })
                } else {
                    None
                };
                (
                    materialize_acquired_agent_claim(event, control_source)
                        .expect("AgentClaimed event"),
                    state
                        .agent_claim_last_processed_epoch
                        .max(*claimed_at_epoch),
                )
            }
            DomainEvent::AgentClaimUpkeepSettled {
                target_agent_id,
                settled_at_epoch,
                charged_epochs,
                amount,
                restricted_spent_amount,
                liquid_spent_amount,
                upkeep_paid_through_epoch,
                ..
            } => {
                let mut claim = state
                    .agent_claims
                    .get(target_agent_id)
                    .cloned()
                    .ok_or_else(|| {
                        invalid(format!("agent claim not found: target={target_agent_id}"))
                    })?;
                if claim.claim_owner_id != *actor {
                    return Err(invalid(format!(
                        "agent claim upkeep owner mismatch: target={target_agent_id} owner={} claimer={actor}",
                        claim.claim_owner_id
                    )));
                }
                if *charged_epochs == 0 || *amount == 0 {
                    return Err(invalid(format!(
                        "agent claim upkeep settlement must be positive: target={target_agent_id}"
                    )));
                }
                let expected = claim.upkeep_per_epoch.checked_mul(*charged_epochs).ok_or_else(|| invalid(format!("agent claim upkeep overflow: target={target_agent_id} upkeep={} epochs={charged_epochs}", claim.upkeep_per_epoch)))?;
                if expected != *amount {
                    return Err(invalid(format!(
                        "agent claim upkeep mismatch: target={target_agent_id} expected={expected} actual={amount}"
                    )));
                }
                let liquid = account.as_ref().map_or(0, |a| a.liquid_balance);
                let restricted = account
                    .as_ref()
                    .map_or(0, |a| a.restricted_starter_claim_balance);
                let funding =
                    split_agent_claim_spend(claim.slot_index, liquid, restricted, *amount)
                        .map_err(invalid)?;
                if funding.restricted_amount != *restricted_spent_amount
                    || funding.liquid_amount != *liquid_spent_amount
                {
                    return Err(invalid(format!(
                        "agent claim upkeep funding split mismatch: target={target_agent_id} slot={} restricted={restricted_spent_amount} liquid={liquid_spent_amount}",
                        claim.slot_index
                    )));
                }
                debit_restricted(&mut account, actor, *restricted_spent_amount)?;
                debit_liquid(&mut account, actor, *liquid_spent_amount)?;
                decrease_circulating(&mut supply, *amount)?;
                add_treasury(
                    state,
                    &mut treasury,
                    MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL,
                    *amount,
                )?;
                claim.upkeep_paid_through_epoch = *upkeep_paid_through_epoch;
                claim.delinquent_since_epoch = None;
                claim.grace_deadline_epoch = None;
                (
                    claim,
                    state
                        .agent_claim_last_processed_epoch
                        .max(*settled_at_epoch),
                )
            }
            _ => unreachable!(),
        };
        match event {
            DomainEvent::AgentClaimUpkeepSettled {
                activity_contract_version: 1,
                ..
            } => {}
            DomainEvent::AgentClaimUpkeepSettled {
                activity_contract_version,
                ..
            } if *activity_contract_version > 1 => {
                return Err(invalid("unsupported_claim_activity_contract"));
            }
            _ => agent.last_active = now,
        }
        Ok(Self {
            event: event.clone(),
            manufactured,
            acquisition_sequence_update,
            actor: actor.clone(),
            claim,
            account: account.expect("validated claim funding owns account"),
            supply,
            treasury,
            last_epoch,
            agent,
            materials: state
                .material_ledgers
                .get(&MaterialLedgerId::world())
                .filter(|m| !m.is_empty())
                .unwrap_or(&state.materials)
                .clone(),
        })
    }
    pub fn matches_event(&self, e: &DomainEvent) -> bool {
        &self.event == e
    }
    pub fn install_infallible(self, state: &mut WorldState) {
        if let Some((id, cell)) = self.manufactured {
            state.agents.insert(id, cell);
        }
        if let Some((target, sequence)) = self.acquisition_sequence_update {
            state
                .agent_claim_acquisition_sequences
                .insert(target, sequence);
        }
        state.agents.insert(self.actor.clone(), self.agent);
        state.main_token_balances.insert(self.actor, self.account);
        state.main_token_supply = self.supply;
        state.main_token_treasury_balances.extend(self.treasury);
        state
            .agent_claims
            .insert(self.claim.target_agent_id.clone(), self.claim);
        state.agent_claim_last_processed_epoch = self.last_epoch;
        state.materials = self.materials.clone();
        state
            .material_ledgers
            .insert(MaterialLedgerId::world(), self.materials);
    }
    pub fn set_routed_event(&mut self, event: DomainEvent) {
        self.event = event;
    }
    pub fn serialize_agents<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let mut a = self.agent.clone();
        a.mailbox.push_back(self.event.clone());
        let mut u = BTreeMap::from([(self.actor.clone(), a)]);
        if let Some((id, cell)) = &self.manufactured {
            u.insert(id.clone(), cell.clone());
        }
        out.serialize_field(
            "agents",
            &SparseMapProjection {
                base: &state.agents,
                updates: &u,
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
        let u = BTreeMap::from([(MaterialLedgerId::world(), self.materials.clone())]);
        out.serialize_field(
            "material_ledgers",
            &SparseMapProjection {
                base: &state.material_ledgers,
                updates: &u,
                deletion: None,
            },
        )
    }
    pub fn serialize_claims<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let u = BTreeMap::from([(self.claim.target_agent_id.clone(), self.claim.clone())]);
        out.serialize_field(
            "agent_claims",
            &SparseMapProjection {
                base: &state.agent_claims,
                updates: &u,
                deletion: None,
            },
        )
    }
    pub fn has_acquisition_sequence_update(&self) -> bool {
        self.acquisition_sequence_update.is_some()
    }
    pub fn serialize_acquisition_sequences<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        if let Some((target, sequence)) = &self.acquisition_sequence_update {
            let updates = BTreeMap::from([(target.clone(), *sequence)]);
            out.serialize_field(
                "agent_claim_acquisition_sequences",
                &SparseMapProjection {
                    base: &state.agent_claim_acquisition_sequences,
                    updates: &updates,
                    deletion: None,
                },
            )
        } else if !state.agent_claim_acquisition_sequences.is_empty() {
            out.serialize_field(
                "agent_claim_acquisition_sequences",
                &state.agent_claim_acquisition_sequences,
            )
        } else {
            Ok(())
        }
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
        let u = BTreeMap::from([(self.actor.clone(), self.account.clone())]);
        out.serialize_field(
            "main_token_balances",
            &SparseMapProjection {
                base: &state.main_token_balances,
                updates: &u,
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
/// Validate the raw delivered principal after the monetary checks.
pub fn acquisition_control_root<'a>(
    actor: &str,
    root: Option<&'a StarterOcClaimState>,
) -> Result<&'a StarterOcClaimState, &'static str> {
    let root = root.ok_or("manufactured_claim_root_unavailable")?;
    if root.agent_id != actor
        || root.player_id.is_empty()
        || root.public_key.as_ref().is_none_or(String::is_empty)
    {
        return Err("manufactured_claim_root_invalid");
    }
    Ok(root)
}

/// The actual canonical signed-control evidence input shared with paid replay.
pub fn acquisition_digest_preimage(
    event: &DomainEvent,
    sequence: u64,
) -> (&'static str, &DomainEvent, u64) {
    ("oasis7.agent-claim.acquisition.v1", event, sequence)
}

/// Materialize the verified native row. A bounded caller funds ownership of
/// the event's IDs, optional treasury source, and optional control source.
pub fn materialize_acquired_agent_claim(
    event: &DomainEvent,
    control_source: Option<AgentClaimControlSourceV1>,
) -> Option<AgentClaimState> {
    let DomainEvent::AgentClaimed {
        claimer_agent_id,
        target_agent_id,
        reputation_tier,
        slot_index,
        activation_fee_amount,
        activation_fee_burn_amount,
        activation_fee_treasury_amount,
        claim_bond_amount,
        upfront_restricted_spent_amount,
        upfront_liquid_spent_amount,
        auto_issued_restricted_source_treasury_bucket_id,
        claim_bond_locked_restricted_amount,
        claim_bond_locked_liquid_amount,
        upkeep_per_epoch,
        release_cooldown_epochs,
        grace_epochs,
        idle_warning_epochs,
        forced_idle_reclaim_epochs,
        forced_reclaim_penalty_bps,
        claimed_at_epoch,
        upkeep_paid_through_epoch,
        ..
    } = event
    else {
        return None;
    };
    Some(AgentClaimState {
        control_source,
        target_agent_id: target_agent_id.clone(),
        claim_owner_id: claimer_agent_id.clone(),
        reputation_tier: *reputation_tier,
        slot_index: *slot_index,
        activation_fee_amount: *activation_fee_amount,
        activation_fee_burn_amount: *activation_fee_burn_amount,
        activation_fee_treasury_amount: *activation_fee_treasury_amount,
        claim_bond_amount: *claim_bond_amount,
        locked_bond_amount: *claim_bond_amount,
        upfront_restricted_spent_amount: *upfront_restricted_spent_amount,
        upfront_liquid_spent_amount: *upfront_liquid_spent_amount,
        claim_bond_locked_restricted_amount: *claim_bond_locked_restricted_amount,
        claim_bond_locked_liquid_amount: *claim_bond_locked_liquid_amount,
        claim_bond_restricted_source_treasury_bucket_id:
            auto_issued_restricted_source_treasury_bucket_id.clone(),
        upkeep_per_epoch: *upkeep_per_epoch,
        release_cooldown_epochs: *release_cooldown_epochs,
        grace_epochs: *grace_epochs,
        idle_warning_epochs: *idle_warning_epochs,
        forced_idle_reclaim_epochs: *forced_idle_reclaim_epochs,
        forced_reclaim_penalty_bps: *forced_reclaim_penalty_bps,
        claimed_at_epoch: *claimed_at_epoch,
        upkeep_paid_through_epoch: *upkeep_paid_through_epoch,
        delinquent_since_epoch: None,
        grace_deadline_epoch: None,
        release_requested_at_epoch: None,
        release_ready_at_epoch: None,
        idle_warning_emitted_at_epoch: None,
    })
}

fn invalid(r: impl Into<String>) -> WorldError {
    WorldError::ResourceBalanceInvalid { reason: r.into() }
}
fn value(s: &WorldState, u: &BTreeMap<String, u64>, k: &str) -> u64 {
    u.get(k)
        .copied()
        .or_else(|| s.main_token_treasury_balances.get(k).copied())
        .unwrap_or(0)
}
fn add_treasury(
    s: &WorldState,
    u: &mut BTreeMap<String, u64>,
    k: &str,
    a: u64,
) -> Result<(), WorldError> {
    let n = value(s, u, k).checked_add(a).ok_or_else(|| {
        invalid(format!(
            "main token treasury overflow: bucket={k} amount={a}"
        ))
    })?;
    u.insert(k.into(), n);
    Ok(())
}
fn account<'a>(
    a: &'a mut Option<MainTokenAccountBalance>,
    id: &str,
) -> Result<&'a mut MainTokenAccountBalance, WorldError> {
    a.as_mut()
        .ok_or_else(|| invalid(format!("main token account not found: {id}")))
}
fn debit_liquid(
    a: &mut Option<MainTokenAccountBalance>,
    id: &str,
    n: u64,
) -> Result<(), WorldError> {
    let x = account(a, id)?;
    if x.liquid_balance < n {
        return Err(invalid(format!(
            "main token liquid balance insufficient: account={id} balance={} amount={n}",
            x.liquid_balance
        )));
    }
    x.liquid_balance -= n;
    Ok(())
}
fn debit_restricted(
    a: &mut Option<MainTokenAccountBalance>,
    id: &str,
    n: u64,
) -> Result<(), WorldError> {
    let x = account(a, id)?;
    if x.restricted_starter_claim_balance < n {
        return Err(invalid(format!(
            "restricted starter claim balance insufficient: account={id} balance={} amount={n}",
            x.restricted_starter_claim_balance
        )));
    }
    x.restricted_starter_claim_balance -= n;
    Ok(())
}
fn decrease_circulating(s: &mut MainTokenSupplyState, n: u64) -> Result<(), WorldError> {
    if s.circulating_supply < n {
        return Err(invalid(format!(
            "main token circulating supply insufficient: circulating={} amount={n}",
            s.circulating_supply
        )));
    }
    s.circulating_supply -= n;
    Ok(())
}
