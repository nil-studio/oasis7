//! Field-level candidate tests; these do not confer FIFO/Rule qualification.
use super::*;
use crate::world::paged_actions::tests::{no_stop, quota, work};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::control_page_cbor::ControlPageError;

#[test]
fn native_registration_map_requires_mailbox_evidence_before_preparing_paid_cells() {
    let base = World::new();
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let pos = GeoPos::new(1, 2, 3);
    let mut rows = AgentRows::new(&base);
    let previous = MapAllocations::default();
    let mut initial_quota = quota();
    let mut ctx =
        ControlPageContext::new(&memory, &mut initial_quota, work(), 1_000_000, no_stop).unwrap();
    assert!(
        AgentRows::new(&base)
            .prepare_registration_map(&previous, &mut ctx)
            .unwrap()
            .registrations
            .is_none()
    );
    rows.contribute_registration("new", pos, 1, 1 << 20, &mut ctx)
        .unwrap();
    assert!(matches!(
        rows.prepare_registration_map(&previous, &mut ctx),
        Err(PagedActionError::Invalid("registration mailbox source"))
    ));
    drop(ctx);
    assert_eq!(memory.used(), 0);

    let mut second_quota = quota();
    let mut ctx =
        ControlPageContext::new(&memory, &mut second_quota, work(), 1_000_000, no_stop).unwrap();
    let mut rows = AgentRows::new(&base);
    rows.contribute_registration("new", pos, 1, 1 << 20, &mut ctx)
        .unwrap();
    rows.route_mailbox_data(
        &crate::DomainEvent::AgentRegistered {
            registration_contract_version: 1,
            agent_id: "new".into(),
            pos,
        },
        1 << 20,
        &mut ctx,
    )
    .unwrap();
    let prepared = rows.prepare_registration_map(&previous, &mut ctx).unwrap();
    let (key, cell) = prepared.registrations.as_ref().unwrap().proposal();
    assert_eq!(key, "new");
    assert_eq!(cell.state.pos, pos);
    assert!(base.state.agents.is_empty());
    drop(ctx);
    drop(prepared);
    assert_eq!(memory.used(), 0);
}

#[test]
fn registration_and_movement_read_latest_fields_and_reregistration_resets_move() {
    let base = World::new();
    let before = serde_cbor::to_vec(&base.state).unwrap();
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let mut quota = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, no_stop).unwrap();
    let mut rows = AgentRows::new(&base);
    let first = GeoPos::new(1, 2, 3);
    let second = GeoPos::new(4, 5, 6);
    let replacement = GeoPos::new(7, 8, 9);
    assert!(rows.read("new", &mut ctx).unwrap().is_none());
    rows.contribute_registration("new", first, 9, 1 << 20, &mut ctx)
        .unwrap();
    let registered_event = crate::DomainEvent::AgentRegistered {
        agent_id: "new".into(),
        pos: first,
        registration_contract_version: 0,
    };
    assert!(
        rows.try_registered_mailbox_append(&registered_event, 1 << 20, &mut ctx)
            .unwrap()
    );
    let current = rows.read("new", &mut ctx).unwrap().unwrap();
    assert_eq!(current.position(), first);
    assert_eq!(current.last_active(), 9);
    assert_eq!(
        current.mailbox().get(0, &mut ctx).unwrap(),
        Some(&registered_event)
    );
    assert_eq!(
        rows.plan_movement("new", second, &[], &mut ctx).unwrap(),
        MovementPlan::Move {
            from: first,
            to: second
        }
    );
    rows.contribute_move("new", second, 9, &mut ctx).unwrap();
    assert_eq!(
        rows.read("new", &mut ctx).unwrap().unwrap().position(),
        second
    );
    rows.contribute_registration("new", replacement, 9, 1 << 20, &mut ctx)
        .unwrap();
    assert!(
        rows.read("new", &mut ctx)
            .unwrap()
            .unwrap()
            .mailbox()
            .len(&mut ctx)
            .unwrap()
            == 0
    );
    assert_eq!(
        rows.read("new", &mut ctx).unwrap().unwrap().position(),
        replacement
    );
    assert_eq!(
        rows.plan_movement("new", first, &[], &mut ctx).unwrap(),
        MovementPlan::Move {
            from: replacement,
            to: first
        }
    );
    assert_eq!(serde_cbor::to_vec(&base.state).unwrap(), before);
    drop(ctx);
    assert!(
        memory.used() > 0,
        "latest cells/keys lost their reservations"
    );
    drop(rows);
    assert_eq!(memory.used(), 0);
}

