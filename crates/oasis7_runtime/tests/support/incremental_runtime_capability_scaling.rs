use super::*;
#[allow(clippy::duplicate_mod)]
#[path = "incremental_scaling_and_genesis_harness.rs"]
mod scaling_harness;
use oasis7_runtime::incremental_field_overlay::WorldFieldOverlayContextV1;
use scaling_harness::{CountState, ForbidValue};
use std::cell::Cell;
fn exercise_unchanged_grant(sizes: &[usize]) {
    let mut observed = None;
    for &length in sizes {
        let directory = Directory::new();
        let path = directory.0.join("scale");
        // Borrow an original source; storage never clones or serializes the whole grant.
        let (nonces, mut budgets, effect_links) = sources();
        budgets.get_mut("agent-key").unwrap().grant_id = "g".repeat(length);
        let memory = MemoryBudget::new(24 << 20, 4 << 20).unwrap();
        let store =
            IncrementalPageStore::create(&path, memory.clone(), PageCompression::Raw).unwrap();
        let roots = seed_source(
            &store,
            &memory,
            RuntimeCapabilityRecordsRefV1 {
                nonces: &nonces,
                budgets: &budgets,
                effect_links: &effect_links,
            },
            165.max(length as u64),
        );
        drop((nonces, budgets, effect_links));
        let recovery = store
            .state_session(physical(), MemoryClass::Recovery)
            .unwrap();
        let recovered_values = store.value_session(physical());
        let mut io = logical();
        let mut keys = SemanticKeyBudget {
            bytes_remaining: 1 << 20,
        };
        let mut bootstrap = read_ctx!(
            roots
                .state
                .iter()
                .find(|r| r.namespace == StateNamespaceV1::Authorization)
                .unwrap(),
            &recovery,
            &recovered_values,
            &memory,
            MemoryClass::Recovery,
            &mut io,
            &mut keys
        );
        bootstrap.record_bytes = 4096.max(length as u64 + 4096);
        let family = qualify_runtime_capability_family_v1(
            &roots,
            &mut bootstrap,
            &mut scan(),
            &mut scan(),
            &mut 1000,
            165.max(length as u64),
        )
        .unwrap();
        let key = RuntimeCapabilityRecordKeyV1 {
            kind: RuntimeCapabilityRecordKindV1::Budget,
            id: "agent-key",
        };
        let record =
            open_qualified_runtime_capability_record_v1(key, &roots, &family, &mut bootstrap)
                .unwrap()
                .unwrap();
        let family =
            readmit_runtime_capability_family_ordinary_v1(&family, &roots, &memory, || false)
                .unwrap();
        let record =
            readmit_runtime_capability_record_ordinary_v1(&record, &roots, &memory, || false)
                .unwrap();
        // Independent relative key tuple(Unit, original grant_id field).
        let mut h = blake3::Hasher::new();
        h.update(b"oasis7.iws.semantic-key.v1\0");
        h.update(&[5, 0, 1]);
        h.update(&8u64.to_be_bytes());
        h.update(b"grant_id");
        let field = FieldDescriptor {
            owner: FieldOwner::Runtime,
            name: "capability_budget_accounts",
            shape: FieldShape::Map,
            destination: FieldDestination::State(StateNamespaceV1::Authorization),
        };
        let oldkey = WorldFieldKeyV1::new(
            field,
            WorldFieldRecordKindV1::Entry,
            Some(*h.finalize().as_bytes()),
        )
        .unwrap();
        let old = record
            .root()
            .get(oldkey.as_bytes(), &recovery)
            .unwrap()
            .unwrap();
        let parent = scaling_harness::test_parent(roots.clone());
        let live = parent.fence().unwrap();
        let state_backend = store
            .state_session(physical(), MemoryClass::Ordinary)
            .unwrap();
        let state = CountState {
            source: &state_backend,
            calls: Cell::new(0),
        };
        let values = store.value_session(physical());
        let hits = Cell::new(0);
        let max = Cell::new(0);
        let forbid = ForbidValue {
            source: &values,
            forbidden_id: old,
            error: "unchanged grant root read forbidden",
            hits: &hits,
            calls: None,
            max_read: Some(&max),
        };
        let mut tx = ExecutionTransaction::begin(
            parent.clone(),
            [6; 32],
            &state,
            &memory,
            TransactionLimits {
                max_reads: 16,
                max_writes: 4,
                max_facts: 1,
                max_pending_node_bytes: 4 << 20,
            },
        )
        .unwrap();
        let mut io = logical();
        let mut keys = SemanticKeyBudget {
            bytes_remaining: 1 << 20,
        };
        let mut overlay = WorldFieldOverlayContextV1 {
            transaction: &mut tx,
            values: ValueReadContext {
                source: &forbid,
                memory: &memory,
                class: MemoryClass::Ordinary,
                io: &mut io,
            },
            key_work: &mut keys,
            semantic_bytes: 1024,
            record_bytes: 4096,
            take_state_error: || state.take_read_error().map(state_error),
            cancelled: || false,
        };
        let mut writer = store.value_session(physical());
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
        let guard = overlay.transaction.guard();
        change_qualified_runtime_capability_cell_v1(
            RuntimeCapabilityPointChangeV1 {
                request: RuntimeCapabilityPointRequestV1 {
                    key,
                    column: RuntimeCapabilityColumnV1::RemainingUnits,
                    qualification: &record,
                },
                expected: RuntimeCapabilityValueRefV1::Signed(i64::MIN),
                after: RuntimeCapabilityValueRefV1::Signed(17),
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
        let guard = overlay.transaction.guard();
        let sealed = tx.seal(&guard, &live, 1).unwrap();
        assert_eq!(sealed.record.writes.len(), 1);
        let state2_backend = store
            .state_session(physical(), MemoryClass::Ordinary)
            .unwrap();
        let state2 = CountState {
            source: &state2_backend,
            calls: Cell::new(0),
        };
        let values2 = store.value_session(physical());
        let forbid2 = ForbidValue {
            source: &values2,
            forbidden_id: old,
            error: "unchanged grant root read forbidden",
            hits: &hits,
            calls: None,
            max_read: Some(&max),
        };
        let mut rio = logical();
        let mut rkeys = SemanticKeyBudget {
            bytes_remaining: 1 << 20,
        };
        let mut ctx = read_ctx!(
            sealed
                .record
                .after
                .state
                .iter()
                .find(|r| r.namespace == StateNamespaceV1::Authorization)
                .unwrap(),
            &state2,
            &forbid2,
            &memory,
            MemoryClass::Ordinary,
            &mut rio,
            &mut rkeys
        );
        let verifier = TransitionVerifier {
            parent: &parent,
            operation: [6; 32],
            source: &state2,
            memory: &memory,
            class: MemoryClass::Ordinary,
            max_pending_node_bytes: 4 << 20,
        };
        let accepted = accept_runtime_capability_transition_v1(
            &family,
            &verifier,
            &sealed.record,
            &mut ctx,
            &mut scan(),
            // Exactly one outer write plus one changed 256-bit leaf path.
            &mut (1 + 257),
            165,
        )
        .unwrap();
        accepted
            .validate_binding(&sealed.record.after.digest().unwrap())
            .unwrap();
        let structural_bound =
            (sealed.record.reads.len() + 2 * sealed.record.writes.len()) as u64 * 257;
        assert!(
            state.calls.get() <= structural_bound,
            "sender logical State paths"
        );
        assert!(
            state2.calls.get() <= structural_bound,
            "full generic+typed State paths"
        );
        eprintln!(
            "capability logical State sender={} generic+typed={} structuralbound={structural_bound}",
            state.calls.get(),
            state2.calls.get()
        );
        assert_eq!(hits.get(), 0);
        assert!(max.get() <= VALUE_MAX_NODE_BYTES);
        let sender = (
            logical().nodes_remaining - io.nodes_remaining,
            logical().read_bytes_remaining - io.read_bytes_remaining,
        );
        let owner_receiver = (
            logical().nodes_remaining - rio.nodes_remaining,
            logical().read_bytes_remaining - rio.read_bytes_remaining,
        );
        // State source counters include the actual generic replay inside typed accept.
        // Physical recipe lookup paths depend on content hashes; report them separately
        // rather than asserting byte-for-byte equality of physical index work.
        let sender_state = state.remaining_io().unwrap();
        let receiver_state = state2.remaining_io().unwrap();
        let source_values = values.remaining_io().unwrap();
        let receiver_values = values2.remaining_io().unwrap();
        let counts = (sender, owner_receiver, max.get());
        eprintln!(
            "capability grant={length} max={}; senderLogical={sender:?} ownerReceiverLogical={owner_receiver:?} senderState={sender_state:?} genericAndTypedState={receiver_state:?} senderValues={source_values:?} receiverValues={receiver_values:?}",
            max.get()
        );
        if let Some(before) = observed {
            assert_eq!(counts, before, "fixed logical delta source={length}");
        } else {
            observed = Some(counts);
        }
    }
}

#[test]
fn unchanged_grant_is_not_read_by_capability_sender_or_complete_receiver_across_value_chunks() {
    exercise_unchanged_grant(&[
        64,
        2 * oasis7_formal_protocol::incremental_value::VALUE_CHUNK_BYTES + 17,
    ]);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn unchanged_32m_grant_is_not_read_by_capability_sender_or_complete_receiver() {
    exercise_unchanged_grant(&[64, 1 << 20, 32 << 20]);
}
