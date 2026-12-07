use super::*;
use oasis7_formal_protocol::{
    incremental_execution::{
        AuthorityBinding, ExecutionError, ExecutionParent, ExecutionTransaction, TransactionLimits,
    },
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_runtime::incremental_field_overlay::{
    WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1,
};
use std::{cell::Cell, sync::Arc};
struct Writer<'a, W> {
    source: &'a mut W,
    enabled: &'a Cell<bool>,
    written: &'a Cell<usize>,
    cancel: &'a Cell<bool>,
    mode: usize,
    option: bool,
    batches: &'a Cell<usize>,
}
impl<W: ValueNodeReader> ValueNodeReader for Writer<'_, W> {
    fn read_node(
        &self,
        id: &[u8; 32],
        max: usize,
        memory: &MemoryBudget,
        class: MemoryClass,
    ) -> Result<Arc<ReservedValue<Vec<u8>>>, ValueTreeError> {
        self.source.read_node(id, max, memory, class)
    }
}
impl<W: ValueNodeWriter> ValueNodeWriter for Writer<'_, W> {
    fn put_node(
        &mut self,
        id: [u8; 32],
        bytes: ReservedValue<Vec<u8>>,
    ) -> Result<(), ValueTreeError> {
        if self.enabled.get() && !self.option && self.mode == 2 && self.written.get() == 1 {
            return Err(ValueTreeError::Io(std::io::Error::other(
                "diplomacy injected put",
            )));
        }
        self.source.put_node(id, bytes)?;
        if self.enabled.get() {
            self.written.set(self.written.get() + 1);
            if self.mode == 1 && !self.option {
                self.cancel.set(true);
            }
        }
        Ok(())
    }
}
impl<W: StatePageWriter> StatePageWriter for Writer<'_, W> {
    fn put_state_pages_cancelled(
        &mut self,
        delta: &ReservedValue<StateDeltaV1>,
        memory: &MemoryBudget,
        cancel: &mut dyn FnMut() -> bool,
    ) -> Result<(), ValueTreeError> {
        self.source
            .put_state_pages_cancelled(delta, memory, cancel)?;
        if self.enabled.get() {
            self.batches.set(self.batches.get() + 1);
            if self.option && self.mode == 1 {
                self.cancel.set(true);
            }
            if self.option && self.mode == 2 {
                return Err(ValueTreeError::Io(std::io::Error::other(
                    "after actual Option flag state batch",
                )));
            }
        }
        Ok(())
    }
}
#[test]
fn final_noop_and_real_put_failures_poison_a_successful_typed_prefix() {
    fault_cases(false, false);
}
#[test]
fn point_scalar_final_noop_and_real_put_failures_poison_a_successful_typed_prefix() {
    fault_cases(true, false);
}
#[test]
fn option_flag_batch_then_failure_never_publishes_half_a_column() {
    fault_cases(true, true);
}
fn fault_cases(point: bool, option: bool) {
    let final_noop = Cell::new(0usize);
    // Baseline measures the public callback boundary; subsequent identical NoOp
    // cancels exactly at its observed final check (no production test hook).
    for mode in 0..7 {
        let directory = Directory::new();
        let memory = MemoryBudget::new(64 << 20, 8 << 20).unwrap();
        let store = IncrementalPageStore::create(
            &directory.0.join("fault"),
            memory.clone(),
            PageCompression::Raw,
        )
        .unwrap();
        let before = build(
            &store,
            &memory,
            &produce(&store, &memory, &WorldState::default()),
        );
        let parent = ExecutionParent {
            roots: roots(&before),
            commit: [4; 32],
            authority: AuthorityBinding {
                token: [5; 32],
                epoch: 7,
            },
        };
        let live = parent.fence().unwrap();
        let mut state = store
            .state_session(physical(), MemoryClass::Ordinary)
            .unwrap();
        if !cfg!(feature = "test_tier_full") {
            state = state.with_read_memo(256, 1 << 20).unwrap();
        }
        let values = store.value_session(physical());
        let mut io = logical();
        let mut keys = SemanticKeyBudget {
            bytes_remaining: 1 << 20,
        };
        let mut read = fixed!(&before, &state, &values, &memory, &mut io, &mut keys);
        let family = qualify_diplomacy_family_v1(
            &parent.roots,
            &mut read,
            &mut scan(),
            &mut scan(),
            &mut 8192,
            165,
        )
        .unwrap();
        let mut tx = ExecutionTransaction::begin(
            parent.clone(),
            [6; 32],
            &state,
            &memory,
            TransactionLimits {
                max_reads: 160,
                max_writes: 96,
                max_facts: 4,
                max_pending_node_bytes: 4 << 20,
            },
        )
        .unwrap();
        let active = Cell::new(false);
        let callbacks = Cell::new(0usize);
        let cancelled = Cell::new(false);
        let written = Cell::new(0usize);
        let batches = Cell::new(0usize);
        let mut overlay_io = logical();
        let mut overlay_keys = SemanticKeyBudget {
            bytes_remaining: 1 << 20,
        };
        let mut overlay = WorldFieldOverlayContextV1 {
            transaction: &mut tx,
            values: ValueReadContext {
                source: &values,
                memory: &memory,
                class: MemoryClass::Ordinary,
                io: &mut overlay_io,
            },
            key_work: &mut overlay_keys,
            semantic_bytes: 1024,
            record_bytes: 8192,
            take_state_error: || state.take_read_error().map(state_error),
            cancelled: || {
                if active.get() {
                    callbacks.set(callbacks.get() + 1);
                    if mode == 3 && callbacks.get() >= final_noop.get() {
                        return true;
                    }
                }
                cancelled.get()
            },
        };
        let mut backend = store.value_session(physical());
        let mut writer = Writer {
            source: &mut backend,
            enabled: &active,
            written: &written,
            cancel: &cancelled,
            mode,
            option,
            batches: &batches,
        };
        let mut write_io = logical();
        let mut write_keys = SemanticKeyBudget {
            bytes_remaining: 1 << 20,
        };
        let mut write = MemberRecordWriteContext {
            sink: &mut writer,
            memory: &memory,
            io: &mut write_io,
            key_work: &mut write_keys,
            limits: limits(),
            cancelled: || false,
        };
        let mut alliance = source().alliances.remove(KEY).unwrap();
        alliance.members.clear();
        let guard = overlay.transaction.guard();
        let mut proof = create_qualified_diplomacy_empty_v1(
            DiplomacyEmptyCreateV1 {
                id: KEY,
                source: DiplomacySourceV1::Alliance(&alliance),
                family: &family,
                max_pending_node_bytes: 4 << 20,
            },
            &mut overlay,
            &mut write,
            &guard,
            &live,
            &mut 128,
        )
        .unwrap();
        if point {
            let guard = overlay.transaction.guard();
            proof = change_qualified_diplomacy_scalar_v1(
                DiplomacyScalarChangeV1 {
                    field: DiplomacyFieldV1::Alliances,
                    id: KEY,
                    column: DiplomacyScalarV1::Alliance(AllianceScalarV1::FormedAt),
                    qualification: &proof,
                    expected: Some(DiplomacyScalarValueV1::U64(u64::MAX)),
                    after: Some(DiplomacyScalarValueV1::U64(0)),
                    max_current_payload_bytes: 165,
                    max_pending_node_bytes: 4 << 20,
                },
                &mut overlay,
                &mut write,
                &guard,
                &live,
            )
            .unwrap()
            .unwrap();
            alliance.formed_at = 0;
        }
        if option {
            let crisis = source().crises.remove(KEY).unwrap();
            let guard = overlay.transaction.guard();
            proof = create_qualified_diplomacy_empty_v1(
                DiplomacyEmptyCreateV1 {
                    id: KEY,
                    source: DiplomacySourceV1::Crisis(&crisis),
                    family: &family,
                    max_pending_node_bytes: 4 << 20,
                },
                &mut overlay,
                &mut write,
                &guard,
                &live,
                &mut 128,
            )
            .unwrap();
        }
        let prefix_recipes = std::fs::read_dir(store.root().join("recipes"))
            .unwrap()
            .count();
        assert!(prefix_recipes > 0);
        let mut after = alliance.clone();
        if matches!(mode, 1 | 2) {
            after.charter = "new-value".into();
        }
        active.set(true);
        callbacks.set(0);
        written.set(0);
        if mode == 4 {
            overlay.values.io.nodes_remaining = 0;
        }
        if mode == 5 {
            overlay.key_work.bytes_remaining = 0;
        }
        let guard = overlay.transaction.guard();
        let result = if point {
            change_qualified_diplomacy_scalar_v1(
                DiplomacyScalarChangeV1 {
                    field: if option {
                        DiplomacyFieldV1::Crises
                    } else {
                        DiplomacyFieldV1::Alliances
                    },
                    id: KEY,
                    column: if option {
                        DiplomacyScalarV1::Crisis(CrisisScalarV1::Strategy)
                    } else {
                        DiplomacyScalarV1::Alliance(AllianceScalarV1::Charter)
                    },
                    qualification: &proof,
                    expected: if mode == 6 {
                        Some(DiplomacyScalarValueV1::U64(0))
                    } else if option {
                        None
                    } else {
                        Some(DiplomacyScalarValueV1::Text(""))
                    },
                    after: if matches!(mode, 1 | 2) {
                        Some(DiplomacyScalarValueV1::Text("new-value"))
                    } else if option {
                        None
                    } else {
                        Some(DiplomacyScalarValueV1::Text(""))
                    },
                    max_current_payload_bytes: 165,
                    max_pending_node_bytes: 4 << 20,
                },
                &mut overlay,
                &mut write,
                &guard,
                &live,
            )
        } else if mode == 6 {
            change_qualified_diplomacy_member_v1(
                DiplomacyMemberChangeV1 {
                    field: DiplomacyFieldV1::Alliances,
                    id: KEY,
                    qualification: &proof,
                    expected_length: 1,
                    ordinal: 1,
                    expected: None,
                    after: Some(DiplomacyMemberV1::Alliance("hole")),
                    max_current_payload_bytes: 165,
                    max_pending_node_bytes: 4 << 20,
                },
                &mut overlay,
                &mut write,
                &guard,
                &live,
            )
        } else {
            change_qualified_diplomacy_scalars_v1(
                DiplomacyScalarsChangeV1 {
                    id: KEY,
                    qualification: &proof,
                    expected: DiplomacySourceV1::Alliance(&alliance),
                    after: DiplomacySourceV1::Alliance(&after),
                    max_current_payload_bytes: 165,
                    max_pending_node_bytes: 4 << 20,
                },
                &mut overlay,
                &mut write,
                &guard,
                &live,
            )
        };
        match mode {
            0 => {
                assert!(result.unwrap().is_none());
                assert_eq!(written.get(), 0);
                assert!(callbacks.get() > 1);
                final_noop.set(callbacks.get());
                eprintln!(
                    "public final NoOp point={point} option={option} callback={}",
                    callbacks.get()
                );
                continue;
            }
            1 | 3 => assert!(
                matches!(
                    result,
                    Err(WorldFieldOverlayErrorV1::Value(ValueTreeError::Cancelled)
                        | WorldFieldOverlayErrorV1::Member(MemberRecordError::Value(
                            ValueTreeError::Cancelled
                        )))
                ),
                "mode {mode}: {result:?}, puts={}",
                written.get()
            ),
            2 => assert!(
                matches!(
                    result,
                    Err(WorldFieldOverlayErrorV1::Value(ValueTreeError::Io(_))
                        | WorldFieldOverlayErrorV1::Member(MemberRecordError::Value(
                            ValueTreeError::Io(_)
                        )))
                ),
                "mode {mode}: {result:?}, puts={}",
                written.get()
            ),
            4 | 5 => assert!(
                matches!(
                    result,
                    Err(WorldFieldOverlayErrorV1::Value(
                        ValueTreeError::ResourceLimited(_)
                    ))
                ),
                "mode {mode}: {result:?}"
            ),
            6 => assert!(matches!(
                result,
                Err(WorldFieldOverlayErrorV1::Value(ValueTreeError::Invalid(_)))
            )),
            _ => unreachable!(),
        }
        if matches!(mode, 1 | 2) {
            assert_eq!(written.get(), if option { 4 } else { 1 });
            if option {
                assert_eq!(
                    batches.get(),
                    1,
                    "the Option flag StateDelta batch really completed before failure"
                );
            }
            assert!(
                std::fs::read_dir(store.root().join("recipes"))
                    .unwrap()
                    .count()
                    > prefix_recipes,
                "new real put after successful prefix"
            );
        }
        if mode == 3 {
            assert_eq!(callbacks.get(), final_noop.get());
            assert_eq!(written.get(), 0);
        }
        let guard = overlay.transaction.guard();
        assert!(matches!(
            tx.seal(&guard, &live, 1),
            Err(ExecutionError::Aborted)
        ));
    }
}

