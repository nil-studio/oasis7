use super::super::build_factory::tests::with_frame;
use crate::{AgentCell, World, agent_state::AgentState};
use oasis7_agent_api::world_action::{GeoPos, ResourceKind};

#[test]
fn activity_batch_is_funded_before_touch_and_preserves_latest_stock() {
    const MAXIMUM: usize = 1 << 20;
    let mut source = World::new();
    for id in ["a", "b", "c"] {
        source.state.agents.insert(
            id.into(),
            AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 1),
        );
    }
    with_frame(
        source,
        || false,
        |frame, _| {
            let stock = frame
                .contribute(|ctx| {
                    frame.agents.prepare_actor_stock(
                        "a",
                        Some((ResourceKind::Data, 17)),
                        Some(1),
                        ctx,
                    )
                })
                .unwrap();
            stock.apply(&mut frame.agents);
            let participants = ["b", "a", "b", "missing"];
            let planned = frame
                .contribute(|ctx| {
                    assert!(
                        frame
                            .agents
                            .prepare_activity_batch(participants.into_iter(), 3, 1, ctx,)
                            .is_err()
                    );
                    assert_eq!(frame.agents.read("b", ctx)?.unwrap().last_active(), 1);
                    frame
                        .agents
                        .prepare_activity_batch(participants.into_iter(), 3, MAXIMUM, ctx)
                })
                .unwrap();
            assert_eq!(planned.updates.len(), 2);
            frame
                .contribute(|ctx| {
                    assert_eq!(frame.agents.read("a", ctx)?.unwrap().last_active(), 1);
                    assert_eq!(frame.agents.read("b", ctx)?.unwrap().last_active(), 1);
                    Ok(())
                })
                .unwrap();
            planned.apply(&mut frame.agents);
            frame
                .contribute(|ctx| {
                    assert_eq!(frame.agents.read("a", ctx)?.unwrap().last_active(), 3);
                    assert_eq!(frame.agents.read("b", ctx)?.unwrap().last_active(), 3);
                    assert_eq!(frame.agents.read("c", ctx)?.unwrap().last_active(), 1);
                    assert_eq!(
                        frame
                            .agents
                            .latest_actor_stock("a", ResourceKind::Data, ctx)?,
                        Some(17)
                    );
                    Ok(())
                })
                .unwrap();
        },
    );
}
