use super::*;
use std::collections::VecDeque;
fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 100_000,
        bytes_remaining: 1 << 24,
        max_depth: 64,
        max_map_keys: 1024,
        max_key_bytes: 1 << 16,
    }
}
fn quota() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 100_000,
        read_bytes_remaining: 1 << 24,
        write_bytes_remaining: 1 << 24,
    }
}
#[test]
fn deque_clone_and_retained_modes_use_actual_distinct_storage_profiles() {
    let mut source = VecDeque::with_capacity(64);
    for _ in 0..64 {
        let mut text = String::with_capacity(128);
        text.push_str("abc");
        source.push_back(text);
    }
    source.drain(..50);
    for _ in 0..10 {
        let mut text = String::with_capacity(128);
        text.push_str("abc");
        source.push_back(text);
    }
    assert!(
        !source.as_slices().1.is_empty(),
        "fixture must exercise wrapped slices"
    );
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let before = memory.used();
    let copied = children::<false, _, _>(
        &source,
        &mut Work {
            ctx: &mut ctx,
            fresh_empty_trees: false,
        },
        0,
    )
    .unwrap();
    let retained = children::<true, _, _>(
        &source,
        &mut Work {
            ctx: &mut ctx,
            fresh_empty_trees: false,
        },
        0,
    )
    .unwrap();
    assert_eq!(
        copied,
        source.len() * size_of::<String>() + source.iter().map(String::len).sum::<usize>()
    );
    assert_eq!(
        retained,
        source.capacity() * size_of::<String>()
            + source.iter().map(String::capacity).sum::<usize>()
    );
    let clone = source.clone();
    assert_eq!(clone.capacity(), source.len());
    assert!(clone.iter().all(|text| text.capacity() == text.len()));
    assert!(retained > copied);
    assert_eq!(memory.used(), before, "measurement minted a reservation");
    source.clear();
    let empty_retained = children::<true, _, _>(
        &source,
        &mut Work {
            ctx: &mut ctx,
            fresh_empty_trees: false,
        },
        0,
    )
    .unwrap();
    let empty_clone = children::<false, _, _>(
        &source,
        &mut Work {
            ctx: &mut ctx,
            fresh_empty_trees: false,
        },
        0,
    )
    .unwrap();
    assert_eq!(empty_retained, source.capacity() * size_of::<String>());
    assert_eq!(empty_clone, 0);
    assert_eq!(source.clone().capacity(), 0);
}
#[test]
fn concrete_cell_drop_visit_is_read_only_and_rejects_work_before_any_mint() {
    let pos = oasis7_agent_api::world_action::GeoPos::new(0, 0, 0);
    let mut cell =
        crate::agent_cell::AgentCell::new(crate::agent_state::AgentState::new("actor", pos), 1);
    cell.state.body_state.slots[0].installed_module = Some("large-module".repeat(4096));
    cell.mailbox
        .push_back(crate::events::DomainEvent::AgentRegistered {
            agent_id: "large-mail".repeat(4096),
            pos,
            registration_contract_version: 0,
        });
    cell.activity = Some(crate::agent_cell::AgentActivityV1::idle(1));
    cell.activity.as_mut().unwrap().reason_summary = Some("large-reason".repeat(4096));
    let before_source = cell.clone();
    for constrained in [false, true] {
        let memory = MemoryBudget::new(16 << 20, 0).unwrap();
        let mut io = quota();
        let mut budget = work();
        if constrained {
            budget.bytes_remaining = 256;
        }
        let mut ctx = ControlPageContext::new(&memory, &mut io, budget, 100_000, || false).unwrap();
        let before = memory.used();
        let result = ctx.visit_tick_agent_cell_drop_source(&cell, 0);
        if constrained {
            assert!(result.is_err());
            assert!(ctx.is_poisoned());
        } else {
            result.unwrap();
        }
        assert_eq!(memory.used(), before);
        assert_eq!(cell, before_source);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}
