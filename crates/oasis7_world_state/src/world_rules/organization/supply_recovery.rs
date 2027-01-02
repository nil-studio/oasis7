//! Supply transitions for retained transfers and certified minimum services.
//! The unactivated material contract cannot open additional obligations.
use super::*;
use crate::DomainEvent;
use crate::control_page_cbor::{ControlPageContext, ControlPageError};
use crate::world_rules::availability_work::{self, Failure, Meter, allocation_limit};
use crate::world_rules::{
    SupplyAuthorizationV1 as Auth, SupplyBatchV1 as Batch, SupplyLineageV1 as Line,
    SupplyShipmentV1 as Shipment, WorldRuleReceiptV1, lineage,
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, requested_btree_bytes};
use oasis7_world_state_rules::world_rules::organization::{
    Funding, RuleCommitInput, checked_sum, prepare_rule_commit,
};
use oasis7_world_state_rules::world_rules::organization::{availability, registration};

pub(super) fn world<'a>(read: OrganizationAvailabilityRead<'a>) -> &'a WorldState {
    read.host_world::<WorldState>()
        .expect("WorldState-backed availability read")
}
use std::mem::size_of;
type Result<T> = availability_work::Result<T>;

use crate::world_rules::MinimumServiceContractV1 as Contract;
#[derive(Debug)]
pub struct MinimumRegistration {
    pub world: String,
    pub region: String,
    pub lineage: String,
    pub id: String,
    pub contract: Contract,
}
#[path = "emergency.rs"]
mod emergency;
#[path = "industrial_escrow.rs"]
mod escrow;
#[path = "industrial_execution.rs"]
mod execution;
#[path = "manufacturing.rs"]
mod manufacturing;
pub use manufacturing::{Delivery, OrderChange, OrderFiles};
#[path = "substitution_authority.rs"]
mod publication;
#[path = "starter.rs"]
mod starter;
use crate::world_rules::EmergencySupplyStateV1 as Emergency;
use oasis7_agent_api::world_action::SubstitutionExecutionAuthorityV1 as Substitute;
use oasis7_agent_api::world_action::{
    IndustrialWorkStateV1 as WorkState, SubstitutionStateV1 as Substitutions,
};
pub use starter::StarterGrant;
#[derive(Debug)]
pub struct IndustrialStop {
    pub failure: crate::state::FactoryProductionFailureDispositionV1,
    pub order: u64,
    pub next: u64,
    pub factory: Option<crate::FactoryState>,
    pub activity: crate::AgentActivityV1,
    pub bytes: usize,
}
#[derive(Debug)]
pub struct IndustrialStart {
    pub job: crate::state::RecipeJobState,
    pub job_bytes: usize,
    pub active_jobs: u16,
    pub at: u64,
    pub consumed: BTreeMap<String, i64>,
    pub paths: BTreeMap<String, i64>,
}
pub struct SupplyInputs<'a> {
    pub delivery_probe: Option<&'a std::cell::Cell<bool>>,
    pub observation: Option<&'a BTreeMap<&'a str, i64>>,
    pub order: Option<OrderFiles<'a>>,
    pub stage: crate::IndustryStage,
    pub industry: &'a crate::state::TickIndustryEdits,
    pub paths: &'a [(&'a str, i64)],
    pub other_factories: &'a [crate::state::TickFactoryFields<'a>],
    pub pending: &'a [&'a crate::state::RecipeJobState],
    pub supplier: Option<i64>,
    pub request_digest: &'a std::cell::Cell<bool>,
    pub state_digest: Option<&'a str>,
    pub factory: Option<crate::state::TickFactoryFields<'a>>,
    pub prior: &'a [&'a SupplyRecovery],
    pub electricity: Option<i64>,
    pub restricted: &'a BTreeMap<String, i64>,
}
#[derive(Debug)]
pub struct SupplyRecovery {
    pub order: Option<Box<OrderChange>>,
    pub stop: Option<Box<IndustrialStop>>,
    pub start: Option<Box<IndustrialStart>>,
    pub starter: Option<Box<StarterGrant>>,
    pub emergency: Option<Box<Emergency>>,
    pub execution: Option<Box<Substitutions>>,
    pub work: Option<Box<WorkState>>,
    pub substitute: Option<(String, Box<Substitute>)>,
    pub electricity: Option<i64>,
    pub governance_effect: Option<(String, String)>,
    pub minimum: Option<MinimumRegistration>,
    pub receipt: (String, WorldRuleReceiptV1),
    pub activity: Option<(String, u64)>,
    pub conversion: Option<(MaterialLedgerId, BTreeMap<String, i64>)>,
    pub credit: Option<(MaterialLedgerId, String, i64)>,
    pub auth: Option<(String, Auth)>,
    pub batches: Vec<(String, Batch)>,
    pub lines: BTreeMap<String, Line>,
    pub shipment: Option<(u64, Shipment)>,
}

