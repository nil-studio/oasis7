use super::*;
use crate::overlay_suite_support::{
    default_field_overlay_tx_limits, make_parent_with_roots, reopen_cold_store_for_classes,
    run_field_overlay_poison_case, seal_verify_and_persist_transition,
};
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_world_incremental::incremental_field_overlay::{
    WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1,
};
use std::path::Path;

pub(super) fn exercise(path: &Path, compression: PageCompression, roots: &[Vec<u8>; 5]) {
    use WorldTextMapFieldV1 as F;
    let after = {
        let memory = MemoryBudget::new(32 << 20, 1 << 20).unwrap();
        let _requests = memory.reserve(64 << 10, MemoryClass::Ordinary).unwrap();
        let store =
            IncrementalPageStore::open(path, memory.clone(), compression, MemoryClass::Ordinary)
                .unwrap();
        let parent = make_parent_with_roots(
            "text-maps",
            roots[..2]
                .iter()
                .map(|bytes| StateRootV1::from_canonical_bytes(bytes).unwrap()),
        );
        let live = parent.fence().unwrap();
        let limits = default_field_overlay_tx_limits();
        let state = store
            .state_session(physical(), MemoryClass::Ordinary)
            .unwrap();
        let mut transaction =
            ExecutionTransaction::begin(parent.clone(), [6; 32], &state, &memory, limits).unwrap();
        let values = store.value_session(physical());
        let mut writer = store.value_session(physical());
        {
            let mut read = WorldFieldOverlayContextV1 {
                transaction: &mut transaction,
                values: ValueReadContext {
                    source: &values,
                    memory: &memory,
                    class: MemoryClass::Ordinary,
                    io: &mut logical(),
                },
                key_work: &mut SemanticKeyBudget {
                    bytes_remaining: 8192,
                },
                semantic_bytes: 1024,
                record_bytes: 8192,
                take_state_error: || {
                    state.take_read_error().map(|e| {
                        eprintln!("text overlay state: {e:?}");
                        ValueTreeError::Invalid("state page failure")
                    })
                },
                cancelled: || false,
            };
            let mut write = MemberRecordWriteContext {
                sink: &mut writer,
                memory: &memory,
                io: &mut logical(),
                key_work: &mut SemanticKeyBudget {
                    bytes_remaining: 8192,
                },
                limits: MemberRecordLimitsV1 {
                    semantic_bytes: 1024,
                    payload_bytes: 128,
                    record_bytes: 8192,
                },
                cancelled: || false,
            };
            for (field, key, expected, after, changed) in [
                (
                    F::ModuleArtifactOwners,
                    "artifact",
                    Some(" Agent\0é "),
                    Some("owner-é"),
                    true,
                ),
                (F::ModuleArtifactOwners, "", Some(""), None, true),
                (F::ModuleArtifactOwners, "", None, Some(""), true),
                (
                    F::NodeIdentityBindings,
                    "n",
                    Some("Key-A"),
                    Some("Key-B"),
                    true,
                ),
                (F::NodeIdentityBindings, "n", Some("Key-B"), None, true),
                (
                    F::NodeIdentityBindings,
                    "empty",
                    Some(""),
                    Some("身份"),
                    true,
                ),
                (
                    F::NodeMainTokenAccountBindings,
                    "n",
                    Some("acct"),
                    Some("acct"),
                    false,
                ),
                (F::NodeMainTokenAccountBindings, "new", None, Some(""), true),
                (
                    F::NodeMainTokenAccountBindings,
                    "new",
                    Some(""),
                    Some("账户"),
                    true,
                ),
            ] {
                let guard = read.transaction.guard();
                assert_eq!(
                    change_world_text_map_overlay_v1(
                        WorldTextMapChangeV1 {
                            field,
                            key,
                            expected,
                            after,
                            max_current_payload_bytes: 128,
                        },
                        &mut read,
                        &mut write,
                        &guard,
                        &live,
                    )
                    .unwrap_or_else(|e| panic!("text update {field:?}/{key}: {e:?}")),
                    changed
                );
                let mut output = Vec::with_capacity(128);
                assert_eq!(
                    read_world_text_map_overlay_v1(field, key, &mut read, 128, &mut output)
                        .unwrap(),
                    after.map(|s| s.len() as u64)
                );
                assert_eq!(output, after.unwrap_or("").as_bytes());
            }
        }
        let sealed = seal_verify_and_persist_transition(
            transaction,
            &live,
            &parent,
            &store,
            physical(),
            &memory,
            &mut writer,
        );
        assert_eq!(sealed.record.reads.len(), 9);
        assert_eq!(sealed.record.writes.len(), 4);
        assert_eq!(
            sealed
                .record
                .writes
                .iter()
                .filter(|w| w.namespace == Ns::Authorization)
                .count(),
            3
        );
        // Every failure follows a successful contribution, so a failure must
        // poison the whole transaction rather than leave a sealable prefix.
        for case in 0..17 {
            let mut case_parent = parent.clone();
            if (9..12).contains(&case) {
                *case_parent
                    .roots
                    .state
                    .iter_mut()
                    .find(|r| r.namespace == Ns::Authorization)
                    .unwrap() = StateRootV1::from_canonical_bytes(&roots[case - 7]).unwrap();
            }
            run_field_overlay_poison_case!(
                store: store,
                values: values,
                writer: writer,
                memory: memory,
                case_parent: case_parent,
                limits: limits,
                payload_bytes: 128,
                foreign_op: (case == 14).then_some([8; 32]),
                case: case,
                |case_live, alien, foreign, read, write, cancelled, armed, put, read_checks, write_checks, cancel_at| {
                    let stale = read.transaction.guard();
                    assert!(
                        change_world_text_map_overlay_v1(
                            WorldTextMapChangeV1 {
                                field: F::ModuleArtifactOwners,
                                key: "artifact",
                                expected: Some(" Agent\0é "),
                                after: Some("first"),
                                max_current_payload_bytes: 128,
                            },
                            &mut read,
                            &mut write,
                            &stale,
                            &case_live,
                        )
                        .unwrap()
                    );
                    if case == 16 {
                        let before = read_checks.get();
                        assert_eq!(
                            read_world_text_map_overlay_v1(
                                F::NodeIdentityBindings,
                                "n",
                                &mut read,
                                128,
                                &mut io::sink(),
                            )
                            .unwrap(),
                            Some(5)
                        );
                        let complete_read_checks = read_checks.get() - before;
                        assert!(complete_read_checks > 0);
                        cancel_at.set(Some(complete_read_checks + 1));
                    }
                    let guard = if case == 14 {
                        foreign.unwrap()
                    } else if case == 3 {
                        stale
                    } else {
                        read.transaction.guard()
                    };
                    let expected = match case {
                        0 => Some("Key-X"),
                        1 => Some("Key"),
                        2 => Some("Key-A-extra"),
                        4 => None,
                        _ => Some("Key-A"),
                    };
                    if case == 5 {
                        write.limits.payload_bytes = 0;
                    }
                    if case == 6 {
                        cancelled.set(true);
                    }
                    if case == 8 {
                        read.values.io.nodes_remaining = 0;
                    }
                    if case == 12 {
                        write.memory = &alien;
                    }
                    if case == 13 {
                        read.values.class = MemoryClass::Recovery;
                    }
                    if case == 15 {
                        armed.set(true);
                    }
                    let result = change_world_text_map_overlay_v1(
                        WorldTextMapChangeV1 {
                            field: F::NodeIdentityBindings,
                            key: "n",
                            expected,
                            after: Some(if case == 16 { "Key-A" } else { "next" }),
                            max_current_payload_bytes: if case == 7 { 0 } else { 128 },
                        },
                        &mut read,
                        &mut write,
                        &guard,
                        &case_live,
                    );
                    assert!(result.is_err(), "case {case}");
                    if case == 16 {
                        assert_eq!(write_checks.get(), cancel_at.get().unwrap());
                        assert!(matches!(
                            result,
                            Err(WorldFieldOverlayErrorV1::Value(ValueTreeError::Cancelled))
                        ));
                    }
                    if case == 15 {
                        assert!(put.get(), "cancel only after a real provisional value put");
                        assert!(matches!(
                            result,
                            Err(WorldFieldOverlayErrorV1::Value(ValueTreeError::Cancelled))
                                | Err(WorldFieldOverlayErrorV1::Member(MemberRecordError::Value(
                                    ValueTreeError::Cancelled
                                )))
                        ));
                    }
                }
            );
        }
        sealed.record.after.clone()
    };
    // Close the entire preparation store/pool before cold old/new root reads.
    reopen_cold_store_for_classes(path, compression, true, |class, memory, store| {
        let reader = Reader {
            store,
            memory,
            class,
            state_io: physical(),
        };
        for (field, key, old, new) in [
            (
                F::ModuleArtifactOwners,
                "artifact",
                Some(" Agent\0é "),
                Some("owner-é"),
            ),
            (F::ModuleArtifactOwners, "", Some(""), Some("")),
            (F::NodeIdentityBindings, "n", Some("Key-A"), None),
            (F::NodeIdentityBindings, "empty", Some(""), Some("身份")),
            (
                F::NodeMainTokenAccountBindings,
                "n",
                Some("acct"),
                Some("acct"),
            ),
            (F::NodeMainTokenAccountBindings, "new", None, Some("账户")),
        ] {
            let old_root = StateRootV1::from_canonical_bytes(
                &roots[usize::from(field.namespace() == Ns::Authorization)],
            )
            .unwrap();
            let new_root = after
                .state
                .iter()
                .find(|r| r.namespace == field.namespace())
                .unwrap();
            for (root, expected) in [(&old_root, old), (new_root, new)] {
                let mut output = Vec::with_capacity(128);
                assert_eq!(
                    reader
                        .read(root, field, key, 128, &mut output, || false)
                        .unwrap(),
                    expected.map(|s| s.len() as u64)
                );
                assert_eq!(output, expected.unwrap_or("").as_bytes());
            }
        }
    });
}
