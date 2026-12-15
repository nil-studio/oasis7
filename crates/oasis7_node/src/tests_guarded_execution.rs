use super::*;

fn batch_addresses(context: &NodeExecutionCommitContext) -> (usize, usize) {
    let actions = &context.committed_actions;
    (
        actions.as_ptr() as usize,
        actions
            .first()
            .map_or(0, |action| action.payload_cbor.as_ptr() as usize),
    )
}

struct RetainedHook {
    contexts: Vec<NodeExecutionCommitContext>,
    fail: bool,
    prepared: Option<(usize, usize)>,
}
impl NodeExecutionHook for RetainedHook {
    fn guarded_local_execution(&self) -> bool {
        true
    }
    fn prepare_local_continuation(
        &mut self,
        continuation: &NodeLocalExecutionContinuation,
    ) -> Result<(), String> {
        assert!(self.contexts.is_empty());
        self.prepared = Some(batch_addresses(&continuation.context));
        Ok(())
    }
    fn on_commit(
        &mut self,
        _: NodeExecutionCommitContext,
    ) -> Result<NodeExecutionCommitResult, String> {
        panic!("guarded caller must use typed outcome")
    }
    fn on_commit_outcome_with_expected(
        &mut self,
        context: NodeExecutionCommitContext,
        _: Option<&str>,
        _: Option<&str>,
    ) -> Result<NodeExecutionCommitOutcome, String> {
        let height = context.height;
        if self.contexts.is_empty() {
            assert_eq!(self.prepared.take(), Some(batch_addresses(&context)));
        }
        self.contexts.push(context);
        if self.fail {
            return Err(format!(
                "{EXECUTION_MISSING_PREDECESSOR_RECORD_SIGNATURE}: retained proof missing"
            ));
        }
        Ok(NodeExecutionCommitOutcome::Applied(
            NodeExecutionCommitResult {
                execution_height: height,
                execution_block_hash: "retained-execution".into(),
                execution_state_root: "retained-state".into(),
            },
        ))
    }
}

#[test]
fn guarded_same_height_revalidates_original_hook_and_never_uses_gap_fallback() {
    check_guarded_replay(vec![]);
}

#[test]
fn guarded_preparation_transfers_original_batch_to_execution() {
    let action = NodeConsensusAction::from_payload(1, "player-a", vec![1]).unwrap();
    check_guarded_replay(vec![action]);
}

fn check_guarded_replay(actions: Vec<NodeConsensusAction>) {
    let config = NodeConfig::new("node-a", "guarded-fixture", NodeRole::Sequencer)
        .unwrap()
        .with_require_execution_on_commit(false);
    let mut engine = PosNodeEngine::new(&config).unwrap();
    let decision = PosDecision {
        height: 1,
        slot: 1,
        epoch: 0,
        proposer_id: "node-a".into(),
        status: PosConsensusStatus::Committed,
        block_hash: "original-node-block".into(),
        action_root: compute_consensus_action_root(&actions).unwrap(),
        committed_actions: actions,
        approved_stake: 1,
        rejected_stake: 0,
        required_stake: 1,
        total_stake: 1,
    };
    let mut hook = RetainedHook {
        contexts: vec![],
        fail: false,
        prepared: None,
    };
    for (block, root) in [(Some("peer-block"), None), (None, Some("peer-root"))] {
        let result = engine.apply_committed_execution_with_expected(
            "node-a",
            "guarded-fixture",
            123,
            std::borrow::Cow::Borrowed(&decision),
            Some(&mut hook),
            block,
            root,
        );
        assert!(matches!(result, Err(NodeError::Execution { reason })
            if reason == "guarded engineering execution requires an original local decision"));
        assert!(hook.prepared.is_none());
        assert!(hook.contexts.is_empty());
        assert_eq!(engine.last_execution_height, 0);
    }
    assert!(
        engine
            .apply_committed_execution("node-a", "guarded-fixture", 123, &decision, Some(&mut hook))
            .unwrap()
    );
    assert_eq!(engine.last_execution_height, 1);
    assert_eq!(
        hook.contexts[0].committed_actions,
        decision.committed_actions
    );
    hook.fail = true;
    assert!(
        engine
            .apply_committed_execution("node-a", "guarded-fixture", 123, &decision, Some(&mut hook))
            .is_err()
    );
    assert_eq!(hook.contexts.len(), 2);
    assert_eq!(hook.contexts[0], hook.contexts[1]);
    assert_eq!(
        engine.last_execution_block_hash.as_deref(),
        Some("retained-execution")
    );
    assert_eq!(engine.committed_height, 0);
    let mut alien = decision;
    alien.proposer_id = "network-peer".into();
    assert!(
        engine
            .apply_committed_execution("node-a", "guarded-fixture", 123, &alien, Some(&mut hook))
            .is_err()
    );
    assert_eq!(hook.contexts.len(), 2);
}