pub struct OwnedSupplyRecovery {
    change: SupplyRecovery,
    fee: MemoryReservation,
}
impl OwnedSupplyRecovery {
    pub fn change(&self) -> &SupplyRecovery {
        &self.change
    }
    pub fn transfer_into(
        mut self,
        fee: &mut MemoryReservation,
    ) -> std::result::Result<SupplyRecovery, ControlPageError> {
        fee.merge(&mut self.fee)
            .map_err(ControlPageError::Invalid)?;
        Ok(self.change)
    }
}
fn tree<K, V>(n: usize) -> std::result::Result<usize, ControlPageError> {
    requested_btree_bytes::<K, V>(n).ok_or_else(allocation_limit)
}
fn copy_cost<T: Serialize>(
    value: &T,
    extra: usize,
    meter: &mut Meter<'_>,
    fund: &mut Funding,
) -> Result<()> {
    // These rows contain only strings, integers and explicitly charged trees.
    let bytes = checked_sum(&[
        crate::util::measure_json_with_work_v1(value, meter.work)?,
        extra,
    ])?;
    fund.add(meter, bytes)?;
    meter.charge(bytes, bytes)?;
    Ok(())
}

struct Source<'a> {
    rules: Option<&'a WorldRulesStateV1>,
    prior: &'a [&'a SupplyRecovery],
}
impl Source<'_> {
    fn line(&self, key: &str, meter: &mut Meter<'_>) -> Result<Line> {
        let lines = self.rules.map(|r| &r.supply_lineages);
        // Reserve install traversal as well as the read.
        meter.lookup(lines.map_or(0, BTreeMap::len), key.len())?;
        for delta in self.prior.iter().rev() {
            meter.lookup(delta.lines.len(), key.len())?;
            if let Some(line) = delta.lines.get(key) {
                return Ok(line.clone());
            }
        }
        meter.lookup(lines.map_or(0, BTreeMap::len), key.len())?;
        Ok(lines
            .and_then(|v| v.get(key))
            .ok_or_else(|| invalid("lineage_missing"))?
            .clone())
    }
    fn settle(
        &self,
        state: &WorldState,
        id: u64,
        change: &mut SupplyRecovery,
        meter: &mut Meter<'_>,
        fund: &mut Funding,
    ) -> Result<()> {
        let shipments = self.rules.map(|r| &r.supply_shipments);
        for _ in 0..2 {
            meter.lookup(shipments.map_or(0, BTreeMap::len), 8)?;
        }
        let shipment = shipments
            .and_then(|v| v.get(&id))
            .ok_or_else(|| invalid("shipment_missing"))?;
        meter.lookup(state.logistics_settlement_receipts.len(), 8)?;
        meter.lookup(state.settled_logistics_transit_ids.len(), 8)?;
        meter.scan(self.prior.len())?;
        if shipment.settled
            || self
                .prior
                .iter()
                .any(|row| row.shipment.as_ref().is_some_and(|(key, _)| *key == id))
            || !state.logistics_settlement_receipts.contains_key(&id)
            || !state.settled_logistics_transit_ids.contains(&id)
        {
            return Err(invalid("await_logistics_receipt_or_already_settled").into());
        }
        let key = &shipment.lineage_id;
        let mut line = self.line(key, meter)?;
        line.reserved = line
            .reserved
            .checked_sub(shipment.input_amount)
            .filter(|v| *v >= 0)
            .ok_or_else(|| invalid("lineage_reservation_mismatch"))?;
        line.fulfilled = line
            .fulfilled
            .checked_add(shipment.delivered_amount)
            .ok_or_else(|| invalid("lineage_overflow"))?;
        copy_cost(
            shipment,
            checked_sum(&[key.len(), tree::<String, Line>(1)?])?,
            meter,
            fund,
        )?;
        let mut next = shipment.clone();
        next.settled = true;
        change.shipment = Some((id, next));
        change.lines.insert(key.clone(), line);
        change.receipt.1.result_id = id.to_string();
        Ok(())
    }
    fn close(
        &self,
        read: OrganizationAvailabilityRead<'_>,
        id: &str,
        change: &mut SupplyRecovery,
        meter: &mut Meter<'_>,
        fund: &mut Funding,
    ) -> Result<()> {
        let rules = self.rules.ok_or_else(|| invalid("authorization_missing"))?;
        for _ in 0..2 {
            meter.lookup(rules.supply_authorizations.len(), id.len())?;
        }
        let auth = rules
            .supply_authorizations
            .get(id)
            .ok_or_else(|| invalid("authorization_missing"))?;
        meter.charge(self.prior.len(), self.prior.len().saturating_mul(id.len()))?;
        if !auth.active
            || self
                .prior
                .iter()
                .any(|row| row.auth.as_ref().is_some_and(|(key, _)| key == id))
        {
            return Err(invalid("revocation_not_authorized").into());
        }
        let mut count = 0usize;
        let mut cells = 0usize;
        let batches = &rules.supply_batches;
        for row in batches.values() {
            meter.charge(2, auth.id.len().saturating_mul(2))?;
            if row.allocated && row.authorization_id == auth.id {
                count += 1;
                cells = checked_sum(&[cells, row.allocation.len()])?;
            }
        }
        change.batches = fund.list(meter, count)?;
        fund.add(meter, tree::<String, Line>(cells)?)?;
        for (key, row) in batches {
            if !row.allocated || row.authorization_id != auth.id {
                continue;
            }
            meter.lookup(batches.len(), key.len())?;
            let mut current = row;
            for earlier in self.prior.iter().rev() {
                meter.charge(
                    earlier.batches.len() + 1,
                    key.len().saturating_mul(earlier.batches.len()),
                )?;
                if let Some((_, value)) = earlier.batches.iter().find(|(k, _)| k == key) {
                    current = value;
                    break;
                }
            }
            copy_cost(
                current,
                checked_sum(&[
                    key.len(),
                    tree::<String, Line>(current.frozen_lineages.len())?,
                    tree::<String, i64>(current.demands.len())?,
                    tree::<String, i64>(current.allocation.len())?,
                ])?,
                meter,
                fund,
            )?;
            let mut next = current.clone();
            for (beneficiary, amount) in &mut next.allocation {
                let n = checked_sum(&[
                    auth.crisis_id.len(),
                    auth.material.len(),
                    beneficiary.len(),
                    64,
                ])?;
                fund.add(meter, n.checked_mul(2).ok_or_else(allocation_limit)?)?;
                meter.charge(4, n.saturating_mul(4))?;
                let outer = lineage(auth, beneficiary);
                meter.lookup(cells, n)?;
                let line = match change.lines.entry(outer) {
                    std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                    std::collections::btree_map::Entry::Vacant(entry) => {
                        let line = self.line(entry.key(), meter)?;
                        entry.insert(line)
                    }
                };
                line.reserved = line
                    .reserved
                    .checked_sub(*amount)
                    .ok_or_else(allocation_limit)?;
                *amount = 0;
            }
            change.batches.push((key.clone(), next));
        }
        if auth.remaining_escrow < 0 {
            return Err(invalid("negative_credit").into());
        }
        copy_cost(
            auth,
            checked_sum(&[
                tree::<String, ()>(auth.beneficiaries.len())?,
                tree::<String, i64>(auth.requests.len())?,
                auth.provider_id.len(),
                auth.material.len(),
                id.len(),
                id.len(),
            ])?,
            meter,
            fund,
        )?;
        let ledger = MaterialLedgerId::agent(&auth.provider_id);
        let amount = read
            .raw_material_balance(&ledger, &auth.provider_id, &auth.material, None, meter)?
            .checked_add(auth.remaining_escrow)
            .ok_or_else(|| invalid("material_overflow"))?;
        change.credit = Some((ledger, auth.material.clone(), amount));
        let mut next = auth.clone();
        next.active = false;
        next.remaining_escrow = 0;
        change.auth = Some((id.to_owned(), next));
        change.receipt.1.result_id = id.to_owned();
        Ok(())
    }
}

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    pub fn prepare_supply_recovery(
        &mut self,
        read: OrganizationAvailabilityRead<'_>,
        latest: SupplyInputs<'_>,
        event: &DomainEvent,
        now: u64,
        maximum: usize,
    ) -> std::result::Result<Option<OwnedSupplyRecovery>, OrganizationAvailabilityError> {
        match self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, 0)?;
            let input = RuleCommitInput::read(event)
                .ok_or(ControlPageError::Invalid("supply recovery original"))?;
            let memory = ctx.memory_budget().clone();
            let diagnostic = memory.reserve(1024, MemoryClass::Ordinary)?;
            let mut work = |visits, bytes| ctx.charge_work(visits, bytes);
            let mut meter = Meter {
                work: &mut work,
                memory: Some(&memory),
            };
            let key = match prepare_rule_commit(read, input, &mut meter) {
                Ok(None) => return Ok(Ok(None)),
                Ok(Some(key)) => key,
                Err(Failure::Rule(e)) => return Ok(Err(diagnostic.retain(e))),
                Err(Failure::Control(e)) => return Err(e),
            };
            let command = ctx.world_rule_command_clone_bytes(input.command)?;
            let mut work = |visits, bytes| ctx.charge_work(visits, bytes);
            let mut meter = Meter {
                work: &mut work,
                memory: Some(&memory),
            };
            let mut fund = Funding::new(&meter, maximum)?;
            let bytes = checked_sum(&[
                size_of::<SupplyRecovery>(),
                key.key.capacity(),
                input.actor.len(),
                input.actor.len(),
                input.request_id.len(),
                command,
                32,
            ])?;
            fund.add(&mut meter, bytes)?;
            meter.charge(bytes, bytes)?;
            let mut change = SupplyRecovery {
                order:None,
                stop:None,
                start:None,
                starter: None,
                emergency: None,
                execution: None,
                work: None,
                substitute: None,
                electricity: None,
                governance_effect: None,
                receipt: (
                    key.key,
                    WorldRuleReceiptV1 {
                        actor_id: input.actor.into(),
                        request_id: input.request_id.into(),
                        committed_at: now,
                        result_id: String::new(),
                        command: input.command.clone(),
                    },
                ),
                activity: (input.action_id != 0).then(|| (input.actor.to_owned(), now)),
                minimum: None,
                conversion:None,
                credit: None,
                auth: None,
                shipment: None,
                batches: Vec::new(),
                lines: BTreeMap::new(),
            };
            let source = Source {
                rules: read.rules,
                prior: latest.prior,
            };
            let result = match input.command {
                _ if latest.order.is_some()=>execution::Transition{read,latest,input,event,command}.order(&mut change,&mut meter,&mut fund),
                WorldRuleCommandV1::OrdinaryStarter { .. } => starter::Transition {
                    read,
                    latest,
                    event,
                    input,
                    command,
                }
                .apply(&mut change, &mut meter, &mut fund),
                WorldRuleCommandV1::RecipeSubstitution {command:op} if !matches!(op.as_ref(),oasis7_agent_api::world_action::RecipeSubstitutionCommandV1::PublishAuthority{..})=>execution::Transition{read,latest,input,event,command}.apply(&mut change,&mut meter,&mut fund),
                WorldRuleCommandV1::RecipeSubstitution { .. } => {
                    source.publish(read, input, &mut change, &mut meter, &mut fund)
                }
                WorldRuleCommandV1::IndustrialWork { command: op } if escrow_command(op) => {
                    escrow::Transition {
                        industry:latest.industry,stage:latest.stage,
                        request_digest: latest.request_digest,
                        state_digest: latest.state_digest,
                        factory: latest.factory,
                        read,
                        prior: latest.prior,
                        event,
                        input,
                        op,
                        command,
                    }
                    .apply(&mut change, &mut meter, &mut fund)
                }
                WorldRuleCommandV1::IndustrialWork{..}=>execution::Transition{read,latest,input,event,command}.apply(&mut change,&mut meter,&mut fund),
                WorldRuleCommandV1::EmergencySupply { command: operation }
                    if !input.command.is_runtime_observation() || input.action_id==0 =>
                {
                    emergency::Transition {
                        read,
                        latest,
                        event,
                        input,
                        operation,
                        command,
                    }
                    .apply(&mut change, &mut meter, &mut fund)
                }
                WorldRuleCommandV1::MinimumService { .. } => {
                    source.register(read, input, &mut change, &mut meter, &mut fund, command)
                }
                WorldRuleCommandV1::SettleSupply { job_id } => {
                    source.settle(world(read), *job_id, &mut change, &mut meter, &mut fund)
                }
                WorldRuleCommandV1::CloseSupply { authorization_id } => {
                    source.close(read, authorization_id, &mut change, &mut meter, &mut fund)
                }
                _ => return Err(ControlPageError::Invalid("not a retained supply recovery")),
            };
            match result {
                Ok(()) => Ok(Ok(Some(OwnedSupplyRecovery {
                    change,
                    fee: fund.fee.expect("funded recovery"),
                }))),
                Err(Failure::Rule(e)) => Ok(Err(diagnostic.retain(e))),
                Err(Failure::Control(e)) => Err(e),
            }
        }) {
            Ok(Ok(change)) => Ok(change),
            Ok(Err(error)) => Err(OrganizationAvailabilityError::Rejected(error)),
            Err(error) => Err(OrganizationAvailabilityError::Control(error)),
        }
    }
}

