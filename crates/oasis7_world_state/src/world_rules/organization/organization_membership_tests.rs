use super::registration_tests::{approve, attach_estate, enable, fixture, hot_install, io, work};
use super::*;
use oasis7_proto::memory_budget::MemoryBudget;

#[test]
fn paid_membership_preserves_native_reference_binding_and_latest_interval() {
    const LIMIT: usize = 1 << 23;
    let mut base = fixture();
    attach_estate(&mut base);
    let enable = enable(&base);
    approve(&mut base, &enable);
    hot_install(&mut base, &enable, 4);
    let join = DomainEvent::AllianceJoined {
        operator_agent_id: "owner".into(),
        alliance_id: "org".into(),
        member_agent_id: "external".into(),
    };
    let leave = DomainEvent::AllianceLeft {
        operator_agent_id: "owner".into(),
        alliance_id: "org".into(),
        member_agent_id: "external".into(),
    };
    let read = OrganizationAvailabilityRead::from_world(&base);
    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();

    let joined = ctx
        .prepare_organization_membership(read, &[], &join, 5, LIMIT)
        .unwrap()
        .unwrap();
    let digest = crate::util::hash_json(&join).unwrap();
    let mut expected = base
        .world_rules
        .as_ref()
        .unwrap()
        .organization_continuity
        .clone();
    expected
        .record_membership_from_event(&base, "org", "external", 5, &digest, true)
        .unwrap();
    match &joined.change().change {
        OrganizationMembershipChange::Join {
            joined,
            event_ref,
            binding,
        } => {
            assert_eq!(*joined, 5);
            assert_eq!(
                event_ref,
                &expected.membership_history["org"]["external"][0].2
            );
            assert_eq!(
                binding,
                &expected.registrations["org"].membership_controller_bindings["external"]
            );
        }
        other => panic!("unexpected native membership: {other:?}"),
    }
    let closed = ctx
        .prepare_organization_membership(read, &[&joined], &leave, 6, LIMIT)
        .unwrap()
        .unwrap();
    assert!(matches!(
        closed.change().change,
        OrganizationMembershipChange::Leave { left: 6 }
    ));
    assert!(
        ctx.prepare_organization_membership(read, &[&joined, &closed], &join, 7, LIMIT)
            .unwrap()
            .is_none()
    );
    let missing = ctx
        .prepare_organization_membership(read, &[], &leave, 6, LIMIT)
        .unwrap()
        .unwrap();
    assert!(matches!(
        missing.change().change,
        OrganizationMembershipChange::CreateHistory
    ));
    assert!(
        ctx.prepare_organization_membership(read, &[], &join, 5, 0)
            .is_err()
    );
}
