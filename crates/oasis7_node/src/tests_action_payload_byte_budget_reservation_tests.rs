use super::*;

#[test]
fn synced_replication_and_restore_state_clear_release_owned_pending_reservation() {
    for (world_id, pending_hash, via_restore) in [
        ("world-sync-clear-reservation", "sync-clear-pending", false),
        (
            "world-restore-clear-reservation",
            "restore-clear-pending",
            true,
        ),
    ] {
        let config = proposal_budget_config(world_id, 32);
        let mut engine = PosNodeEngine::new(&config).expect("engine");
        let actions = vec![proposal_action(&config, 1, 16)];
        reserve_action_payload_bytes(
            &engine.pending_consensus_action_queue_bytes,
            engine.max_pending_consensus_action_queue_bytes,
            16,
        )
        .expect("pending reservation");
        engine.pending = Some(pending_proposal(
            &config,
            "node-a",
            1,
            pending_hash,
            actions,
        ));

        if via_restore {
            let snapshot = engine.export_state_snapshot();
            engine
                .restore_state_snapshot(snapshot, None)
                .expect("restore state snapshot");
        } else {
            engine
                .record_synced_replication_height(1, "sync-boundary".to_string(), 2_000)
                .expect("record synced height");
        }

        assert!(engine.pending.is_none());
        assert_eq!(
            engine
                .pending_consensus_action_queue_bytes
                .load(Ordering::Acquire),
            0,
        );
    }
}

#[test]
fn rollback_clear_releases_owned_pending_reservation() {
    let config = proposal_budget_config("world-rollback-clear-reservation", 32);
    let mut engine = PosNodeEngine::new(&config).expect("engine");
    let actions = vec![proposal_action(&config, 1, 16)];
    reserve_action_payload_bytes(
        &engine.pending_consensus_action_queue_bytes,
        engine.max_pending_consensus_action_queue_bytes,
        16,
    )
    .expect("pending reservation");
    engine.pending = Some(pending_proposal(
        &config,
        "node-a",
        2,
        "rollback-clear-pending",
        actions,
    ));

    engine
        .rollback_to_replicated_commit_boundary(
            1,
            "rollback-boundary".to_string(),
            2_000,
            None,
            None,
        )
        .expect("rollback boundary");

    assert!(
        engine.pending.is_none(),
        "rollback must clear pending proposal"
    );
    assert_eq!(
        engine
            .pending_consensus_action_queue_bytes
            .load(Ordering::Acquire),
        0,
        "rollback clear must release the owned reservation"
    );
}

#[test]
fn rejected_proposal_requeue_keeps_owned_reservation_on_conflict() {
    let config = proposal_budget_config("world-requeue-owned-reservation", 48);
    let mut engine = PosNodeEngine::new(&config).expect("engine");
    let original = proposal_action(&config, 1, 16);
    let pointer = original.payload_cbor.as_ptr();
    let conflicting =
        NodeConsensusAction::from_payload(1, config.player_id.clone(), vec![0xff; 16]).unwrap();
    let decision = PosDecision {
        height: 1,
        slot: 0,
        epoch: 0,
        proposer_id: config.node_id.clone(),
        status: PosConsensusStatus::Rejected,
        block_hash: "rejected".into(),
        action_root: compute_consensus_action_root(std::slice::from_ref(&original)).unwrap(),
        committed_actions: vec![original.clone()],
        approved_stake: 0,
        rejected_stake: 100,
        required_stake: 67,
        total_stake: 100,
    };
    engine.pending = Some(pending_proposal(
        &config,
        &config.node_id,
        1,
        "rejected",
        vec![original],
    ));
    engine.pending_consensus_actions.insert(1, conflicting);
    engine.set_pending_action_reservation(16);
    // Proposal, engine queue, and an independently occupied external slot.
    engine
        .pending_consensus_action_queue_bytes
        .store(48, Ordering::Release);
    let err = engine.apply_decision(&decision).unwrap_err();
    assert!(err.to_string().contains("conflicting consensus action"));
    assert_eq!(engine.pending_action_reservation_bytes(), 16);
    assert_eq!(
        engine.pending.as_ref().unwrap().committed_actions[0]
            .payload_cbor
            .as_ptr(),
        pointer
    );
    assert_eq!(engine.pending_consensus_actions.len(), 1);
    assert_eq!(
        engine
            .pending_consensus_action_queue_bytes
            .load(Ordering::Acquire),
        48
    );
    // Release only the unrelated conflicting queue entry and retry.
    engine.pending_consensus_actions.remove(&1).unwrap();
    release_action_payload_bytes(&engine.pending_consensus_action_queue_bytes, 16);
    engine.apply_decision(&decision).unwrap();
    assert!(engine.pending.is_none());
    assert_eq!(engine.pending_action_reservation_bytes(), 0);
    assert_eq!(
        engine.pending_consensus_actions[&1],
        decision.committed_actions[0]
    );
    assert_eq!(
        engine.pending_consensus_actions[&1].payload_cbor.as_ptr(),
        pointer,
        "successful requeue moves the original allocation"
    );
    let bytes = &engine.pending_consensus_action_queue_bytes;
    assert_eq!(bytes.load(Ordering::Acquire), 32);

    let h = engine.next_height;
    let proposal = pending_proposal(&config, "node-a", h, "next", vec![]);
    engine.pending = Some(proposal);
    let idle = engine.refresh_pending_votes(20).unwrap();
    assert_eq!(idle.height, engine.committed_height);
    assert_eq!(engine.pending.as_ref().unwrap().height, 2);
}

