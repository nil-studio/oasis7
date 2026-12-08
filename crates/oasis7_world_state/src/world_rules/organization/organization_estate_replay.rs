//! Shared organization disposition and custody return over authoritative staged facts.
use super::*;
use crate::world_rules::availability_work::allocation_limit;
use oasis7_proto::memory_budget::requested_btree_bytes;
use registration::check_approval;
use remedy_facts::asset;
use successor_facts::{organization_scope_blocked, pending_remedy, quarantined, staged_amount};

type Result<T> = availability_work::Result<T>;
type MaterialLedgers = BTreeMap<MaterialLedgerId, BTreeMap<String, i64>>;

fn appointing_authority(
    facts: CaseFacts<'_>,
    registration: &OrganizationRegistrationV1,
    actor: &str,
    meter: &mut Meter<'_>,
) -> Result<bool> {
    meter.lookup(registration.appointment_authorities.len(), actor.len())?;
    Ok(registration.appointment_authorities.contains(actor)
        && facts.controller(registration, actor, meter)?)
}

pub(super) fn advance(
    facts: CaseFacts<'_>,
    request: CaseRequest<'_>,
    meter: &mut Meter<'_>,
    funding: &mut Funding,
) -> Result<OrganizationCaseChange> {
    use OrganizationDispositionStageV1 as Stage;
    let Command::AdvanceDisposition {
        case_id,
        expected_revision,
        governance_proposal_key,
    } = request.subject()
    else {
        unreachable!("disposition case command");
    };
    let case = reducer::checked_case(facts, case_id, *expected_revision, meter)?;
    let registration = reducer::registration_for_case(facts, case, meter)?;
    let clock = facts
        .clock(registration, &case.row.organization_id, request.now, meter)?
        .0;
    if !matches!(
        case.phase,
        OrganizationContinuityPhaseV1::Protected | OrganizationContinuityPhaseV1::Disposition
    ) || !appointing_authority(facts, registration, request.actor, meter)?
        || pending_remedy(case_id, case, &case.row.manifest_asset_refs, false, meter)?
        || clock < case.protection_ends_at_clock.unwrap_or(u64::MAX)
    {
        return Err(invalid("organization_disposition_gate_closed").into());
    }
    check_approval(
        facts.read,
        request.actor,
        request.command,
        governance_proposal_key,
        meter,
    )?;

    let (stage, started_at_clock) = match case.disposition_stage {
        Stage::None => (Stage::Frozen, Some(clock)),
        Stage::Frozen => (Stage::ExistingContracts, None),
        Stage::ExistingContracts => {
            return Err(invalid("organization_contract_inventory_adapter_unavailable").into());
        }
        Stage::CustodyReturn => {
            for key in &case.row.manifest_asset_refs {
                meter.charge(1, key.len())?;
                if asset(facts, key, meter)?.is_some_and(|row| row.held_in_trust && !row.disposed) {
                    return Err(invalid("organization_custody_returns_pending").into());
                }
            }
            (Stage::ClaimsAndCosts, None)
        }
        Stage::ClaimsAndCosts => {
            return Err(invalid("organization_liability_adapter_unavailable").into());
        }
        Stage::BusinessTransfer => {
            return Err(invalid("organization_business_transfer_adapter_unavailable").into());
        }
        Stage::Residual => {
            return Err(invalid("organization_liability_clearance_unavailable").into());
        }
        Stage::Complete => return Err(invalid("organization_disposition_already_complete").into()),
    };
    funding.add(meter, request.key.len())?;
    Ok(OrganizationCaseChange::Disposition(
        OrganizationDispositionChange {
            stage,
            started_at_clock,
            revision: case.revision.saturating_add(1),
            stage_receipt: request.key.to_owned(),
        },
    ))
}

