//! Manufacturing uses the native quote, order lifecycle and claim reducer.
//! Keep only the selected order and its payment, material and delivery writes.
use super::execution::{Transition, size};
use super::*;
use crate::gameplay_state::AgentClaimState;
use crate::world_rules::AgentIndustrialOrderV1 as Order;
use crate::{
    MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL as ECO, MainTokenAccountBalance as Account,
    MainTokenSupplyState as Supply,
};
use oasis7_agent_api::world_action::{GeoPos, ResourceKind, WorldRuleCommandV1 as Cmd};

pub struct OrderFiles<'a> {
    pub account: Option<&'a Account>,
    pub supply: &'a Supply,
    pub ecosystem: u128,
    pub grant: Option<&'a crate::RestrictedStarterClaimGrantState>,
    pub position: GeoPos,
    pub reputation: Option<i64>,
    pub conflict: bool,
}
#[derive(Debug)]
pub struct Delivery {
    pub claim: AgentClaimState,
    pub sequence: u64,
    pub location: crate::AgentLocationAuthorityV1,
    pub position: GeoPos,
    pub supply: Supply,
    pub ecosystem: u128,
    pub claim_bytes: usize,
}
#[derive(Debug)]
pub struct OrderChange {
    pub key: String,
    pub row: Order,
    pub payment: Option<Account>,
    pub delivery: Option<Box<Delivery>>,
}

