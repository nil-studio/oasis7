//! Original organization checks at alliance action admission and event publication.
use super::{
    OrganizationActivityStage, OrganizationAvailabilityRead, OrganizationCaseChange, WorldState,
    cases,
};
use crate::{
    DomainEvent,
    control_page_cbor::{ControlPageContext, ControlPageError},
    world_rules::{
        OrganizationCaseV1, OrganizationEstateDepositV1, OrganizationProtectionPhaseV1,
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

impl WorldState {
    /// Native early action rule for a canonical alliance key. The event
    /// preflight is separate: a legacy notice can block admission before it
    /// qualifies as frozen at event publication.
    pub fn organization_alliance_action_protected(&self, id: &str, dissolving: bool) -> bool {
        self.world_rules.as_ref().is_some_and(|rules| {
            (dissolving && rules.organization_continuity.registrations.contains_key(id))
                || self.organization_risk_frozen(id)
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

#[cfg(test)]
mod tests {
    use super::super::registration::tests::{
        approve, attach_estate, enable, fixture, hot_install, io, work,
    };
    use super::*;
    use oasis7_proto::memory_budget::MemoryBudget;

    #[test]
    fn action_protection_preserves_native_legacy_phase_distinction() {
        use crate::world_rules::OrganizationDispositionPhaseV1 as Disposition;
        use OrganizationProtectionPhaseV1 as Phase;

        let pool = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut quota = io();
        let mut ctx =
            ControlPageContext::new(&pool, &mut quota, work(), 1 << 19, || false).unwrap();
        let event = DomainEvent::AllianceDissolved {
            operator_agent_id: "owner".into(),
            alliance_id: "org".into(),
            reason: "end ordinary alliance".into(),
            former_members: vec!["owner".into(), "member".into()],
        };
        for (phase, disposition, action_blocked, event_blocked) in [
            (Phase::Active, Disposition::None, true, false),
            (Phase::Notice, Disposition::None, true, false),
            (Phase::Protected, Disposition::None, true, true),
            (Phase::Resolved, Disposition::Complete, false, false),
        ] {
            let mut state = fixture();
            let case = OrganizationCaseV1 {
                id: "original".into(),
                organization_id: "org".into(),
                founder_id: "owner".into(),
                members: state.alliances["org"].members.iter().cloned().collect(),
                policy_version: 1,
                revision: 2,
                phase,
                disposition,
                notified_at: (phase != Phase::Active).then_some(1),
                protected_at: matches!(phase, Phase::Protected | Phase::Resolved).then_some(2),
                grants: Default::default(),
                requests: Default::default(),
                stage_receipts: Vec::new(),
            };
            state
                .world_rules
                .get_or_insert_with(Default::default)
                .organization_cases
                .insert(case.id.clone(), case);
            let read = OrganizationAvailabilityRead::from_world(&state);
            for dissolving in [false, true] {
                assert_eq!(
                    state.organization_alliance_action_protected("org", dissolving),
                    action_blocked
                );
                assert_eq!(
                    ctx.paid_alliance_action_protected(read, "org", dissolving)
                        .unwrap(),
                    action_blocked
                );
            }
            assert!(
                !ctx.paid_alliance_action_protected(read, "another", true)
                    .unwrap()
            );
            assert_eq!(
                state.organization_alliance_event_protected(&event),
                event_blocked
            );
            assert_eq!(
                ctx.paid_alliance_membership_protected(read, &event)
                    .unwrap(),
                event_blocked
            );
        }
    }

    #[test]
    fn early_alliance_action_uses_authentic_paid_registration_before_install() {
        const LIMIT: usize = 1 << 24;
        let mut retained = fixture();
        retained.world_rules.get_or_insert_with(Default::default);
        let event = enable(&retained);
        approve(&mut retained, &event);
        let pool = MemoryBudget::new(LIMIT, 0).unwrap();
        let mut quota = io();
        let mut ctx =
            ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
        let read = OrganizationAvailabilityRead::from_world(&retained);
        assert!(!retained.organization_alliance_action_protected("org", true));
        assert!(
            !ctx.paid_alliance_action_protected(read, "org", true)
                .unwrap()
        );
        let installed = ctx
            .prepare_organization_registration(read, &event, 4, LIMIT)
            .unwrap()
            .unwrap();
        let observations = [OrganizationActivityStage::Registration(installed.change())];
        let staged = read.with_staged_activity(&observations);
        assert!(
            ctx.paid_alliance_action_protected(staged, "org", true)
                .unwrap()
        );
        assert!(
            !ctx.paid_alliance_action_protected(staged, "org", false)
                .unwrap()
        );
        assert!(
            !ctx.paid_alliance_action_protected(staged, "another", true)
                .unwrap()
        );
        assert!(!retained.organization_alliance_action_protected("org", true));
        let mut hot = retained.clone();
        hot_install(&mut hot, &event, 4);
        assert!(hot.organization_alliance_action_protected("org", true));
        assert!(!hot.organization_alliance_action_protected("org", false));

        let mut quota = io();
        let mut no_work = work();
        no_work.visits_remaining = 0;
        let mut refused =
            ControlPageContext::new(&pool, &mut quota, no_work, 1 << 20, || false).unwrap();
        assert!(
            refused
                .paid_alliance_action_protected(staged, "org", true)
                .is_err()
        );
        assert!(!retained.organization_alliance_action_protected("org", true));
    }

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