#[test]
fn pos_merge_index_uses_shared_pool_and_preserves_reservation_contract() {
    use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, requested_btree_bytes};

    let action = NodeConsensusAction::from_payload(1, "player", vec![1; 16]).unwrap();
    let index_bytes = requested_btree_bytes::<u64, &NodeConsensusAction>(1).unwrap();
    let pool = MemoryBudget::new(index_bytes, 0).unwrap();
    let occupied = pool.reserve(1, MemoryClass::Ordinary).unwrap();
    let mut pending = BTreeMap::new();
    let counter = AtomicUsize::new(32);

    // The unrelated reservation (16 bytes) survives a refused ordinary merge.
    assert_payload_budget_reservation_err(
        &merge_pending_consensus_actions_with_budget(
            &mut pending,
            crate::consensus_support::QueuedMergeInput {
                actions: vec![action.clone()],
                index_fee: None,
            },
            8,
            &counter,
            64,
            true,
            &pool,
        ),
        "merge_pending_consensus_actions_with_budget( &mut pending, crate::con...",
    );
    assert!(pending.is_empty());
    assert_eq!(counter.load(Ordering::Acquire), 16);
    assert_eq!(pool.used(), 1);

    // A rejected proposal still owns its original reservation and bytes.
    counter.store(32, Ordering::Release);
    let mut rejected = vec![action];
    let pointer = rejected[0].payload_cbor.as_ptr();
    assert_payload_budget_reservation_err(
        &crate::consensus_support::merge_rejected_consensus_actions_with_budget(
            &mut pending,
            &mut rejected,
            8,
            &counter,
            64,
            true,
            &pool,
        ),
        "crate::consensus_support::merge_rejected_consensus_actions_with_budge...",
    );
    assert!(pending.is_empty());
    assert_eq!(counter.load(Ordering::Acquire), 32);
    assert_eq!(rejected[0].payload_cbor.as_ptr(), pointer);
    assert_eq!(pool.used(), 1);

    drop(occupied);
    crate::consensus_support::merge_rejected_consensus_actions_with_budget(
        &mut pending,
        &mut rejected,
        8,
        &counter,
        64,
        true,
        &pool,
    )
    .unwrap();
    assert!(rejected.is_empty());
    assert_eq!(pending[&1].payload_cbor.as_ptr(), pointer);
    assert_eq!(counter.load(Ordering::Acquire), 32);
    assert_eq!(pool.used(), 0);
}

#[test]
fn pos_merge_scratch_shortage_keeps_public_queue_until_admitted() {
    use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, requested_btree_bytes};

    let original = NodeConsensusAction::from_payload(1, "player", vec![1; 16]).unwrap();
    let pointer = original.payload_cbor.as_ptr();
    let mut public = vec![original];
    let mut pending = BTreeMap::new();
    let counter = AtomicUsize::new(16);
    let bytes = requested_btree_bytes::<u64, &NodeConsensusAction>(1).unwrap();
    let pool = MemoryBudget::new(bytes, 0).unwrap();
    let occupied = pool.reserve(1, MemoryClass::Ordinary).unwrap();
    let refused =
        crate::consensus_support::dequeue_pending_consensus_actions(&mut public, 1, &pool);
    assert!(refused.actions.is_empty());
    assert!(refused.index_fee.is_none());
    assert_eq!(public[0].payload_cbor.as_ptr(), pointer);
    assert_eq!(counter.load(Ordering::Acquire), 16);
    assert_eq!(pool.used(), 1);
    drop(occupied);

    let admitted =
        crate::consensus_support::dequeue_pending_consensus_actions(&mut public, 1, &pool);
    assert!(public.is_empty());
    assert_eq!(pool.used(), bytes);
    assert_eq!(admitted.actions[0].payload_cbor.as_ptr(), pointer);
    merge_pending_consensus_actions_with_budget(
        &mut pending,
        admitted,
        8,
        &counter,
        64,
        true,
        &pool,
    )
    .unwrap();
    assert_eq!(pending[&1].payload_cbor.as_ptr(), pointer);
    assert_eq!(counter.load(Ordering::Acquire), 16);
    assert_eq!(pool.used(), 0);
}

