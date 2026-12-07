use super::*;
use crate::agent_cell::{AgentActivityV1, AgentCell};
use crate::agent_state::{AgentState, BodyKernelView, CargoEntityEntry, CargoEntityKind};
use crate::events::DomainEvent;
use crate::state::WorldState;
use oasis7_agent_api::world_action::{GeoPos, ResourceKind};

fn populated_cell() -> AgentCell {
    let mut cell = AgentCell::new(AgentState::new("body-owner", GeoPos::new(3, 4, 5)), 7);
    cell.state.body_view = BodyKernelView {
        mass_kg: 73,
        radius_cm: 19,
        thrust_limit: 251,
        cross_section_cm2: 367,
    };
    cell.state.body_state.frame_kind = "retained-frame".into();
    cell.state.body_state.expansion_level = 2;
    cell.state.body_state.cargo_entries.push(CargoEntityEntry {
        entity_id: "retained-cargo".into(),
        entity_kind: CargoEntityKind::Mineral,
        quantity: 5,
        size_per_unit: 11,
    });
    cell.state.resources.amounts.insert(ResourceKind::Data, -9);
    cell.mailbox
        .push_back(DomainEvent::ModuleTickScheduleUpdated {
            instance_id: "retained-mailbox-event".into(),
            next_tick: Some(29),
        });
    cell.activity = Some(AgentActivityV1::idle(7));
    cell.intent = Some(
        serde_json::from_value(serde_json::json!({
            "schema_version": 2,
            "agent_id": "body-owner",
            "intent_id": "retained-intent",
            "kind": "move",
            "summary": "retained",
            "status": "accepted",
            "source": "client",
            "logical_time": 4,
            "event_seq": 8,
            "updated_at": 7
        }))
        .unwrap(),
    );
    cell
}

#[test]
fn replace_then_touch_matches_direct_assignments_and_preserves_other_cell_fields() {
    let mut actual = populated_cell();
    let mut expected = actual.clone();
    let replacement = BodyKernelView {
        mass_kg: u64::MAX,
        radius_cm: 0,
        thrust_limit: u64::MAX,
        cross_section_cm2: 0,
    };

    let replace = prepare_body_scalar_fields(
        Some(&actual.state.body_view),
        BodyScalarChange::Replace(&replacement),
        31,
    )
    .expect("existing cell prepares replace");
    let previous = replace.clone();
    apply_body_scalar_fields(
        &mut actual.state.body_view,
        &mut actual.last_active,
        replace,
    );
    expected.state.body_view = replacement.clone();
    expected.last_active = 31;
    assert_eq!(actual, expected);

    let mut touch =
        prepare_body_scalar_fields(Some(&actual.state.body_view), BodyScalarChange::Touch, 43)
            .expect("existing cell prepares touch");
    assert!(touch.body_view().is_none());
    touch.preserve_previous_view(&previous);
    assert_eq!(touch.body_view(), Some(&replacement));
    assert_eq!(touch.last_active(), 43);
    touch.set_last_active(47);
    assert_eq!(touch.last_active(), 47);
    apply_body_scalar_fields(&mut actual.state.body_view, &mut actual.last_active, touch);
    expected.last_active = 47;
    assert_eq!(actual, expected);
}

#[test]
fn absent_target_does_not_prepare_replace_or_touch() {
    let replacement = BodyKernelView {
        mass_kg: 1,
        radius_cm: 2,
        thrust_limit: 3,
        cross_section_cm2: 4,
    };
    assert!(
        prepare_body_scalar_fields(None, BodyScalarChange::Replace(&replacement), 17).is_none()
    );
    assert!(prepare_body_scalar_fields(None, BodyScalarChange::Touch, 19).is_none());
}

#[test]
fn body_events_replace_then_rejections_only_touch_existing_cell() {
    let original = populated_cell();
    let mut state = WorldState::default();
    state
        .agents
        .insert(original.state.agent_id.clone(), original.clone());

    let replacement = BodyKernelView {
        mass_kg: u64::MAX,
        radius_cm: 0,
        thrust_limit: u64::MAX,
        cross_section_cm2: 0,
    };
    state
        .apply_domain_event(
            &DomainEvent::BodyAttributesUpdated {
                agent_id: "body-owner".into(),
                view: replacement.clone(),
                reason: "already validated by the action path".into(),
            },
            31,
        )
        .unwrap();
    let mut expected = original;
    expected.state.body_view = replacement;
    expected.last_active = 31;
    assert_eq!(state.agents["body-owner"], expected);

    for (event, now) in [
        (
            DomainEvent::BodyAttributesRejected {
                agent_id: "body-owner".into(),
                reason: "rejected".into(),
            },
            43,
        ),
        (
            DomainEvent::BodyInterfaceExpandRejected {
                agent_id: "body-owner".into(),
                consumed_item_id: "retained-cargo".into(),
                reason: "rejected".into(),
            },
            47,
        ),
    ] {
        let before = state.agents["body-owner"].clone();
        state.apply_domain_event(&event, now).unwrap();
        let mut expected = before;
        expected.last_active = now;
        assert_eq!(state.agents["body-owner"], expected);
    }
}
