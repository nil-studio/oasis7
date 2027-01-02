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

fn main_balance(id: &str, [a, b, c, d]: [u128; 4]) -> WorldBalanceRefV1<'_> {
    WorldBalanceRefV1::MainToken {
        account_id: id,
        liquid_balance: a,
        vested_balance: b,
        restricted_starter_claim_balance: c,
        restricted_fee_grant_balance: d,
    }
}

fn node_balance(id: &str, [a, b, c]: [u64; 3]) -> WorldBalanceRefV1<'_> {
    WorldBalanceRefV1::NodeAsset {
        node_id: id,
        power_credit_balance: a,
        total_minted_credits: b,
        total_burned_credits: c,
    }
}

fn expected_summary(balance: WorldBalanceRefV1<'_>) -> WorldBalanceReadV1 {
    match balance {
        WorldBalanceRefV1::MainToken {
            account_id,
            liquid_balance,
            vested_balance,
            restricted_starter_claim_balance,
            restricted_fee_grant_balance,
        } => WorldBalanceReadV1::MainToken {
            identity_utf8_bytes: account_id.len() as u64,
            liquid_balance,
            vested_balance,
            restricted_starter_claim_balance,
            restricted_fee_grant_balance,
        },
        WorldBalanceRefV1::NodeAsset {
            node_id,
            power_credit_balance,
            total_minted_credits,
            total_burned_credits,
        } => WorldBalanceReadV1::NodeAsset {
            identity_utf8_bytes: node_id.len() as u64,
            power_credit_balance,
            total_minted_credits,
            total_burned_credits,
        },
    }
}

fn expected_identity(balance: Option<WorldBalanceRefV1<'_>>) -> &str {
    match balance {
        Some(WorldBalanceRefV1::MainToken { account_id, .. }) => account_id,
        Some(WorldBalanceRefV1::NodeAsset { node_id, .. }) => node_id,
        None => "",
    }
}