#[derive(Default, Debug)]
pub struct TickSupplyChanges<'a> {
    pub completed: BTreeMap<u64, &'a crate::state::RecipeCompletionReceiptV1>,
    pub milestone: Option<&'a crate::state::StarterIndustrialMilestoneV1>,
    pub manufacturing: BTreeMap<&'a str, &'a crate::world_rules::AgentIndustrialOrderV1>,
    pub failures: BTreeMap<u64, &'a crate::state::FactoryProductionFailureDispositionV1>,
    pub orders: BTreeMap<u64, u64>,
    pub next_order: Option<u64>,
    pub claims: BTreeMap<&'a str, &'a oasis7_agent_api::world_action::OrdinaryStarterClaimV1>,
    pub locations: BTreeMap<&'a str, &'a crate::AgentLocationAuthorityV1>,
    pub sites: BTreeMap<&'a str, &'a crate::FactorySiteAuthorityV1>,
    pub decisions: BTreeMap<&'a str, &'a oasis7_agent_api::world_action::SubstitutionDecisionV1>,
    pub settlements: BTreeMap<&'a str, &'a oasis7_agent_api::world_action::ConversionSettlementV1>,
    pub domains: std::collections::BTreeSet<&'a str>,
    pub terminal_used: BTreeMap<&'a str, &'a u64>,
    pub residuals:
        BTreeMap<&'a str, &'a oasis7_agent_api::world_action::SubstitutionResidualBalanceV1>,
    pub receipts: BTreeMap<&'a str, &'a oasis7_agent_api::world_action::IndustrialReceiptV1>,
    pub dispositions: BTreeMap<&'a str, &'a oasis7_agent_api::world_action::DispositionPlanV1>,
    pub sinks: std::collections::BTreeSet<&'a str>,
    pub bindings: Vec<&'a oasis7_agent_api::world_action::ParentBindingRevisionV1>,
    pub substitutes: BTreeMap<&'a str, &'a Substitute>,
    pub emergency: Option<&'a Emergency>,
    pub lots: BTreeMap<&'a str, &'a oasis7_agent_api::world_action::IndustrialLotV1>,
    pub authorities:
        BTreeMap<&'a str, &'a oasis7_agent_api::world_action::IndustrialLotAuthorityV1>,
    pub roots: BTreeMap<&'a str, &'a oasis7_agent_api::world_action::RootOperationV1>,
    pub world: Option<&'a String>,
    pub minimum: BTreeMap<&'a str, &'a Contract>,
    pub regions: BTreeMap<&'a str, &'a String>,
    pub authorizations: BTreeMap<&'a String, &'a Auth>,
    pub batches: BTreeMap<&'a String, &'a Batch>,
    pub lineages: BTreeMap<&'a String, &'a Line>,
    pub shipments: BTreeMap<&'a u64, &'a Shipment>,
}
pub(crate) struct Replaced<'a, K, V>(
    pub &'a BTreeMap<K, V>,
    pub Option<&'a BTreeMap<&'a K, &'a V>>,
);
impl<K: Ord + Serialize, V: Serialize> Serialize for Replaced<'_, K, V> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let Some(changes) = self.1.filter(|rows| !rows.is_empty()) else {
            return self.0.serialize(serializer);
        };
        let mut rows = changes.iter().peekable();
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (id, retained) in self.0 {
            let value = rows
                .next_if(|(key, _)| **key == id)
                .map_or(retained, |(_, v)| *v);
            map.serialize_entry(id, value)?;
        }
        if rows.next().is_some() {
            return Err(serde::ser::Error::custom("unbound supply recovery"));
        }
        map.end()
    }
}

