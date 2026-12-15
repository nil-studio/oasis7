use super::*;

pub(super) struct MismatchingRollbackExecutionHook {
    pub(super) received: Vec<NodeConsensusAction>,
    pub(super) restores: Arc<Mutex<Vec<(String, u64)>>>,
}

impl NodeExecutionHook for MismatchingRollbackExecutionHook {
    fn on_commit(
        &mut self,
        context: NodeExecutionCommitContext,
    ) -> Result<NodeExecutionCommitResult, String> {
        self.received = context.committed_actions;
        Ok(NodeExecutionCommitResult {
            execution_height: context.height,
            execution_block_hash: format!("local-exec-block-{}", context.height),
            execution_state_root: format!("local-exec-state-{}", context.height),
        })
    }

    fn restore_to_height(&mut self, world_id: &str, height: u64) -> Result<bool, String> {
        self.restores
            .lock()
            .expect("record restore calls")
            .push((world_id.to_string(), height));
        Ok(true)
    }
}