pub(super) fn exercise(path: &Path, compression: PageCompression, roots: &[Vec<u8>]) {
    use WorldBalanceFieldV1 as F;
    let original_main = main_balance(" 原\0é ", [0, u128::from(u64::MAX), 17, 29]);
    let original_empty = main_balance("", [u128::from(u64::MAX), 0, 1, 3]);
    let original_node = node_balance("账户", [u64::MAX, 17, 0]);
    let original_zero = node_balance("", [0, 0, 0]);
    let new_main = main_balance("owner-é", [7, u128::MAX, 9, 11]);
    let final_main = main_balance("", [0, 0, 0, 0]);
    let new_node = node_balance("fresh-node", [17, 18, 19]);
    let inserted_node = node_balance("inner-node\0", [u64::MAX, u64::MAX, 1]);
    let inserted_main = main_balance("inner-main", [u128::MAX, 7, 8, 9]);
    let after = {
        let memory = MemoryBudget::new(32 << 20, 1 << 20).unwrap();
        let _requests = memory.reserve(64 << 10, MemoryClass::Ordinary).unwrap();
        let store =
            IncrementalPageStore::open(path, memory.clone(), compression, MemoryClass::Ordinary)
                .unwrap();
        let parent = make_parent_with_roots(
            "world-balances",
            [StateRootV1::from_canonical_bytes(&roots[0]).unwrap()],
        );
        let live = parent.fence().unwrap();
        let limits = default_field_overlay_tx_limits();
        let state = store
            .state_session(physical(), MemoryClass::Ordinary)
            .unwrap();
        let values = store.value_session(physical());
        let mut writer = store.value_session(physical());
        let mut tx =
            ExecutionTransaction::begin(parent.clone(), [6; 32], &state, &memory, limits).unwrap();
        {
            let mut read = WorldFieldOverlayContextV1 {
                transaction: &mut tx,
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
                        eprintln!("balance overlay state: {e:?}");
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
                    payload_bytes: 160,
                    record_bytes: 8192,
                },
                cancelled: || false,
            };
            for (field, key, expected, after, changed) in [
                (
                    F::MainToken,
                    "main-map",
                    Some(original_main),
                    Some(new_main),
                    true,
                ),
                (F::MainToken, "main-map", Some(new_main), None, true),
                (F::MainToken, "main-map", None, Some(final_main), true),
                (
                    F::MainToken,
                    "empty-id",
                    Some(original_empty),
                    Some(original_empty),
                    false,
                ),
                (
                    F::NodeAsset,
                    "node-map",
                    Some(original_node),
                    Some(new_node),
                    true,
                ),
                (F::NodeAsset, "zero", Some(original_zero), None, true),
                (F::NodeAsset, "zero", None, Some(original_zero), true),
                (F::NodeAsset, "new", None, Some(inserted_node), true),
                (F::MainToken, "new", None, Some(inserted_main), true),
            ] {
                let guard = read.transaction.guard();
                assert_eq!(
                    change_world_balance_overlay_v1(
                        WorldBalanceChangeV1 {
                            field,
                            key,
                            expected,
                            after,
                            max_current_identity_bytes: 128,
                        },
                        &mut read,
                        &mut write,
                        &guard,
                        &live,
                    )
                    .unwrap_or_else(|e| panic!("balance update {field:?}/{key}: {e:?}")),
                    changed
                );
                // The unique empty-id no-op must add its own dependency.
                if changed {
                    let mut output = Vec::with_capacity(128);
                    assert_eq!(
                        read_world_balance_overlay_v1(field, key, &mut read, 128, &mut output)
                            .unwrap(),
                        after.map(expected_summary)
                    );
                    assert_eq!(output, expected_identity(after).as_bytes());
                }
            }
        }
        let sealed = seal_verify_and_persist_transition(
            tx,
            &live,
            &parent,
            &store,
            physical(),
            &memory,
            &mut writer,
        );
        assert_eq!(sealed.record.reads.len(), 8);
        assert_eq!(sealed.record.writes.len(), 4);
        assert!(
            sealed
                .record
                .writes
                .iter()
                .all(|w| w.namespace == Ns::Business)
        );
        assert_eq!(
            parent
                .roots
                .state
                .iter()
                .find(|r| r.namespace == Ns::Business)
                .unwrap()
                .leaf_count,
            6
        );
        assert_eq!(
            sealed
                .record
                .after
                .state
                .iter()
                .find(|r| r.namespace == Ns::Business)
                .unwrap()
                .leaf_count,
            8
        );
        let same_length_wrong_identity = " WRONG! ";
        assert_eq!(
            same_length_wrong_identity.len(),
            expected_identity(Some(original_main)).len()
        );
        assert_ne!(
            same_length_wrong_identity.as_bytes(),
            expected_identity(Some(original_main)).as_bytes()
        );
        for case in 0..26 {
            let mut case_parent = parent.clone();
            if (16..25).contains(&case) {
                *case_parent
                    .roots
                    .state
                    .iter_mut()
                    .find(|r| r.namespace == Ns::Business)
                    .unwrap() = StateRootV1::from_canonical_bytes(&roots[case - 15]).unwrap();
            }
            run_field_overlay_poison_case!(
                store: store,
                values: values,
                writer: writer,
                memory: memory,
                case_parent: case_parent,
                limits: limits,
                payload_bytes: 160,
                foreign_op: (case == 8).then_some([9; 32]),
                case: case,
                |case_live, alien, foreign, read, write, cancelled, armed, put, read_checks, write_checks, cancel_at| {
                    let stale = read.transaction.guard();
                    assert!(
                        change_world_balance_overlay_v1(
                            WorldBalanceChangeV1 {
                                field: F::NodeAsset,
                                key: "node-map",
                                expected: Some(original_node),
                                after: Some(node_balance("prefix", [1, 2, 3])),
                                max_current_identity_bytes: 128,
                            },
                            &mut read,
                            &mut write,
                            &stale,
                            &case_live,
                        )
                        .unwrap()
                    );
                    if case == 25 {
                        let before = read_checks.get();
                        let mut output = io::sink();
                        assert_eq!(
                            read_world_balance_overlay_v1(
                                F::MainToken,
                                "main-map",
                                &mut read,
                                128,
                                &mut output,
                            )
                            .unwrap(),
                            Some(expected_summary(original_main))
                        );
                        let count = read_checks.get() - before;
                        assert!(count > 0);
                        cancel_at.set(Some(count + 1));
                    }
                    let guard = if case == 8 {
                        foreign.unwrap()
                    } else if case == 7 {
                        stale
                    } else {
                        read.transaction.guard()
                    };
                    let expected = match case {
                        0 => None,
                        1 => Some(main_balance(
                            same_length_wrong_identity,
                            [0, u128::from(u64::MAX), 17, 29],
                        )),
                        2 => Some(main_balance(" 原\0é ", [1, u128::from(u64::MAX), 17, 29])),
                        3 => Some(main_balance(" 原", [0, u128::from(u64::MAX), 17, 29])),
                        4 => Some(main_balance(" 原\0é extra", [0, u128::from(u64::MAX), 17, 29])),
                        5 => Some(node_balance(" 原\0é ", [0, u64::MAX, 17])),
                        _ => Some(original_main),
                    };
                    let after = if case == 6 {
                        Some(node_balance("next", [7, 8, 9]))
                    } else if case == 25 {
                        expected
                    } else {
                        Some(new_main)
                    };
                    if case == 9 {
                        write.memory = &alien;
                    }
                    if case == 10 {
                        read.values.class = MemoryClass::Recovery;
                    }
                    if case == 12 {
                        write.limits.payload_bytes = 31;
                    }
                    if case == 13 {
                        read.values.io.nodes_remaining = 0;
                    }
                    if case == 14 {
                        cancelled.set(true);
                    }
                    if case == 15 {
                        armed.set(true);
                    }
                    let result = change_world_balance_overlay_v1(
                        WorldBalanceChangeV1 {
                            field: F::MainToken,
                            key: "main-map",
                            expected,
                            after,
                            max_current_identity_bytes: if case == 11 { 0 } else { 128 },
                        },
                        &mut read,
                        &mut write,
                        &guard,
                        &case_live,
                    );
                    assert!(result.is_err(), "case {case}");
                    if case <= 4 {
                        assert!(matches!(
                            result,
                            Err(WorldFieldOverlayErrorV1::Value(ValueTreeError::Invalid(
                                "world balance expected value"
                            )))
                        ));
                    }
                    if case == 5 || case == 6 {
                        assert!(matches!(
                            result,
                            Err(WorldFieldOverlayErrorV1::Value(ValueTreeError::Invalid(
                                "world balance value type"
                            )))
                        ));
                    }
                    if case == 15 {
                        assert!(put.get());
                        assert!(matches!(
                            result,
                            Err(WorldFieldOverlayErrorV1::Value(ValueTreeError::Cancelled))
                                | Err(WorldFieldOverlayErrorV1::Member(MemberRecordError::Value(
                                    ValueTreeError::Cancelled
                                )))
                        ));
                    }
                    if case == 25 {
                        assert_eq!(write_checks.get(), cancel_at.get().unwrap());
                        assert!(matches!(
                            result,
                            Err(WorldFieldOverlayErrorV1::Value(ValueTreeError::Cancelled))
                        ));
                    }
                }
            );
        }
        sealed.record.after.clone()
    };
    reopen_cold_store_for_classes(path, compression, true, |class, memory, store| {
        let reader = Reader {
            store,
            memory,
            class,
            state_io: physical(),
        };
        let old_root = StateRootV1::from_canonical_bytes(&roots[0]).unwrap();
        let new_root = after
            .state
            .iter()
            .find(|r| r.namespace == Ns::Business)
            .unwrap();
        for (field, key, old, new) in [
            (
                F::MainToken,
                "main-map",
                Some(original_main),
                Some(final_main),
            ),
            (
                F::MainToken,
                "empty-id",
                Some(original_empty),
                Some(original_empty),
            ),
            (
                F::NodeAsset,
                "node-map",
                Some(original_node),
                Some(new_node),
            ),
            (
                F::NodeAsset,
                "zero",
                Some(original_zero),
                Some(original_zero),
            ),
            (F::NodeAsset, "new", None, Some(inserted_node)),
            (F::MainToken, "new", None, Some(inserted_main)),
        ] {
            for (root, expected) in [(&old_root, old), (new_root, new)] {
                let mut output = Vec::with_capacity(128);
                assert_eq!(
                    reader
                        .read(root, field, key, 128, &mut output, || false)
                        .unwrap(),
                    expected.map(expected_summary)
                );
                assert_eq!(output, expected_identity(expected).as_bytes());
            }
        }
    });
}
