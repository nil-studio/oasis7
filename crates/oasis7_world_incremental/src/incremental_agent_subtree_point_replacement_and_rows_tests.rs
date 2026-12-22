#![cfg_attr(not(feature = "test_tier_full"), allow(dead_code, unused_imports))]
use super::*;

#[cfg(feature = "test_tier_full")]
#[test]
fn explicit_optional_replacement_supports_same_transaction_remove_create_and_scalar_followup() {
    let memory = MemoryBudget::new(96 << 20, 8 << 20).unwrap();
    let _metadata = memory.reserve(5 << 20, MemoryClass::Ordinary).unwrap();
    let (pages, roots) = fixture::seed(&memory);
    let proof = fixture::qualify(&roots, &pages, &memory).unwrap();
    let extra = RefCell::new(Pages::default());
    let values = Values {
        base: &pages,
        extra: &extra,
    };
    let state = fixture::State::new(&pages, &memory);
    let parent = parent(&roots);
    let live = parent.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent.clone(),
        [9; 32],
        &state,
        &memory,
        TransactionLimits {
            max_reads: 128,
            max_writes: 64,
            ..limits()
        },
    )
    .unwrap();
    let mut read_io = io();
    let mut write_io = io();
    let mut keys = crate::incremental_semantic_key::SemanticKeyBudget {
        bytes_remaining: 1 << 20,
    };
    let mut sink = Sink(&extra);
    let original = oasis7_world_state::agent_cell::AgentActivityV1::idle(u64::MAX);
    let mut replacement = oasis7_world_state::agent_cell::AgentActivityV1::idle(0);
    replacement.reason_summary = Some("".into());
    let intent: oasis7_world_state::AgentIntentV2 = serde_json::from_value(serde_json::json!({
        "schema_version":u32::MAX,"agent_id":"agent α","intent_id":"same-TX original", "kind":"raw kind",
        "summary":"界", "status":"raw status", "source":"raw source", "logical_time":u64::MAX,
        "event_seq":0,"updated_at":0
    })).unwrap();
    use AgentSubtreeOptionalRefV1 as O;
    for (expected, after) in [
        (O::Activity(Some(&original)), O::Activity(None)),
        (O::Activity(None), O::Activity(Some(&replacement))),
        (O::Intent(None), O::Intent(Some(&intent))),
    ] {
        let guard = tx.guard();
        assert!(
            change_agent_subtree_optional_v1(
                AgentSubtreeOptionalChangeV1 {
                    agent: "agent α",
                    qualification: &proof,
                    expected,
                    after,
                    max_scalar_bytes: 1 << 20,
                },
                &mut overlay!(
                    &mut tx,
                    &state,
                    &values,
                    &memory,
                    &mut read_io,
                    &mut keys,
                    || false
                ),
                &mut ValueMutationContextV1 {
                    sink: &mut sink,
                    memory: &memory,
                    io: &mut write_io,
                    cancelled: || false
                },
                &guard,
                &live
            )
            .unwrap()
        );
    }
    let guard = tx.guard();
    assert!(
        change_agent_subtree_scalar_v1(
            AgentSubtreeCellChangeV1 {
                query: AgentSubtreeQualifiedRequestV1 {
                    cell: request("agent α", AgentFieldV1::IntentEventSeq, 0),
                    qualification: &proof
                },
                expected: Some(AgentScalarRefV1::U64(0)),
                after: Some(AgentScalarRefV1::U64(u64::MAX)),
                max_scalar_bytes: 64,
            },
            &mut overlay!(
                &mut tx,
                &state,
                &values,
                &memory,
                &mut read_io,
                &mut keys,
                || false
            ),
            &mut ValueMutationContextV1 {
                sink: &mut sink,
                memory: &memory,
                io: &mut write_io,
                cancelled: || false
            },
            &guard,
            &live
        )
        .unwrap()
    );
    let guard = tx.guard();
    let sealed = tx.seal(&guard, &live, 1).unwrap();
    let verifier = TransitionVerifier {
        parent: &parent,
        operation: [9; 32],
        source: &state,
        memory: &memory,
        class: MemoryClass::Ordinary,
        max_pending_node_bytes: 8 << 20,
    };
    let accepted = accept_agent_subtree_transition_v1(
        &proof,
        &verifier,
        &sealed.record,
        &mut crate::incremental_field_read::WorldFieldReadContextV1 {
            root: &sealed.record.after.state[0],
            state: &state,
            values: ValueReadContext {
                source: &values,
                memory: &memory,
                class: MemoryClass::Ordinary,
                io: &mut io(),
            },
            key_work: &mut crate::incremental_semantic_key::SemanticKeyBudget {
                bytes_remaining: 1 << 20,
            },
            semantic_bytes: 1024,
            record_bytes: 1 << 20,
            take_state_error: || state.take(),
            cancelled: || false,
        },
        &mut AgentSubtreeTransitionWorkV1 {
            cells_remaining: 100,
            max_scalar_bytes: 1 << 20,
        },
    )
    .unwrap();
    accepted.validate_binding(&sealed.record.after).unwrap();
}