impl Transition<'_> {
    pub(super) fn order(
        self,
        change: &mut SupplyRecovery,
        meter: &mut Meter<'_>,
        fund: &mut Funding,
    ) -> Result<()> {
        let actor = self.input.actor;
        let files = self
            .latest
            .order
            .as_ref()
            .ok_or(ControlPageError::Invalid("manufacturing inputs"))?;
        let base = self.read.world;
        let now = change.receipt.1.committed_at;
        let mut scratch = Funding::new(meter, usize::MAX)?;
        scratch.add(
            meter,
            checked_sum(&[size_of::<WorldState>(), self.command, 65536])?,
        )?;
        let mut state = WorldState {
            time: now,
            ..Default::default()
        };
        self.identity(&mut state, meter, &mut scratch)?;
        let missing = || ControlPageError::Invalid("manufacturing actor");
        state.agents.get_mut(actor).ok_or_else(missing)?.state.pos = files.position;
        let rules = state.world_rules.as_mut().ok_or_else(missing)?;
        self.read
            .for_each_order(self.read.rules, meter, |id, o, m| {
                let n = super::execution::order_bytes(o, m)?;
                let bytes = checked_sum(&[
                    tree::<String, Order>(1)?,
                    id.len(),
                    emergency::product(n, 8)?,
                ])?;
                scratch.add(m, bytes)?;
                m.charge(bytes, bytes)?;
                rules.agent_orders.insert(id.into(), o.clone());
                Ok(false)
            })?;
        let key = match self.input.command {
            Cmd::ConfirmAgentOrder { .. } => &change.receipt.0,
            Cmd::AdvanceAgentOrder { order_id }
            | Cmd::DeliverAgentOrder { order_id }
            | Cmd::CancelAgentOrder { order_id }
            | Cmd::DisposeAgentOrder { order_id } => order_id,
            _ => return Err(missing().into()),
        };
        let target = if matches!(self.input.command, Cmd::ConfirmAgentOrder { .. }) {
            let (hash, _fee) = meter.hash_json(key)?;
            Some(format!("industrial:{hash}"))
        } else {
            rules
                .agent_orders
                .get(key)
                .map(|o| o.target_agent_id.clone())
        };
        if files.conflict {
            if matches!(
                self.input.command,
                Cmd::CancelAgentOrder { .. } | Cmd::DisposeAgentOrder { .. }
            ) {
                return Err(invalid("manufacturing_owner_identity_changed").into());
            }
            if matches!(self.input.command, Cmd::ConfirmAgentOrder { .. })
                || rules
                    .agent_orders
                    .get(key)
                    .is_some_and(|o| o.owner_id == actor)
            {
                return Err(invalid("actor_blocked").into());
            }
        }
        if let Some(id) = target.as_deref() {
            if id != actor && self.read.actor_present(id, meter)? {
                state.agents.insert(
                    id.into(),
                    crate::AgentCell::new(
                        crate::agent_state::AgentState::new(id, files.position),
                        now,
                    ),
                );
            }
            if matches!(self.input.command, Cmd::DeliverAgentOrder { .. }) {
                let target_files = self.read.industrial_files(id, meter)?;
                if let Some(seq) = target_files.sequence {
                    state
                        .agent_claim_acquisition_sequences
                        .insert(id.into(), seq);
                }
                if let Some(offers) = self.read.rules.map(|r| &r.ordinary_starter.offers) {
                    for (k, offer) in offers {
                        meter.charge(1, id.len())?;
                        if offer.supplier_agent_id == id {
                            let n = size(offer, meter)?;
                            scratch.add(meter, n)?;
                            rules
                                .ordinary_starter
                                .offers
                                .insert(k.clone(), offer.clone());
                        }
                    }
                }
            }
        }
        let claim_bytes = size(&base.agent_claims, meter)?;
        scratch.add(
            meter,
            checked_sum(&[claim_bytes, emergency::table(&base.agent_claims)?])?,
        )?;
        state.agent_claims.clone_from(&base.agent_claims);
        meter.scan(self.read.activity.len())?;
        for item in self.read.activity {
            if let OrganizationActivityStage::AgentClaim { key, row } = item {
                meter.lookup(state.agent_claims.len(), key.len())?;
                if let Some(v) = row {
                    let n = size(*v, meter)?;
                    scratch.add(meter, n)?;
                    state.agent_claims.insert((*key).into(), (*v).clone());
                } else {
                    state.agent_claims.remove(*key);
                }
            }
        }
        let funding_owner = rules
            .agent_orders
            .get(key)
            .map(|o| o.owner_id.clone())
            .unwrap_or_else(|| actor.to_string());
        let funding_account_key = state.resolve_industrial_funding_account_key(&funding_owner)?;
        state
            .reputation_scores
            .extend(files.reputation.map(|v| (actor.into(), v)));
        if let Some(a) = files.account {
            let n = size(a, meter)?;
            scratch.add(meter, n)?;
            state
                .main_token_balances
                .insert(funding_account_key.clone(), a.clone());
        }
        state.main_token_supply = files.supply.clone();
        state
            .main_token_treasury_balances
            .insert(ECO.into(), files.ecosystem);
        if let Some(g) = files.grant {
            let n = size(g, meter)?;
            scratch.add(meter, n)?;
            state
                .restricted_starter_claim_grants
                .insert(funding_account_key.clone(), g.clone());
        }
        if let Some(f) = &self.latest.factory {
            let n = size(f, meter)?;
            scratch.add(meter, n)?;
            let factory: crate::FactoryState =
                serde_json::from_slice(&serde_json::to_vec(f).map_err(|_| missing())?)
                    .map_err(|_| missing())?;
            let site = &factory.site_id;
            meter.lookup(base.factory_site_authorities.len(), site.len())?;
            meter.charge(
                self.latest.prior.len(),
                emergency::product(self.latest.prior.len(), site.len())?,
            )?;
            if let Some(row) = self
                .latest
                .prior
                .iter()
                .rev()
                .filter_map(|r| r.starter.as_ref())
                .find(|g| &g.site.0 == site)
                .map(|g| &g.site.1)
                .or_else(|| base.factory_site_authorities.get(site))
            {
                let n = size(row, meter)?;
                scratch.add(meter, n)?;
                state
                    .factory_site_authorities
                    .insert(site.clone(), row.clone());
            }
            if let Some(id) = &factory.site_location_id {
                meter.lookup(base.location_anchors.len(), id.len())?;
                if let Some(row) = base.location_anchors.get(id) {
                    let n = size(row, meter)?;
                    scratch.add(meter, n)?;
                    state.location_anchors.insert(id.clone(), row.clone());
                }
            }
            state.factories.insert(f.id.into(), factory);
        }
        let ledger = if let Some(order) = rules.agent_orders.get(key) {
            order.quote.input_ledger.clone()
        } else {
            MaterialLedgerId::agent(actor)
        };
        if !base.module_states.is_empty() {
            use crate::merit_reputation_tracks::{
                M4_PHASE4_MERIT_REPUTATION_STATE_KEY as K, MeritReputationLedgerV1 as L,
                authoritative_principal_tenure_generation_with as auth_g,
            };
            meter.lookup(base.module_states.len(), K.len())?;
            if let Some(raw) = base.module_states.get(K)
                && !raw.is_empty()
            {
                let _dh =
                    meter.reserve(checked_sum(&[4096, emergency::product(raw.len(), 16)?])?)?;
                for ch in raw.chunks(256) {
                    meter.charge(1 + ch.len().div_ceil(32), ch.len())?;
                }
                if let Ok(mut led) = serde_json::from_slice::<L>(raw)
                    && led.mode.is_active()
                {
                    let cnt = checked_sum(&[
                        led.transfer_legs.len(),
                        led.sc31_charter_samples.len(),
                        led.corridor_samples.len(),
                    ])?;
                    let _eh =
                        meter.reserve(checked_sum(&[4096, emergency::product(cnt, 384)?])?)?;
                    let mut pay = |v: u64, b: u64| {
                        meter.charge(
                            usize::try_from(v).unwrap_or(usize::MAX),
                            usize::try_from(b).unwrap_or(usize::MAX),
                        )
                    };
                    let g = auth_g(&state, &led, actor, &mut pay)?
                        .max(auth_g(base, &led, actor, &mut pay)?);
                    led.principal_tenure_generations.insert(actor.into(), g);
                    let t = match *self.input.command {
                        Cmd::ConfirmAgentOrder { quoted_at, .. } => quoted_at,
                        _ => now,
                    };
                    if let Ok(r) = led.evaluate_agent_acquisition_qualification_metered_v1(
                        actor,
                        t.saturating_add(1),
                        None,
                        None,
                        &mut pay,
                    )? {
                        state
                            .reputation_scores
                            .insert(actor.into(), r.acquisition_reputation_units_v1());
                    }
                }
            }
        }
        self.read
            .copy_order_ledger(&ledger, &mut state, meter, &mut scratch)?;
        self.jobs(
            &mut state,
            &WorldRulesStateV1::default(),
            meter,
            &mut scratch,
        )?;
        let bytes = scratch.fee.as_ref().ok_or_else(allocation_limit)?.bytes();
        let _native = meter.reserve(emergency::product(bytes, 6)?)?;
        meter.charge(
            emergency::product(bytes, 4)?,
            emergency::product(bytes, 16)?,
        )?;
        if let Some(probe) = self.latest.delivery_probe
            && let Some(order) = state
                .world_rules
                .as_ref()
                .and_then(|r| r.agent_orders.get(key))
        {
            probe.set(
                order.quote.world_binding.as_deref() == self.input.world_binding
                    && order.blocker(&state, now).is_none(),
            );
        }
        let mut next = PreparedWorldRule::prepare(&state, self.event, now)?;
        let row = next.rules.agent_orders.remove(key).ok_or_else(missing)?;
        let result = next
            .rules
            .requests
            .remove(&change.receipt.0)
            .ok_or_else(missing)?
            .result_id;
        let mut payment = next.token_accounts.remove(&funding_account_key);
        if let Some((id, mut amounts)) = next.ledgers.pop_first() {
            amounts.retain(|k, _| row.inputs.contains_key(k));
            let n = size(&amounts, meter)?;
            scratch.add(meter, n)?;
            fund.add(
                meter,
                checked_sum(&[
                    n,
                    emergency::table(&amounts)?,
                    size_of::<MaterialLedgerId>(),
                    actor.len(),
                ])?,
            )?;
            change.conversion = Some((id, amounts));
            change.electricity = Some(
                next.agents[actor]
                    .state
                    .resources
                    .get(ResourceKind::Electricity),
            );
        }
        let delivery = if let Some(claim) = next.claim {
            claim.install_infallible(&mut state);
            let id = &row.target_agent_id;
            let claim = state.agent_claims.remove(id).ok_or_else(missing)?;
            let sequence = state
                .agent_claim_acquisition_sequences
                .remove(id)
                .ok_or_else(missing)?;
            let location = next.locations.remove(id).ok_or_else(missing)?;
            payment = state.main_token_balances.remove(&funding_account_key);
            let claim_bytes = size(&claim, meter)?;
            let bytes =
                checked_sum(&[size_of::<Delivery>(), claim_bytes, size(&location, meter)?])?;
            fund.add(meter, bytes)?;
            Some(Box::new(Delivery {
                claim,
                sequence,
                location,
                position: files.position,
                supply: state.main_token_supply,
                ecosystem: state.main_token_treasury_balances[ECO],
                claim_bytes,
            }))
        } else {
            None
        };
        let n = checked_sum(&[
            key.len(),
            size(&row, meter)?,
            size(&payment, meter)?,
            result.capacity(),
            size_of::<OrderChange>(),
        ])?;
        fund.add(meter, n)?;
        change.order = Some(Box::new(OrderChange {
            key: key.clone(),
            row,
            payment,
            delivery,
        }));
        change.receipt.1.result_id = result;
        Ok(())
    }
}