#[test]
fn pos_partial_dequeue_admits_batch_backing_before_moving_originals() {
    use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, requested_btree_bytes};

    let first = NodeConsensusAction::from_payload(1, "player", vec![1; 16]).unwrap();
    let second = NodeConsensusAction::from_payload(2, "player", vec![2; 16]).unwrap();
    let first_ptr = first.payload_cbor.as_ptr();
    let second_ptr = second.payload_cbor.as_ptr();
    let mut public = vec![first, second];
    let mut pending = BTreeMap::new();
    let counter = AtomicUsize::new(32);
    let bytes = requested_btree_bytes::<u64, &NodeConsensusAction>(1).unwrap()
        + std::mem::size_of::<NodeConsensusAction>();
    let pool = MemoryBudget::new(bytes, 0).unwrap();
    let occupied = pool.reserve(1, MemoryClass::Ordinary).unwrap();
    let refused =
        crate::consensus_support::dequeue_pending_consensus_actions(&mut public, 1, &pool);
    assert!(refused.actions.is_empty());
    assert!(refused.index_fee.is_none());
    assert_eq!(public.len(), 2);
    assert_eq!(public[0].payload_cbor.as_ptr(), first_ptr);
    assert_eq!(public[1].payload_cbor.as_ptr(), second_ptr);
    assert_eq!(counter.load(Ordering::Acquire), 32);
    assert_eq!(pool.used(), 1);
    drop(occupied);

    let admitted =
        crate::consensus_support::dequeue_pending_consensus_actions(&mut public, 1, &pool);
    assert_eq!(public.len(), 1);
    assert_eq!(public[0].payload_cbor.as_ptr(), second_ptr);
    assert_eq!(admitted.actions.capacity(), 1);
    assert_eq!(admitted.actions[0].payload_cbor.as_ptr(), first_ptr);
    assert_eq!(pool.used(), bytes);
    merge_pending_consensus_actions_with_budget(
        &mut pending,
        admitted,
        8,
        &counter,
        64,
        true,
        &pool,
    )
    .unwrap();
    assert_eq!(pending[&1].payload_cbor.as_ptr(), first_ptr);
    assert_eq!(counter.load(Ordering::Acquire), 32);
    assert_eq!(pool.used(), 0);
}

#[test]
fn pos_worker_preserves_public_original_when_hook_lock_fails() {
    let config = NodeConfig::new("node-hook-poison", "world-hook-poison", NodeRole::Observer)
        .unwrap()
        .with_tick_interval(Duration::from_millis(10))
        .unwrap();
    let mut runtime = NodeRuntime::new(config).with_execution_hook(ByteBudgetExecutionHook);
    runtime.start().unwrap();
    let hook = Arc::clone(runtime.execution_hook.as_ref().unwrap());
    let raw = accepted_action_payload();
    let pointer = raw.as_ptr();
    let used = runtime.memory_budget.used();
    let poison = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _held = hook.lock().unwrap();
        // Ordinary legacy ingress does not require governance hook preflight.
        runtime.submit_consensus_action_payload(1, raw).unwrap();
        panic!("poison execution hook after accepting the action");
    }));
    assert_payload_budget_reservation_err(&poison, "poison");
    assert!(hook.is_poisoned());

    let deadline = Instant::now() + Duration::from_secs(3);
    while !runtime
        .snapshot()
        .last_error
        .as_deref()
        .is_some_and(|error| error.contains("execution hook lock poisoned"))
        && Instant::now() < deadline
    {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        runtime
            .snapshot()
            .last_error
            .as_deref()
            .is_some_and(|error| error.contains("execution hook lock poisoned"))
    );
    {
        let pending = runtime.pending_consensus_actions.lock().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].payload_cbor.as_ptr(), pointer);
    }
    assert_eq!(
        runtime
            .pending_consensus_action_queue_bytes
            .load(Ordering::Acquire),
        16
    );
    assert_eq!(runtime.memory_budget.used(), used);
    hook.clear_poison();
    runtime.stop().unwrap();
}

