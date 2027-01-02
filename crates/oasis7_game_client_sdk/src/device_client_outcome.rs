use super::*;

impl Client {
    /// Reject creating or submitting a context outcome while a cached original
    /// action is not canonically verified `Rejected`. Unsettled (`Unknown`,
    /// `Pending`, `Received`, `Expired`, `HistoryUnavailable`) and `Committed`
    /// actions, as well as lookup/signature failures, always fail closed.
    pub(crate) fn ensure_no_unsettled_or_committed_action(
        &self,
        operation: &str,
    ) -> Result<Option<SubmitIntentRequest<WorldServicePayloadV1>>, String> {
        let Some(action) = self.cached_intent(ClientStateKind::Action, operation)? else {
            return Ok(None);
        };
        let response = self.lookup(&action)?;
        if matches!(response.outcome, IntentOutcome::Rejected { .. }) {
            Ok(Some(action))
        } else {
            Err("context has an original action; recover that result instead".into())
        }
    }

    /// Settle only the original context with an explicit public terminal reason.
    /// An unsettled or committed action always retains this operation's identity;
    /// only a canonically verified `Rejected` action may be followed by an outcome.
    pub fn outcome(&self, operation: &str, reason: &str) -> Result<IntentResponse<Value>, String> {
        if ![
            "executor_aborted",
            "provider_failed",
            "transport_exhausted",
            "context_expired",
        ]
        .contains(&reason)
        {
            return Err("unsupported context outcome".into());
        }
        let verified_rejected_action = self.ensure_no_unsettled_or_committed_action(operation)?;
        let request =
            if let Some(request) = self.cached_intent(ClientStateKind::Outcome, operation)? {
                let WorldServicePayloadV1::Scheduler(signed) = &request.signed_payload else {
                    return Err("invalid cached outcome".into());
                };
                let SchedulerOperationV1::TaskProviderFailure {
                    reason: original, ..
                } = &signed.request.operation
                else {
                    return Err("invalid cached outcome".into());
                };
                if original != reason {
                    return Err("context already has a different original outcome".into());
                }
                request
            } else {
                let (intent, used_public_fallback) = if reason == "context_expired" {
                    (self.public_outcome_from_prefix(operation, reason)?, true)
                } else {
                    let signed = self.context_read_proof(operation)?;
                    match self.read_context_original(&signed) {
                        Ok(captured) => (outcome_intent(&captured, reason)?, false),
                        Err(crate::WorldServiceClientError::Rejected { status: 409, .. }) => {
                            (self.public_outcome_from_prefix(operation, reason)?, true)
                        }
                        Err(error) => {
                            return Err(format!(
                                "private context {}; query original results and refresh",
                                failure_tag(&error)
                            ));
                        }
                    }
                };
                if used_public_fallback {
                    if self
                        .cached_intent(ClientStateKind::Outcome, operation)?
                        .is_some()
                    {
                        return Err("original write exists; query original result".into());
                    }
                    if let Some(current_action) =
                        self.cached_intent(ClientStateKind::Action, operation)?
                        && verified_rejected_action.as_ref().map(|a| &a.correlation)
                            != Some(&current_action.correlation)
                    {
                        self.ensure_no_unsettled_or_committed_action(operation)?;
                    }
                }
                let signed = self.sign("scheduler", intent)?;
                self.cache_intent(
                    ClientStateKind::Outcome,
                    operation,
                    WorldServicePayloadV1::Scheduler(signed),
                )?
            };
        self.submit_and_poll(&request)
    }

    fn public_outcome_from_prefix(
        &self,
        operation: &str,
        reason: &str,
    ) -> Result<SchedulerIntentV1, String> {
        let prefix = self
            .cached_intent(ClientStateKind::Prefix, operation)?
            .ok_or("original context prefix unavailable")?;
        let prefix_result = self.lookup(&prefix)?;
        if !matches!(prefix_result.outcome, IntentOutcome::Committed { .. }) {
            return Err(
                "original context prefix is not committed; recover that result instead".into(),
            );
        }
        let WorldServicePayloadV1::Scheduler(signed) = prefix.signed_payload else {
            return Err("invalid original prefix".into());
        };
        let SchedulerOperationV1::TaskProviderPrefix { context } = signed.request.operation else {
            return Err("invalid original prefix".into());
        };
        let view = self.public_view()?;
        if reason == "context_expired" {
            validate_expired_retirement(&context, view.task_fence(), view.logical_tick())?;
        } else {
            validate_active_public_closure(&context, view.task_fence(), view.logical_tick())?;
        }
        let binding = view
            .projection()
            .runtime_binding
            .as_ref()
            .ok_or("current public Runtime binding unavailable")?;
        let base = oasis7_agent_api::world_cognition::RuntimeCognitionBaseBindingV1 {
            world_id: binding.world_id.clone(),
            branch_id: binding.branch_id.clone(),
            finality_epoch: binding.finality_epoch,
            finality_block_hash: binding
                .finality_block_hash
                .as_ref()
                .map(ToString::to_string),
            finality_status: binding.finality_status.clone(),
            base_tick: binding.base_tick,
            base_world_hash: binding.base_world_hash.to_string(),
            reorg_epoch: binding.reorg_epoch,
            runtime_manifest_hash: binding.runtime_manifest_hash.to_string(),
        };
        public_outcome_intent(&context, base, reason)
    }
}

/// First-creation guard only: cached outcomes keep their exact original request.
fn validate_expired_retirement(
    context: &oasis7_agent_api::game::TaskContextIdentityV1,
    current_fence: Option<&GameTaskFenceV1>,
    current_tick: u64,
) -> Result<(), String> {
    use oasis7_agent_api::game::GameTaskStatusV1;
    if current_fence != Some(&context.fence)
        || context.fence.task_status != GameTaskStatusV1::Active
        || current_tick <= context.valid_until_tick.0
    {
        return Err(
            "context retirement requires current Active task fence and strictly expired lease"
                .into(),
        );
    }
    Ok(())
}

fn validate_active_public_closure(
    context: &oasis7_agent_api::game::TaskContextIdentityV1,
    current_fence: Option<&GameTaskFenceV1>,
    current_tick: u64,
) -> Result<(), String> {
    use oasis7_agent_api::game::GameTaskStatusV1;
    if current_fence != Some(&context.fence)
        || context.fence.task_status != GameTaskStatusV1::Active
        || current_tick > context.valid_until_tick.0
    {
        return Err(
            "context closure requires current Active task fence and unexpired lease".into(),
        );
    }
    Ok(())
}

#[cfg(test)]
#[path = "device_client_outcome_tests.rs"]
mod tests;
