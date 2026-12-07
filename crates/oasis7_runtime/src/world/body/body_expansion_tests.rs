use super::*;
use oasis7_world_state::agent_state::{CargoEntityEntry, CargoEntityKind};
// Frozen original guards, independent of the typed kernel.
fn original<'a>(
    body: &AgentBodyState,
    input: &'a str,
) -> Result<(&'a str, u16, u16), (&'a str, String)> {
    let id = input.trim();
    if id.is_empty() {
        return Err((input, "interface module item id is empty".into()));
    }
    if body.slot_capacity >= BODY_SLOT_CAPACITY_MAX {
        return Err((
            id,
            format!("body slot capacity reached max {}", BODY_SLOT_CAPACITY_MAX),
        ));
    }
    if !body.cargo_entries.iter().any(|entry| {
        entry.entity_id == id
            && entry.entity_kind == CargoEntityKind::InterfaceModuleItem
            && entry.quantity > 0
    }) {
        return Err((id, "interface module item unavailable or depleted".into()));
    }
    Ok((
        id,
        body.slot_capacity.saturating_add(1),
        body.expansion_level.saturating_add(1),
    ))
}

#[test]
fn expansion_guards_match_original_unicode_boundary_duplicates_and_saturation() {
    for capacity in [127, 128, 129] {
        for input in ["", " \t", "\u{2003}item\u{2003}", "missing"] {
            let body = AgentBodyState {
                slot_capacity: capacity,
                expansion_level: u16::MAX,
                cargo_entries: vec![
                    CargoEntityEntry {
                        entity_id: "item".into(),
                        entity_kind: CargoEntityKind::InterfaceModuleItem,
                        quantity: 0,
                        size_per_unit: 1,
                    },
                    CargoEntityEntry {
                        entity_id: "item".into(),
                        entity_kind: CargoEntityKind::InterfaceModuleItem,
                        quantity: 1,
                        size_per_unit: 1,
                    },
                ],
                ..Default::default()
            };
            let actual = prepare_expansion_with_work(&body, input, |_, _| Ok::<_, ()>(()))
                .unwrap()
                .map(|p| (p.item_id, p.slot_capacity, p.expansion_level))
                .map_err(|e| (e.item_id, e.reason.to_string()));
            assert_eq!(actual, original(&body, input));
        }
    }
    assert_eq!(
        ExpansionFailure::Capacity.to_string(),
        "body slot capacity reached max 128"
    );
}

#[test]
fn expansion_work_failure_precedes_guard_and_empty_terminal_scan() {
    let body = AgentBodyState::default();
    assert_eq!(
        prepare_expansion_with_work(&body, "", |_, _| Err("work")),
        Err("work")
    );
    let mut calls = 0;
    let result = prepare_expansion_with_work(&body, "item", |_, _| {
        calls += 1;
        if calls == 4 { Err("terminal") } else { Ok(()) }
    });
    assert_eq!(result, Err("terminal"));
    assert_eq!(calls, 4);
    assert_eq!(
        prepare_expansion_with_work(&body, "item", |_, _| Ok::<_, ()>(()))
            .unwrap()
            .unwrap_err()
            .reason,
        ExpansionFailure::Unavailable
    );
}

#[test]
fn expansion_failure_bound_covers_original_display_without_new_template() {
    for reason in [
        ExpansionFailure::Empty,
        ExpansionFailure::Capacity,
        ExpansionFailure::Unavailable,
    ] {
        assert!(reason.to_string().len() <= reason.maximum_bytes());
    }
}