#[cfg(feature = "test_tier_full")]
#[test]
fn receiver_checks_row_peer_presence_count_and_monotonic_allocation() {
    for member_count in [0usize, 3, 4] {
        let memory = MemoryBudget::new(64 << 20, 8 << 20).unwrap();
        let _metadata = memory.reserve(5 << 20, MemoryClass::Ordinary).unwrap();
        let (pages, roots) = fixture::seed(&memory);
        let proof = fixture::qualify(&roots, &pages, &memory).unwrap();
        let extra = RefCell::new(Pages::default());
        let values = Values {
            base: &pages,
            extra: &extra,
        };
        let state = fixture::State::new(&pages, &memory);
        let parent = parent(&roots);
        let live = parent.fence().unwrap();
        let mut tx =
            ExecutionTransaction::begin(parent.clone(), [10; 32], &state, &memory, limits())
                .unwrap();
        let mut sink = Sink(&extra);
        let mut write_io = io();
        use AgentFieldV1 as F;
        use AgentScalarRefV1 as V;
        for (field, ordinal, value) in [(F::SlotCount, 0, V::U64(3)), (F::SlotNext, 0, V::U64(3))]
            .into_iter()
            .chain(
                [
                    (F::SlotId, 2, V::Text(" repeated original ")),
                    (F::SlotType, 2, V::U8(5)),
                    (F::SlotInstalled, 2, V::OptionalText(Some(""))),
                    (F::SlotLocked, 2, V::Bool(true)),
                ]
                .into_iter()
                .take(member_count),
            )
        {
            let value = write_agent_scalar_stream_v1(
                value,
                &mut ValueMutationContextV1 {
                    sink: &mut sink,
                    memory: &memory,
                    io: &mut write_io,
                    cancelled: || false,
                },
            )
            .unwrap();
            let key = AgentFieldKeyV1::new("agent α", field, ordinal).unwrap();
            tx.write(
                field.namespace(),
                key.as_bytes(),
                Some(value.digest().unwrap()),
            )
            .unwrap();
        }
        let guard = tx.guard();
        let sealed = tx.seal(&guard, &live, 1).unwrap();
        let verifier = TransitionVerifier {
            parent: &parent,
            operation: [10; 32],
            source: &state,
            memory: &memory,
            class: MemoryClass::Ordinary,
            max_pending_node_bytes: 8 << 20,
        };
        verifier.verify(&sealed.record).unwrap();
        let accepted = accept_agent_subtree_transition_v1(
            &proof,
            &verifier,
            &sealed.record,
            &mut crate::incremental_field_read::WorldFieldReadContextV1 {
                root: &sealed.record.after.state[0],
                state: &state,
                values: ValueReadContext {
                    source: &values,
                    memory: &memory,
                    class: MemoryClass::Ordinary,
                    io: &mut io(),
                },
                key_work: &mut crate::incremental_semantic_key::SemanticKeyBudget {
                    bytes_remaining: 1 << 20,
                },
                semantic_bytes: 1024,
                record_bytes: 1 << 20,
                take_state_error: || state.take(),
                cancelled: || false,
            },
            &mut AgentSubtreeTransitionWorkV1 {
                cells_remaining: 100,
                max_scalar_bytes: 1 << 20,
            },
        );
        if member_count == 4 {
            accepted
                .unwrap()
                .validate_binding(&sealed.record.after)
                .unwrap();
        } else {
            assert!(matches!(
                accepted,
                Err(WorldFieldOverlayErrorV1::Value(ValueTreeError::Invalid(_)))
            ));
        }
    }
}

