use std::collections::BTreeMap;

use oasis7_distfs_incremental::incremental_page_store::{
    IncrementalPageStore, PageCompression, PageStoreError,
};
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionTransaction, TransactionLimits},
    incremental_state::{
        StateDeltaV1, StateNamespaceV1, StatePageWriter, StateRootV1, StateWriteV1,
    },
    incremental_value::{ValueReadContext, ValueTreeError},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use oasis7_world_incremental::{
    incremental_durable_effect_outbox::{
        DurableEffectOutboxOverlayChangeV1, DurableEffectOutboxOverlayOutcomeV1,
        MAX_DURABLE_OUTBOX_RECORD_CBOR_BYTES, change_durable_effect_outbox_overlay_v1,
        prepare_durable_effect_outbox_genesis_v1, read_durable_effect_outbox_overlay_v1,
        read_durable_effect_outbox_v1,
    },
    incremental_field_member::{MemberRecordLimitsV1, MemberRecordWriteContext, SemanticKeyBudget},
    incremental_field_overlay::WorldFieldOverlayContextV1,
    incremental_field_read::WorldFieldReadContextV1,
};
use oasis7_world_state::{
    DurableEffectDispatchStateV1, DurableEffectExternalAckReceiptV1, DurableEffectOutboxRecordV1,
    DurableEffectOutboxSpecV1, MAX_DURABLE_OUTBOX_PAYLOAD_BYTES, REASON_EFFECT_ID_CONFLICT,
    canonical_payload_blake3_hex,
};

use crate::overlay_suite_support::{
    SuiteDirectory, logical_io, make_parent_with_roots, physical_io,
    seal_verify_and_persist_transition,
};

fn digest_hex(byte: u8) -> String {
    hex::encode([byte; 32])
}

fn sample_outbox_record(ordinal: u64, payload: &[u8]) -> DurableEffectOutboxRecordV1 {
    DurableEffectOutboxRecordV1::from_spec(DurableEffectOutboxSpecV1 {
        world_id: "world-sc32-p3-3".to_string(),
        execution_receipt_id: "rcpt-escrow-0001".to_string(),
        effect_ordinal: ordinal,
        effect_kind: "contract_lifecycle_notice.v1".to_string(),
        descriptor_hash: digest_hex(0x11),
        pre_state_root: digest_hex(0x22),
        post_state_root: digest_hex(0x33),
        intent_hash: digest_hex(0x44),
        canonical_payload: payload.to_vec(),
    })
    .expect("valid sample outbox record")
}