use oasis7_agent_api::world_action::{MinimumServiceCommandV1, minimum_service_authority_manifest};

impl Source<'_> {
    fn register(
        &self,
        read: OrganizationAvailabilityRead<'_>,
        input: RuleCommitInput<'_>,
        change: &mut SupplyRecovery,
        meter: &mut Meter<'_>,
        fund: &mut Funding,
        command_bytes: usize,
    ) -> Result<()> {
        let WorldRuleCommandV1::MinimumService {
            command:
                MinimumServiceCommandV1::Register {
                    registration: r,
                    region_budget_lineage: line,
                    certificate,
                },
        } = input.command
        else {
            return Err(allocation_limit().into());
        };
        let binding = input.world_binding.unwrap_or("");
        let now = change.receipt.1.committed_at;
        let agent = &r.beneficiary_id;
        meter.charge(1, binding.len())?;
        if read
            .scope_for_actor(agent, meter)?
            .is_some_and(|scope| scope != Some(binding))
        {
            return Err(invalid("manufactured_actor_world_binding_mismatch").into());
        }
        let unavailable = || invalid("need_source_unverifiable");
        let owner = read
            .owner(read.rules, agent, meter)?
            .ok_or_else(unavailable)?;
        let state = world(read);
        let base = self.rules.map(|rules| &rules.emergency_supply);
        let prior = || self.prior.iter().filter_map(|d| d.minimum.as_ref());
        let retained = base.map_or(0, |s| s.minimum_services.len());
        meter.scan(retained)?;
        meter.scan(self.prior.len())?;
        let entries = checked_sum(&[retained, self.prior.len()])?;
        let bytes = checked_sum(&[
            command_bytes,
            owner.primary_agent_id.len(),
            binding.len(),
            input.actor.len(),
            512,
        ])?;
        meter.charge(bytes, bytes.saturating_mul(6))?;
        if (input.actor != agent && input.actor != owner.primary_agent_id)
            || r.controller_id != owner.player_id
            || !owner.source_id_matches(&r.source_ref)
            || r.registered_at != now
            || r.electricity_per_interval <= 0
            || r.electricity_per_interval > 1_000_000_000
            || r.recipe_ids.is_empty()
            || r.recipe_ids.len() > 128
            || r.source_ref.len() > 256
            || [
                &r.obligation_id,
                &r.region_id,
                &r.location_id,
                &r.controller_id,
                agent,
                line,
            ]
            .iter()
            .any(|v| v.is_empty() || v.len() > 128)
        {
            return Err(unavailable().into());
        }
        meter.lookup(retained, r.obligation_id.len())?;
        if base.is_some_and(|s| s.minimum_services.contains_key(&r.obligation_id)) {
            return Err(unavailable().into());
        }
        meter.scan(self.prior.len())?;
        for entry in prior() {
            meter.charge(1, checked_sum(&[entry.id.len(), r.obligation_id.len()])?)?;
            if entry.id == r.obligation_id {
                return Err(unavailable().into());
            }
        }
        let mut scope = false;
        let mut overlap = false;
        for existing in base
            .into_iter()
            .flat_map(|s| s.minimum_services.values())
            .chain(prior().map(|s| &s.contract))
        {
            meter.charge(6, 6 * 128)?;
            let old = &existing.registration;
            scope |= old.location_id == r.location_id && old.region_id != r.region_id;
            if old.beneficiary_id == *agent {
                for recipe in &r.recipe_ids {
                    meter.lookup(old.recipe_ids.len(), recipe.len())?;
                    overlap |= old.recipe_ids.contains(recipe);
                }
            }
        }
        if scope {
            return Err(invalid("scope_mismatch").into());
        }
        if overlap {
            return Err(unavailable().into());
        }
        meter.lookup(state.agent_location_authorities.len(), agent.len())?;
        meter.lookup(state.location_anchors.len(), r.location_id.len())?;
        meter.charge(
            self.prior.len(),
            emergency::product(self.prior.len(), agent.len())?,
        )?;
        let location = crate::world_rules::latest_location(state, self.prior, agent)
            .ok_or_else(unavailable)?;
        let anchor = state
            .location_anchors
            .get(&r.location_id)
            .ok_or_else(unavailable)?;
        if !location.active
            || !anchor.active
            || location.location_id != r.location_id
            || location.effective_at > now
            || anchor.effective_at > now
        {
            return Err(unavailable().into());
        }
        meter.scan(self.prior.len())?;
        let world = prior()
            .next_back()
            .map(|m| &m.world)
            .or_else(|| base.and_then(|s| s.world_id.as_ref()));
        if binding.is_empty() || world.is_some_and(|id| id != binding) {
            return Err(invalid("scope_mismatch").into());
        }
        let payload = crate::util::measure_json_with_work_v1(r, meter.work)?;
        let _scratch = meter.reserve(
            checked_sum(&[payload, bytes])?
                .checked_mul(4)
                .ok_or_else(allocation_limit)?,
        )?;
        meter.charge(payload, payload.saturating_mul(4))?;
        let _ = (&availability::checked_sum, &registration::check_approval);
        let hash = minimum_service_authority_manifest(input.actor, r, line, binding, now)
            .map_err(|_| invalid("invalid_evidence"))?;
        if u64::from_str_radix(&hash[..16], 16).ok() != Some(certificate.proposal_id) {
            return Err(invalid("invalid_evidence").into());
        }
        crate::world_rules::authority::verify_world_rule_authority_paid(
            state.governance_finality_signer_registry.as_ref(),
            &state.node_identity_bindings,
            &hash,
            now,
            certificate,
            meter,
        )?;
        meter.lookup(
            base.map_or(0, |s| s.region_lineages.len()),
            r.region_id.len(),
        )?;
        if let Some(value) = base.and_then(|s| s.region_lineages.get(&r.region_id)) {
            meter.charge(1, checked_sum(&[value.len(), line.len()])?)?;
            if value != line {
                return Err(invalid("scope_mismatch").into());
            }
        }
        meter.scan(self.prior.len())?;
        for entry in prior() {
            meter.charge(1, checked_sum(&[entry.region.len(), r.region_id.len()])?)?;
            if entry.region == r.region_id {
                meter.charge(1, checked_sum(&[entry.lineage.len(), line.len()])?)?;
                if entry.lineage != *line {
                    return Err(invalid("scope_mismatch").into());
                }
            }
        }
        meter.lookup(entries, r.obligation_id.len())?;
        meter.lookup(
            checked_sum(&[
                base.map_or(0, |s| s.region_lineages.len()),
                self.prior.len(),
            ])?,
            r.region_id.len(),
        )?;
        fund.add(
            meter,
            checked_sum(&[
                bytes,
                r.obligation_id.len(),
                r.obligation_id.len(),
                r.source_ref.len(),
                r.region_id.len(),
                line.len(),
            ])?,
        )?;
        change.receipt.1.result_id = r.obligation_id.clone();
        change.minimum = Some(MinimumRegistration {
            world: binding.into(),
            region: r.region_id.clone(),
            lineage: line.clone(),
            id: r.obligation_id.clone(),
            contract: Contract {
                registration: r.clone(),
                owner_source_id: r.source_ref.clone(),
                operator_agent_id: owner.primary_agent_id.into(),
                region_budget_lineage: line.clone(),
                registered_at: now,
                certificate: certificate.clone(),
            },
        });
        Ok(())
    }
}

