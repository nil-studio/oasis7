use super::*;
use oasis7_runtime_host::runner::RuntimeRunnerHostExt;

impl RuntimeLlmSidecar {
    pub(in crate::viewer::runtime_live) fn next_llm_decision(
        &mut self,
        world: &mut RuntimeWorld,
        config: &WorldConfig,
        world_id: &str,
    ) -> Option<RuntimeLlmDecision> {
        if !self.is_llm_mode() || self.llm_decision_mailbox == 0 {
            return None;
        }
        self.llm_decision_mailbox = self.llm_decision_mailbox.saturating_sub(1);

        if let Err(message) = self.sync_shadow_kernel(world, config) {
            return Some(RuntimeLlmDecision::from_error(world, message));
        }
        if let Err(message) = self.ensure_runner_initialized() {
            return Some(RuntimeLlmDecision::from_error(world, message));
        }
        if self.provider_service_required
            && let Err(message) = self.sync_canonical_goal_prompt()
        {
            return Some(RuntimeLlmDecision::from_error(world, message));
        }
        {
            let Some(runner) = self
                .runner
                .as_mut()
                .and_then(RuntimeDecisionRunner::async_runner_mut)
            else {
                return Some(RuntimeLlmDecision::from_error(
                    world,
                    "native provider runner is unavailable for feedback recovery".to_string(),
                ));
            };
            if runner.active_turn_count() == 0 && self.provider_service_required {
                // A redacted local World is not canonical feedback history.
                // Missing history leaves recovery uninitialized; fresh admission
                // fails closed separately so issued cleanup can still progress.
                if let Some(view) = self.provider_service_projection.as_ref()
                    && let Some(authority) = view.agent_context.as_ref()
                    && let Some(history) = view.feedback_history.as_ref()
                    && let Err(message) = crate::runtime_host::feedback::restore_preverified(history, &authority.agent_id, runner) {
                        tracing::warn!(%message, "authenticated feedback recovery fenced");
                    }
            } else if runner.active_turn_count() == 0
                && runner.host_needs_feedback_recovery()
                && let Err(message) = crate::viewer::runtime_live::llm_sidecar_feedback_recovery::
                    restore_agent_feedback_history(world, runner)
            {
                return Some(RuntimeLlmDecision::from_error(world, message));
            }
        }
        // Chain-sync can enqueue authoritative completions before this lazy
        // runner is registered.  Flush the durable mailbox immediately after
        // registration so Builtin and ProviderBacked lanes share the same
        // startup delivery guarantee.
        self.flush_pending_provider_world_events();
        let mut kernel = match self.shadow_kernel.take() {
            Some(kernel) => kernel,
            None => {
                return Some(RuntimeLlmDecision::from_error(
                    world,
                    "shadow kernel not initialized".to_string(),
                ));
            }
        };
        if matches!(
            self.runner,
            Some(RuntimeDecisionRunner::Builtin(_) | RuntimeDecisionRunner::ProviderBacked(_))
        ) {
            let decision = self.next_async_provider_decision(world, &mut kernel, world_id);
            self.shadow_kernel = Some(kernel);
            return decision;
        }
        self.shadow_kernel = Some(kernel);
        None
    }
}
