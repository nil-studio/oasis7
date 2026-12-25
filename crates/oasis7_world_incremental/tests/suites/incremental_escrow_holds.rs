use std::collections::{BTreeMap, BTreeSet};

use oasis7_agent_api::world_action::ResourceKind;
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
    incremental_escrow_holds::{
        EscrowHoldOverlayOutcomeV1, MAX_ESCROW_SLOT_RECORD_CBOR_BYTES,
        prepare_escrow_holds_genesis_v1, read_escrow_hold_overlay_v1, read_escrow_hold_v1,
        upsert_escrow_hold_overlay_v1,
    },
    incremental_field_member::{MemberRecordLimitsV1, MemberRecordWriteContext, SemanticKeyBudget},
    incremental_field_overlay::WorldFieldOverlayContextV1,
    incremental_field_read::WorldFieldReadContextV1,
};
use oasis7_world_state::{EscrowHoldKeyV1, EscrowSlotRecordV1};

use crate::overlay_suite_support::{
    SuiteDirectory, logical_io, make_parent_with_roots, physical_io,
    seal_verify_and_persist_transition,
};

fn slot(instance_id: &str, slot_id: &str, elec: i64, data: i64) -> EscrowSlotRecordV1 {
    EscrowSlotRecordV1 {
        instance_id: instance_id.into(),
        escrow_slot_id: slot_id.into(),
        locked_resources: BTreeMap::from([
            (ResourceKind::Electricity, elec),
            (ResourceKind::Data, data),
        ]),
        authorized_parties: BTreeSet::from(["alice".into(), "bob".into()]),
        created_at_tick: 5,
        updated_at_tick: 5,
        settled_operation_count: 1,
    }
}

