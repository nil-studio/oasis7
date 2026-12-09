//! Borrowed authoritative agency and occupancy facts for ordinary acquisition.
use super::{
    AgentIndustrialOrderV1,
    availability_work::{Meter, allocation_limit},
};
use crate::{
    AgentClaimState, WorldState, control_page_cbor::ControlPageError,
    gameplay_state::StarterOcClaimState,
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryReservation, requested_btree_bytes};
use std::collections::{BTreeMap, BTreeSet};

type Result<T> = std::result::Result<T, ControlPageError>;
type Staged<'a, T> = &'a [(&'a str, Option<&'a T>)];

/// Qualified earlier effects indexed by the actual outer file keys. A named
/// key with no row is a removal. Repeated keys take the last accepted row.
#[derive(Clone, Copy, Default)]
pub struct ClaimAcquisitionStages<'a> {
    pub starter_claims: Staged<'a, StarterOcClaimState>,
    pub claims: Staged<'a, AgentClaimState>,
    pub orders: Staged<'a, AgentIndustrialOrderV1>,
}

#[derive(Clone, Copy)]
pub struct ClaimAcquisitionRead<'a> {
    state: &'a WorldState,
    staged: ClaimAcquisitionStages<'a>,
}

pub struct ClaimAcquisitionMeter<'a>(Meter<'a>);

impl<'a> ClaimAcquisitionMeter<'a> {
    pub fn new(
        work: &'a mut dyn FnMut(u64, u64) -> Result<()>,
        memory: Option<&'a MemoryBudget>,
    ) -> Self {
        Self(Meter { work, memory })
    }
}

pub struct ClaimOccupancy {
    /// Existing + reserved unique targets before adding the proposed target.
    pub quote_count: usize,
    /// Number after adding the proposed target, for the cap gate.
    pub capacity_count: usize,
    /// The cap gate asks about the actual existing claims, before reservations.
    pub creates_identity: bool,
}

fn staged_lookup<'a, T>(
    staged: Staged<'a, T>,
    key: &str,
    meter: &mut Meter<'_>,
) -> Result<Option<Option<&'a T>>> {
    for &(candidate, row) in staged.iter().rev() {
        meter.charge(1, key.len().saturating_add(candidate.len()))?;
        if candidate == key {
            return Ok(Some(row));
        }
    }
    Ok(None)
}

fn latest<'a, T>(
    base: &'a BTreeMap<String, T>,
    staged: Staged<'a, T>,
    key: &str,
    meter: &mut Meter<'_>,
) -> Result<Option<&'a T>> {
    if let Some(row) = staged_lookup(staged, key, meter)? {
        return Ok(row);
    }
    meter.lookup(base.len(), key.len())?;
    Ok(base.get(key))
}

