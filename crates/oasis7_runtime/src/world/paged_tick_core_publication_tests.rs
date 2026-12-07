//! Component publication oracle; this does not certify complete E or a Ready.
use super::tests::owner;
use super::*;
use crate::world::World;
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use crate::world::module_runtime::ModuleSelectionSources;
use crate::world::paged_actions::tests::{limits, pages, parent, quota, work};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::control_page_cbor::ControlPageContext;
#[test]
fn core_publication_matches_hot_order_and_latest_actor_mailbox_without_installing_owner() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let p = pages(&memory);
    let owner = owner(&p);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &p,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = p.clone();
    let control =
        IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, 8 << 20).unwrap();
    let mut frame = TickFrame::begin(&owner, &control).unwrap_or_else(|_| panic!("begin"));

    let mut hot = World::new();
    hot.state.time = frame.clock.time();
    let registry = Default::default();
    let instances = std::collections::BTreeMap::new();
    let installed_targets = std::collections::BTreeMap::new();
    let actions = [
        crate::Action::RegisterAgent {
            agent_id: "actor".into(),
            pos: GeoPos::new(1, 2, 3),
        },
        crate::Action::MoveAgent {
            agent_id: "actor".into(),
            to: GeoPos::new(4, 5, 6),
        },
        crate::Action::MoveAgent {
            agent_id: "absent".into(),
            to: GeoPos::new(0, 0, 0),
        },
        crate::Action::RegisterAgent {
            agent_id: "industrial:actor".into(),
            pos: GeoPos::new(0, 0, 0),
        },
    ];
    for (ordinal, action) in actions.into_iter().enumerate() {
        let envelope = crate::ActionEnvelope {
            id: ordinal as u64 + 7,
            action,
            governance_authorization: None,
            committed_recipe_origin: None,
        };
        let expected = hot.action_to_event(&envelope).unwrap();
        hot.preflight_domain_event(&expected).unwrap();
        let expected_id = hot
            .append_event(expected.clone(), Some(crate::CausedBy::Action(envelope.id)))
            .unwrap();
        let body = frame
            .prepare_core_actor_body(&envelope, &[], 8 << 20)
            .unwrap()
            .unwrap();
        let actual = frame
            .publish_core_actor_body(
                body,
                envelope.id,
                ModuleSelectionSources {
                    registry: &registry,
                    instances: &instances,
                    installed_targets: &installed_targets,
                },
                8 << 20,
            )
            .unwrap();
        assert_eq!(actual, expected_id);
        control.with_io(|_, _, _, ctx| {
            let read = frame.agents.read("actor", ctx).unwrap().unwrap();
            let expected = &hot.state.agents["actor"];
            assert_eq!(read.position(), expected.state.pos);
            assert_eq!(read.last_active(), expected.last_active);
            assert_eq!(read.mailbox().len(ctx).unwrap(), expected.mailbox.len());
            for (index, event) in expected.mailbox.iter().enumerate() {
                assert_eq!(read.mailbox().get(index, ctx).unwrap(), Some(event));
            }
        });
        assert!(owner.state().world.state.agents.is_empty());
    }
    let stage = frame.commands.stage.take().unwrap();
    let parts = stage.into_indexed_parts().unwrap();
    assert_eq!(parts.events, hot.journal.events);
}
