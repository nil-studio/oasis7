//! Sparse atomic projection for claim creation and upkeep settlement.

use serde::ser::SerializeStruct;
use std::collections::BTreeMap;

use super::super::agent_claims::agent_claim_quote;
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
    WorldError, WorldTime,
};
use super::agent_claim_monetary_replay::{ClaimMonetaryRead, prepare_agent_claim_monetary_replay};
use super::agent_claim_nonterminal_replay::{
    ClaimUpkeepRead, ClaimUpkeepReplayError, prepare_claim_upkeep_replay,
};
use super::economy_data_publication::{
    into_u128, invalid_resource_balance as invalid, serialize_main_token_treasury,
    serialize_sparse_map, serialize_world_materials,
};

#[derive(Debug)]
pub struct PreparedAgentClaimEconomic {
    event: DomainEvent,
    manufactured: Option<(String, AgentCell)>,
    acquisition_sequence_update: Option<(String, u64)>,
    nonce_update: Option<(String, u64)>,
    actor: String,
    account_key: String,
    claim: AgentClaimState,
    account: MainTokenAccountBalance,
    supply: MainTokenSupplyState,
    treasury: BTreeMap<String, u128>,
    last_epoch: u64,
    agent: AgentCell,
    materials: BTreeMap<String, i64>,
}

impl PreparedAgentClaimEconomic {
    pub fn prepare(
        state: &impl crate::AsPublicationWorldView,
        event: &DomainEvent,
        now: WorldTime,
    ) -> Result<Self, WorldError> {
        let state = &state.as_publication_world_view();
        Self::prepare_with_manufactured(state, event, now, None)
    }

