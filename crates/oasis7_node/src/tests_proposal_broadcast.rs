use super::*;

#[test]
fn proposal_broadcast_restores_original_actions_and_reservation_until_retry() {
    let config = proposal_budget_config("world-proposal-retry", 16);
    let mut engine = PosNodeEngine::new(&config).unwrap();
    let actions = vec![proposal_action(&config, 1, 16)];
    let batch = actions.as_ptr();
    let child = actions[0].payload_cbor.as_ptr();
    engine.adjust_pending_proposal_reservation(16).unwrap();
    engine.set_pending_action_reservation(16);
    engine.pending = Some(pending_proposal(&config, "node-a", 1, "block", actions));
    let check = |engine: &PosNodeEngine| {
        let actions = &engine.pending.as_ref().unwrap().committed_actions;
        assert_eq!(actions.as_ptr(), batch);
        assert_eq!(actions[0].payload_cbor.as_ptr(), child);
        assert_eq!(engine.pending_action_reservation_bytes(), 16);
        assert_eq!(
            engine
                .pending_consensus_action_queue_bytes
                .load(Ordering::Acquire),
            16
        );
    };
    let failure = engine.publish_pending_proposal("node-a", &config.world_id, 1000, |message| {
        assert_eq!(message.actions.as_ptr(), batch);
        assert_eq!(message.actions[0].payload_cbor.as_ptr(), child);
        Err(NodeError::Gossip {
            reason: "injected".into(),
        })
    });
    assert!(matches!(failure, Err(NodeError::Gossip { reason }) if reason == "injected"));
    check(&engine);
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            engine.publish_pending_proposal("node-a", &config.world_id, 1000, |_| {
                panic!("transport unwind")
            })
        }))
        .is_err()
    );
    check(&engine);
    engine
        .publish_pending_proposal("node-a", &config.world_id, 1000, |message| {
            assert_eq!(message.actions.as_ptr(), batch);
            assert_eq!(message.actions[0].payload_cbor.as_ptr(), child);
            Ok(())
        })
        .unwrap();
    check(&engine);
    assert_eq!(engine.last_broadcast_proposal_height, 1);
    engine
        .publish_pending_proposal("node-a", &config.world_id, 1000, |_| {
            panic!("duplicate broadcast")
        })
        .unwrap();
}
