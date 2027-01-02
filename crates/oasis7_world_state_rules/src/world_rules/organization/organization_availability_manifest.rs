use super::helpers::manifest_source_receipt_matches;
use super::{OrganizationAvailabilityRead, WorldRulesStateV1, invalid};
use serde::Serialize;
use std::collections::BTreeMap;

use crate::world_rules::availability_work::{self, Meter, allocation_limit};
use oasis7_proto::memory_budget::{MemoryReservation, requested_btree_bytes};

type Deposit = super::super::OrganizationEstateDepositV1;

pub(super) struct Manifest<'a> {
    rows: BTreeMap<(&'a str, &'a str), &'a Deposit>,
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

#[doc(hidden)]
pub fn availability_manifest_root(
    read: OrganizationAvailabilityRead<'_>,
    rules: Option<&WorldRulesStateV1>,
    organization_id: &str,
    meter: &mut Meter<'_>,
) -> availability_work::Result<(String, Option<MemoryReservation>)> {
    let manifest = read_manifest(read, rules, organization_id, meter)?;
    meter.hash_json(&manifest)
}

pub(super) fn read_manifest<'a>(
    read: OrganizationAvailabilityRead<'a>,
    rules: Option<&'a WorldRulesStateV1>,
    organization_id: &str,
    meter: &mut Meter<'_>,
) -> availability_work::Result<Manifest<'a>> {
    // Validate in authoritative outer-key order, then serialize by the
    // embedded deposit ID with ties in the original stable outer-key order.
    let mut count = 0usize;
    read.for_each_deposit(rules, meter, |_, deposit, meter| {
        meter.charge(1, organization_id.len())?;
        if deposit.organization_id != organization_id {
            return Ok(false);
        }
        let mut matched = false;
        read.for_each_receipt(rules, meter, |_, receipt, meter| {
            meter.charge(
                1,
                deposit
                    .id
                    .len()
                    .saturating_add(deposit.material.len())
                    .saturating_add(organization_id.len()),
            )?;
            matched = manifest_source_receipt_matches(receipt, organization_id, deposit);
            Ok(matched)
        })?;
        if !matched {
            return Err(invalid("organization_manifest_source_receipt_missing").into());
        }
        if deposit.id.is_empty()
            || deposit.material.is_empty()
            || deposit.amount <= 0
            || !read.actor_present(&deposit.contributor_id, meter)?
        {
            return Err(invalid("organization_manifest_asset_source_invalid").into());
        }
        count += 1;
        Ok(false)
    })?;
    let _fee = meter.reserve(
        requested_btree_bytes::<(&str, &str), &Deposit>(count).ok_or_else(allocation_limit)?,
    )?;
    let mut rows = BTreeMap::new();
    read.for_each_deposit(rules, meter, |key, deposit, meter| {
        meter.charge(1, organization_id.len())?;
        if deposit.organization_id == organization_id {
            meter.lookup(rows.len(), deposit.id.len().saturating_add(key.len()))?;
            rows.insert((deposit.id.as_str(), key), deposit);
        }
        Ok(false)
    })?;
    meter.scan(rows.len())?;
    Ok(Manifest { rows, _fee })
}
