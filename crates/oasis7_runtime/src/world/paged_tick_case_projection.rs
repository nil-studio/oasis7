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
    total = add(total, tree::<&str, &str>(count)?)?;
    total = add(total, tree::<&str, Members>(count)?)?;
    add(total, tree::<&str, Contracts>(count)?)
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
    rules: Option<&'a Rules>,
    fee: &mut MemoryReservation,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<()> {
    let OrganizationEffect::Case(delta) = &effect.delta else {
        return Err(invalid());
    };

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
            let retained = &rules.ok_or_else(invalid)?.organization_continuity;
            pay_lookup(retained.cases.len(), id, ctx)?;
            retained.cases.get(id).ok_or_else(invalid)?
        };
        let n = case_copy(current, ctx)?;
        extend(fee, n, maximum, ctx)?;
        ctx.charge_work(n as u64, n as u64)?;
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
                        let rules = rules.ok_or_else(invalid)?;
                        pay_lookup(rules.organization_estate.len(), asset, ctx)?;
                        row.insert(Cow::Borrowed(
                            rules.organization_estate.get(asset).ok_or_else(invalid)?,
                        ))
                    }
                };
                let n = measured(slot.as_ref(), ctx)?;
                extend(fee, n, maximum, ctx)?;
                ctx.charge_work(n as u64, n as u64)?;
                let deposit = slot.to_mut();
                deposit.disposed = true;
                deposit.effect_receipt = change.asset.effect_receipt.clone();
            }
        }
        change => super::install::write_case(current, change.clone()),
    }
    Ok(())
}

