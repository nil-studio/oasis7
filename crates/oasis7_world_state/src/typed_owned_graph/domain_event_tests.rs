use super::*;
use crate::{events::CausedBy, world_event::WorldEventBody};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_formal_protocol::incremental_value::{ValueIoBudget, ValueTreeError};
use oasis7_proto::memory_budget::MemoryBudget;

fn quota() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 100_000,
        read_bytes_remaining: 1 << 20,
        write_bytes_remaining: 1 << 20,
    }
}

fn work(max_depth: usize) -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 100_000,
        bytes_remaining: 1 << 20,
        max_depth,
        max_map_keys: 1024,
        max_key_bytes: 1 << 16,
    }
}

fn moved_parts<'a>(agent_id: &'a str, from: &'a GeoPos, to: &'a GeoPos) -> DomainEventParts<'a> {
    DomainEventParts::AgentMoved { agent_id, from, to }
}

#[test]
fn action_rejected_rule_notes_build_from_borrowed_texts() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(64), 100_000, || false).unwrap();
    let notes = vec!["missing_capability".to_owned(), "policy_denied".to_owned()];
    let body = ctx
        .construct_tick_domain_event_body(
            DomainEventParts::ActionRejected {
                action_id: 41,
                reason: RejectReasonParts::RuleDenied {
                    notes: TickTextList::Strings(&notes),
                },
            },
            1 << 19,
        )
        .unwrap();

    let crate::events::DomainEvent::ActionRejected { action_id, reason } = body.value() else {
        panic!("constructed ActionRejected domain event");
    };
    assert_eq!(*action_id, 41);
    assert_eq!(
        reason,
        &oasis7_agent_api::world_quote::RejectReason::RuleDenied {
            notes: vec!["missing_capability".to_owned(), "policy_denied".to_owned()],
        }
    );
    assert!(body.fee.uses_budget(&memory));
    drop(body);
    assert_eq!(memory.used(), 1024);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn action_rejected_can_borrow_an_already_owned_reason() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(64), 100_000, || false).unwrap();
    let source = oasis7_agent_api::world_quote::RejectReason::AgentsNotCoLocated {
        agent_id: "worker-a".into(),
        other_agent_id: "worker-b".into(),
    };
    let body = ctx
        .construct_tick_domain_event_body(
            DomainEventParts::ActionRejected {
                action_id: 42,
                reason: RejectReasonParts::borrow_fields(&source),
            },
            1 << 19,
        )
        .unwrap();

    let crate::events::DomainEvent::ActionRejected { action_id, reason } = body.value() else {
        panic!("constructed ActionRejected domain event");
    };
    assert_eq!(*action_id, 42);
    assert_eq!(reason, &source);
    assert!(body.fee.uses_budget(&memory));
    drop(body);
    assert_eq!(memory.used(), 1024);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

fn body_bytes(agent_id: &str) -> usize {
    size_of::<DomainEvent>() + agent_id.len()
}

fn header_bytes() -> usize {
    size_of::<WorldEvent>() - size_of::<DomainEvent>()
}

#[test]
fn domain_body_wraps_once_into_the_same_funded_world_event() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(64), 100_000, || false).unwrap();
    let baseline = memory.used();
    let agent_id = "paid-agent-界";
    let from = GeoPos::new(1, 2, 3);
    let to = GeoPos::new(4, 5, 6);
    let body = ctx
        .construct_tick_domain_event_body(moved_parts(agent_id, &from, &to), 1 << 19)
        .unwrap();
    assert_eq!(
        body.value(),
        &DomainEvent::AgentMoved {
            agent_id: agent_id.into(),
            from,
            to,
        }
    );
    assert_eq!(memory.used(), baseline + body_bytes(agent_id));

    let intent_id = "intent-界";
    let cause = CausedBy::Effect {
        intent_id: intent_id.into(),
    };
    let event = ctx
        .wrap_tick_domain_event(
            TickEventMeta {
                id: 7,
                time: 11,
                caused_by: Some(&cause),
            },
            body,
            1 << 19,
        )
        .unwrap();
    assert_eq!(
        event.value(),
        &WorldEvent {
            id: 7,
            time: 11,
            caused_by: Some(cause),
            body: WorldEventBody::Domain(DomainEvent::AgentMoved {
                agent_id: agent_id.into(),
                from,
                to,
            }),
        }
    );
    let full_bytes = size_of::<WorldEvent>() + agent_id.len() + intent_id.len();
    assert_eq!(memory.used(), baseline + full_bytes);
    assert!(event.uses_budget(&memory));

    // The graph and its merged fee remain alive after the construction context
    // retires; dropping the event releases the combined charge exactly once.
    drop(ctx);
    assert_eq!(memory.used(), full_bytes);
    drop(event);
    assert_eq!(memory.used(), 0);
}