#[test]
fn escrow_holds_sparse_table_isolates_dual_instances_and_seals_overlay_settlement() {
    let dir = SuiteDirectory::new("escrow-holds-sparse-table");
    let memory = MemoryBudget::new(32 << 20, 4 << 20).unwrap();
    let store =
        IncrementalPageStore::create(&dir.0.join("pages"), memory.clone(), PageCompression::Raw)
            .unwrap();

    let (slot_a, slot_b) = (
        slot("inst-a", "deal-1", 40, 0),
        slot("inst-b", "deal-1", 0, 75),
    );
    let (d1, d2) = (
        slot("inst:a:1", "slot:x", 10, 20),
        slot("inst:a", "1:slot:x", 30, 40),
    );
    let genesis_map: BTreeMap<_, _> = [&slot_a, &slot_b, &d1, &d2]
        .into_iter()
        .map(|r| (r.key(), r.clone()))
        .collect();
    assert_eq!(genesis_map.len(), 4);

    let limits = MemberRecordLimitsV1 {
        semantic_bytes: 2048,
        payload_bytes: MAX_ESCROW_SLOT_RECORD_CBOR_BYTES,
        record_bytes: MAX_ESCROW_SLOT_RECORD_CBOR_BYTES + 4096,
    };
    let mut genesis_writes = Vec::new();
    {
        let (mut values, mut io) = (store.value_session(physical_io()), logical_io());
        let mut key_work = SemanticKeyBudget {
            bytes_remaining: 1 << 20,
        };
        let mut ctx = MemberRecordWriteContext {
            sink: &mut values,
            memory: &memory,
            io: &mut io,
            key_work: &mut key_work,
            limits,
            cancelled: || false,
        };
        let mut records_budget = 32u64;
        let emitted = prepare_escrow_holds_genesis_v1(
            &genesis_map,
            &mut ctx,
            &mut records_budget,
            &mut |w| {
                assert_eq!(w.namespace, StateNamespaceV1::Business);
                genesis_writes.push(StateWriteV1 {
                    key: w.mutation.key.clone(),
                    before: None,
                    after: w.mutation.after,
                });
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(emitted, 4);
    }
    genesis_writes.sort_by(|a, b| a.key.cmp(&b.key));
    let business_root = {
        let src = store
            .state_session(physical_io(), MemoryClass::Ordinary)
            .unwrap();
        let charge = memory.reserve(4 << 20, MemoryClass::Ordinary).unwrap();
        let delta = charge.retain(
            StateDeltaV1::build(
                StateRootV1::empty(StateNamespaceV1::Business).unwrap(),
                genesis_writes,
                &src,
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

    {
        let state_session = store
            .state_session(physical_io(), MemoryClass::Ordinary)
            .unwrap();
        let (value_session, mut io) = (store.value_session(physical_io()), logical_io());
        let mut key_work = SemanticKeyBudget {
            bytes_remaining: 64 << 10,
        };
        let mut read_ctx = WorldFieldReadContextV1 {
            root: &business_root,
            state: &state_session,
            values: ValueReadContext {
                source: &value_session,
                memory: &memory,
                class: MemoryClass::Ordinary,
                io: &mut io,
            },
            key_work: &mut key_work,
            semantic_bytes: 2048,
            record_bytes: MAX_ESCROW_SLOT_RECORD_CBOR_BYTES + 4096,
            take_state_error: || {
                state_session.take_read_error().map(|err| match err {
                    PageStoreError::ResourceLimited(r) => ValueTreeError::ResourceLimited(r),
                    _ => ValueTreeError::Invalid("state page error"),
                })
            },
            cancelled: || false,
        };
        for expected in [&slot_a, &slot_b, &d1, &d2] {
            assert_eq!(
                read_escrow_hold_v1(
                    &expected.key(),
                    &mut read_ctx,
                    MAX_ESCROW_SLOT_RECORD_CBOR_BYTES
                )
                .unwrap()
                .as_ref(),
                Some(expected)
            );
        }
        let absent = EscrowHoldKeyV1::new("inst-a", "deal-absent").unwrap();
        assert!(
            read_escrow_hold_v1(&absent, &mut read_ctx, MAX_ESCROW_SLOT_RECORD_CBOR_BYTES)
                .unwrap()
                .is_none()
        );
    }

    let parent = make_parent_with_roots("world-sc32-p3-4", [business_root]);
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

    let mut settled_a = slot_a.clone();
    settled_a
        .locked_resources
        .insert(ResourceKind::Electricity, 0);
    settled_a.updated_at_tick = 9;
    settled_a.settled_operation_count = 2;
    assert!(settled_a.is_drained());
    let new_a2 = slot("inst-a", "deal-2", 55, 15);

    {
        let (value_reader, mut value_writer) = (
            store.value_session(physical_io()),
            store.value_session(physical_io()),
        );
        let mut apply = |key: &EscrowHoldKeyV1, cand: EscrowSlotRecordV1| {
            let guard = tx.guard();
            let (mut r_io, mut w_io) = (logical_io(), logical_io());
            let mut r_kw = SemanticKeyBudget {
                bytes_remaining: 64 << 10,
            };
            let mut w_kw = SemanticKeyBudget {
                bytes_remaining: 64 << 10,
            };
            let mut o_ctx = WorldFieldOverlayContextV1 {
                transaction: &mut tx,
                values: ValueReadContext {
                    source: &value_reader,
                    memory: &memory,
                    class: MemoryClass::Ordinary,
                    io: &mut r_io,
                },
                key_work: &mut r_kw,
                semantic_bytes: 2048,
                record_bytes: MAX_ESCROW_SLOT_RECORD_CBOR_BYTES + 4096,
                take_state_error: || None,
                cancelled: || false,
            };
            let mut w_ctx = MemberRecordWriteContext {
                sink: &mut value_writer,
                memory: &memory,
                io: &mut w_io,
                key_work: &mut w_kw,
                limits,
                cancelled: || false,
            };
            upsert_escrow_hold_overlay_v1(
                key,
                Box::new(cand),
                &mut o_ctx,
                &mut w_ctx,
                &guard,
                &live,
                MAX_ESCROW_SLOT_RECORD_CBOR_BYTES,
            )
            .unwrap()
        };
        assert!(matches!(
            apply(&slot_b.key(), slot_b.clone()),
            EscrowHoldOverlayOutcomeV1::IdempotentNoOp(_)
        ));
        assert!(matches!(
            apply(&settled_a.key(), settled_a.clone()),
            EscrowHoldOverlayOutcomeV1::Updated(_)
        ));
        assert!(matches!(
            apply(&new_a2.key(), new_a2.clone()),
            EscrowHoldOverlayOutcomeV1::Inserted(_)
        ));

        let mut r_io = logical_io();
        let mut r_kw = SemanticKeyBudget {
            bytes_remaining: 64 << 10,
        };
        let mut o_read = WorldFieldOverlayContextV1 {
            transaction: &mut tx,
            values: ValueReadContext {
                source: &value_reader,
                memory: &memory,
                class: MemoryClass::Ordinary,
                io: &mut r_io,
            },
            key_work: &mut r_kw,
            semantic_bytes: 2048,
            record_bytes: MAX_ESCROW_SLOT_RECORD_CBOR_BYTES + 4096,
            take_state_error: || None,
            cancelled: || false,
        };
        for expected in [&settled_a, &slot_b, &new_a2] {
            assert_eq!(
                read_escrow_hold_overlay_v1(
                    &expected.key(),
                    &mut o_read,
                    MAX_ESCROW_SLOT_RECORD_CBOR_BYTES
                )
                .unwrap()
                .as_ref(),
                Some(expected)
            );
        }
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
