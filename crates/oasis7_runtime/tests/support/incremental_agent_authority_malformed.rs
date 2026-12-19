use super::*;
#[allow(clippy::duplicate_mod)]
#[path = "incremental_malformed_harness.rs"]
mod harness;

const NAME: &str = "agent_intent_ledger";
const OUTER: &str = " outer intent ";

fn schema() -> [u8; 32] {
    harness::padded_schema(b"oasis7.agent.intent-ledger.v1")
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
    harness::child_changes(store, memory, physical_scope(), true, child, changes)
}

fn raw(
    store: &IncrementalPageStore,
    memory: &MemoryBudget,
    roots: &RootSetV1,
) -> Result<ReservedValue<AgentAuthorityFamilyQualificationV1>, ValueTreeError> {
    let state = harness::open_state_session(store, physical_scope(), true);
    let values = store.value_session(physical_scope());
    qualify_agent_authority_family_v1(
        roots,
        &mut WorldFieldReadContextV1 {
            root: &roots.state[0],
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
            take_state_error: || state.take_read_error().map(super::pages::state_error),
            cancelled: || false,
        },
        &mut work().scan,
        &mut work().scan,
        &mut 100_000,
        4096,
    )
}

#[test]
fn malformed_raw_and_changed_closures_are_rejected() {
    let memory = MemoryBudget::new(128 << 20, 16 << 20).unwrap();
    let _caller = memory.reserve(2 << 20, MemoryClass::Ordinary).unwrap();
    let dir = Directory::new();
    let store =
        IncrementalPageStore::create(&dir.0.join("pages"), memory.clone(), PageCompression::Raw)
            .unwrap();
    let source = source();
    let roots = seed(&store, &memory, &source);
    let qualification = raw(&store, &memory, &roots).unwrap();
    assert_eq!(qualification.record_counts(), [1, 1, 1]);
    let (outer, _, child) = original_child(&store, &memory, &roots);
    let parent = ExecutionParent {
        roots: roots.clone(),
        commit: [4; 32],
        authority: AuthorityBinding {
            token: [5; 32],
            epoch: 7,
        },
    };
    let live = parent.fence().unwrap();
    let cases: &[usize] = if cfg!(feature = "test_tier_full") {
        &[0, 1, 2, 3, 4, 5, 6]
    } else {
        &[0, 2, 4, 6]
    };
    for &case in cases {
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
                    (((), "record"), "schema_version"),
                    MemberPayloadRefV1::U64(u64::MAX)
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
                vec![(column("target_id"), None)],
            ),
            4 => {
                let row = member!(
                    &store,
                    &memory,
                    (((), "record"), "summary"),
                    MemberPayloadRefV1::Bool(false)
                );
                child_changes(
                    &store,
                    &memory,
                    child.clone(),
                    vec![(row.field_key, Some(row.value_root))],
                )
            }
            5 => {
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
                "logical_time",
                "event_seq",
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
            true,
            &roots,
            &outer,
            reference.value_root,
        );
        harness::assert_invalid_raw(raw(&store, &memory, &bad_roots), case);
        let (state, record) = harness::seal_and_verify_generic(
            &store,
            &memory,
            (physical_scope(), true),
            (
                &parent,
                &live,
                TransactionLimits {
                    max_reads: 32,
                    max_writes: 8,
                    max_facts: 4,
                    max_pending_node_bytes: 8 << 20,
                },
            ),
            &outer,
            reference.value_root,
        );
        let values = store.value_session(physical_scope());
        let verifier = TransitionVerifier {
            parent: &parent,
            operation: [0x93; 32],
            source: &state,
            memory: &memory,
            class: MemoryClass::Ordinary,
            max_pending_node_bytes: 8 << 20,
        };
        let typed = accept_agent_authority_transition_v1(
            &qualification,
            &verifier,
            &record,
            &mut WorldFieldReadContextV1 {
                root: &record.after.state[0],
                state: &state,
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
                take_state_error: || state.take_read_error().map(super::pages::state_error),
                cancelled: || false,
            },
            &mut work().scan,
            &mut 100_000,
            4096,
        );
        harness::assert_invalid_typed(typed, case, "agent authority");
    }
}