#[test]
fn current_crisis_reads_real_physical_overlay_after_scalar_update() {
    // This is a real physical page-store consumer of the Current opener.
    // It does not mint a GEN/Host/Accepted capability or execute ResolveCrisis.
    let directory = Directory::new();
    let memory = MemoryBudget::new(64 << 20, 8 << 20).unwrap();
    let store = IncrementalPageStore::create(
        &directory.0.join("current-crisis"),
        memory.clone(),
        PageCompression::Raw,
    )
    .unwrap();
    let original = source();
    let before = build(&store, &memory, &produce(&store, &memory, &original));
    let parent = ExecutionParent {
        roots: roots(&before),
        commit: [84; 32],
        authority: AuthorityBinding {
            token: [85; 32],
            epoch: 7,
        },
    };
    let live = parent.fence().unwrap();
    let mut state = store
        .state_session(physical(), MemoryClass::Ordinary)
        .unwrap();
    if !cfg!(feature = "test_tier_full") {
        state = state.with_read_memo(256, 1 << 20).unwrap();
    }
    let values = store.value_session(physical());
    let mut io = logical();
    let mut keys = SemanticKeyBudget {
        bytes_remaining: 1 << 20,
    };
    let family = {
        let mut read = fixed!(&before, &state, &values, &memory, &mut io, &mut keys);
        qualify_diplomacy_family_v1(
            &parent.roots,
            &mut read,
            &mut scan(),
            &mut scan(),
            &mut 8192,
            4096,
        )
        .unwrap()
    };

    let mut tx = ExecutionTransaction::begin(
        parent.clone(),
        [86; 32],
        &state,
        &memory,
        TransactionLimits {
            max_reads: 160,
            max_writes: 96,
            max_facts: 4,
            max_pending_node_bytes: 4 << 20,
        },
    )
    .unwrap();
    let mut io = logical();
    let mut keys = SemanticKeyBudget {
        bytes_remaining: 1 << 20,
    };
    let mut scan_work = scan();
    let mut cells = 8192;
    let guard = tx.guard();
    let current = {
        let mut read = fixed!(&before, &state, &values, &memory, &mut io, &mut keys);
        open_current_diplomacy_crisis_record_v1(
            KEY,
            &family,
            &parent.roots,
            &mut tx,
            &mut read,
            &mut scan_work,
            &mut cells,
            4096,
            &guard,
            &live,
        )
        .unwrap()
        .unwrap()
    };
    assert_ne!(KEY, original.crises[KEY].crisis_id);

    let mut backend = store.value_session(physical());
    let mut write_io = logical();
    let mut write_keys = SemanticKeyBudget {
        bytes_remaining: 1 << 20,
    };
    let mut write = MemberRecordWriteContext {
        sink: &mut backend,
        memory: &memory,
        io: &mut write_io,
        key_work: &mut write_keys,
        limits: limits(),
        cancelled: || false,
    };
    let guard = tx.guard();
    let changed = {
        let mut overlay = WorldFieldOverlayContextV1 {
            transaction: &mut tx,
            values: ValueReadContext {
                source: &values,
                memory: &memory,
                class: MemoryClass::Ordinary,
                io: &mut io,
            },
            key_work: &mut keys,
            semantic_bytes: 1024,
            record_bytes: 8192,
            take_state_error: || state.take_read_error().map(state_error),
            cancelled: || false,
        };
        change_qualified_diplomacy_scalar_v1(
            DiplomacyScalarChangeV1 {
                field: DiplomacyFieldV1::Crises,
                id: KEY,
                column: DiplomacyScalarV1::Crisis(CrisisScalarV1::Strategy),
                qualification: &current,
                expected: None,
                after: Some(DiplomacyScalarValueV1::Text("patched-current")),
                max_current_payload_bytes: 8192,
                max_pending_node_bytes: 4 << 20,
            },
            &mut overlay,
            &mut write,
            &guard,
            &live,
        )
        .unwrap()
        .unwrap()
    };
    assert_ne!(changed.root(), current.root());

    let guard = tx.guard();
    let reopened = {
        let mut read = fixed!(&before, &state, &values, &memory, &mut io, &mut keys);
        open_current_diplomacy_crisis_record_v1(
            KEY,
            &family,
            &parent.roots,
            &mut tx,
            &mut read,
            &mut scan_work,
            &mut cells,
            4096,
            &guard,
            &live,
        )
        .unwrap()
        .unwrap()
    };
    assert_eq!(reopened.root(), changed.root());

    let mut actual = Vec::new();
    {
        let mut point = fixed!(
            reopened.root(),
            &state,
            &values,
            &memory,
            &mut io,
            &mut keys
        );
        assert_eq!(
            read_qualified_diplomacy_scalar_v1(
                KEY,
                DiplomacyFieldV1::Crises,
                DiplomacyScalarV1::Crisis(CrisisScalarV1::Strategy),
                &reopened,
                &mut point,
                4096,
                &mut actual,
            )
            .unwrap(),
            Some(DiplomacyValueV1::Text {
                utf8_bytes: "patched-current".len() as u64
            })
        );
    }
    assert_eq!(actual, b"patched-current");
    assert!(cells < 8192);
    let guard = tx.guard();
    tx.seal(&guard, &live, 1).unwrap();
}
