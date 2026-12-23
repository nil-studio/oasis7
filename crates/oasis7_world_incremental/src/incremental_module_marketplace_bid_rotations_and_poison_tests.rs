#![cfg_attr(not(feature = "test_tier_full"), allow(dead_code, unused_imports))]
use super::*;

#[cfg(feature = "test_tier_full")]
#[test]
fn marketplace_bid_index_rotations_match_independent_vec_and_node_oracles() {
    let memory = MemoryBudget::new(256 << 20, 16 << 20).unwrap();
    let (mut values, parent, state_pages, mut expected) = bid_overlay_parent(&memory, 0);
    let live = parent.fence().unwrap();
    let mut transaction = ExecutionTransaction::begin(
        parent.clone(),
        [36; 32],
        &state_pages,
        &memory,
        TransactionLimits {
            max_reads: 16,
            max_writes: 8,
            max_facts: 0,
            max_pending_node_bytes: 32 << 20,
        },
    )
    .unwrap();
    let mut read_io = ValueIoBudget {
        nodes_remaining: 1_000_000,
        read_bytes_remaining: 1 << 35,
        write_bytes_remaining: 32 << 20,
    };
    let mut write_io = ValueIoBudget {
        nodes_remaining: 1_000_000,
        read_bytes_remaining: 1 << 35,
        write_bytes_remaining: 256 << 20,
    };
    let mut read_key_work = SemanticKeyBudget {
        bytes_remaining: 64 << 20,
    };
    let mut write_key_work = SemanticKeyBudget {
        bytes_remaining: 64 << 20,
    };
    let mut remaining = 100_000;
    let mut expected_ids = Vec::new();

    // Monotone tail insertion and repeated head insertion force the AVL
    // single rotations; alternating ranks then exercise both double rotations.
    let insert_ranks = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 0, 0, 0, 0, 0, 8, 4, 12, 3];
    for (stable_id, ordinal) in insert_ranks.into_iter().enumerate() {
        let bid = ModuleArtifactBidState {
            order_id: 10_000 + stable_id as u64,
            bidder_agent_id: format!("rotation/{stable_id}"),
            price_kind: if stable_id % 2 == 0 {
                ResourceKind::Electricity
            } else {
                ResourceKind::Data
            },
            price_amount: stable_id as i64 - 9,
            bid_at: u64::MAX - stable_id as u64,
        };
        let guard = transaction.guard();
        expected = apply_bid_change(
            &mut transaction,
            &mut values,
            &memory,
            &expected,
            ModuleArtifactBidChangeV1::Insert { ordinal, bid: &bid },
            &guard,
            &live,
            &mut read_io,
            &mut write_io,
            &mut read_key_work,
            &mut write_key_work,
            &mut remaining,
        )
        .unwrap();
        expected_ids.insert(ordinal as usize, stable_id as u64);
        let child = expected
            .validate_binding(
                &ModuleMarketplaceFieldV1::ArtifactBids.schema(),
                &expected.owner_key,
                StateNamespaceV1::Business,
            )
            .unwrap();
        audit_bid_index_tree(child, &values, &memory, &expected_ids);
        assert_eq!(
            read_bid_ids(child, &values, &memory, expected_ids.len() as u64).ids,
            expected_ids
        );
    }

    let delete_ranks = [0, 17, 8, 3, 13, 1, 10, 5, 0, 6, 2, 4, 3, 0, 2, 1, 0, 0, 0];
    for ordinal in delete_ranks {
        let stable_id = expected_ids[ordinal];
        let order_id = 10_000 + stable_id;
        let bidder_agent_id = format!("rotation/{stable_id}");
        let guard = transaction.guard();
        expected = apply_bid_change(
            &mut transaction,
            &mut values,
            &memory,
            &expected,
            ModuleArtifactBidChangeV1::Delete {
                ordinal: ordinal as u64,
                expected_order_id: order_id,
                expected_bidder_agent_id: &bidder_agent_id,
            },
            &guard,
            &live,
            &mut read_io,
            &mut write_io,
            &mut read_key_work,
            &mut write_key_work,
            &mut remaining,
        )
        .unwrap();
        expected_ids.remove(ordinal);
        let child = expected
            .validate_binding(
                &ModuleMarketplaceFieldV1::ArtifactBids.schema(),
                &expected.owner_key,
                StateNamespaceV1::Business,
            )
            .unwrap();
        audit_bid_index_tree(child, &values, &memory, &expected_ids);
        assert_eq!(
            read_bid_ids(child, &values, &memory, expected_ids.len() as u64).ids,
            expected_ids
        );
    }

    let guard = transaction.guard();
    let prepared = transaction.seal(&guard, &live, 0).unwrap();
    assert_eq!(prepared.record.reads.len(), 2);
    assert_eq!(prepared.record.writes.len(), 1);
    TransitionVerifier {
        parent: &parent,
        operation: [36; 32],
        source: &state_pages,
        memory: &memory,
        class: MemoryClass::Ordinary,
        max_pending_node_bytes: 32 << 20,
    }
    .verify(&prepared.record)
    .unwrap();
}