/// Visit only latest rows. Meter the outer-key lookups before comparing
/// identifiers and preserve removals and historic embedded-ID aliases.
fn any_latest<'a, T>(
    base: Option<&'a BTreeMap<String, T>>,
    stages: Staged<'a, T>,
    meter: &mut Meter<'_>,
    mut matches: impl FnMut(&'a T, &mut Meter<'_>) -> Result<bool>,
) -> Result<bool> {
    if let Some(base) = base {
        meter.scan(base.len())?;
        for (key, row) in base {
            if staged_lookup(stages, key, meter)?.is_none() && matches(row, meter)? {
                return Ok(true);
            }
        }
    }
    meter.scan(stages.len())?;
    for (index, &(key, row)) in stages.iter().enumerate() {
        if let Some(row) = row
            && staged_lookup(&stages[index + 1..], key, meter)?.is_none()
            && matches(row, meter)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

impl<'a> ClaimAcquisitionRead<'a> {
    pub fn new(state: &'a WorldState, staged: ClaimAcquisitionStages<'a>) -> Self {
        Self { state, staged }
    }

    pub fn starter(
        self,
        key: &str,
        meter: &mut ClaimAcquisitionMeter<'_>,
    ) -> Result<Option<&'a StarterOcClaimState>> {
        latest(
            &self.state.starter_oc_claims,
            self.staged.starter_claims,
            key,
            &mut meter.0,
        )
    }

    pub fn claim(
        self,
        key: &str,
        meter: &mut ClaimAcquisitionMeter<'_>,
    ) -> Result<Option<&'a AgentClaimState>> {
        latest(
            &self.state.agent_claims,
            self.staged.claims,
            key,
            &mut meter.0,
        )
    }

    pub fn reserved_supplier(
        self,
        target: &str,
        meter: &mut ClaimAcquisitionMeter<'_>,
    ) -> Result<bool> {
        let Some(rules) = self.state.world_rules.as_ref() else {
            return Ok(false);
        };
        let offers = &rules.ordinary_starter.offers;
        meter.0.scan(offers.len())?;
        for offer in offers.values() {
            meter.0.charge(
                1,
                target.len().saturating_add(offer.supplier_agent_id.len()),
            )?;
            if offer.supplier_agent_id == target {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn manufactured(self, target: &str, meter: &mut ClaimAcquisitionMeter<'_>) -> Result<bool> {
        let orders = self
            .state
            .world_rules
            .as_ref()
            .map(|rules| &rules.agent_orders);
        any_latest(orders, self.staged.orders, &mut meter.0, |order, meter| {
            meter.charge(1, target.len().saturating_add(order.target_agent_id.len()))?;
            Ok(order.target_agent_id == target)
        })
    }

    /// Raw ordinary replay requires a delivered proof, independently of the
    /// action-level classification that recognizes any manufacturing order.
    pub fn delivered(self, target: &str, meter: &mut ClaimAcquisitionMeter<'_>) -> Result<bool> {
        let orders = self
            .state
            .world_rules
            .as_ref()
            .map(|rules| &rules.agent_orders);
        any_latest(orders, self.staged.orders, &mut meter.0, |order, meter| {
            meter.charge(1, target.len().saturating_add(order.target_agent_id.len()))?;
            Ok(order.target_agent_id == target && order.delivered_at.is_some())
        })
    }

    pub fn owned_claim_count(
        self,
        owner: &str,
        meter: &mut ClaimAcquisitionMeter<'_>,
    ) -> Result<usize> {
        let mut count = 0_usize;
        any_latest(
            Some(&self.state.agent_claims),
            self.staged.claims,
            &mut meter.0,
            |claim, meter| {
                meter.charge(1, owner.len().saturating_add(claim.claim_owner_id.len()))?;
                if claim.claim_owner_id == owner {
                    count = count.checked_add(1).ok_or_else(allocation_limit)?;
                }
                Ok(false)
            },
        )?;
        Ok(count)
    }

    /// Same root predicate as industrial admission and the complete deduplicated
    /// union used by the successful native cap + quote path.
    pub fn bound_occupancy(
        self,
        owner: &str,
        target: &str,
        meter: &mut ClaimAcquisitionMeter<'_>,
    ) -> Result<std::result::Result<ClaimOccupancy, &'static str>> {
        let Some(root) = self.starter(owner, meter)? else {
            return Ok(Err("primary_bound_agent_required"));
        };
        let meter = &mut meter.0;
        meter.charge(1, owner.len().saturating_add(root.agent_id.len()))?;
        if root.agent_id != owner
            || root.player_id.is_empty()
            || root.public_key.as_ref().is_none_or(String::is_empty)
        {
            return Ok(Err("primary_owner_source_unavailable"));
        }
        let mut targets = BTreeSet::new();
        let mut scratch = meter.reserve(0)?;
        insert_target(&mut targets, owner, &mut scratch, meter)?;
        any_latest(
            Some(&self.state.agent_claims),
            self.staged.claims,
            meter,
            |claim, meter| {
                meter.charge(1, owner.len().saturating_add(claim.claim_owner_id.len()))?;
                if claim.claim_owner_id == owner {
                    insert_target(&mut targets, &claim.target_agent_id, &mut scratch, meter)?;
                }
                Ok(false)
            },
        )?;
        meter.lookup(targets.len(), target.len())?;
        let creates_identity = !targets.contains(target);
        let orders = self
            .state
            .world_rules
            .as_ref()
            .map(|rules| &rules.agent_orders);
        any_latest(orders, self.staged.orders, meter, |order, meter| {
            meter.charge(1, owner.len().saturating_add(order.owner_id.len()))?;
            if order.owner_id == owner && !order.is_terminal() {
                insert_target(&mut targets, &order.target_agent_id, &mut scratch, meter)?;
            }
            Ok(false)
        })?;
        let quote_count = targets.len();
        meter.lookup(quote_count, target.len())?;
        let capacity_count = quote_count
            .checked_add(usize::from(!targets.contains(target)))
            .ok_or_else(allocation_limit)?;
        Ok(Ok(ClaimOccupancy {
            quote_count,
            capacity_count,
            creates_identity,
        }))
    }
}

fn insert_target<'a>(
    targets: &mut BTreeSet<&'a str>,
    target: &'a str,
    scratch: &mut Option<MemoryReservation>,
    meter: &mut Meter<'_>,
) -> Result<()> {
    meter.lookup(targets.len(), target.len())?;
    if targets.contains(target) {
        return Ok(());
    }
    let count = targets.len().checked_add(1).ok_or_else(allocation_limit)?;
    if let Some(scratch) = scratch {
        let before =
            requested_btree_bytes::<&str, ()>(targets.len()).ok_or_else(allocation_limit)?;
        let after = requested_btree_bytes::<&str, ()>(count).ok_or_else(allocation_limit)?;
        let mut added = meter
            .reserve(after.checked_sub(before).ok_or_else(allocation_limit)?)?
            .expect("paid claim target scratch");
        scratch
            .merge(&mut added)
            .map_err(ControlPageError::Invalid)?;
    }
    targets.insert(target);
    Ok(())
}
