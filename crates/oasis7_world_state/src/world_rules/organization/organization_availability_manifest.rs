use super::helpers::manifest_source_receipt_matches;
use super::{WorldRulesStateV1, WorldState, invalid};
use serde::Serialize;
use std::collections::BTreeMap;

pub(super) fn availability_manifest_root(
    state: &WorldState,
    rules: Option<&WorldRulesStateV1>,
    organization_id: &str,
    meter: &mut crate::world_rules::availability_work::Meter<'_>,
) -> crate::world_rules::availability_work::Result<(
    String,
    Option<oasis7_proto::memory_budget::MemoryReservation>,
)> {
    use crate::world_rules::availability_work::allocation_limit;
    use oasis7_proto::memory_budget::requested_btree_bytes;
    type Deposit = super::super::OrganizationEstateDepositV1;
    type Index<'a> = BTreeMap<(&'a str, usize), &'a Deposit>;

    struct Manifest<'a> {
        rows: Index<'a>,
    }
    impl Serialize for Manifest<'_> {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeSeq;
            let mut sequence = serializer.serialize_seq(Some(self.rows.len()))?;
            for row in self.rows.values() {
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

    let Some(rules) = rules else {
        return meter.hash_json(&Manifest {
            rows: BTreeMap::new(),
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
    meter.hash_json(&Manifest { rows })
}