use oasis7_world_state::{
    state::TickActivityContracts as Contracts,
    world_rules::{OrganizationRegistrationChange as Registration, WorldRulesStateV1 as Rules},
};
type Members<'a> = std::collections::BTreeMap<&'a str, &'a (u64, Option<u64>, String)>;
pub(super) fn registration<'a>(
    rows: &mut TickRuleDebits<'a>,
    delta: &'a OrganizationRegistrationDelta,
    fee: &mut MemoryReservation,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<()> {
    let org = delta.organization_id.as_str();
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
    match &delta.change {
        Registration::Enable {
            registration,
            members,
            assets,
            effects,
        } => {
            let n = add(
                tree::<&str, &(u64, Option<u64>, String)>(members.len())?,
                add(
                    tree::<&str, &str>(assets.len())?,
                    tree::<&str, &str>(effects.len())?,
                )?,
            )?;
            extend(fee, n, maximum, ctx)?;
            pay_lookup(rows.enabled.len(), org, ctx)?;
            if rows.enabled.insert(org, registration).is_some() {
                return Err(invalid());
            }
            pay_lookup(rows.members.len(), org, ctx)?;
            let history = rows.members.entry(org).or_default();
            for member in members {
                pay_lookup(history.len(), &member.member_id, ctx)?;
                if history
                    .insert(&member.member_id, &member.interval)
                    .is_some()
                {
                    return Err(invalid());
                }
            }
            for (id, asset) in assets {
                pay_lookup(rows.assets.len(), id, ctx)?;
                if rows.assets.insert(id, asset).is_some() {
                    return Err(invalid());
                }
            }
            for (id, value) in effects {
                pay_lookup(rows.consumed.len(), id, ctx)?;
                if rows.consumed.insert(id, value).is_some() {
                    return Err(invalid());
                }
            }
        }
        Registration::RegisterActivityContract {
            contract_id,
            source,
            start_observation,
            pause,
        } => {
            extend(fee, tree::<&str, &str>(1)?, maximum, ctx)?;
            pay_lookup(rows.contracts.len(), org, ctx)?;
            let edits = rows.contracts.entry(org).or_default();
            pay_lookup(edits.sources.len(), contract_id, ctx)?;
            edits.sources.insert(contract_id, source.as_ref());
            edits.start = start_observation.or(edits.start);
            edits.pause = pause.as_deref().or(edits.pause);
        }
    }
    Ok(())
}
pub(super) fn pay_histories(
    rows: &TickRuleDebits<'_>,
    rules: &Rules,
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<()> {
    let retained = &rules.organization_continuity;
    for id in retained.membership_history.keys() {
        ctx.charge_work(16, 16 * id.len() as u64)?;
    }
    for (&org, edits) in &rows.members {
        let history = &retained.membership_history;
        for _ in 0..3 {
            pay_lookup(history.len(), org, ctx)?;
        }
        let old = history.get(org);
        for id in old.into_iter().flat_map(|v| v.keys()) {
            ctx.charge_work(16, 16 * id.len() as u64)?;
        }
        for id in edits.keys() {
            for _ in 0..2 {
                pay_lookup(old.map_or(0, |m| m.len()), id, ctx)?;
            }
            ctx.charge_work(16, 16 * id.len() as u64)?;
        }
    }
    for (&org, edits) in &rows.contracts {
        pay_lookup(retained.registrations.len(), org, ctx)?;
        pay_lookup(rows.enabled.len(), org, ctx)?;
        let current = retained
            .registrations
            .get(org)
            .or_else(|| rows.enabled.get(org).copied())
            .ok_or_else(invalid)?;
        for id in current
            .activity_sources
            .keys()
            .map(String::as_str)
            .chain(edits.sources.keys().copied())
        {
            ctx.charge_work(16, 16 * id.len() as u64)?;
        }
    }
    Ok(())
}

pub(super) fn recover<'a>(
    rows: &mut TickRuleDebits<'a>,
    delta: &'a SupplyRecovery,
    fee: &mut MemoryReservation,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<()> {
    if install::retains_supply_receipt(delta) {
        let (key, receipt) = &delta.receipt;
        pay_lookup(rows.receipts.len(), key, ctx)?;
        if rows.receipts.insert(key, receipt).is_some() {
            return Err(invalid());
        }
    }
    if let Some((proposal, result)) = &delta.governance_effect {
        extend(fee, tree::<&String, &String>(1)?, maximum, ctx)?;
        pay_lookup(rows.governance.len(), proposal, ctx)?;
        if rows.governance.insert(proposal, result).is_some() {
            return Err(invalid());
        }
    }
    let edits = &mut rows.recovery;
    if let Some(stop) = &delta.stop {
        extend(fee, tree::<u64, u64>(2)?, maximum, ctx)?;
        let id = stop.failure.action_id;
        ctx.charge_work(128, 1024)?;
        edits.orders.insert(id, stop.order);
        edits.next_order = Some(stop.next);
        edits.failures.insert(id, &stop.failure);
    }
    if let Some(o) = &delta.order {
        extend(fee, tree::<&str, &String>(2)?, maximum, ctx)?;
        pay_lookup(edits.manufacturing.len(), &o.key, ctx)?;
        edits.manufacturing.insert(&o.key, &o.row);
        if let Some(d) = &o.delivery {
            pay_lookup(edits.locations.len(), &d.claim.target_agent_id, ctx)?;
            edits
                .locations
                .insert(&d.claim.target_agent_id, &d.location);
        }
    }
    if let Some(g) = &delta.starter {
        extend(fee, tree::<&str, &String>(3)?, maximum, ctx)?;
        pay_lookup(edits.claims.len(), &g.owner, ctx)?;
        edits.claims.insert(&g.owner, &g.claim);
        pay_lookup(edits.locations.len(), &g.location.0, ctx)?;
        edits.locations.insert(&g.location.0, &g.location.1);
        pay_lookup(edits.sites.len(), &g.site.0, ctx)?;
        edits.sites.insert(&g.site.0, &g.site.1);
    }
    if let Some(r) = delta.execution.as_deref() {
        extend(fee, tree::<&str, &str>(r.decisions.len())?, maximum, ctx)?;
        for (key, v) in &r.decisions {
            pay_lookup(edits.decisions.len(), key, ctx)?;
            edits.decisions.insert(key, v);
        }
        extend(fee, tree::<&str, &str>(r.settlements.len())?, maximum, ctx)?;
        for (key, v) in &r.settlements {
            pay_lookup(edits.settlements.len(), key, ctx)?;
            edits.settlements.insert(key, v);
        }
        extend(
            fee,
            tree::<&str, &str>(r.terminal_used.len())?,
            maximum,
            ctx,
        )?;
        for (key, v) in &r.terminal_used {
            pay_lookup(edits.terminal_used.len(), key, ctx)?;
            edits.terminal_used.insert(key, v);
        }
        extend(
            fee,
            tree::<&str, &str>(r.retained_residuals.len())?,
            maximum,
            ctx,
        )?;
        for (key, v) in &r.retained_residuals {
            pay_lookup(edits.residuals.len(), key, ctx)?;
            edits.residuals.insert(key, v);
        }
        extend(
            fee,
            tree::<&str, &str>(r.conversion_domains.len())?,
            maximum,
            ctx,
        )?;
        for key in &r.conversion_domains {
            pay_lookup(edits.domains.len(), key, ctx)?;
            edits.domains.insert(key);
        }
    }
    if let Some(r) = delta.work.as_deref() {
        extend(fee, tree::<&str, &str>(r.receipts.len())?, maximum, ctx)?;
        for (key, v) in &r.receipts {
            pay_lookup(edits.receipts.len(), key, ctx)?;
            edits.receipts.insert(key, v);
        }
        extend(fee, tree::<&str, &str>(r.dispositions.len())?, maximum, ctx)?;
        for (key, v) in &r.dispositions {
            pay_lookup(edits.dispositions.len(), key, ctx)?;
            edits.dispositions.insert(key, v);
        }
        extend(fee, tree::<&str, &str>(r.sink_keys.len())?, maximum, ctx)?;
        for key in &r.sink_keys {
            pay_lookup(edits.sinks.len(), key, ctx)?;
            edits.sinks.insert(key);
        }
        extend(fee, tree::<&str, &str>(r.bindings.len())?, maximum, ctx)?;
        ctx.charge_work(r.bindings.len() as u64, 0)?;
        edits.bindings.extend(&r.bindings);
    }
    if let Some((id, substitute)) = &delta.substitute {
        extend(fee, tree::<&str, &String>(1)?, maximum, ctx)?;
        pay_lookup(edits.substitutes.len(), id, ctx)?;
        edits.substitutes.insert(id, substitute);
    }
    if let Some(work) = delta.work.as_deref() {
        extend(
            fee,
            tree::<&str, &String>(add(
                add(work.lots.len(), work.roots.len())?,
                work.imported_lot_authorities.len(),
            )?)?,
            maximum,
            ctx,
        )?;
        for (k, v) in &work.lots {
            pay_lookup(edits.lots.len(), k, ctx)?;
            edits.lots.insert(k, v);
        }
        for (k, v) in &work.imported_lot_authorities {
            pay_lookup(edits.authorities.len(), k, ctx)?;
            edits.authorities.insert(k, v);
        }
        for (k, v) in &work.roots {
            pay_lookup(edits.roots.len(), k, ctx)?;
            edits.roots.insert(k, v);
        }
    }
    if let Some(s) = delta.emergency.as_deref() {
        edits.emergency = Some(s);
    }
    let count = add(add(delta.batches.len(), delta.lines.len())?, 2)?;
    extend(
        fee,
        tree::<&String, &String>(1)?
            .checked_mul(count)
            .ok_or_else(invalid)?,
        maximum,
        ctx,
    )?;
    if let Some(row) = &delta.minimum {
        extend(
            fee,
            tree::<&str, &String>(1)?
                .checked_mul(2)
                .ok_or_else(invalid)?,
            maximum,
            ctx,
        )?;
        edits.world = Some(&row.world);
        pay_lookup(edits.minimum.len(), &row.id, ctx)?;
        edits.minimum.insert(&row.id, &row.contract);
        pay_lookup(edits.regions.len(), &row.region, ctx)?;
        edits.regions.insert(&row.region, &row.lineage);
    }
    if let Some((key, value)) = &delta.auth {
        pay_lookup(edits.authorizations.len(), key, ctx)?;
        edits.authorizations.insert(key, value);
    }
    if let Some((id, value)) = &delta.shipment {
        pay_lookup(edits.shipments.len(), "shipment", ctx)?;
        edits.shipments.insert(id, value);
    }
    for (key, value) in &delta.batches {
        pay_lookup(edits.batches.len(), key, ctx)?;
        edits.batches.insert(key, value);
    }
    for (key, value) in &delta.lines {
        pay_lookup(edits.lineages.len(), key, ctx)?;
        edits.lineages.insert(key, value);
    }
    Ok(())
}
pub(super) fn pay_recovery(
    rows: &TickRuleDebits<'_>,
    base: &Rules,
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<()> {
    let edits = &rows.recovery;
    if !edits.decisions.is_empty() {
        for key in base
            .substitution
            .decisions
            .keys()
            .map(String::as_str)
            .chain(edits.decisions.keys().copied())
        {
            ctx.charge_work(32, 32 * key.len() as u64)?;
        }
    }
    if !edits.settlements.is_empty() {
        for key in base
            .substitution
            .settlements
            .keys()
            .map(String::as_str)
            .chain(edits.settlements.keys().copied())
        {
            ctx.charge_work(32, 32 * key.len() as u64)?;
        }
    }
    if !edits.terminal_used.is_empty() {
        for key in base
            .substitution
            .terminal_used
            .keys()
            .map(String::as_str)
            .chain(edits.terminal_used.keys().copied())
        {
            ctx.charge_work(32, 32 * key.len() as u64)?;
        }
    }
    if !edits.residuals.is_empty() {
        for key in base
            .substitution
            .retained_residuals
            .keys()
            .map(String::as_str)
            .chain(edits.residuals.keys().copied())
        {
            ctx.charge_work(32, 32 * key.len() as u64)?;
        }
    }
    if !edits.domains.is_empty() {
        for key in base
            .substitution
            .conversion_domains
            .iter()
            .map(String::as_str)
            .chain(edits.domains.iter().copied())
        {
            ctx.charge_work(32, 32 * key.len() as u64)?;
        }
    }
    if !edits.receipts.is_empty() {
        for key in base
            .industrial_work
            .receipts
            .keys()
            .map(String::as_str)
            .chain(edits.receipts.keys().copied())
        {
            ctx.charge_work(32, 32 * key.len() as u64)?;
        }
    }
    if !edits.dispositions.is_empty() {
        for key in base
            .industrial_work
            .dispositions
            .keys()
            .map(String::as_str)
            .chain(edits.dispositions.keys().copied())
        {
            ctx.charge_work(32, 32 * key.len() as u64)?;
        }
    }
    if !edits.sinks.is_empty() {
        for key in base
            .industrial_work
            .sink_keys
            .iter()
            .map(String::as_str)
            .chain(edits.sinks.iter().copied())
        {
            ctx.charge_work(32, 32 * key.len() as u64)?;
        }
    }
    if !edits.manufacturing.is_empty() {
        for key in base
            .agent_orders
            .keys()
            .map(String::as_str)
            .chain(edits.manufacturing.keys().copied())
        {
            ctx.charge_work(16, 16 * key.len() as u64)?;
        }
    }
    if !edits.claims.is_empty() || !edits.locations.is_empty() {
        for id in base
            .ordinary_starter
            .claims
            .keys()
            .map(String::as_str)
            .chain(edits.claims.keys().copied())
            .chain(edits.locations.keys().copied())
            .chain(edits.sites.keys().copied())
        {
            ctx.charge_work(16, 16 * id.len() as u64)?;
        }
    }
    if !edits.substitutes.is_empty() {
        for id in base
            .substitution
            .authorities
            .keys()
            .map(String::as_str)
            .chain(edits.substitutes.keys().copied())
        {
            ctx.charge_work(16, 16 * id.len() as u64)?;
        }
    }
    if !edits.lots.is_empty() || !edits.authorities.is_empty() || !edits.roots.is_empty() {
        let work = &base.industrial_work;
        for id in work
            .lots
            .keys()
            .chain(work.imported_lot_authorities.keys())
            .chain(work.roots.keys())
            .map(String::as_str)
            .chain(edits.lots.keys().copied())
            .chain(edits.authorities.keys().copied())
            .chain(edits.roots.keys().copied())
        {
            ctx.charge_work(16, 16 * id.len() as u64)?;
        }
    }
    if edits.world.is_some() {
        let supply = edits.emergency.unwrap_or(&base.emergency_supply);
        for id in supply
            .minimum_services
            .keys()
            .chain(supply.region_lineages.keys())
            .map(String::as_str)
            .chain(edits.minimum.keys().copied())
            .chain(edits.regions.keys().copied())
        {
            ctx.charge_work(16, 16 * id.len() as u64)?;
        }
    }
    for key in base
        .supply_batches
        .keys()
        .take(if edits.batches.is_empty() {
            0
        } else {
            usize::MAX
        })
        .chain(
            base.supply_authorizations
                .keys()
                .take(if edits.authorizations.is_empty() {
                    0
                } else {
                    usize::MAX
                }),
        )
        .chain(
            base.supply_lineages
                .keys()
                .take(if edits.lineages.is_empty() {
                    0
                } else {
                    usize::MAX
                }),
        )
    {
        ctx.charge_work(8, 8 * key.len() as u64)?;
    }
    if !edits.shipments.is_empty() {
        let count = base.supply_shipments.len() as u64;
        ctx.charge_work(count.saturating_mul(8), count.saturating_mul(64))?;
    }
    Ok(())
}