pub fn escrow_command(op: &oasis7_agent_api::world_action::IndustrialWorkCommandV1) -> bool {
    use oasis7_agent_api::world_action::IndustrialWorkCommandV1 as C;
    matches!(
        op,
        C::ImportQualifiedLot { .. } | C::ReleaseLot { .. } | C::AcceptRoot { .. }
    )
}

fn draft(event: &DomainEvent, rules: WorldRulesStateV1) -> PreparedWorldRule {
    PreparedWorldRule {
        event: event.clone(),
        rules,
        ledgers: Default::default(),
        agents: Default::default(),
        locations: Default::default(),
        sites: Default::default(),
        factory_profiles: Default::default(),
        construction_power_profiles: Default::default(),
        token_accounts: Default::default(),
        removed_alliance: None,
        industry: None,
        claim: None,
    }
}

impl TickSupplyChanges<'_> {
    pub(crate) fn serialize_starter_sites<S: serde::ser::SerializeStruct>(
        &self,
        state: &WorldState,
        output: &mut S,
    ) -> std::result::Result<(), S::Error> {
        use crate::state::RuleOverlay;
        output.serialize_field(
            "agent_location_authorities",
            &RuleOverlay(&state.agent_location_authorities, Some(&self.locations)),
        )?;
        output.serialize_field("location_anchors", &state.location_anchors)?;
        output.serialize_field(
            "factory_site_authorities",
            &RuleOverlay(&state.factory_site_authorities, Some(&self.sites)),
        )?;
        output.serialize_field(
            "factory_construction_power_profiles",
            &state.factory_construction_power_profiles,
        )
    }
}
