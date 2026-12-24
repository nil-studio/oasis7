#![cfg_attr(not(feature = "test_tier_full"), allow(dead_code, unused_imports))]
use super::*;
use crate::{
    incremental_field_overlay::{WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1},
    incremental_value_mutation::ValueMutationContextV1,
};
use oasis7_formal_protocol::incremental_execution::*;
use std::cell::{Cell, RefCell};
struct Values<'a> {
    base: &'a Pages,
    extra: &'a RefCell<Pages>,
}
impl ValueNodeReader for Values<'_> {
    fn read_node(
        &self,
        id: &[u8; 32],
        max: usize,
        memory: &MemoryBudget,
        class: MemoryClass,
    ) -> Result<Arc<ReservedValue<Vec<u8>>>, ValueTreeError> {
        if let Some(page) = self.extra.borrow().0.get(id) {
            if page.len() > max {
                return Err(ValueTreeError::Invalid("point fixture bound"));
            }
            return Ok(page.clone());
        }
        self.base.read_node(id, max, memory, class)
    }
}
struct Sink<'a>(&'a RefCell<Pages>);
impl ValueNodeWriter for Sink<'_> {
    fn put_node(
        &mut self,
        id: [u8; 32],
        bytes: ReservedValue<Vec<u8>>,
    ) -> Result<(), ValueTreeError> {
        self.0.borrow_mut().put_node(id, bytes)
    }
}
macro_rules! overlay {
    ($tx:expr,$state:expr,$values:expr,$memory:expr,$io:expr,$keys:expr,$cancel:expr) => {
        WorldFieldOverlayContextV1 {
            transaction: $tx,
            values: ValueReadContext {
                source: $values,
                memory: $memory,
                class: MemoryClass::Ordinary,
                io: $io,
            },
            key_work: $keys,
            semantic_bytes: 1024,
            record_bytes: 1 << 20,
            take_state_error: || $state.take(),
            cancelled: $cancel,
        }
    };
}
fn parent(roots: &RootSetV1) -> ExecutionParent {
    ExecutionParent {
        roots: roots.clone(),
        commit: [1; 32],
        authority: AuthorityBinding {
            token: [2; 32],
            epoch: 3,
        },
    }
}
fn limits() -> TransactionLimits {
    TransactionLimits {
        max_reads: 64,
        max_writes: 16,
        max_facts: 4,
        max_pending_node_bytes: 8 << 20,
    }
}
fn request(agent: &str, field: AgentFieldV1, ordinal: u64) -> AgentSubtreeScalarRequestV1<'_> {
    AgentSubtreeScalarRequestV1 {
        agent,
        field,
        ordinal,
    }
}
#[test]
fn ordinary_scalars_preserve_same_transaction_optional_members_and_original_groups() {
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
        ExecutionTransaction::begin(parent.clone(), [4; 32], &state, &memory, limits()).unwrap();
    let mut read_io = io();
    let mut write_io = io();
    let mut keys = crate::incremental_semantic_key::SemanticKeyBudget {
        bytes_remaining: 1 << 20,
    };
    let mut sink = Sink(&extra);
    use AgentFieldV1 as F;
    use AgentScalarRefV1 as V;
    use AgentSubtreeValueV1 as O;
    macro_rules! edit {
        ($agent:expr,$field:expr,$ordinal:expr,$expected:expr,$after:expr) => {{
            let guard = tx.guard();
            change_agent_subtree_scalar_v1(
                AgentSubtreeCellChangeV1 {
                    query: AgentSubtreeQualifiedRequestV1 {
                        cell: request($agent, $field, $ordinal),
                        qualification: &proof,
                    },
                    expected: $expected,
                    after: $after,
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
                    cancelled: || false,
                },
                &guard,
                &live,
            )
            .unwrap()
        }};
    }
    macro_rules! get {
        ($agent:expr,$field:expr,$ordinal:expr) => {{
            let guard = tx.guard();
            read_agent_subtree_scalar_overlay_v1(
                AgentSubtreeQualifiedRequestV1 {
                    cell: request($agent, $field, $ordinal),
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
                &live,
            )
            .unwrap()
        }};
    }
    assert!(edit!(
        "agent β",
        F::IntentEventSeq,
        0,
        Some(V::U64(u64::MAX)),
        Some(V::U64(7))
    ));
    assert_eq!(get!("agent β", F::IntentEventSeq, 0), Some(O::U64(7)));
    assert_eq!(get!("agent α", F::ResourceAmount, 1), None);
    assert!(edit!(
        "agent α",
        F::ResourceAmount,
        1,
        None,
        Some(V::I64(0))
    ));
    assert_eq!(get!("agent α", F::ResourceAmount, 1), Some(O::I64(0)));
    assert!(edit!(
        "agent α",
        F::ResourceAmount,
        1,
        Some(V::I64(0)),
        None
    ));
    assert_eq!(get!("agent α", F::ResourceAmount, 1), None);
    assert_eq!(
        get!("agent β", F::IntentTarget, 0),
        Some(O::OptionalText(Some(0)))
    );
    assert!(edit!(
        "agent β",
        F::IntentTarget,
        0,
        Some(V::OptionalText(Some(""))),
        Some(V::OptionalText(None))
    ));
    assert_eq!(
        get!("agent β", F::IntentTarget, 0),
        Some(O::OptionalText(None))
    );
    assert!(edit!(
        "agent α",
        F::SlotLocked,
        0,
        Some(V::Bool(false)),
        Some(V::Bool(true))
    ));
    assert_eq!(get!("agent α", F::SlotLocked, 0), Some(O::Bool(true)));
    assert!(edit!(
        "agent α",
        F::ActivityReasonSummary,
        0,
        Some(V::OptionalText(None)),
        Some(V::OptionalText(Some("世界🙂")))
    ));
    assert_eq!(
        get!("agent α", F::ActivityReasonSummary, 0),
        Some(O::OptionalText(Some("世界🙂".len() as u64)))
    );
    assert!(!edit!("agent α", F::IntentSummary, 0, None, None));
    let guard = tx.guard();
    let sealed = tx.seal(&guard, &live, 1).unwrap();
    let verified = TransitionVerifier {
        parent: &parent,
        operation: [4; 32],
        source: &state,
        memory: &memory,
        class: MemoryClass::Ordinary,
        max_pending_node_bytes: 8 << 20,
    }
    .verify(&sealed.record)
    .unwrap();
    assert_eq!(verified.record.after, sealed.record.after);
    let accepted = accept_agent_subtree_transition_v1(
        &proof,
        &TransitionVerifier {
            parent: &parent,
            operation: [4; 32],
            source: &state,
            memory: &memory,
            class: MemoryClass::Ordinary,
            max_pending_node_bytes: 8 << 20,
        },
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
    assert_eq!(accepted.agent_count(), 2);
    assert_eq!(accepted.mailbox_reference_count(), 0);
}
#[cfg(feature = "test_tier_full")]
#[test]
fn public_getter_n_then_noop_n_plus_one_cancellation_poison_successful_prefix() {
    for write_channel in [false, true] {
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
            ExecutionTransaction::begin(parent, [5; 32], &state, &memory, limits()).unwrap();
        let mut read_io = io();
        let mut write_io = io();
        let mut keys = crate::incremental_semantic_key::SemanticKeyBudget {
            bytes_remaining: 1 << 20,
        };
        let mut sink = Sink(&extra);
        let guard = tx.guard();
        assert!(
            change_agent_subtree_scalar_v1(
                AgentSubtreeCellChangeV1 {
                    query: AgentSubtreeQualifiedRequestV1 {
                        cell: request("agent β", AgentFieldV1::IntentEventSeq, 0),
                        qualification: &proof
                    },
                    expected: Some(AgentScalarRefV1::U64(u64::MAX)),
                    after: Some(AgentScalarRefV1::U64(7)),
                    max_scalar_bytes: 128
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
        let n = Cell::new(0usize);
        let guard = tx.guard();
        let got = read_agent_subtree_scalar_overlay_v1(
            AgentSubtreeQualifiedRequestV1 {
                cell: request("agent β", AgentFieldV1::IntentLogicalTime, 0),
                qualification: &proof,
            },
            &mut overlay!(
                &mut tx,
                &state,
                &values,
                &memory,
                &mut read_io,
                &mut keys,
                || {
                    n.set(n.get() + 1);
                    false
                }
            ),
            128,
            &mut io::sink(),
            &guard,
            &live,
        )
        .unwrap();
        assert_eq!(got, Some(AgentSubtreeValueV1::U64(u64::MAX)));
        let count = Cell::new(0usize);
        let guard = tx.guard();
        let result = change_agent_subtree_scalar_v1(
            AgentSubtreeCellChangeV1 {
                query: AgentSubtreeQualifiedRequestV1 {
                    cell: request("agent β", AgentFieldV1::IntentLogicalTime, 0),
                    qualification: &proof,
                },
                expected: Some(AgentScalarRefV1::U64(u64::MAX)),
                after: Some(AgentScalarRefV1::U64(u64::MAX)),
                max_scalar_bytes: 128,
            },
            &mut overlay!(
                &mut tx,
                &state,
                &values,
                &memory,
                &mut read_io,
                &mut keys,
                || {
                    if write_channel {
                        false
                    } else {
                        count.set(count.get() + 1);
                        count.get() == n.get() + 1
                    }
                }
            ),
            &mut ValueMutationContextV1 {
                sink: &mut sink,
                memory: &memory,
                io: &mut write_io,
                cancelled: || {
                    if write_channel {
                        count.set(count.get() + 1);
                        count.get() == n.get() + 1
                    } else {
                        false
                    }
                },
            },
            &guard,
            &live,
        );
        assert!(matches!(
            result,
            Err(WorldFieldOverlayErrorV1::Value(ValueTreeError::Cancelled))
        ));
        assert_eq!(count.get(), n.get() + 1);
        let guard = tx.guard();
        assert!(matches!(
            tx.seal(&guard, &live, 1),
            Err(ExecutionError::Aborted)
        ));
        eprintln!(
            "agent getterN={} noopN+1={} writer={write_channel} prefixAborted",
            n.get(),
            count.get()
        );
    }
}

#[cfg(feature = "test_tier_full")]
#[test]
fn receiver_requires_option_flag_and_complete_original_group_delta() {
    for removed in [0usize, 1, 7] {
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
            ExecutionTransaction::begin(parent.clone(), [8; 32], &state, &memory, limits())
                .unwrap();
        let mut sink = Sink(&extra);
        let false_value = write_agent_scalar_stream_v1(
            AgentScalarRefV1::Bool(false),
            &mut ValueMutationContextV1 {
                sink: &mut sink,
                memory: &memory,
                io: &mut io(),
                cancelled: || false,
            },
        )
        .unwrap();
        let flag = AgentFieldKeyV1::new("agent α", AgentFieldV1::ActivityPresent, 0).unwrap();
        tx.write(
            AgentFieldV1::ActivityPresent.namespace(),
            flag.as_bytes(),
            Some(false_value.digest().unwrap()),
        )
        .unwrap();
        for field in AgentFieldV1::ALL
            .iter()
            .copied()
            .filter(|field| schema::group(*field) == schema::Group::Activity)
            .take(removed)
        {
            let key = AgentFieldKeyV1::new("agent α", field, 0).unwrap();
            tx.write(field.namespace(), key.as_bytes(), None).unwrap();
        }
        let guard = tx.guard();
        let sealed = tx.seal(&guard, &live, 1).unwrap();
        let verifier = TransitionVerifier {
            parent: &parent,
            operation: [8; 32],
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
        if removed == 7 {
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

#[path = "incremental_agent_subtree_point_replacement_and_rows_tests.rs"]
mod replacement_and_rows_tests;

#[path = "incremental_agent_subtree_row_noop_tests.rs"]
mod row_noop;

#[path = "incremental_agent_subtree_create_tests.rs"]
mod create_tests;

#[path = "incremental_agent_subtree_delete_tests.rs"]
mod delete_tests;

#[path = "incremental_agent_subtree_mailbox_tests.rs"]
mod mailbox_tests;

#[path = "incremental_agent_subtree_source_tests.rs"]
mod source_tests;

#[cfg(feature = "test_tier_full")]
#[test]
fn recovery_structure_cannot_mint_ordinary_balance_access() {
    let memory = MemoryBudget::new(64 << 20, 8 << 20).unwrap();
    let (pages, roots) = fixture::seed(&memory);
    let proof = fixture::qualify_class(&roots, &pages, &memory, 2, MemoryClass::Recovery).unwrap();
    assert_eq!(proof.allocation_class(), MemoryClass::Recovery);
    let before = memory.used();
    let mut wrong = roots.clone();
    wrong.world_id.push_str("wrong");
    assert_agent_subtree_point_err(
        &readmit_agent_subtree_structure_ordinary_v1(&proof, &wrong, &memory, || false),
        "readmit_agent_subtree_structure_ordinary_v1(&proof, &wrong, &memory, ...",
    );
    assert_agent_subtree_point_err(
        &readmit_agent_subtree_structure_ordinary_v1(
            &proof,
            &roots,
            &MemoryBudget::new(64 << 20, 8 << 20).unwrap(),
            || false,
        ),
        "readmit_agent_subtree_structure_ordinary_v1( &proof, &roots, &MemoryB...",
    );
    assert_agent_subtree_point_err(
        &readmit_agent_subtree_structure_ordinary_v1(&proof, &roots, &memory, || true),
        "readmit_agent_subtree_structure_ordinary_v1(&proof, &roots, &memory, ...",
    );
    let mut polls = 0;
    assert_agent_subtree_point_err(
        &readmit_agent_subtree_structure_ordinary_v1(&proof, &roots, &memory, || {
            polls += 1;
            polls == 2
        }),
        "readmit_agent_subtree_structure_ordinary_v1(&proof, &roots, &memory, ...",
    );
    assert_eq!(memory.used(), before);
    let full = memory
        .reserve((56 << 20) - memory.used(), MemoryClass::Ordinary)
        .unwrap();
    assert!(matches!(
        readmit_agent_subtree_structure_ordinary_v1(&proof, &roots, &memory, || false),
        Err(ValueTreeError::Memory(_))
    ));
    drop(full);
    let ordinary =
        readmit_agent_subtree_structure_ordinary_v1(&proof, &roots, &memory, || false).unwrap();
    assert_eq!(ordinary.allocation_class(), MemoryClass::Ordinary);
    assert_agent_subtree_point_err(
        &readmit_agent_subtree_structure_ordinary_v1(&ordinary, &roots, &memory, || false),
        "readmit_agent_subtree_structure_ordinary_v1(&ordinary, &roots, &memor...",
    );
    let state = fixture::State::new(&pages, &memory);
    let parent = parent(&roots);
    let live = parent.fence().unwrap();
    let extra = RefCell::new(Pages::default());
    let values = Values {
        base: &pages,
        extra: &extra,
    };
    let mut sink = Sink(&extra);
    let mut tx =
        ExecutionTransaction::begin(parent.clone(), [4; 32], &state, &memory, limits()).unwrap();
    let guard = tx.guard();
    let mut io = io();
    let mut write_io = super::io();
    let mut keys = crate::incremental_semantic_key::SemanticKeyBudget {
        bytes_remaining: 1 << 20,
    };
    change_agent_subtree_scalar_v1(
        AgentSubtreeCellChangeV1 {
            query: AgentSubtreeQualifiedRequestV1 {
                cell: request("agent α", AgentFieldV1::ResourceAmount, 0),
                qualification: &ordinary,
            },
            expected: Some(AgentScalarRefV1::I64(77)),
            after: Some(AgentScalarRefV1::I64(76)),
            max_scalar_bytes: 64,
        },
        &mut overlay!(
            &mut tx,
            &state,
            &values,
            &memory,
            &mut io,
            &mut keys,
            || false
        ),
        &mut ValueMutationContextV1 {
            sink: &mut sink,
            memory: &memory,
            io: &mut write_io,
            cancelled: || false,
        },
        &guard,
        &live,
    )
    .unwrap();
    let guard = tx.guard();
    let result = read_agent_subtree_scalar_overlay_v1(
        AgentSubtreeQualifiedRequestV1 {
            cell: request("agent α", AgentFieldV1::ResourceAmount, 1),
            qualification: &proof,
        },
        &mut overlay!(
            &mut tx,
            &state,
            &values,
            &memory,
            &mut io,
            &mut keys,
            || false
        ),
        64,
        &mut std::io::sink(),
        &guard,
        &live,
    );
    assert_agent_subtree_point_err(&result, "Recovery structure minted ordinary balance access");
    let guard = tx.guard();
    assert!(matches!(
        tx.seal(&guard, &live, 0),
        Err(ExecutionError::Aborted)
    ));
    drop(proof);
    let mut tx = ExecutionTransaction::begin(parent, [5; 32], &state, &memory, limits()).unwrap();
    let guard = tx.guard();
    assert_eq!(
        read_agent_subtree_scalar_overlay_v1(
            AgentSubtreeQualifiedRequestV1 {
                cell: request("agent α", AgentFieldV1::ResourceAmount, 0),
                qualification: &ordinary
            },
            &mut overlay!(&mut tx, &state, &pages, &memory, &mut io, &mut keys, || {
                false
            }),
            64,
            &mut std::io::sink(),
            &guard,
            &live
        )
        .unwrap(),
        Some(AgentSubtreeValueV1::I64(77))
    );
}

#[path = "incremental_agent_current_presence_tests.rs"]
mod current_presence_tests;

fn assert_agent_subtree_point_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