#[test]
fn durable_effect_outbox_sparse_table_genesis_point_read_and_overlay_conflict_freeze() {
    let dir = SuiteDirectory::new("durable-effect-outbox");
    let memory = MemoryBudget::new(32 << 20, 4 << 20).unwrap();
    let store = IncrementalPageStore::open(
        &dir.0,
        memory.clone(),
        PageCompression::Raw,
        MemoryClass::Ordinary,
    )
    .unwrap();

    let r0 = sample_outbox_record(0, b"{\"notice\":\"opened\"}");
    let k0 = r0.key();
    let max_payload = vec![0xff; MAX_DURABLE_OUTBOX_PAYLOAD_BYTES];
    let r_max = sample_outbox_record(99, &max_payload);
    let k_max = r_max.key();
    let mut genesis_map = BTreeMap::new();
    genesis_map.insert(k0.clone(), r0.clone());
    genesis_map.insert(k_max.clone(), r_max.clone());

    let mut genesis_writes = Vec::new();
    {
        let mut values = store.value_session(physical_io());
        let mut io = logical_io();
        let mut key_work = SemanticKeyBudget {
            bytes_remaining: 1 << 20,
        };
        let mut ctx = MemberRecordWriteContext {
            sink: &mut values,
            memory: &memory,
            io: &mut io,
            key_work: &mut key_work,
            limits: MemberRecordLimitsV1 {
                semantic_bytes: 2048,
                payload_bytes: MAX_DURABLE_OUTBOX_RECORD_CBOR_BYTES,
                record_bytes: MAX_DURABLE_OUTBOX_RECORD_CBOR_BYTES + 4096,
            },
            cancelled: || false,
        };
        let mut records_budget = 16u64;
        let emitted = prepare_durable_effect_outbox_genesis_v1(
            &genesis_map,
            &mut ctx,
            &mut records_budget,
            &mut |write| {
                assert_eq!(write.namespace, StateNamespaceV1::Effects);
                genesis_writes.push(StateWriteV1 {
                    key: write.mutation.key.clone(),
                    before: None,
                    after: write.mutation.after,
                });
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(emitted, 2);
    }
    genesis_writes.sort_by(|a, b| a.key.cmp(&b.key));
    let effects_root = {
        let state_source = store
            .state_session(physical_io(), MemoryClass::Ordinary)
            .unwrap();
        let charge = memory.reserve(4 << 20, MemoryClass::Ordinary).unwrap();
        let delta = charge.retain(
            StateDeltaV1::build(
                StateRootV1::empty(StateNamespaceV1::Effects).unwrap(),
                genesis_writes,
                &state_source,
                2 << 20,
            )
            .unwrap(),
        );
        store
            .value_session(physical_io())
            .put_state_pages(&delta, &memory)
            .unwrap();
        delta.after.clone()
    };

    // 1. Fixed-root point read authenticates present (including worst-case 64 KiB `0xff` CBOR
    //    expansion) and absent composite keys.
    {
        let state_session = store
            .state_session(physical_io(), MemoryClass::Ordinary)
            .unwrap();
        let value_session = store.value_session(physical_io());
        let mut io = logical_io();
        let mut key_work = SemanticKeyBudget {
            bytes_remaining: 64 << 10,
        };
        let mut read_ctx = WorldFieldReadContextV1 {
            root: &effects_root,
            state: &state_session,
            values: ValueReadContext {
                source: &value_session,
                memory: &memory,
                class: MemoryClass::Ordinary,
                io: &mut io,
            },
            key_work: &mut key_work,
            semantic_bytes: 2048,
            record_bytes: MAX_DURABLE_OUTBOX_RECORD_CBOR_BYTES + 4096,
            take_state_error: || {
                state_session.take_read_error().map(|err| match err {
                    PageStoreError::ResourceLimited(r) => ValueTreeError::ResourceLimited(r),
                    _ => ValueTreeError::Invalid("state page error"),
                })
            },
            cancelled: || false,
        };
        let loaded =
            read_durable_effect_outbox_v1(&k0, &mut read_ctx, MAX_DURABLE_OUTBOX_RECORD_CBOR_BYTES)
                .unwrap();
        assert_eq!(loaded.as_ref(), Some(&r0));

        let loaded_max = read_durable_effect_outbox_v1(
            &k_max,
            &mut read_ctx,
            MAX_DURABLE_OUTBOX_RECORD_CBOR_BYTES,
        )
        .unwrap();
        assert_eq!(loaded_max.as_ref(), Some(&r_max));

        let r_absent = sample_outbox_record(1, b"{\"notice\":\"settled\"}");
        let absent = read_durable_effect_outbox_v1(
            &r_absent.key(),
            &mut read_ctx,
            MAX_DURABLE_OUTBOX_RECORD_CBOR_BYTES,
        )
        .unwrap();
        assert!(absent.is_none());
    }

    // 2. Transactional overlay CAS: same-key dedup, new insert + dispatch + ack, and same-key
    //    conflicting payload freeze (`effect_id_conflict`) preserving original payload bytes.
    let parent = make_parent_with_roots("world-sc32-p3-3", [effects_root]);
    let live = parent.fence().unwrap();
    let state_reader = store
        .state_session(physical_io(), MemoryClass::Ordinary)
        .unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent.clone(),
        [6; 32],
        &state_reader,
        &memory,
        TransactionLimits {
            max_reads: 64,
            max_writes: 32,
            max_facts: 4,
            max_pending_node_bytes: 4 << 20,
        },
    )
    .unwrap();

    let r1 = sample_outbox_record(1, b"{\"notice\":\"settled\"}");
    let k1 = r1.key();
    {
        let value_reader = store.value_session(physical_io());
        let mut value_writer = store.value_session(physical_io());
        let guard = tx.guard();

        let mut apply = |key, change| {
            let mut r_io = logical_io();
            let mut r_kw = SemanticKeyBudget {
                bytes_remaining: 64 << 10,
            };
            let mut w_io = logical_io();
            let mut w_kw = SemanticKeyBudget {
                bytes_remaining: 64 << 10,
            };
            let mut overlay_ctx = WorldFieldOverlayContextV1 {
                transaction: &mut tx,
                values: ValueReadContext {
                    source: &value_reader,
                    memory: &memory,
                    class: MemoryClass::Ordinary,
                    io: &mut r_io,
                },
                key_work: &mut r_kw,
                semantic_bytes: 2048,
                record_bytes: MAX_DURABLE_OUTBOX_RECORD_CBOR_BYTES + 4096,
                take_state_error: || None,
                cancelled: || false,
            };
            let mut write_ctx = MemberRecordWriteContext {
                sink: &mut value_writer,
                memory: &memory,
                io: &mut w_io,
                key_work: &mut w_kw,
                limits: MemberRecordLimitsV1 {
                    semantic_bytes: 2048,
                    payload_bytes: MAX_DURABLE_OUTBOX_RECORD_CBOR_BYTES,
                    record_bytes: MAX_DURABLE_OUTBOX_RECORD_CBOR_BYTES + 4096,
                },
                cancelled: || false,
            };
            change_durable_effect_outbox_overlay_v1(
                key,
                change,
                &mut overlay_ctx,
                &mut write_ctx,
                &guard,
                &live,
                MAX_DURABLE_OUTBOX_RECORD_CBOR_BYTES,
            )
            .unwrap()
        };

        // Same-key + identical payload -> IdempotentNoOp
        let dedup = apply(
            &k0,
            DurableEffectOutboxOverlayChangeV1::UpsertCandidate {
                candidate: Box::new(r0.clone()),
                now: 10,
            },
        );
        assert!(matches!(
            dedup,
            DurableEffectOutboxOverlayOutcomeV1::IdempotentNoOp(_)
        ));

        // Same-key + mutated payload -> ConflictFrozen (`effect_id_conflict`), preserving r0 payload
        let mut tampered = r0.clone();
        tampered.canonical_payload = b"{\"notice\":\"forged\"}".to_vec();
        tampered.canonical_payload_hash = canonical_payload_blake3_hex(&tampered.canonical_payload);
        let conflict = apply(
            &k0,
            DurableEffectOutboxOverlayChangeV1::UpsertCandidate {
                candidate: Box::new(tampered),
                now: 11,
            },
        );
        match conflict {
            DurableEffectOutboxOverlayOutcomeV1::ConflictFrozen {
                frozen_record,
                error,
            } => {
                assert_eq!(error.reason_code(), REASON_EFFECT_ID_CONFLICT);
                assert_eq!(
                    frozen_record.dispatch_state,
                    DurableEffectDispatchStateV1::ConflictFrozen
                );
                assert_eq!(frozen_record.canonical_payload, r0.canonical_payload);
            }
            other => panic!("expected ConflictFrozen, got {other:?}"),
        }

        // Insert r1 -> MarkDispatched -> ApplyExternalAck
        assert!(matches!(
            apply(
                &k1,
                DurableEffectOutboxOverlayChangeV1::UpsertCandidate {
                    candidate: Box::new(r1.clone()),
                    now: 12,
                },
            ),
            DurableEffectOutboxOverlayOutcomeV1::Inserted(_)
        ));
        assert!(matches!(
            apply(&k1, DurableEffectOutboxOverlayChangeV1::MarkDispatched),
            DurableEffectOutboxOverlayOutcomeV1::Updated(_)
        ));
        let ack = DurableEffectExternalAckReceiptV1 {
            ack_id: "ack-downstream-01".to_string(),
            acked_at_tick: 13,
            downstream_digest: digest_hex(0x99),
        };
        let acked = apply(
            &k1,
            DurableEffectOutboxOverlayChangeV1::ApplyExternalAck {
                descriptor_hash: r1.descriptor_hash.clone(),
                intent_hash: r1.intent_hash.clone(),
                payload_hash: r1.canonical_payload_hash.clone(),
                ack: ack.clone(),
                now: 13,
            },
        );
        match acked {
            DurableEffectOutboxOverlayOutcomeV1::Updated(updated) => {
                assert_eq!(updated.dispatch_state, DurableEffectDispatchStateV1::Acked);
                assert_eq!(updated.external_ack_receipt, Some(ack));
            }
            other => panic!("expected Updated Acked record, got {other:?}"),
        }

        // Overlay read reflects both frozen k0 and acked k1 before sealing.
        let mut r_io = logical_io();
        let mut r_kw = SemanticKeyBudget {
            bytes_remaining: 64 << 10,
        };
        let mut overlay_read = WorldFieldOverlayContextV1 {
            transaction: &mut tx,
            values: ValueReadContext {
                source: &value_reader,
                memory: &memory,
                class: MemoryClass::Ordinary,
                io: &mut r_io,
            },
            key_work: &mut r_kw,
            semantic_bytes: 2048,
            record_bytes: MAX_DURABLE_OUTBOX_RECORD_CBOR_BYTES + 4096,
            take_state_error: || None,
            cancelled: || false,
        };
        let k0_after = read_durable_effect_outbox_overlay_v1(
            &k0,
            &mut overlay_read,
            MAX_DURABLE_OUTBOX_RECORD_CBOR_BYTES,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            k0_after.dispatch_state,
            DurableEffectDispatchStateV1::ConflictFrozen
        );
        assert_eq!(k0_after.canonical_payload, r0.canonical_payload);

        let k_max_after = read_durable_effect_outbox_overlay_v1(
            &k_max,
            &mut overlay_read,
            MAX_DURABLE_OUTBOX_RECORD_CBOR_BYTES,
        )
        .unwrap()
        .unwrap();
        assert_eq!(k_max_after, r_max);
    }

    let mut page_writer = store.value_session(physical_io());
    let _verified = seal_verify_and_persist_transition(
        tx,
        &live,
        &parent,
        &store,
        physical_io(),
        &memory,
        &mut page_writer,
    );
}
