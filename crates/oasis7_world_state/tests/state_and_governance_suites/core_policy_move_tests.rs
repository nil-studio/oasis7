use crate::*;
use oasis7_agent_api::world_action::GeoPos;
use oasis7_world_state::state::core_policy_transition::*;
use std::collections::BTreeMap;

fn pos(x_cm: i64) -> GeoPos {
    GeoPos {
        x_cm,
        y_cm: -2,
        z_cm: 3,
    }
}

// Frozen original AgentMoved branch and material normalization. This oracle
// deliberately does not call the new borrowed move result producer.
fn original_move(state: &WorldState, id: &str, to: GeoPos, now: WorldTime) -> WorldState {
    let mut next = state.clone();
    let materials = state
        .material_ledgers
        .get(&MaterialLedgerId::world())
        .filter(|ledger| !ledger.is_empty())
        .cloned()
        .unwrap_or_else(|| state.materials.clone());
    next.materials = materials.clone();
    next.material_ledgers
        .insert(MaterialLedgerId::world(), materials);
    if let Some(mut cell) = state.agents.get(id).cloned() {
        cell.state.pos = to;
        cell.last_active = now;
        next.agents.insert(id.to_owned(), cell);
    }
    next
}

#[test]
fn borrowed_move_missing_agent_preserves_original_noop_and_material_normalization() {
    let mut state = WorldState::default();
    state.materials.insert("wood".into(), 5);
    state.material_ledgers.insert(
        MaterialLedgerId::world(),
        BTreeMap::from([("ore".into(), 8)]),
    );
    let event = DomainEvent::AgentMoved {
        agent_id: "missing".into(),
        from: pos(99),
        to: pos(7),
    };
    assert_eq!(prepare_agent_move(None, pos(7), 0), None);
    let expected = original_move(&state, "missing", pos(7), 0);
    let prepared = PreparedCorePolicyEvent::prepare(&state, &event, 0).unwrap();
    assert!(prepared.matches_event(&event));
    prepared.install_infallible(&mut state);
    assert!(state == expected);
    assert!(state.agents.is_empty());
}

#[test]
fn borrowed_move_hot_consumer_matches_original_cell_children_and_time_behavior() {
    let mut state = WorldState::default();
    let mut cell = AgentCell::new(AgentState::new("agent", pos(1)), u64::MAX);
    cell.activity = Some(AgentActivityV1::idle(42));
    cell.mailbox.push_back(DomainEvent::AgentMoved {
        agent_id: "agent".into(),
        from: pos(-9),
        to: pos(1),
    });
    state.agents.insert("agent".into(), cell);
    state.materials.insert("wood".into(), 5);
    for now in [0, 7, u64::MAX] {
        let event = DomainEvent::AgentMoved {
            agent_id: "agent".into(),
            from: pos(999),
            to: pos(7),
        };
        let before = state.clone();
        let moved = prepare_agent_move(state.agents.get("agent"), pos(7), now).unwrap();
        assert_eq!(
            moved,
            PreparedAgentMove {
                pos: pos(7),
                last_active: now
            }
        );
        assert!(
            state == before,
            "borrowed preparation must not mutate the source"
        );
        let expected = original_move(&state, "agent", pos(7), now);
        let prepared = PreparedCorePolicyEvent::prepare(&state, &event, now).unwrap();
        assert!(prepared.matches_event(&event));
        prepared.install_infallible(&mut state);
        assert!(
            state == expected,
            "entire original state and persistent cell children must match"
        );
    }
}
