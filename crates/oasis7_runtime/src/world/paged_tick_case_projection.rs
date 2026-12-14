//! Project only addressed continuity cases. Existing maps, histories and
//! unrelated organizations stay borrowed throughout canonical serialization.
use super::*;
use oasis7_proto::memory_budget::requested_btree_bytes;
use oasis7_world_state::{
    state::TickRuleDebits,
    util::{JsonHashWorkErrorV1, measure_json_with_work_v1},
    world_rules::{
        OrganizationCaseChange as Change, OrganizationContinuityCaseV1 as Case,
        OrganizationEstateDepositV1 as Deposit, OrganizationRemedyRequestV1 as Remedy,
        OrganizationSuccessorCandidateV1 as Candidate,
    },
};
use std::borrow::Cow;
fn tree<K, V>(count: usize) -> Result<usize> {
    requested_btree_bytes::<K, V>(count).ok_or_else(invalid)
}
fn add(a: usize, b: usize) -> Result<usize> {
    a.checked_add(b).ok_or_else(invalid)
}

pub(super) fn indexes(count: usize) -> Result<usize> {
    let mut total = tree::<&str, Case>(count)?;
    total = add(total, tree::<&str, Cow<'_, Deposit>>(count)?)?;
    total = add(
        total,
        tree::<&str, &str>(count)?
            .checked_mul(2)
            .ok_or_else(invalid)?,
    )?;
    Ok(total)
}

fn measured<T: serde::Serialize>(
    row: &T,
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<usize> {
    measure_json_with_work_v1(row, &mut |n, b| ctx.charge_work(n, b)).map_err(|error| match error {
        JsonHashWorkErrorV1::Work(error) => error.into(),
        _ => invalid(),
    })
}
// These concrete rows have no skipped strings. JSON length bounds the sum
// of UTF-8 buffers only. Every collection pays separate typed node backing.
fn case_copy(row: &Case, ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>) -> Result<usize> {
    let mut total = measured(row, ctx)?;
    total = add(total, tree::<String, Candidate>(row.candidates.len())?)?;
    total = add(total, tree::<String, Remedy>(row.remedies.len())?)?;
    total = add(total, bytes::<String>(row.stage_receipts.len())?)?;
    for set in [
        &row.manifest_asset_refs,
        &row.recipients,
        &row.quarantined_scope_refs,
        &row.handoff_scope_refs,
    ] {
        total = add(total, tree::<String, ()>(set.len())?)?;
    }
    for candidate in row.candidates.values() {
        ctx.charge_work(4, 0)?;
        for set in [
            &candidate.scope_refs,
            &candidate.qualification_receipts,
            &candidate.conflict_disclosures,
        ] {
            total = add(total, tree::<String, ()>(set.len())?)?;
        }
        total = add(total, tree::<String, i64>(candidate.budget_snapshot.len())?)?;
    }
    for remedy in row.remedies.values() {
        ctx.charge_work(3, 0)?;
        total = add(total, tree::<String, ()>(remedy.scope_refs.len())?)?;
        total = add(
            total,
            tree::<String, ()>(remedy.supported_scope_refs.len())?,
        )?;
        total = add(total, bytes::<String>(remedy.evidence_refs.len())?)?;
    }
    Ok(total)
}
fn extend(
    fee: &mut MemoryReservation,
    n: usize,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<()> {
    if add(fee.bytes(), n)? > maximum {
        return Err(invalid());
    }
    ctx.charge_work(1, n as u64)?;
    fee.merge(&mut reserve(n, maximum, ctx)?)
        .map_err(|_| invalid())
}
pub(super) fn project<'a>(
    rows: &mut TickRuleDebits<'a>,
    effect: &'a InstallEffect,
    base: &WorldState,
    fee: &mut MemoryReservation,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<()> {
    let OrganizationEffect::Case(delta) = &effect.delta else {
        return Err(invalid());
    };
    let rules = base.world_rules.as_ref().ok_or_else(invalid)?;
    let retained = &rules.organization_continuity;
    let id = delta.case_key.as_str();
    let (key, receipt) = &delta.receipt;
    pay_lookup(rows.receipts.len(), key, ctx)?;
    if rows.receipts.insert(key, receipt).is_some() {
        return Err(invalid());
    }
    if let Some((proposal, result)) = &delta.governance_effect {
        pay_lookup(rows.governance.len(), proposal, ctx)?;
        if rows.governance.insert(proposal, result).is_some() {
            return Err(invalid());
        }
    }
    pay_lookup(rows.cases.len(), id, ctx)?;
    if let std::collections::btree_map::Entry::Vacant(slot) = rows.cases.entry(id) {
        let current = if let Change::Open(new) = &delta.change {
            new.as_ref()
        } else {
            pay_lookup(retained.cases.len(), id, ctx)?;
            retained.cases.get(id).ok_or_else(invalid)?
        };
        let n = case_copy(current, ctx)?;
        extend(fee, n, maximum, ctx)?;
        slot.insert(current.clone());
        if matches!(&delta.change, Change::Open(_)) {
            return Ok(());
        }
    }
    pay_lookup(rows.cases.len(), id, ctx)?;
    let current = rows.cases.get_mut(id).ok_or_else(invalid)?;
    // Reuse the exact no-fail installer on one private case. The retained
    // change fee includes its graph and structural growth for this prefix.
    extend(fee, effect.fee.bytes(), maximum, ctx)?;
    let work = add(measured(current, ctx)?, effect.fee.bytes())?;
    ctx.charge_work(work as u64, (work as u64).saturating_mul(64))?;
    match &delta.change {
        Change::Open(_) => return Err(invalid()),
        Change::Custody(change) => {
            current.revision = change.revision;
            current.stage_receipts.push(change.stage_receipt.clone());
            let asset = change.asset_key.as_str();
            pay_lookup(rows.assets.len(), asset, ctx)?;
            rows.assets.insert(asset, &change.asset);
            pay_lookup(rows.consumed.len(), &change.consumed_effect, ctx)?;
            if rows
                .consumed
                .insert(&change.consumed_effect, asset)
                .is_some()
            {
                return Err(invalid());
            }
            if change.update_deposit {
                pay_lookup(rows.deposits.len(), asset, ctx)?;
                let slot = match rows.deposits.entry(asset) {
                    std::collections::btree_map::Entry::Occupied(row) => row.into_mut(),
                    std::collections::btree_map::Entry::Vacant(row) => {
                        pay_lookup(rules.organization_estate.len(), asset, ctx)?;
                        row.insert(Cow::Borrowed(
                            rules.organization_estate.get(asset).ok_or_else(invalid)?,
                        ))
                    }
                };
                let n = measured(slot.as_ref(), ctx)?;
                extend(fee, n, maximum, ctx)?;
                let deposit = slot.to_mut();
                deposit.disposed = true;
                deposit.effect_receipt = change.asset.effect_receipt.clone();
            }
        }
        change => super::install::write_case(current, change.clone()),
    }
    Ok(())
}