#[cfg(feature = "test_tier_full")]
#[test]
fn marketplace_bid_overlay_keeps_vec_order_and_removes_duplicate_matches_one_at_a_time() {
    let memory = MemoryBudget::new(128 << 20, 4 << 20).unwrap();
    let (mut values, parent, mut state_pages, mut expected) = bid_overlay_parent(&memory, 9);
    let live = parent.fence().unwrap();
    let mut transaction = ExecutionTransaction::begin(
        parent.clone(),
        [34; 32],
        &state_pages,
        &memory,
        TransactionLimits {
            max_reads: 16,
            max_writes: 8,
            max_facts: 0,
            max_pending_node_bytes: 16 << 20,
        },
    )
    .unwrap();
    let mut read_io = ValueIoBudget {
        nodes_remaining: 100_000,
        read_bytes_remaining: 1 << 30,
        write_bytes_remaining: 64 << 20,
    };
    let mut write_io = ValueIoBudget {
        nodes_remaining: 100_000,
        read_bytes_remaining: 1 << 30,
        write_bytes_remaining: 64 << 20,
    };
    let mut read_key_work = SemanticKeyBudget {
        bytes_remaining: 16 << 20,
    };
    let mut write_key_work = SemanticKeyBudget {
        bytes_remaining: 16 << 20,
    };
    let mut remaining = 20_000;
    let mut expected_ids = (0..9).collect::<Vec<_>>();

    let inserted = ModuleArtifactBidState {
        order_id: 555,
        bidder_agent_id: "inserted/雪".into(),
        price_kind: ResourceKind::Data,
        price_amount: i64::MIN,
        bid_at: u64::MAX,
    };
    let mut guard = transaction.guard();
    let mut operation_nodes = read_io.nodes_remaining;
    let mut operation_bytes = read_io.read_bytes_remaining;
    let mut operation_reads = values.read_counts();
    let mut operation_puts = values.put_count();
    expected = apply_bid_change(
        &mut transaction,
        &mut values,
        &memory,
        &expected,
        ModuleArtifactBidChangeV1::Insert {
            ordinal: 5,
            bid: &inserted,
        },
        &guard,
        &live,
        &mut read_io,
        &mut write_io,
        &mut read_key_work,
        &mut write_key_work,
        &mut remaining,
    )
    .unwrap();
    let mutation_nodes = operation_nodes - read_io.nodes_remaining;
    let mutation_bytes = operation_bytes - read_io.read_bytes_remaining;
    let mutation_reads = values.read_counts().0 - operation_reads.0;
    let mutation_state_reads = values.read_counts().1 - operation_reads.1;
    let mutation_puts = values.put_count() - operation_puts;
    expected_ids.insert(5, 9);
    let child = expected
        .validate_binding(
            &ModuleMarketplaceFieldV1::ArtifactBids.schema(),
            &expected.owner_key,
            StateNamespaceV1::Business,
        )
        .unwrap();
    let oracle = read_bid_ids(child, &values, &memory, expected_ids.len() as u64);
    assert_eq!(oracle.ids, expected_ids, "sequence after insertion");
    audit_bid_index_tree(child, &values, &memory, &expected_ids);
    eprintln!(
        "mutator insert: nodes={mutation_nodes} bytes={mutation_bytes} value_reads={mutation_reads} state_reads={mutation_state_reads} puts={mutation_puts}"
    );
    eprintln!(
        "insert full readback oracle: nodes={} bytes={} value_reads={} state_reads={}",
        oracle.nodes, oracle.bytes, oracle.value_reads, oracle.state_reads
    );

    for ordinal in [0, 3, 7] {
        guard = transaction.guard();
        operation_nodes = read_io.nodes_remaining;
        operation_bytes = read_io.read_bytes_remaining;
        operation_reads = values.read_counts();
        operation_puts = values.put_count();
        let change_result = apply_bid_change(
            &mut transaction,
            &mut values,
            &memory,
            &expected,
            ModuleArtifactBidChangeV1::Delete {
                ordinal,
                expected_order_id: 77,
                expected_bidder_agent_id: "duplicate/β",
            },
            &guard,
            &live,
            &mut read_io,
            &mut write_io,
            &mut read_key_work,
            &mut write_key_work,
            &mut remaining,
        );
        expected = change_result.unwrap_or_else(|error| {
            panic!(
                "delete ordinal {ordinal} failed with {error:?}; read nodes/bytes remaining={}/{}, write nodes/read-bytes remaining={}/{}, puts={}; operation read nodes={} bytes={} value_reads={} state_reads={} puts={}",
                read_io.nodes_remaining,
                read_io.read_bytes_remaining,
                write_io.nodes_remaining,
                write_io.read_bytes_remaining,
                values.put_count(),
                operation_nodes - read_io.nodes_remaining,
                operation_bytes - read_io.read_bytes_remaining,
                values.read_counts().0 - operation_reads.0,
                values.read_counts().1 - operation_reads.1,
                values.put_count() - operation_puts,
            )
        });
        let mutation_nodes = operation_nodes - read_io.nodes_remaining;
        let mutation_bytes = operation_bytes - read_io.read_bytes_remaining;
        let mutation_reads = values.read_counts().0 - operation_reads.0;
        let mutation_state_reads = values.read_counts().1 - operation_reads.1;
        let mutation_puts = values.put_count() - operation_puts;
        expected_ids.remove(ordinal as usize);
        let child = expected
            .validate_binding(
                &ModuleMarketplaceFieldV1::ArtifactBids.schema(),
                &expected.owner_key,
                StateNamespaceV1::Business,
            )
            .unwrap();
        let oracle = read_bid_ids(child, &values, &memory, expected_ids.len() as u64);
        assert_eq!(
            oracle.ids, expected_ids,
            "sequence after deleting ordinal {ordinal}"
        );
        audit_bid_index_tree(child, &values, &memory, &expected_ids);
        eprintln!(
            "mutator delete {ordinal}: nodes={mutation_nodes} bytes={mutation_bytes} value_reads={mutation_reads} state_reads={mutation_state_reads} puts={mutation_puts}"
        );
        eprintln!(
            "delete {ordinal} full readback oracle: nodes={} bytes={} value_reads={} state_reads={}",
            oracle.nodes, oracle.bytes, oracle.value_reads, oracle.state_reads
        );
    }

    guard = transaction.guard();
    let prepared = transaction.seal(&guard, &live, 0).unwrap();
    assert_eq!(prepared.record.reads.len(), 2);
    assert_eq!(prepared.record.writes.len(), 1);
    assert_eq!(
        prepared.record.writes[0].namespace,
        StateNamespaceV1::Business
    );
    assert_eq!(
        prepared.record.writes[0].mutation.before,
        Some(
            parent
                .roots
                .state_root(StateNamespaceV1::Business)
                .get(&prepared.record.writes[0].mutation.key, &state_pages)
                .unwrap()
                .unwrap()
        )
    );
    TransitionVerifier {
        parent: &parent,
        operation: [34; 32],
        source: &state_pages,
        memory: &memory,
        class: MemoryClass::Ordinary,
        max_pending_node_bytes: 16 << 20,
    }
    .verify(&prepared.record)
    .unwrap();
    for page in &prepared.new_nodes {
        state_pages
            .0
            .insert(page.digest.clone(), page.bytes.clone());
    }

    let descriptor = ModuleMarketplaceFieldV1::ArtifactBids.descriptor().unwrap();
    let outer_key = WorldFieldKeyV1::new(
        descriptor,
        WorldFieldRecordKindV1::Entry,
        Some({
            let mut semantic = Vec::new();
            write_semantic_key_v1(&"bid-map-key", &mut semantic).unwrap();
            *blake3::hash(&semantic).as_bytes()
        }),
    )
    .unwrap();
    let outer_root = prepared
        .record
        .after
        .state_root(StateNamespaceV1::Business)
        .get(outer_key.as_bytes(), &state_pages)
        .unwrap()
        .unwrap();
    let (outer_info, outer_semantic, outer_payload) =
        read_member(&outer_root, &outer_key, &values, &memory);
    assert_eq!(outer_info.codec, MemberPayloadCodecV1::RecordRoot);
    assert_eq!(outer_semantic, {
        let mut semantic = Vec::new();
        write_semantic_key_v1(&"bid-map-key", &mut semantic).unwrap();
        semantic
    });
    assert_eq!(outer_payload, expected.canonical_bytes().unwrap());

    let child = expected
        .validate_binding(
            &ModuleMarketplaceFieldV1::ArtifactBids.schema(),
            &expected.owner_key,
            StateNamespaceV1::Business,
        )
        .unwrap();
    assert_eq!(child.leaf_count, 3 + 7 * 7 + 7);
    let oracle = read_bid_ids(child, &values, &memory, 7);
    eprintln!(
        "independent read_bid_ids oracle: nodes={} bytes={} value_reads={} state_reads={}",
        oracle.nodes, oracle.bytes, oracle.value_reads, oracle.state_reads
    );
    assert_eq!(oracle.ids, [1, 2, 3, 9, 5, 6, 7]);
    let bids_field = ModuleMarketplaceFieldV1::ArtifactBids.descriptor().unwrap();
    let expected_order_ids = [101, 102, 103, 555, 105, 106, 107];
    for (stable_id, order_id) in [1, 2, 3, 9, 5, 6, 7].into_iter().zip(expected_order_ids) {
        let key = |field| (("bid", stable_id), field);
        assert_eq!(
            child_payload(child, bids_field, &key("order_id"), &values, &memory),
            (
                MemberPayloadCodecV1::U64,
                (order_id as u64).to_be_bytes().to_vec()
            )
        );
        if stable_id == 9 {
            assert_eq!(
                child_payload(child, bids_field, &key("bidder_agent_id"), &values, &memory,),
                (
                    MemberPayloadCodecV1::Text,
                    "inserted/雪".as_bytes().to_vec()
                )
            );
            assert_eq!(
                child_payload(child, bids_field, &key("price_amount"), &values, &memory),
                (MemberPayloadCodecV1::I64, i64::MIN.to_be_bytes().to_vec())
            );
        }
    }
    for deleted_id in [0u64, 4, 8] {
        let semantic_key = (("bid", deleted_id), "present");
        let mut semantic = Vec::new();
        write_semantic_key_v1(&semantic_key, &mut semantic).unwrap();
        let deleted_key = WorldFieldKeyV1::new(
            bids_field,
            WorldFieldRecordKindV1::Entry,
            Some(*blake3::hash(&semantic).as_bytes()),
        )
        .unwrap();
        assert!(
            child
                .get(deleted_key.as_bytes(), &values)
                .unwrap()
                .is_none()
        );
    }
}