    pub fn prepare_with_manufactured(
        state: &impl crate::AsPublicationWorldView,
        event: &DomainEvent,
        now: WorldTime,
        manufactured: Option<(String, AgentCell)>,
    ) -> Result<Self, WorldError> {
        let state = &state.as_publication_world_view();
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
        let mut account;
        let account_key: String;
        let supply;
        let mut treasury = BTreeMap::new();
        let mut acquisition_sequence_update = None;
        let mut nonce_update = None;
        let mut activate_owner = true;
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
                owner_account_id,
                owner_auth_nonce,
                ..
            } => {
                if let Some(acct) = owner_account_id.as_deref() {
                    oasis7_world_state_records::parse_canonical_main_token_user_account_pubkey(
                        acct,
                    )
                    .map_err(invalid)?;
                    if let Some(bound_acct) = state
                        .resolve_bound_starter_owner_account_id(actor)
                        .map_err(invalid)?
                        && bound_acct != acct
                    {
                        return Err(invalid(format!(
                            "agent claim owner_account_id mismatch for claimer {actor}: expected {bound_acct}, got {acct}"
                        )));
                    }
                } else if owner_auth_nonce.is_some() {
                    return Err(invalid(
                        "agent claim owner_auth_nonce requires canonical owner_account_id",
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
                account_key = match owner_account_id.as_deref() {
                    Some(acct) => acct.to_string(),
                    None => state
                        .resolve_bound_starter_owner_account_id(actor)
                        .map_err(invalid)?
                        .unwrap_or_else(|| actor.clone()),
                };
                account = state.main_token_balances.get(&account_key).cloned();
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
                    crate::world_rules::manufacturing_capacity_guard_at(
                        state,
                        actor,
                        Some(target_agent_id),
                        false,
                        now,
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
                        crate::merit_reputation_tracks::effective_claim_acquisition_reputation_score_at(
                            state,
                            actor,
                            now,
                        ),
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
                        account: state.main_token_balances.get(&account_key),
                        supply: state.main_token_supply,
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
                            .get(&account_key)
                            .is_some_and(|grant| {
                                grant.status == RestrictedStarterClaimGrantStatus::Issued
                            }),
                    },
                )
                .map_err(|reason| invalid(reason.to_string()))?;
                let mut next_account = account.unwrap_or_else(|| MainTokenAccountBalance {
                    account_id: account_key.clone(),
                    ..Default::default()
                });
                next_account.liquid_balance = tokens.liquid;
                next_account.vested_balance = tokens.vested;
                next_account.restricted_starter_claim_balance = tokens.restricted;
                next_account.restricted_fee_grant_balance = tokens.fee_grant;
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
                target_agent_id, ..
            } => {
                let raw = state.agent_claims.get(target_agent_id);
                account_key = raw
                    .and_then(|c| c.owner_account_id.as_deref())
                    .unwrap_or(actor.as_str())
                    .to_string();
                let plan = prepare_claim_upkeep_replay(
                    event,
                    ClaimUpkeepRead {
                        claim: raw,
                        account: state.main_token_balances.get(&account_key),
                        supply: state.main_token_supply,
                    },
                    || {
                        Ok::<_, std::convert::Infallible>(value(
                            state,
                            &treasury,
                            MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL,
                        ))
                    },
                )
                .map_err(|error| match error {
                    ClaimUpkeepReplayError::Rule(reason) => invalid(reason.to_string()),
                    ClaimUpkeepReplayError::Source(never) => match never {},
                })?;
                let mut claim = raw.expect("upkeep validated claim").clone();
                plan.apply_claim(&mut claim);
                account = Some(MainTokenAccountBalance {
                    account_id: plan.account_id.to_owned(),
                    liquid_balance: plan.liquid,
                    vested_balance: plan.vested,
                    restricted_starter_claim_balance: plan.restricted,
                    restricted_fee_grant_balance: plan.fee_grant,
                });
                supply = plan.supply;
                treasury.insert(
                    MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL.into(),
                    plan.ecosystem,
                );
                activate_owner = plan.activate_owner;
                (
                    claim,
                    state
                        .agent_claim_last_processed_epoch
                        .max(plan.settled_at_epoch),
                )
            }
            _ => unreachable!(),
        };
        if activate_owner {
            agent.last_active = now;
        }
        Ok(Self {
            event: event.clone(),
            manufactured,
            acquisition_sequence_update,
            nonce_update,
            actor: actor.clone(),
            account_key,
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
                .unwrap_or(state.materials)
                .clone(),
        })
    }
    pub fn matches_event(&self, e: &DomainEvent) -> bool {
        &self.event == e
    }
    pub fn install_infallible(self, state: &mut impl crate::AsPublicationWorldMut) {
        let state = state.as_publication_world_mut();
        if let Some((id, cell)) = self.manufactured {
            state.agents.insert(id, cell);
        }
        if let Some((target, sequence)) = self.acquisition_sequence_update {
            state
                .agent_claim_acquisition_sequences
                .insert(target, sequence);
        }
        if let Some((key, nonce)) = self.nonce_update {
            state.main_token_transfer_nonces.insert(key, nonce);
        }
        state.agents.insert(self.actor.clone(), self.agent);
        state
            .main_token_balances
            .insert(self.account_key, self.account);
        *state.main_token_supply = self.supply;
        state.main_token_treasury_balances.extend(self.treasury);
        state
            .agent_claims
            .insert(self.claim.target_agent_id.clone(), self.claim);
        *state.agent_claim_last_processed_epoch = self.last_epoch;
        *state.materials = self.materials.clone();
        state
            .material_ledgers
            .insert(MaterialLedgerId::world(), self.materials);
    }
    pub fn set_routed_event(&mut self, event: DomainEvent) {
        self.event = event;
    }
    pub fn serialize_agents<S: SerializeStruct>(
        &self,
        state: &impl crate::AsPublicationWorldView,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let state = &state.as_publication_world_view();
        let mut a = self.agent.clone();
        a.mailbox.push_back(self.event.clone());
        let mut u = BTreeMap::from([(self.actor.clone(), a)]);
        if let Some((id, cell)) = &self.manufactured {
            u.insert(id.clone(), cell.clone());
        }
        serialize_sparse_map(out, "agents", state.agents, &u)
    }
    pub fn serialize_materials<S: SerializeStruct>(
        &self,
        state: &impl crate::AsPublicationWorldView,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let state = &state.as_publication_world_view();
        serialize_world_materials(out, state, &self.materials)
    }
    pub fn serialize_claims<S: SerializeStruct>(
        &self,
        state: &impl crate::AsPublicationWorldView,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let state = &state.as_publication_world_view();
        let u = BTreeMap::from([(self.claim.target_agent_id.clone(), self.claim.clone())]);
        serialize_sparse_map(out, "agent_claims", state.agent_claims, &u)
    }
    pub fn has_acquisition_sequence_update(&self) -> bool {
        self.acquisition_sequence_update.is_some()
    }
    pub fn serialize_acquisition_sequences<S: SerializeStruct>(
        &self,
        state: &impl crate::AsPublicationWorldView,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let state = &state.as_publication_world_view();
        if let Some((target, sequence)) = &self.acquisition_sequence_update {
            let updates = BTreeMap::from([(target.clone(), *sequence)]);
            serialize_sparse_map(
                out,
                "agent_claim_acquisition_sequences",
                state.agent_claim_acquisition_sequences,
                &updates,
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
        state: &impl crate::AsPublicationWorldView,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let state = &state.as_publication_world_view();
        out.serialize_field("main_token_supply", &self.supply)?;
        let u = BTreeMap::from([(self.account_key.clone(), self.account.clone())]);
        serialize_sparse_map(out, "main_token_balances", state.main_token_balances, &u)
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
    pub fn serialize_treasury<S: SerializeStruct>(
        &self,
        state: &impl crate::AsPublicationWorldView,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let state = &state.as_publication_world_view();
        serialize_main_token_treasury(out, state, &self.treasury)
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
        owner_account_id,
        ..
    } = event
    else {
        return None;
    };
    Some(AgentClaimState {
        control_source,
        target_agent_id: target_agent_id.clone(),
        claim_owner_id: claimer_agent_id.clone(),
        owner_account_id: owner_account_id.clone(),
        reputation_tier: *reputation_tier,
        slot_index: *slot_index,
        activation_fee_amount: into_u128(*activation_fee_amount),
        activation_fee_burn_amount: into_u128(*activation_fee_burn_amount),
        activation_fee_treasury_amount: into_u128(*activation_fee_treasury_amount),
        claim_bond_amount: into_u128(*claim_bond_amount),
        locked_bond_amount: into_u128(*claim_bond_amount),
        upfront_restricted_spent_amount: into_u128(*upfront_restricted_spent_amount),
        upfront_liquid_spent_amount: into_u128(*upfront_liquid_spent_amount),
        claim_bond_locked_restricted_amount: into_u128(*claim_bond_locked_restricted_amount),
        claim_bond_locked_liquid_amount: into_u128(*claim_bond_locked_liquid_amount),
        claim_bond_restricted_source_treasury_bucket_id:
            auto_issued_restricted_source_treasury_bucket_id.clone(),
        upkeep_per_epoch: into_u128(*upkeep_per_epoch),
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

fn value(s: &impl crate::AsPublicationWorldView, u: &BTreeMap<String, u128>, k: &str) -> u128 {
    let s = &s.as_publication_world_view();
    u.get(k)
        .copied()
        .or_else(|| s.main_token_treasury_balances.get(k).copied())
        .unwrap_or(0)
}
