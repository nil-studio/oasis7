//! Finish retained legacy transfers. Only addressed rows are funded and copied.
//! The unactivated material contract cannot open additional obligations.
use super::*;
use crate::DomainEvent;
use crate::control_page_cbor::{ControlPageContext, ControlPageError};
use crate::world_rules::availability_work::{self, Failure, Meter, allocation_limit};
use crate::world_rules::{
    SupplyAuthorizationV1 as Auth, SupplyBatchV1 as Batch, SupplyLineageV1 as Line,
    SupplyShipmentV1 as Shipment, WorldRuleReceiptV1, lineage,
};
use availability::{RuleCommitInput, checked_sum, prepare_rule_commit};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, requested_btree_bytes};
use registration::Funding;
use std::mem::size_of;
type Result<T> = availability_work::Result<T>;

#[derive(Debug)]
pub struct SupplyRecovery {
    pub receipt: (String, WorldRuleReceiptV1),
    pub activity: Option<(String, u64)>,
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
        prior: &[&SupplyRecovery],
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
                credit: None,
                auth: None,
                shipment: None,
                batches: Vec::new(),
                lines: BTreeMap::new(),
            };
            let source = Source {
                rules: read.rules,
                prior,
            };
            let result = match input.command {
                WorldRuleCommandV1::SettleSupply { job_id } => {
                    source.settle(read.world, *job_id, &mut change, &mut meter, &mut fund)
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
