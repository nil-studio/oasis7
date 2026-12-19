use super::*;
#[allow(clippy::duplicate_mod)]
#[path = "incremental_malformed_harness.rs"]
mod harness;

const NAME: &str = "completed_logistics_paths";
const OUTER: &str = " outer/path ";

fn schema() -> [u8; 32] {
    harness::padded_schema(b"oasis7.logistics.path.v1")
}

fn key(token: &[u8]) -> WorldFieldKeyV1 {
    harness::key(NAME, token)
}

fn column(name: &str) -> WorldFieldKeyV1 {
    harness::column(NAME, name)
}

macro_rules! member {
    ($store:expr,$memory:expr,$key:expr,$payload:expr) => {
        harness::write_member(
            $store,
            $memory,
            physical_scope(),
            logical(),
            NAME,
            &$key,
            $payload,
        )
    };
}

pub(super) fn original_child(
    store: &IncrementalPageStore,
    memory: &MemoryBudget,
    roots: &RootSetV1,
) -> (WorldFieldKeyV1, [u8; 32], StateRootV1) {
    harness::original_child(
        store,
        memory,
        roots,
        physical_scope(),
        logical(),
        harness::MalformedOuterSpec {
            field_name: NAME,
            outer_name: OUTER,
            schema_id: schema(),
        },
    )
}

fn child_changes(
    store: &IncrementalPageStore,
    memory: &MemoryBudget,
    child: StateRootV1,
    changes: Vec<(WorldFieldKeyV1, Option<[u8; 32]>)>,
) -> StateRootV1 {
    harness::child_changes(store, memory, physical_scope(), false, child, changes)
}

fn raw(
    store: &IncrementalPageStore,
    memory: &MemoryBudget,
    roots: &RootSetV1,
) -> Result<ReservedValue<LogisticsFamilyQualificationV1>, ValueTreeError> {
    let state = harness::open_state_session(store, physical_scope(), false);
    let values = store.value_session(physical_scope());
    qualify_logistics_family_v1(
        roots,
        &mut LogisticsFamilyReadContextV1 {
            state: &state,
            values: ValueReadContext {
                source: &values,
                memory,
                class: MemoryClass::Ordinary,
                io: &mut logical(),
            },
            key_work: &mut SemanticKeyBudget {
                bytes_remaining: 16 << 20,
            },
            semantic_bytes: 4096,
            record_bytes: 8192,
            max_payload_bytes: 4096,
            outer_scan: &mut StateScanBudget {
                nodes_remaining: 1_000_000,
                read_bytes_remaining: 256 << 20,
                leaves_remaining: 10_000,
            },
            take_state_error: || {
                state
                    .take_read_error()
                    .map(|_| ValueTreeError::Invalid("logistics malformed state"))
            },
            cancelled: || false,
        },
        &mut work(),
    )
}

pub(super) fn malformed_raw_and_changed_closures_are_rejected() {
    let memory = MemoryBudget::new(128 << 20, 16 << 20).unwrap();
    let _caller = memory.reserve(2 << 20, MemoryClass::Ordinary).unwrap();
    let dir = Directory::new();
    let store =
        IncrementalPageStore::create(&dir.0.join("pages"), memory.clone(), PageCompression::Raw)
            .unwrap();
    let source = source();
    let roots = seed(&store, &memory, &source);
    let qualification = raw(&store, &memory, &roots).unwrap();
    assert_eq!(qualification.record_counts(), [1, 2]);
    let (outer, _, child) = original_child(&store, &memory, &roots);
    let parent = parent(roots.clone());
    let live = parent.fence().unwrap();
    for case in 0..8 {
        let bad = match case {
            0 => {
                let row = member!(
                    &store,
                    &memory,
                    (((), "record"), "unknown_column"),
                    MemberPayloadRefV1::Unit
                );
                child_changes(
                    &store,
                    &memory,
                    child.clone(),
                    vec![(row.field_key, Some(row.value_root))],
                )
            }
            1 => {
                let row = member!(
                    &store,
                    &memory,
                    ((((), "record"), "route_ids"), "not-an-index"),
                    MemberPayloadRefV1::I64(17)
                );
                child_changes(
                    &store,
                    &memory,
                    child.clone(),
                    vec![(row.field_key, Some(row.value_root))],
                )
            }
            2 => child_changes(&store, &memory, child.clone(), vec![(key(&[0]), None)]),
            3 => child_changes(
                &store,
                &memory,
                child.clone(),
                vec![(column("settled_amount"), None)],
            ),
            4 => {
                let row = member!(
                    &store,
                    &memory,
                    ((((), "record"), "route_ids"), ()),
                    MemberPayloadRefV1::U64(4)
                );
                child_changes(
                    &store,
                    &memory,
                    child.clone(),
                    vec![(row.field_key, Some(row.value_root))],
                )
            }
            5 => {
                let count = member!(
                    &store,
                    &memory,
                    ((((), "record"), "route_ids"), ()),
                    MemberPayloadRefV1::U64(4)
                );
                let gap = member!(
                    &store,
                    &memory,
                    ((((), "record"), "route_ids"), 4u64),
                    MemberPayloadRefV1::Text("gap-tail")
                );
                child_changes(
                    &store,
                    &memory,
                    child.clone(),
                    vec![
                        (count.field_key, Some(count.value_root)),
                        (gap.field_key, Some(gap.value_root)),
                    ],
                )
            }
            6 => {
                let mut bad = child.clone();
                bad.leaf_count += 1;
                bad
            }
            _ => harness::swapped_leaf_paths(
                &store,
                &memory,
                physical_scope(),
                NAME,
                &child,
                "settled_amount",
                "remaining_recipe_amount",
            ),
        };
        let reference = harness::outer_reference(
            &store,
            &memory,
            physical_scope(),
            logical(),
            harness::MalformedOuterSpec {
                field_name: NAME,
                outer_name: OUTER,
                schema_id: schema(),
            },
            bad,
        );
        let bad_roots = harness::changed_roots(
            &store,
            &memory,
            physical_scope(),
            false,
            &roots,
            &outer,
            reference.value_root,
        );
        harness::assert_invalid_raw(raw(&store, &memory, &bad_roots), case);
        let (_state, record) = harness::seal_and_verify_generic(
            &store,
            &memory,
            (physical_scope(), false),
            (&parent, &live, tx_limits()),
            &outer,
            reference.value_root,
        );
        let values = store.value_session(physical_scope());
        let typed = verify_logistics_transition_v1(
            &parent,
            [0x93; 32],
            &record,
            &qualification,
            &mut LogisticsTransitionReadContextV1 {
                values: ValueReadContext {
                    source: &values,
                    memory: &memory,
                    class: MemoryClass::Ordinary,
                    io: &mut logical(),
                },
                key_work: &mut SemanticKeyBudget {
                    bytes_remaining: 16 << 20,
                },
                semantic_bytes: 4096,
                record_bytes: 8192,
                max_payload_bytes: 4096,
                cancelled: || false,
            },
            &mut work(),
        );
        harness::assert_invalid_typed(typed, case, "logistics");
    }
}