#[test]
fn domain_body_constructor_reserves_zero_n_minus_one_and_exact_n() {
    let agent_id = "paid-agent-界";
    let from = GeoPos::new(0, 1, 2);
    let to = GeoPos::new(3, 4, 5);
    let n = body_bytes(agent_id);

    for available in [0, n - 1, n] {
        let memory = MemoryBudget::new(1024 + available, 0).unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(64), 100_000, || false).unwrap();
        assert_eq!(memory.used(), 1024);
        let result = ctx.construct_tick_domain_event_body(moved_parts(agent_id, &from, &to), n);
        if available < n {
            assert!(matches!(
                result,
                Err(ControlPageError::Value(ValueTreeError::Memory(_)))
            ));
            assert!(ctx.is_poisoned());
            assert_eq!(memory.used(), 1024);
        } else {
            let body = result.unwrap();
            assert_eq!(body.fee.bytes(), n);
            assert_eq!(memory.used(), 1024 + n);
            drop(body);
            assert_eq!(memory.used(), 1024);
        }
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn wrapper_reserves_header_delta_before_moving_body_at_zero_n_minus_one_and_n() {
    let agent_id = "paid-agent";
    let from = GeoPos::new(0, 1, 2);
    let to = GeoPos::new(3, 4, 5);
    let body_n = body_bytes(agent_id);
    let header_n = header_bytes();
    let total_n = body_n + header_n;

    for available in [0, header_n - 1, header_n] {
        let memory = MemoryBudget::new(1024 + body_n + available, 0).unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(64), 100_000, || false).unwrap();
        let body = ctx
            .construct_tick_domain_event_body(moved_parts(agent_id, &from, &to), body_n)
            .unwrap();
        assert_eq!(memory.used(), 1024 + body_n);
        let result = ctx.wrap_tick_domain_event(
            TickEventMeta {
                id: 9,
                time: 12,
                caused_by: None,
            },
            body,
            total_n,
        );
        if available < header_n {
            assert!(matches!(
                result,
                Err(ControlPageError::Value(ValueTreeError::Memory(_)))
            ));
            assert!(ctx.is_poisoned());
            assert_eq!(memory.used(), 1024);
        } else {
            let event = result.unwrap();
            assert_eq!(event.value().id, 9);
            assert_eq!(event.value().time, 12);
            assert_eq!(event.fee.bytes(), total_n);
            assert_eq!(memory.used(), 1024 + total_n);
            drop(event);
            assert_eq!(memory.used(), 1024);
        }
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn wrapper_rechecks_old_domain_root_owners_at_final_world_event_depth() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(3), 100_000, || false).unwrap();
    let baseline = memory.used();
    let source = DomainEvent::ActionAccepted {
        action_id: 7,
        action_kind: "move_agent".into(),
        actor_id: "actor".into(),
        eta_ticks: 0,
        notes: vec!["nested".into()],
    };
    // The legacy clone owner admits this graph at domain-root depth zero.
    let body = ctx.clone_tick_domain_event_graph(&source, 1 << 19).unwrap();
    assert!(memory.used() > baseline);
    let result = ctx.wrap_tick_domain_event(
        TickEventMeta {
            id: 1,
            time: 2,
            caused_by: None,
        },
        body,
        1 << 19,
    );
    assert!(matches!(
        result,
        Err(ControlPageError::Value(ValueTreeError::ResourceLimited(
            "control consumer depth"
        )))
    ));
    assert!(ctx.is_poisoned());
    assert_eq!(memory.used(), baseline);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn wrapper_rejects_foreign_pool_and_releases_the_unmoved_body() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let foreign = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut foreign_io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(64), 100_000, || false).unwrap();
    let mut foreign_ctx =
        ControlPageContext::new(&foreign, &mut foreign_io, work(64), 100_000, || false).unwrap();
    let from = GeoPos::new(0, 0, 0);
    let to = GeoPos::new(1, 1, 1);
    let body = ctx
        .construct_tick_domain_event_body(moved_parts("actor", &from, &to), 1 << 19)
        .unwrap();
    assert!(body.uses_budget(&memory));
    assert!(!body.uses_budget(&foreign));
    let result = foreign_ctx.wrap_tick_domain_event(
        TickEventMeta {
            id: 1,
            time: 2,
            caused_by: None,
        },
        body,
        1 << 19,
    );
    assert!(matches!(
        result,
        Err(ControlPageError::Invalid(
            "tick domain event wrapper reservation pool"
        ))
    ));
    assert!(foreign_ctx.is_poisoned());
    assert_eq!(memory.used(), 1024);
    assert_eq!(foreign.used(), 1024);
    drop(ctx);
    drop(foreign_ctx);
    assert_eq!(memory.used(), 0);
    assert_eq!(foreign.used(), 0);
}
