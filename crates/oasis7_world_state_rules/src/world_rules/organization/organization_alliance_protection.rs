//! Original organization checks at alliance action admission and event publication.
use super::{
    OrganizationActivityStage, OrganizationAvailabilityRead, OrganizationCaseChange, cases,
};
use crate::{
    DomainEvent,
    control_page_cbor::{ControlPageContext, ControlPageError},
    world_rules::{
        OrganizationCaseV1, OrganizationEstateDepositV1, OrganizationProtectionPhaseV1,
        WorldRulesStateV1,
        availability_work::{Failure, Meter},
        legacy_organization_risk_frozen, organization_risk_frozen_in_rules,
    },
};

fn subject(event: &DomainEvent) -> Option<(&str, bool)> {
    match event {
        DomainEvent::AllianceJoined { alliance_id, .. }
        | DomainEvent::AllianceLeft { alliance_id, .. } => Some((alliance_id, false)),
        DomainEvent::AllianceDissolved { alliance_id, .. } => Some((alliance_id, true)),
        _ => None,
    }
}

fn pending_deposit(row: &OrganizationEstateDepositV1, id: &str) -> bool {
    row.organization_id == id && !row.disposed
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum ProtectionPoint {
    Action,
    Event,
}

fn legacy_case_blocks(case: &OrganizationCaseV1, point: ProtectionPoint) -> bool {
    match point {
        ProtectionPoint::Action => case.phase != OrganizationProtectionPhaseV1::Resolved,
        ProtectionPoint::Event => legacy_organization_risk_frozen(case),
    }
}

#[doc(hidden)]
pub fn organization_alliance_action_protected_in_rules(
    rules: Option<&WorldRulesStateV1>,
    id: &str,
    dissolving: bool,
) -> bool {
    rules.is_some_and(|rules| {
        (dissolving && rules.organization_continuity.registrations.contains_key(id))
            || organization_risk_frozen_in_rules(Some(rules), id)
            || rules.organization_cases.values().any(|case| {
                case.organization_id == id && legacy_case_blocks(case, ProtectionPoint::Action)
            })
            || dissolving
                && rules
                    .organization_estate
                    .values()
                    .any(|row| pending_deposit(row, id))
    })
}

#[doc(hidden)]
pub fn organization_alliance_event_protected_in_rules(
    rules: Option<&WorldRulesStateV1>,
    event: &DomainEvent,
) -> bool {
    subject(event).is_some_and(|(id, dissolving)| {
        organization_risk_frozen_in_rules(rules, id)
            || dissolving
                && rules.is_some_and(|rules| {
                    rules.organization_continuity.registrations.contains_key(id)
                        || rules
                            .organization_estate
                            .values()
                            .any(|row| pending_deposit(row, id))
                })
    })
}

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Read the accepted organization and estate prefix before appending an alliance event.
    pub fn paid_alliance_membership_protected(
        &mut self,
        read: OrganizationAvailabilityRead<'_>,
        event: &DomainEvent,
    ) -> Result<bool, ControlPageError> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, 0)?;
            let Some((id, dissolving)) = subject(event) else {
                return Ok(false);
            };
            let mut work = |visits, bytes| ctx.charge_work(visits, bytes);
            let mut meter = Meter {
                work: &mut work,
                memory: None,
            };
            paid_protection(read, id, dissolving, ProtectionPoint::Event, &mut meter)
        })
    }

    /// Evaluate only the original early business guard against a canonical
    /// key and the admitted same-Tick organization prefix, before computing
    /// the membership outcome. This is not authorization or event admission.
    // dark: #8600
    pub fn paid_alliance_action_protected(
        &mut self,
        read: OrganizationAvailabilityRead<'_>,
        id: &str,
        dissolving: bool,
    ) -> Result<bool, ControlPageError> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, 0)?;
            let mut work = |visits, bytes| ctx.charge_work(visits, bytes);
            let mut meter = Meter {
                work: &mut work,
                memory: None,
            };
            paid_protection(read, id, dissolving, ProtectionPoint::Action, &mut meter)
        })
    }
}

fn paid_protection(
    read: OrganizationAvailabilityRead<'_>,
    id: &str,
    dissolving: bool,
    point: ProtectionPoint,
    meter: &mut Meter<'_>,
) -> Result<bool, ControlPageError> {
    // Keep registration-first in the action guard and the original #8851
    // event-preflight work order. The event never reuses the broader policy.
    if dissolving && point == ProtectionPoint::Action && read.registration(id, meter)?.is_some() {
        return Ok(true);
    }
    let continuity = read.rules.map(|rules| &rules.organization_continuity);
    let has_open =
        cases::has_open_case(read, continuity, id, meter).map_err(|failure| match failure {
            Failure::Control(error) => error,
            Failure::Rule(_) => ControlPageError::Invalid("paid alliance organization case"),
        })?;
    if has_open {
        return Ok(true);
    }
    if let Some(rules) = read.rules {
        for case in rules.organization_cases.values() {
            meter.charge(1, case.organization_id.len().min(id.len()))?;
            if case.organization_id == id && legacy_case_blocks(case, point) {
                return Ok(true);
            }
        }
    }
    if !dissolving {
        return Ok(false);
    }
    if point == ProtectionPoint::Event && read.registration(id, meter)?.is_some() {
        return Ok(true);
    }
    unsettled_estate(read, id, meter)
}

fn unsettled_estate(
    read: OrganizationAvailabilityRead<'_>,
    id: &str,
    meter: &mut Meter<'_>,
) -> Result<bool, ControlPageError> {
    if let Some(rules) = read.rules {
        for (key, row) in &rules.organization_estate {
            meter.charge(1, row.organization_id.len().min(id.len()))?;
            if pending_deposit(row, id)
                && effective_deposit(read, key, Some(row), meter)?
                    .is_some_and(|row| pending_deposit(row, id))
            {
                return Ok(true);
            }
        }
    }
    for stage in read.activity {
        meter.charge(1, 0)?;
        if let Some((key, row)) = deposit_source(stage) {
            meter.charge(1, row.organization_id.len().min(id.len()))?;
            if pending_deposit(row, id)
                && effective_deposit(read, key, None, meter)?
                    .is_some_and(|row| pending_deposit(row, id))
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn deposit_source<'a>(
    stage: &OrganizationActivityStage<'a>,
) -> Option<(&'a str, &'a OrganizationEstateDepositV1)> {
    match stage {
        OrganizationActivityStage::Deposit(row) => {
            let row = *row;
            Some((&row.asset_key, &row.deposit))
        }
        OrganizationActivityStage::EstateDepositSource { key, row } => Some((*key, *row)),
        _ => None,
    }
}

fn effective_deposit<'a>(
    read: OrganizationAvailabilityRead<'a>,
    key: &str,
    base: Option<&'a OrganizationEstateDepositV1>,
    meter: &mut Meter<'_>,
) -> Result<Option<&'a OrganizationEstateDepositV1>, ControlPageError> {
    for stage in read.activity.iter().rev() {
        meter.charge(1, 0)?;
        if let Some((outer_key, row)) = deposit_source(stage) {
            meter.charge(1, key.len().min(outer_key.len()))?;
            if outer_key == key {
                return Ok(Some(row));
            }
        } else if let OrganizationActivityStage::Case(row) = stage
            && let OrganizationCaseChange::Custody(change) = &row.change
            && change.update_deposit
        {
            meter.charge(1, key.len().min(change.asset_key.len()))?;
            if change.asset_key == key {
                return Ok(None);
            }
        }
    }
    Ok(base)
}
