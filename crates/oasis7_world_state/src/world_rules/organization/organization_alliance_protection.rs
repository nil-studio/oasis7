//! Original organization protection checks for native alliance membership events.
use super::{
    OrganizationActivityStage, OrganizationAvailabilityRead, OrganizationCaseChange, WorldState,
    cases,
};
use crate::{
    DomainEvent,
    control_page_cbor::{ControlPageContext, ControlPageError},
    world_rules::{
        OrganizationEstateDepositV1,
        availability_work::{Failure, Meter},
        legacy_organization_risk_frozen,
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

impl WorldState {
    pub(crate) fn organization_alliance_event_protected(&self, event: &DomainEvent) -> bool {
        subject(event).is_some_and(|(id, dissolving)| {
            self.organization_risk_frozen(id)
                || dissolving
                    && self.world_rules.as_ref().is_some_and(|rules| {
                        rules.organization_continuity.registrations.contains_key(id)
                            || rules
                                .organization_estate
                                .values()
                                .any(|row| pending_deposit(row, id))
                    })
        })
    }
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
            let continuity = read.rules.map(|rules| &rules.organization_continuity);
            let has_open =
                cases::has_open_case(read, continuity, id, &mut meter).map_err(|failure| {
                    match failure {
                        Failure::Control(error) => error,
                        Failure::Rule(_) => {
                            ControlPageError::Invalid("paid alliance organization case")
                        }
                    }
                })?;
            if has_open {
                return Ok(true);
            }
            if let Some(rules) = read.rules {
                for case in rules.organization_cases.values() {
                    meter.charge(1, case.organization_id.len().min(id.len()))?;
                    if case.organization_id == id && legacy_organization_risk_frozen(case) {
                        return Ok(true);
                    }
                }
            }
            if !dissolving {
                return Ok(false);
            }
            if read.registration(id, &mut meter)?.is_some() {
                return Ok(true);
            }
            unsettled_estate(read, id, &mut meter)
        })
    }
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

#[cfg(test)]
mod tests {
    use super::super::registration::tests::{
        approve, attach_estate, enable, fixture, hot_install, io, work,
    };
    use super::*;
    use oasis7_proto::memory_budget::MemoryBudget;

    #[test]
    fn authentic_staged_estate_and_registration_protect_only_native_alliance_events() {
        let mut retained = fixture();
        attach_estate(&mut retained);
        let deposit = retained
            .world_rules
            .as_mut()
            .unwrap()
            .organization_estate
            .remove("first")
            .unwrap();
        retained
            .world_rules
            .as_mut()
            .unwrap()
            .organization_estate
            .clear();
        let dissolving = DomainEvent::AllianceDissolved {
            operator_agent_id: "owner".into(),
            alliance_id: "org".into(),
            reason: "original dissolution".into(),
            former_members: vec!["owner".into(), "member".into()],
        };
        let joining = DomainEvent::AllianceJoined {
            operator_agent_id: "owner".into(),
            alliance_id: "org".into(),
            member_agent_id: "external".into(),
        };
        assert!(!retained.organization_alliance_event_protected(&dissolving));
        let activity = [OrganizationActivityStage::EstateDepositSource {
            key: "first",
            row: &deposit,
        }];
        let pool = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut quota = io();
        let mut ctx =
            ControlPageContext::new(&pool, &mut quota, work(), 1 << 19, || false).unwrap();
        let read =
            OrganizationAvailabilityRead::from_world(&retained).with_staged_activity(&activity);
        assert!(
            ctx.paid_alliance_membership_protected(read, &dissolving)
                .unwrap()
        );
        assert!(
            !ctx.paid_alliance_membership_protected(read, &joining)
                .unwrap()
        );

        attach_estate(&mut retained);
        let event = enable(&retained);
        approve(&mut retained, &event);
        hot_install(&mut retained, &event, 4);
        retained
            .world_rules
            .as_mut()
            .unwrap()
            .organization_estate
            .clear();
        let read = OrganizationAvailabilityRead::from_world(&retained);
        assert_eq!(
            ctx.paid_alliance_membership_protected(read, &dissolving)
                .unwrap(),
            retained.organization_alliance_event_protected(&dissolving),
        );
        assert!(retained.organization_alliance_event_protected(&dissolving));
    }
}