#[test]
fn registration_replaces_an_existing_base_cell_without_cloning_or_mutating_it() {
    let mut base = World::new();
    let mut original = AgentCell::new(
        crate::agent_state::AgentState::new("same", GeoPos::new(1, 2, 3)),
        2,
    );
    original
        .state
        .resources
        .set(
            oasis7_agent_api::world_action::ResourceKind::Electricity,
            77,
        )
        .unwrap();
    base.state.agents.insert("same".into(), original);
    let before = serde_cbor::to_vec(&base.state).unwrap();
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let mut quota = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, no_stop).unwrap();
    let mut rows = AgentRows::new(&base);
    rows.contribute_move("same", GeoPos::new(4, 5, 6), 9, &mut ctx)
        .unwrap();
    let replacement = GeoPos::new(7, 8, 9);
    rows.contribute_registration("same", replacement, 9, 1 << 20, &mut ctx)
        .unwrap();
    let current = rows.read("same", &mut ctx).unwrap().unwrap();
    assert_eq!(current.position(), replacement);
    assert_eq!(current.last_active(), 9);
    assert_eq!(
        current
            .cell
            .state
            .resources
            .get(oasis7_agent_api::world_action::ResourceKind::Electricity),
        0
    );
    assert_eq!(serde_cbor::to_vec(&base.state).unwrap(), before);
    drop(rows);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn registration_allocation_failure_poison_prevents_reading_an_earlier_candidate() {
    let base = World::new();
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let mut quota = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, no_stop).unwrap();
    let mut rows = AgentRows::new(&base);
    rows.contribute_registration("first", GeoPos::new(1, 2, 3), 9, 1 << 20, &mut ctx)
        .unwrap();
    let error = rows
        .contribute_registration("second", GeoPos::new(4, 5, 6), 9, 1, &mut ctx)
        .expect_err("undersized destination budget accepted");
    assert!(
        matches!(
            error,
            PagedActionError::Page(ControlPageError::Value(
                oasis7_formal_protocol::incremental_value::ValueTreeError::ResourceLimited(_)
            ))
        ),
        "{error:?}"
    );
    assert!(ctx.is_poisoned());
    assert!(rows.read("first", &mut ctx).is_err());
    drop(rows);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn shared_recipient_route_matches_native_fifo_for_distinct_equal_and_missing_actors() {
    let mut base = World::new();
    for id in ["a", "b"] {
        base.state.agents.insert(
            id.into(),
            AgentCell::new(
                crate::agent_state::AgentState::new(id, GeoPos::new(0, 0, 0)),
                0,
            ),
        );
    }
    let mut hot = base.clone();
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, no_stop).unwrap();
    let mut rows = AgentRows::new(&base);
    for (from, to) in [("a", "b"), ("a", "a"), ("absent", "b")] {
        for grant in [true, false] {
            let event = if grant {
                crate::DomainEvent::DataAccessGranted {
                    owner_agent_id: from.into(),
                    grantee_agent_id: to.into(),
                }
            } else {
                crate::DomainEvent::DataAccessRevoked {
                    owner_agent_id: from.into(),
                    grantee_agent_id: to.into(),
                }
            };
            hot.state.route_domain_event(&event);
            rows.route_mailbox_data(&event, 1 << 20, &mut ctx).unwrap();
        }
    }
    for id in ["a", "b"] {
        let read = rows.read(id, &mut ctx).unwrap().unwrap();
        let mut cursor = read.mailbox().cursor();
        let mut expected = hot.state.agents[id].mailbox.iter();
        loop {
            let actual = cursor.next(&mut ctx).unwrap();
            let original = expected.next();
            assert_eq!(actual, original);
            if original.is_none() {
                break;
            }
        }
    }
    assert!(
        base.state
            .agents
            .values()
            .all(|cell| cell.mailbox.is_empty())
    );
    drop(ctx);
    drop(rows);
    assert_eq!(memory.used(), 0);
}

#[test]
fn reregistration_prepays_pending_domain_graph_destruction_before_removing_delta() {
    let base = World::new();
    let pos = GeoPos::new(0, 0, 0);
    let memory = MemoryBudget::new(32 << 20, 0).unwrap();
    let mut io = quota();
    let mut staging =
        ControlPageContext::new(&memory, &mut io, work(), 1_000_000, no_stop).unwrap();
    let mut rows = AgentRows::new(&base);
    rows.contribute_registration("new", pos, 1, 1 << 20, &mut staging)
        .unwrap();
    let event = crate::DomainEvent::AgentRegistered {
        agent_id: "new".into(),
        pos,
        registration_contract_version: 0,
    };
    for _ in 0..256 {
        rows.append_mailbox_data("new", &event, 1 << 20, &mut staging)
            .unwrap();
    }
    drop(staging);
    let before = memory.used();
    let mut bounded = work();
    bounded.visits_remaining = 512;
    let mut ctx = ControlPageContext::new(&memory, &mut io, bounded, 1_000_000, no_stop).unwrap();
    let result = rows.contribute_registration("new", GeoPos::new(1, 2, 3), 2, 1 << 20, &mut ctx);
    assert!(matches!(
        result,
        Err(PagedActionError::Page(ControlPageError::Value(
            oasis7_formal_protocol::incremental_value::ValueTreeError::ResourceLimited(
                "control consumer visits"
            )
        )))
    ));
    assert!(ctx.is_poisoned());
    assert_eq!(
        rows.mailboxes["new"].value.len(),
        256,
        "failed admission removed pending source"
    );
    assert_eq!(
        rows.registered["new"].value.cell().state.pos,
        pos,
        "failed admission replaced source cell"
    );
    drop(ctx);
    assert_eq!(memory.used(), before);
    drop(rows);
    assert_eq!(memory.used(), 0);
}

#[test]
fn ordinary_registration_cannot_inherit_manufactured_mailbox_exemption() {
    let base = World::new();
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, no_stop).unwrap();
    let mut rows = AgentRows::new(&base);
    let pos = GeoPos::new(1, 2, 3);
    rows.manufactured("new", pos, 1, 1 << 20, &mut ctx).unwrap();
    rows.contribute_registration("new", pos, 1, 1 << 20, &mut ctx)
        .unwrap();
    assert!(matches!(
        rows.prepare_registration_map(&MapAllocations::default(), &mut ctx),
        Err(PagedActionError::Invalid("registration mailbox source"))
    ));
    drop(ctx);
    assert_eq!(memory.used(), 0);
}