#[cfg(feature = "test_tier_full")]
#[test]
fn marketplace_bid_overlay_expected_mismatch_poisoned_after_prior_prefix() {
    let memory = MemoryBudget::new(128 << 20, 4 << 20).unwrap();
    let (mut values, parent, state_pages, mut expected) = bid_overlay_parent(&memory, 9);
    let live = parent.fence().unwrap();
    let mut transaction = ExecutionTransaction::begin(
        parent,
        [35; 32],
        &state_pages,
        &memory,
        TransactionLimits {
            max_reads: 16,
            max_writes: 8,
            max_facts: 0,
            max_pending_node_bytes: 16 << 20,
        },
    )
    .unwrap();
    let mut read_io = ValueIoBudget {
        nodes_remaining: 100_000,
        read_bytes_remaining: 1 << 30,
        write_bytes_remaining: 64 << 20,
    };
    let mut write_io = ValueIoBudget {
        nodes_remaining: 100_000,
        read_bytes_remaining: 1 << 30,
        write_bytes_remaining: 64 << 20,
    };
    let mut read_key_work = SemanticKeyBudget {
        bytes_remaining: 16 << 20,
    };
    let mut write_key_work = SemanticKeyBudget {
        bytes_remaining: 16 << 20,
    };
    let mut remaining = 20_000;
    let inserted = ModuleArtifactBidState {
        order_id: 555,
        bidder_agent_id: "inserted".into(),
        price_kind: ResourceKind::Electricity,
        price_amount: 10,
        bid_at: 11,
    };
    let guard = transaction.guard();
    expected = apply_bid_change(
        &mut transaction,
        &mut values,
        &memory,
        &expected,
        ModuleArtifactBidChangeV1::Insert {
            ordinal: 5,
            bid: &inserted,
        },
        &guard,
        &live,
        &mut read_io,
        &mut write_io,
        &mut read_key_work,
        &mut write_key_work,
        &mut remaining,
    )
    .unwrap();
    let puts_before_bad_change = values.put_count();
    let guard = transaction.guard();
    let error = apply_bid_change(
        &mut transaction,
        &mut values,
        &memory,
        &expected,
        ModuleArtifactBidChangeV1::Delete {
            ordinal: 0,
            expected_order_id: 999,
            expected_bidder_agent_id: "duplicate/β",
        },
        &guard,
        &live,
        &mut read_io,
        &mut write_io,
        &mut read_key_work,
        &mut write_key_work,
        &mut remaining,
    )
    .unwrap_err();
    assert!(matches!(
        error,
        crate::incremental_field_overlay::WorldFieldOverlayErrorV1::Value(ValueTreeError::Invalid(
            "marketplace bid delete expected value"
        ))
    ));
    assert_eq!(values.put_count(), puts_before_bad_change);
    assert!(matches!(
        transaction.seal(&guard, &live, 0),
        Err(oasis7_formal_protocol::incremental_execution::ExecutionError::Aborted)
    ));
}
