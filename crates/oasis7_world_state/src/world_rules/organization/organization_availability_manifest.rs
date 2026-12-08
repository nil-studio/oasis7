use super::helpers::manifest_source_receipt_matches;
use super::{WorldRulesStateV1, WorldState, invalid};
use serde::Serialize;
use std::collections::BTreeMap;

use crate::world_rules::availability_work::{self, Meter, allocation_limit};
use oasis7_proto::memory_budget::{MemoryReservation, requested_btree_bytes};

type Deposit = super::super::OrganizationEstateDepositV1;

pub(super) struct Manifest<'a> {
    rows: BTreeMap<(&'a str, usize), &'a Deposit>,
    _fee: Option<MemoryReservation>,
}

impl<'a> Manifest<'a> {
    pub(super) fn rows(&self) -> impl ExactSizeIterator<Item = &'a Deposit> + '_ {
        self.rows.values().copied()
    }
}

impl Serialize for Manifest<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let mut sequence = serializer.serialize_seq(Some(self.rows.len()))?;
        for row in self.rows() {
            sequence.serialize_element(&(
                &row.id,
                &row.id,
                &row.organization_id,
                &row.contributor_id,
                &row.material,
                row.amount,
                row.held_in_trust,
            ))?;
        }
        sequence.end()
    }
}

pub(super) fn availability_manifest_root(
    state: &WorldState,
    rules: Option<&WorldRulesStateV1>,
    organization_id: &str,
    meter: &mut Meter<'_>,
) -> availability_work::Result<(String, Option<MemoryReservation>)> {
    let manifest = read_manifest(state, rules, organization_id, meter)?;
    meter.hash_json(&manifest)
}

pub(super) fn read_manifest<'a>(
    state: &WorldState,
    rules: Option<&'a WorldRulesStateV1>,
    organization_id: &str,
    meter: &mut Meter<'_>,
) -> availability_work::Result<Manifest<'a>> {
    let Some(rules) = rules else {
        return Ok(Manifest {
            rows: BTreeMap::new(),
            _fee: None,
        });
    };
    // Validate in legacy map order. Sorting by deposit id, not its enclosing
    // map key, and breaking ties by that order reproduces the original stable
    // sort even when the persisted keys and embedded ids differ.
    meter.scan(rules.organization_estate.len())?;
    let mut count = 0usize;
    for deposit in rules.organization_estate.values() {
        meter.charge(1, organization_id.len())?;
        if deposit.organization_id != organization_id {
            continue;
        }
        meter.scan(rules.requests.len())?;
        let mut matched = false;
        for receipt in rules.requests.values() {
            meter.charge(
                1,
                deposit
                    .id
                    .len()
                    .saturating_add(deposit.material.len())
                    .saturating_add(organization_id.len()),
            )?;
            if manifest_source_receipt_matches(receipt, organization_id, deposit) {
                matched = true;
                break;
            }
        }
        if !matched {
            return Err(invalid("organization_manifest_source_receipt_missing").into());
        }
        meter.lookup(state.agents.len(), deposit.contributor_id.len())?;
        if deposit.id.is_empty()
            || deposit.material.is_empty()
            || deposit.amount <= 0
            || !state.agents.contains_key(&deposit.contributor_id)
        {
            return Err(invalid("organization_manifest_asset_source_invalid").into());
        }
        count += 1;
    }
    let _fee = meter.reserve(
        requested_btree_bytes::<(&str, usize), &Deposit>(count).ok_or_else(allocation_limit)?,
    )?;
    let mut rows = BTreeMap::new();
    meter.scan(rules.organization_estate.len())?;
    for (precedence, deposit) in rules.organization_estate.values().enumerate() {
        meter.charge(1, organization_id.len())?;
        if deposit.organization_id == organization_id {
            meter.lookup(rows.len(), deposit.id.len())?;
            rows.insert((deposit.id.as_str(), precedence), deposit);
        }
    }
    meter.scan(rows.len())?;
    Ok(Manifest { rows, _fee })
}
