use super::*;

fn cargo(kind: CargoEntityKind, quantity: i64) -> CargoEntityEntry {
    CargoEntityEntry {
        entity_id: "item".into(),
        entity_kind: kind,
        quantity,
        size_per_unit: 3,
    }
}

// Frozen original implementation: oracle is independent of the new work kernel.
fn original(state: &mut AgentBodyState, item_id: &str) -> Result<(), String> {
    let Some(entry) = state.cargo_entries.iter_mut().find(|entry| {
        entry.entity_id == item_id && entry.entity_kind == CargoEntityKind::InterfaceModuleItem
    }) else {
        return Err(format!("interface module item not found: {item_id}"));
    };
    if entry.quantity <= 0 {
        return Err(format!(
            "interface module item depleted: {item_id} quantity={}",
            entry.quantity
        ));
    }
    entry.quantity -= 1;
    state
        .cargo_entries
        .retain(|entry| !(entry.entity_id == item_id && entry.quantity <= 0));
    Ok(())
}

#[test]
fn interface_consumption_preserves_duplicates_kind_and_original_diagnostics() {
    use CargoEntityKind::{InterfaceModuleItem as Interface, Mineral, ModuleItem};
    for entries in [
        vec![],
        vec![cargo(Mineral, 4)],
        vec![cargo(Interface, -2)],
        vec![cargo(Interface, 0), cargo(Interface, 5)],
        vec![
            cargo(Interface, 1),
            cargo(Mineral, 0),
            cargo(ModuleItem, -1),
            cargo(Interface, 7),
        ],
        vec![cargo(Mineral, 0), cargo(Interface, 2), cargo(ModuleItem, 8)],
    ] {
        let mut actual = AgentBodyState {
            cargo_entries: entries,
            ..Default::default()
        };
        let mut expected = actual.clone();
        let expected_result = original(&mut expected, "item");
        assert_eq!(
            actual.consume_interface_module_item("item"),
            expected_result
        );
        assert_eq!(actual, expected);
    }
    assert_eq!(
        InterfaceConsumptionFailure::NotFound { item_id: "x" }.to_string(),
        "interface module item not found: x"
    );
    assert_eq!(
        InterfaceConsumptionFailure::Depleted {
            item_id: "x",
            quantity: -7
        }
        .to_string(),
        "interface module item depleted: x quantity=-7"
    );
}

#[test]
fn interface_consumption_work_failure_precedes_search_and_business_error() {
    let mut state = AgentBodyState::default();
    assert_eq!(
        state.consume_interface_module_item_with_work("missing", |_, _| Err("work")),
        Err("work")
    );
    assert!(state.cargo_entries.is_empty());
    let result = state.consume_interface_module_item_with_work("missing", |_, _| Ok::<_, ()>(()));
    assert_eq!(
        result,
        Ok(Err(InterfaceConsumptionFailure::NotFound {
            item_id: "missing"
        }))
    );
}

#[test]
fn interface_consumption_late_work_failure_requires_discard_without_retain() {
    let source = AgentBodyState {
        cargo_entries: vec![
            cargo(CargoEntityKind::InterfaceModuleItem, 1),
            cargo(CargoEntityKind::Mineral, 0),
        ],
        ..Default::default()
    };
    let mut candidate = source.clone();
    let mut calls = 0;
    let result = candidate.consume_interface_module_item_with_work("item", |_, _| {
        calls += 1;
        // Search next/id/kind/quantity/write complete; refuse retain's first next.
        if calls == 6 {
            Err("retain work")
        } else {
            Ok(())
        }
    });
    assert_eq!(result, Err("retain work"));
    assert_eq!(candidate.cargo_entries.len(), 2);
    assert_eq!(candidate.cargo_entries[0].quantity, 0);
    drop(candidate);
    assert_eq!(source.cargo_entries[0].quantity, 1);
    assert_eq!(source.cargo_entries.len(), 2);
}

#[test]
fn interface_availability_shared_work_kernel_preserves_any_short_circuit() {
    let body = AgentBodyState {
        cargo_entries: vec![
            cargo(CargoEntityKind::InterfaceModuleItem, 0),
            cargo(CargoEntityKind::InterfaceModuleItem, 2),
        ],
        ..Default::default()
    };
    assert!(body.has_interface_module_item("item"));
    let mut calls = 0;
    assert_eq!(
        body.has_interface_module_item_with_work("item", |_, _| {
            calls += 1;
            Ok::<_, ()>(())
        }),
        Ok(true)
    );
    assert_eq!(calls, 8); // four operations per match; no terminal after success
    assert_eq!(
        body.has_interface_module_item_with_work("item", |_, _| Err("work")),
        Err("work")
    );
    let empty = AgentBodyState::default();
    assert_eq!(
        empty.has_interface_module_item_with_work("item", |_, _| Err("terminal")),
        Err("terminal")
    );
}