#[test]
fn pos_proposal_selection_reuses_validated_input_height_and_original() {
    use oasis7_consensus::replicated_execution_input::NodeReplicatedExecutionInputV1;

    let config = NodeConfig::new(
        "node-input-height",
        "world-input-height",
        NodeRole::Observer,
    )
    .unwrap();
    let mut engine = PosNodeEngine::new(&config).unwrap();
    let input = NodeConsensusAction::from_payload(
        REPLICATED_EXECUTION_INPUT_ACTION_ID,
        REPLICATED_EXECUTION_INPUT_SUBMITTER,
        NodeReplicatedExecutionInputV1::new("fixture", 4, vec![1, 2, 3])
            .encode()
            .unwrap(),
    )
    .unwrap();
    let pointer = input.payload_cbor.as_ptr();
    let bytes = input.payload_cbor.len();
    engine
        .pending_consensus_action_queue_bytes
        .store(bytes, Ordering::Release);
    engine
        .pending_consensus_actions
        .insert(input.action_id, input);
    engine.next_height = 3;
    assert!(
        engine
            .drain_proposable_consensus_actions(1)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        engine.pending_consensus_actions[&REPLICATED_EXECUTION_INPUT_ACTION_ID]
            .payload_cbor
            .as_ptr(),
        pointer
    );
    assert_eq!(
        engine
            .pending_consensus_action_queue_bytes
            .load(Ordering::Acquire),
        bytes
    );
    engine.next_height = 4;
    let selected = engine.drain_proposable_consensus_actions(1).unwrap();
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].payload_cbor.as_ptr(), pointer);
    assert!(engine.pending_consensus_actions.is_empty());
    assert_eq!(
        engine
            .pending_consensus_action_queue_bytes
            .load(Ordering::Acquire),
        bytes
    );
    let input = selected.into_iter().next().unwrap();
    engine
        .pending_consensus_actions
        .insert(input.action_id, input);
    engine.next_height = 5;
    assert!(
        engine
            .drain_proposable_consensus_actions(1)
            .unwrap()
            .is_empty()
    );
    assert!(engine.pending_consensus_actions.is_empty());
    assert_eq!(
        engine
            .pending_consensus_action_queue_bytes
            .load(Ordering::Acquire),
        0
    );
}

#[test]
fn pos_proposal_filter_keeps_order_and_refunds_rejected_batch() {
    let config = NodeConfig::new("node-filter", "world-filter", NodeRole::Observer).unwrap();
    let mut engine = PosNodeEngine::new(&config).unwrap();
    let first = NodeConsensusAction::from_payload(1, "player", accepted_action_payload()).unwrap();
    let last = NodeConsensusAction::from_payload(3, "player", accepted_action_payload()).unwrap();
    let pointers = [first.payload_cbor.as_ptr(), last.payload_cbor.as_ptr()];
    engine.pending_consensus_actions.insert(3, last);
    engine.pending_consensus_actions.insert(1, first);
    engine
        .pending_consensus_action_queue_bytes
        .store(32, Ordering::Release);
    let selected = engine.drain_proposable_consensus_actions(1).unwrap();
    assert_eq!(selected.len(), 2);
    assert_eq!(selected[0].action_id, 1);
    assert_eq!(selected[1].action_id, 3);
    assert_eq!(selected[0].payload_cbor.as_ptr(), pointers[0]);
    assert_eq!(selected[1].payload_cbor.as_ptr(), pointers[1]);

    for action in selected {
        engine
            .pending_consensus_actions
            .insert(action.action_id, action);
    }
    let malformed = NodeConsensusAction::from_payload(2, "player", vec![0xff]).unwrap();
    engine.pending_consensus_actions.insert(2, malformed);
    engine
        .pending_consensus_action_queue_bytes
        .store(33, Ordering::Release);
    assert_payload_budget_reservation_err(
        &engine.drain_proposable_consensus_actions(1),
        "engine.drain_proposable_consensus_actions(1)",
    );
    assert!(engine.pending_consensus_actions.is_empty());
    assert_eq!(
        engine
            .pending_consensus_action_queue_bytes
            .load(Ordering::Acquire),
        0
    );
}

fn assert_payload_budget_reservation_err<T, E: std::fmt::Debug>(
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
