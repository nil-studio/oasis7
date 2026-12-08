use super::*;
use crate::World;
use crate::world::effect_event_stage::EventStageAllocations;
use crate::world::paged_actions::tests::{bootstrap, limits, pages, parent, quota, work};
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::control_page_cbor::ControlPageContext;

#[test]
fn actual_frame_tc_uses_current_projection_and_original_hot_kernel() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let pages = pages(&memory);
    let mut original = World::new();
    original
        .append_event(
            crate::WorldEventBody::Domain(crate::DomainEvent::AgentRegistered {
                agent_id: "old".into(),
                pos: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
                registration_contract_version: 0,
            }),
            None,
        )
        .unwrap();
    let old_event_id = original.journal.events.last().unwrap().id;
    original.pending_actions.push_back(crate::ActionEnvelope {
        id: 17,
        action: crate::Action::RegisterAgent {
            agent_id: "current".into(),
            pos: oasis7_agent_api::world_action::GeoPos::new(9, 8, 7),
        },
        governance_authorization: None,
        committed_recipe_origin: None,
    });
    let original_queue = original.pending_actions.clone();
    let owner = bootstrap(original, &pages);
    let owner = {
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        owner
            .bootstrap_effects(&mut pages.clone(), &mut ctx)
            .map_err(|(_, error)| error)
            .unwrap()
    };
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &pages,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = pages.clone();
    let control =
        IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 8 << 20).unwrap();
    let mut frame = TickFrame::begin(&owner, &control).unwrap();
    let mut expected = owner.state().world.clone();
    expected.pending_actions = original_queue;
    expected.state.time = frame.clock.time();
    let front = frame.next_front(8 << 20).unwrap().unwrap();
    let queued = expected.pending_actions.pop_front().unwrap();
    assert_eq!(queued, *front.original);
    let body = expected.action_to_event(&queued).unwrap();
    expected.preflight_domain_event(&body).unwrap();
    expected.append_action_accepted_event(&queued).unwrap();
    expected
        .append_event(body, Some(crate::CausedBy::Action(queued.id)))
        .unwrap();
    let prepared = frame
        .prepare_actor_dispatch(&front, None, &[], 8 << 20)
        .unwrap()
        .unwrap();
    frame
        .publish_actor_dispatch(&front, prepared, 8 << 20)
        .unwrap();
    let candidate = frame.prepare_tick_consensus(8 << 20).unwrap();
    let base = &owner.state().world;
    assert!(base.tick_consensus_records.is_empty());
    expected.record_tick_consensus().unwrap();
    let mut installed = base.clone();
    let mut ledger = EventStageAllocations::default();
    candidate.install(&mut installed, &mut ledger);
    assert_eq!(
        installed.tick_consensus_records,
        expected.tick_consensus_records
    );
    assert_ne!(
        installed.tick_consensus_records[0].block.header.state_root,
        base.current_state_root_hash().unwrap()
    );
    assert!(
        !installed.tick_consensus_records[0]
            .block
            .ordered_event_ids
            .contains(&old_event_id)
    );
    assert_eq!(installed.tick_consensus_records[0].block.event_count, 1);
    assert_eq!(installed.state.time, base.state.time);
}