#[cfg(feature = "test_tier_full")]
#[test]
fn normal_rows_preserve_burned_ordinals_duplicate_ids_and_cargo_holes() {
    let memory = MemoryBudget::new(96 << 20, 8 << 20).unwrap();
    let _metadata = memory.reserve(5 << 20, MemoryClass::Ordinary).unwrap();
    let (pages, roots) = fixture::seed(&memory);
    let proof = fixture::qualify(&roots, &pages, &memory).unwrap();
    let extra = RefCell::new(Pages::default());
    let values = Values {
        base: &pages,
        extra: &extra,
    };
    let state = fixture::State::new(&pages, &memory);
    let parent = parent(&roots);
    let live = parent.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent.clone(),
        [11; 32],
        &state,
        &memory,
        TransactionLimits {
            max_reads: 128,
            max_writes: 64,
            ..limits()
        },
    )
    .unwrap();
    let mut read_io = io();
    let mut write_io = io();
    let mut keys = crate::incremental_semantic_key::SemanticKeyBudget {
        bytes_remaining: 1 << 20,
    };
    let mut sink = Sink(&extra);
    use oasis7_world_state::agent_state::{
        BodyModuleSlot, BodySlotType, CargoEntityEntry, CargoEntityKind,
    };
    let slot = BodyModuleSlot {
        slot_id: " repeated original ".into(),
        slot_type: BodySlotType::Universal,
        installed_module: Some("".into()),
        locked: true,
    };
    let original_cargo = CargoEntityEntry {
        entity_id: " repeated original ".into(),
        entity_kind: CargoEntityKind::Mineral,
        quantity: i64::MIN,
        size_per_unit: 0,
    };
    let cargo = CargoEntityEntry {
        entity_id: " repeated original ".into(),
        entity_kind: CargoEntityKind::InterfaceModuleItem,
        quantity: i64::MAX,
        size_per_unit: i64::MIN,
    };
    use AgentSubtreeRowRefV1 as R;
    for (ordinal, count, next, expected, after) in [
        (2, 2, 2, None, Some(R::Slot(&slot))),
        (2, 3, 3, Some(R::Slot(&slot)), None),
        (3, 2, 3, None, Some(R::Slot(&slot))),
        (1, 1, 1, None, Some(R::Cargo(&cargo))),
        (0, 2, 2, Some(R::Cargo(&original_cargo)), None),
        (2, 1, 2, None, Some(R::Cargo(&cargo))),
    ] {
        let guard = tx.guard();
        assert!(
            change_agent_subtree_row_v1(
                AgentSubtreeRowChangeV1 {
                    agent: "agent α",
                    qualification: &proof,
                    ordinal,
                    expected_count: count,
                    expected_next: next,
                    expected,
                    after,
                    max_scalar_bytes: 1 << 20,
                },
                &mut overlay!(
                    &mut tx,
                    &state,
                    &values,
                    &memory,
                    &mut read_io,
                    &mut keys,
                    || false
                ),
                &mut ValueMutationContextV1 {
                    sink: &mut sink,
                    memory: &memory,
                    io: &mut write_io,
                    cancelled: || false
                },
                &guard,
                &live
            )
            .unwrap()
        );
    }
    for (field, ordinal, expected) in [
        (
            AgentFieldV1::SlotCount,
            0,
            Some(AgentSubtreeValueV1::U64(3)),
        ),
        (AgentFieldV1::SlotNext, 0, Some(AgentSubtreeValueV1::U64(4))),
        (AgentFieldV1::SlotId, 2, None),
        (AgentFieldV1::CargoId, 0, None),
        (
            AgentFieldV1::CargoCount,
            0,
            Some(AgentSubtreeValueV1::U64(2)),
        ),
        (
            AgentFieldV1::CargoNext,
            0,
            Some(AgentSubtreeValueV1::U64(3)),
        ),
    ] {
        let guard = tx.guard();
        assert_eq!(
            read_agent_subtree_scalar_overlay_v1(
                AgentSubtreeQualifiedRequestV1 {
                    cell: request("agent α", field, ordinal),
                    qualification: &proof,
                },
                &mut overlay!(
                    &mut tx,
                    &state,
                    &values,
                    &memory,
                    &mut read_io,
                    &mut keys,
                    || false
                ),
                1 << 20,
                &mut io::sink(),
                &guard,
                &live
            )
            .unwrap(),
            expected
        );
    }
    let guard = tx.guard();
    let sealed = tx.seal(&guard, &live, 1).unwrap();
    let verifier = TransitionVerifier {
        parent: &parent,
        operation: [11; 32],
        source: &state,
        memory: &memory,
        class: MemoryClass::Ordinary,
        max_pending_node_bytes: 8 << 20,
    };
    let accepted = accept_agent_subtree_transition_v1(
        &proof,
        &verifier,
        &sealed.record,
        &mut crate::incremental_field_read::WorldFieldReadContextV1 {
            root: &sealed.record.after.state[0],
            state: &state,
            values: ValueReadContext {
                source: &values,
                memory: &memory,
                class: MemoryClass::Ordinary,
                io: &mut io(),
            },
            key_work: &mut crate::incremental_semantic_key::SemanticKeyBudget {
                bytes_remaining: 1 << 20,
            },
            semantic_bytes: 1024,
            record_bytes: 1 << 20,
            take_state_error: || state.take(),
            cancelled: || false,
        },
        &mut AgentSubtreeTransitionWorkV1 {
            cells_remaining: 100,
            max_scalar_bytes: 1 << 20,
        },
    )
    .unwrap();
    accepted.validate_binding(&sealed.record.after).unwrap();
}