fn staged_effect_consumed(
    read: OrganizationAvailabilityRead<'_>,
    effect: &str,
    meter: &mut Meter<'_>,
) -> Result<bool> {
    for stage in read.activity {
        meter.charge(1, effect.len())?;
        if let OrganizationActivityStage::Case(delta) = stage
            && let OrganizationCaseChange::Custody(change) = &delta.change
            && change.consumed_effect == effect
        {
            return Ok(true);
        }
    }
    for delta in read.staged_registrations(meter)? {
        meter.charge(1, 0)?;
        if let OrganizationRegistrationChange::Enable { effects, .. } = &delta.change {
            for (key, _) in effects {
                meter.charge(1, effect.len())?;
                if key == effect {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

fn effect_consumed(facts: CaseFacts<'_>, effect: &str, meter: &mut Meter<'_>) -> Result<bool> {
    if let Some(continuity) = facts.continuity {
        meter.lookup(continuity.consumed_effects.len(), effect.len())?;
        if continuity.consumed_effects.contains_key(effect) {
            return Ok(true);
        }
    }
    staged_effect_consumed(facts.read, effect, meter)
}

fn deposit_exists(
    read: OrganizationAvailabilityRead<'_>,
    key: &str,
    meter: &mut Meter<'_>,
) -> Result<bool> {
    if let Some(rules) = read.rules {
        meter.lookup(rules.organization_estate.len(), key.len())?;
        if rules.organization_estate.contains_key(key) {
            return Ok(true);
        }
    }
    for stage in read.activity {
        meter.charge(1, key.len())?;
        if matches!(stage, OrganizationActivityStage::Deposit(delta) if delta.asset_key == key) {
            return Ok(true);
        }
        if let OrganizationActivityStage::EstateDeposit { key: earlier }
        | OrganizationActivityStage::EstateDepositSource { key: earlier, .. } = stage
            && *earlier == key
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn estate_scope_blocked(
    facts: CaseFacts<'_>,
    case: CaseView<'_>,
    case_key: &str,
    asset_ref: &str,
    meter: &mut Meter<'_>,
) -> Result<bool> {
    let scratch = requested_btree_bytes::<String, ()>(1).ok_or_else(allocation_limit)?;
    let _fee = meter.reserve(checked_sum(&[scratch, asset_ref.len()])?)?;
    meter.charge(1, asset_ref.len())?;
    let scope = BTreeSet::from([asset_ref.to_owned()]);
    Ok(quarantined(case_key, case, &scope, false, meter)?
        || pending_remedy(case_key, case, &scope, false, meter)?
        || organization_scope_blocked(
            facts,
            &case.row.organization_id,
            &scope,
            quarantined,
            meter,
        )?
        || organization_scope_blocked(
            facts,
            &case.row.organization_id,
            &scope,
            pending_remedy,
            meter,
        )?)
}

struct CustodyAuthority<'a> {
    case_key: &'a str,
    asset_key: &'a str,
    actor: &'a str,
    clock: u64,
}

fn may_return_custody(
    facts: CaseFacts<'_>,
    registration: &OrganizationRegistrationV1,
    case: CaseView<'_>,
    authority: CustodyAuthority<'_>,
    meter: &mut Meter<'_>,
) -> Result<bool> {
    let CustodyAuthority {
        case_key,
        asset_key,
        actor,
        clock,
    } = authority;
    let at_custody = case.phase == OrganizationContinuityPhaseV1::Disposition
        && case.disposition_stage == OrganizationDispositionStageV1::CustodyReturn;
    let appointment = appointing_authority(facts, registration, actor, meter)? && at_custody;
    let scoped = case.any_handoff_scope(case_key, meter, |key, meter| {
        meter.charge(1, asset_key.len())?;
        Ok(key == asset_key)
    })?;
    meter.charge(1, actor.len())?;
    let mut delegated = false;
    if case.handoff_candidate_id == Some(actor)
        && scoped
        && case
            .handoff_expires_at_clock
            .is_some_and(|expires| clock < expires)
        && let Some(candidate) = case.candidate(case_key, actor, meter)?
        && case.candidate_appointed(case_key, actor, candidate, meter)?
    {
        delegated = handoff::still_qualified(
            facts,
            registration,
            case,
            candidate,
            case.notified_at_clock.unwrap_or(clock),
            meter,
        )? && (case.phase == OrganizationContinuityPhaseV1::Protected || at_custody);
    }
    // A retained scope prevents appointment authority from bypassing delegation.
    Ok(delegated || (!scoped && appointment))
}

fn balance_after_credit(
    facts: CaseFacts<'_>,
    asset: &OrganizationManifestAssetV1,
    ledgers: Option<&MaterialLedgers>,
    meter: &mut Meter<'_>,
) -> Result<i64> {
    let _fee = meter.reserve(asset.contributor_id.len())?;
    meter.charge(1, asset.contributor_id.len())?;
    let id = MaterialLedgerId::agent(asset.contributor_id.as_str());
    let balance = if let Some((_, amount)) = staged_amount(
        facts.read,
        &id,
        &asset.contributor_id,
        &asset.material,
        meter,
    )? {
        amount
    } else {
        let mut values = None;
        if let Some(ledgers) = ledgers {
            meter.lookup(ledgers.len(), asset.contributor_id.len())?;
            values = ledgers.get(&id);
        }
        if values.is_none() {
            let retained = &facts.read.world.material_ledgers;
            meter.lookup(retained.len(), asset.contributor_id.len())?;
            values = retained.get(&id);
        }
        if let Some(values) = values {
            meter.lookup(values.len(), asset.material.len())?;
            values.get(&asset.material).copied().unwrap_or_default()
        } else {
            0
        }
    };
    Ok(balance
        .checked_add(asset.amount)
        .ok_or_else(|| invalid("organization_material_overflow"))?)
}

pub(super) fn settle(
    facts: CaseFacts<'_>,
    request: CaseRequest<'_>,
    ledgers: Option<&MaterialLedgers>,
    meter: &mut Meter<'_>,
    funding: &mut Funding,
) -> Result<OrganizationCaseChange> {
    let Command::SettleEstateAsset {
        case_id,
        expected_revision,
        asset_ref,
        expected_asset_version,
        operation,
        amount,
        allocations,
        effect_ref,
        governance_proposal_key,
    } = request.subject()
    else {
        unreachable!("custody case command");
    };
    let case = reducer::checked_case(facts, case_id, *expected_revision, meter)?;
    let registration = reducer::registration_for_case(facts, case, meter)?;
    let clock = facts
        .clock(registration, &case.row.organization_id, request.now, meter)?
        .0;
    let row =
        asset(facts, asset_ref, meter)?.ok_or_else(|| invalid("organization_asset_missing"))?;
    meter.lookup(case.row.manifest_asset_refs.len(), asset_ref.len())?;
    meter.charge(
        1,
        checked_sum(&[row.organization_id.len(), request.key.len()])?,
    )?;
    if !case.row.manifest_asset_refs.contains(asset_ref)
        || row.organization_id != case.row.organization_id
        || row.disposed
        || row.version != *expected_asset_version
        || *amount <= 0
        || *amount != row.amount
        || effect_ref != request.key
        || effect_consumed(facts, effect_ref, meter)?
        || estate_scope_blocked(facts, case, case_id, asset_ref, meter)?
        || clock < case.protection_ends_at_clock.unwrap_or(u64::MAX)
    {
        return Err(invalid("organization_asset_effect_gate_closed").into());
    }
    if *operation == EstateOperation::ReturnCustody {
        let authorized = may_return_custody(
            facts,
            registration,
            case,
            CustodyAuthority {
                case_key: case_id,
                asset_key: asset_ref,
                actor: request.actor,
                clock,
            },
            meter,
        )?;
        if !row.held_in_trust || !authorized {
            return Err(invalid("organization_custody_return_authority_or_stage_invalid").into());
        }
    }
    check_approval(
        facts.read,
        request.actor,
        request.command,
        governance_proposal_key,
        meter,
    )?;
    match operation {
        EstateOperation::ReturnCustody if row.held_in_trust => {
            meter.lookup(allocations.len(), row.contributor_id.len())?;
            if allocations.len() != 1 || allocations.get(&row.contributor_id) != Some(amount) {
                return Err(invalid("organization_custody_return_allocation_invalid").into());
            }
        }
        EstateOperation::PaySecuredClaim
        | EstateOperation::PayApprovedPreservationCost
        | EstateOperation::PayOrdinaryClaim => {
            return Err(invalid("organization_liability_source_adapter_unavailable").into());
        }
        EstateOperation::TransferBusiness => {
            return Err(invalid("organization_business_transfer_adapter_unavailable").into());
        }
        EstateOperation::DistributeResidual => {
            return Err(invalid("organization_liability_clearance_unavailable").into());
        }
        EstateOperation::ReturnCustody => {
            return Err(invalid("organization_asset_not_held_in_custody").into());
        }
    }
    let balance = balance_after_credit(facts, row, ledgers, meter)?;
    let update_deposit = deposit_exists(facts.read, asset_ref, meter)?;
    funding.add(
        meter,
        checked_sum(&[
            size_of::<OrganizationCustodyChange>(),
            asset_ref.len(),
            row.asset_ref.len(),
            row.source_receipt.len(),
            row.organization_id.len(),
            row.contributor_id.len(),
            row.material.len(),
            row.contributor_id.len(),
            row.material.len(),
            effect_ref.len(),
            request.key.len(),
            request.key.len(),
        ])?,
    )?;
    let asset = OrganizationManifestAssetV1 {
        asset_ref: row.asset_ref.clone(),
        source_receipt: row.source_receipt.clone(),
        organization_id: row.organization_id.clone(),
        contributor_id: row.contributor_id.clone(),
        material: row.material.clone(),
        amount: row.amount,
        held_in_trust: row.held_in_trust,
        version: row.version.saturating_add(1),
        disposed: true,
        effect_receipt: Some(request.key.to_owned()),
    };
    Ok(OrganizationCaseChange::Custody(Box::new(
        OrganizationCustodyChange {
            asset_key: asset_ref.clone(),
            asset,
            update_deposit,
            credit: OrganizationCustodyCredit {
                ledger: MaterialLedgerId::agent(row.contributor_id.as_str()),
                material: row.material.clone(),
                balance,
            },
            consumed_effect: effect_ref.clone(),
            revision: case.revision.saturating_add(1),
            stage_receipt: request.key.to_owned(),
        },
    )))
}
