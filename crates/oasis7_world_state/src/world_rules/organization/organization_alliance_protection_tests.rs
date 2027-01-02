use super::registration_tests::{approve, attach_estate, enable, fixture, hot_install, io, work};
use super::*;
use oasis7_proto::memory_budget::MemoryBudget;

#[test]
fn action_protection_preserves_native_legacy_phase_distinction() {
    use crate::world_rules::OrganizationDispositionPhaseV1 as Disposition;
    use OrganizationProtectionPhaseV1 as Phase;

    let pool = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 19, || false).unwrap();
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
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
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
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 19, || false).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&retained).with_staged_activity(&activity);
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
