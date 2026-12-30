use super::*;
use oasis7_agent_api::world_action::{Action, GeoPos, MaterialLedgerId, MaterialTransitPriority};
use oasis7_client_api::world_service::{IntentOutcome, IntentResponse};
use oasis7_game_client_sdk::device_client::{
    BuildQuoteOutcome, Client, ContextTermination, OperationDisposition,
};
use serde_json::json;

/// SDK adapter retains the original encrypted device operation namespace.
pub struct SdkNativeTaskHost {
    client: Arc<Client>,
    run_binding: std::sync::Mutex<Option<Value>>,
}
impl SdkNativeTaskHost {
    pub fn new(client: Arc<Client>) -> Self {
        Self {
            client,
            run_binding: std::sync::Mutex::new(None),
        }
    }
    pub fn client(&self) -> &Client {
        &self.client
    }
    /// Explicit owner-side control, intentionally absent from NativeTaskTool.
    /// Persist the returned original before submitting through client.remote.
    pub fn prepare_owner_safe_alternative(
        &self,
        proof: oasis7_client_api::world_service::SignedReadRequest<
            oasis7_client_api::safe_alternative::SafeAlternativeCommandV1,
        >,
    ) -> Result<
        oasis7_client_api::world_service::SubmitIntentRequest<
            oasis7_client_api::world_service_wire::WorldServicePayloadV1,
        >,
        String,
    > {
        self.client
            .remote
            .prepare_safe_alternative(proof)
            .map_err(|e| e.to_string())
    }
}
fn state(response: &IntentResponse<Value>) -> NativeTaskRecovery {
    match response.outcome {
        IntentOutcome::Committed { .. } => NativeTaskRecovery::Settled,
        IntentOutcome::Rejected { .. } => NativeTaskRecovery::Rejected,
        IntentOutcome::Expired => NativeTaskRecovery::Expired,
        _ => NativeTaskRecovery::Pending,
    }
}
fn lifecycle_state(disposition: OperationDisposition) -> NativeTaskRecovery {
    match disposition {
        OperationDisposition::Vacant => NativeTaskRecovery::Vacant,
        OperationDisposition::ContextReady => NativeTaskRecovery::Ready,
        OperationDisposition::ActionCommitted => NativeTaskRecovery::Settled,
        OperationDisposition::ContextTerminated { reason } if reason == "context_expired" => {
            NativeTaskRecovery::ContextRetired
        }
        OperationDisposition::ContextTerminated { .. } => NativeTaskRecovery::Aborted,
        OperationDisposition::Rejected { .. } => NativeTaskRecovery::Rejected,
        OperationDisposition::Expired => NativeTaskRecovery::Expired,
        _ => NativeTaskRecovery::Pending,
    }
}
impl NativeTaskHost for SdkNativeTaskHost {
    fn initialize_run(&self, config: &NativeTaskRunConfig) -> Result<u32, String> {
        let control = self.current_control()?;
        let binding = json!({"config":config.binding(),"world":self.client.world,
            "agent":self.client.agent,"task_fence":control.fence});
        let spent = self.client.state.initialize_native_run(
            &config.run_id,
            &binding,
            config.max_model_calls,
        )?;
        *self
            .run_binding
            .lock()
            .map_err(|_| "native run binding lock poisoned")? = Some(binding);
        Ok(spent)
    }
    fn reserve_model_call(
        &self,
        config: &NativeTaskRunConfig,
        operation: &str,
    ) -> Result<u32, String> {
        let binding = self
            .run_binding
            .lock()
            .map_err(|_| "native run binding lock poisoned")?
            .clone()
            .ok_or("native run was not initialized")?;
        self.client.state.reserve_native_model_call(
            &config.run_id,
            &binding,
            config.max_model_calls,
            operation,
        )
    }
    fn recover(&self, operation: &str) -> Result<NativeTaskRecovery, String> {
        Ok(lifecycle_state(
            self.client.recover_operation(operation)?.disposition,
        ))
    }
    fn known_rejection_feedback(
        &self,
        operation: &str,
    ) -> Result<Option<oasis7_game_client_sdk::AuthorizedFeedbackRecord>, String> {
        self.client.known_stale_rejection(operation)
    }
    fn settle_exhausted_context(&self, operation: &str) -> Result<NativeTaskRecovery, String> {
        let observed = self
            .client
            .terminate_context(
                operation,
                &self.initial_fence()?,
                ContextTermination::BudgetExhausted,
            )?
            .ok_or("original context outcome unavailable")?;
        // Budget cleanup remains a no-effect settlement for the runner's
        // existing BudgetExhausted report, never a completed action/turn.
        Ok(match observed.disposition {
            OperationDisposition::ContextTerminated { .. } => NativeTaskRecovery::Settled,
            other => lifecycle_state(other),
        })
    }
    fn retire_expired_context(
        &self,
        operation: &str,
    ) -> Result<Option<NativeTaskRecovery>, String> {
        Ok(self
            .client
            .terminate_context(
                operation,
                &self.initial_fence()?,
                ContextTermination::RetireExpired,
            )?
            .map(|observed| lifecycle_state(observed.disposition)))
    }
    fn observe_goal_snapshot(
        &self,
        operation: &str,
    ) -> Result<
        Option<(
            NativeTaskContext,
            oasis7_game_client_sdk::task_lifecycle::ObservationBaseline,
        )>,
        String,
    > {
        let observed =
            oasis7_game_client_sdk::task_lifecycle::read_lock_free_goal_snapshot(&self.client)?;
        if observed.baseline.fence != self.initial_fence()? {
            return Err("task fence differs from immutable native run binding".into());
        }
        let s = &observed.snapshot;
        let ctx = NativeTaskContext {
            operation: operation.into(),
            fence: observed.baseline.fence.clone(),
            valid_until_tick: u64::MAX,
            model_context: json!({
                "goal": {"revision": s.control.active_goal_revision, "content": s.active_goal.owner_proof.request.content},
                "actor_observation_schema": s.actor_observation_schema,
                "actor_observation": s.actor_observation,
                "capability_catalog": s.provider_authority.as_ref().map(|a| &a.capability_catalog),
                "native_authority": s.native_authority,
                "authority_mode": s.authority_mode()?,
                "read_commit": s.read_commit,
                "task_fence": observed.baseline.fence,
                "lock_free_observation": true,
            }),
        };
        Ok(Some((ctx, observed.baseline)))
    }
    fn prepare(&self, operation: &str) -> Result<NativeTaskContext, String> {
        match self.prepare_observed(operation)? {
            NativeTaskPreparation::Ready(context) => Ok(*context),
            NativeTaskPreparation::Blocked(_) | NativeTaskPreparation::ReplanRequired(_) => {
                Err("context prefix has not committed; retain original operation and lookup".into())
            }
        }
    }
    fn acquire_write_context(
        &self,
        operation: &str,
        baseline: Option<&oasis7_game_client_sdk::task_lifecycle::ObservationBaseline>,
    ) -> Result<NativeTaskPreparation, String> {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        use oasis7_game_client_sdk::task_lifecycle::WriteContextAcquisition;
        match oasis7_game_client_sdk::task_lifecycle::acquire_write_context_checked(
            &self.client,
            operation,
            baseline,
            now_ms,
        )? {
            WriteContextAcquisition::Acquired { .. } => self.prepare_observed(operation),
            WriteContextAcquisition::ReplanRequired {
                reasons,
                expected,
                current,
                ..
            } => Ok(NativeTaskPreparation::ReplanRequired(json!({
                "status": "replan_required", "reasons": reasons, "expected": expected, "current": current,
            }))),
            WriteContextAcquisition::RecoveryRequired { response, .. } => {
                Ok(NativeTaskPreparation::Blocked(
                    response
                        .as_deref()
                        .map_or(NativeTaskRecovery::Pending, state),
                ))
            }
            WriteContextAcquisition::Rejected { .. } => {
                Ok(NativeTaskPreparation::Blocked(NativeTaskRecovery::Rejected))
            }
        }
    }
    fn prepare_observed(&self, operation: &str) -> Result<NativeTaskPreparation, String> {
        if self.current_control()?.fence != self.initial_fence()? {
            return Err("task fence differs from immutable native run binding".into());
        }
        let prefix = self.client.prefix(operation)?;
        let result = self.client.submit_and_poll(&prefix)?;
        if state(&result) != NativeTaskRecovery::Settled {
            return Ok(NativeTaskPreparation::Blocked(state(&result)));
        }
        // Native object grants are absent from TaskPublicContextV1. Obtain
        // them only from a currently authorized, signed read at its exact
        // commit; a historical read could retain a revoked reader's scope.
        // Drift retries reread this same committed context, never its prefix.
        let mut matching = None;
        for _ in 0..3 {
            let captured = self.client.captured(operation)?;
            let view = self.client.public_view()?;
            if view.task_fence() != Some(&captured.prepared.identity.fence)
                || captured.prepared.identity.fence != self.initial_fence()?
                || view.logical_tick() > captured.prepared.valid_until_tick.0
            {
                return Err(
                    "native capability discovery authority or context lease changed".into(),
                );
            }
            if view.version().commit == captured.current_public_context.read_commit
                && view.logical_tick()
                    == captured
                        .current_public_context
                        .captured_base_binding
                        .base_tick
            {
                matching = Some((captured, view));
                break;
            }
        }
        let (captured, view) = matching
            .ok_or("native capability discovery drifted; retain original context and refresh")?;
        let grants: Vec<_> = view
            .projection()
            .native_delegation_authorizations
            .iter()
            .filter(|authorization| {
                let grant = &authorization.grant;
                !grant.revoked
                    && grant.valid_from_tick <= view.logical_tick()
                    && view.logical_tick() <= grant.valid_until_tick
                    && authorization.remaining_units > 0
            })
            .collect();
        let prepared = &captured.prepared;
        Ok(NativeTaskPreparation::Ready(Box::new(NativeTaskContext {
            operation: operation.into(),
            fence: prepared.identity.fence.clone(),
            valid_until_tick: prepared.valid_until_tick.0,
            model_context: json!({
                "goal":{"revision":prepared.snapshot.control.active_goal_revision,
                    "content":prepared.snapshot.active_goal.owner_proof.request.content},
                "actor_observation_schema":prepared.snapshot.actor_observation_schema,
                "actor_observation":prepared.snapshot.actor_observation,
                "current_actor_observation":captured.current_public_context.actor_observation,
                "capability_catalog":captured.current_public_context.provider_authority.as_ref().map(|authority| &authority.capability_catalog),
                "native_authority":captured.current_public_context.native_authority,
                "authority_mode":captured.current_public_context.authority_mode()?,
                "native_delegation_authorizations":grants.iter().take(128).collect::<Vec<_>>(),
                "native_authorization_count":grants.len(),
                "native_authorizations_truncated":grants.len()>128,
                "native_authorization_read_commit":view.version().commit,
                "native_authorization_logical_tick":view.logical_tick(),
                "native_authorization_scope":"current action/object grants only; choose BuildFactory factory ID from grant.object_id; admission still required",
                "native_industry_profile":true,"task_fence":prepared.identity.fence,
                "capture_commit":captured.capture_commit,"current_read_commit":captured.current_public_context.read_commit,
                "context_identity":prepared.identity,
            }),
        })))
    }
    fn current_control(&self) -> Result<NativeTaskControl, String> {
        let view = self.client.public_view()?;
        let fence = view
            .task_fence()
            .ok_or("native task control unavailable")?
            .clone();
        Ok(NativeTaskControl {
            fence,
            logical_tick: view.logical_tick(),
        })
    }
    fn initial_fence(&self) -> Result<GameTaskFenceV1, String> {
        let binding = self
            .run_binding
            .lock()
            .map_err(|_| "native run binding lock poisoned")?;
        let binding = binding.as_ref().ok_or("native run was not initialized")?;
        serde_json::from_value(binding["task_fence"].clone())
            .map_err(|_| "invalid native run task binding".into())
    }
    fn invoke(
        &self,
        context: &NativeTaskContext,
        tool: &NativeTaskTool,
    ) -> Result<NativeTaskToolResult, String> {
        let operation = &context.operation;
        let mut effect = None;
        let mut decision_required = false;
        let value = match tool {
            NativeTaskTool::Wait(v) => {
                // Observe independently progressing Runtime time via bounded_wait.
                // Never steps the World, extends context validity, or fabricates progress.
                let outcome = execute_sdk_wait_with_clock(
                    v.ticks,
                    &context.fence,
                    context.valid_until_tick,
                    &oasis7_game_client_sdk::bounded_wait::BoundedWaitConfig {
                        valid_until_tick: (context.valid_until_tick != u64::MAX)
                            .then_some(context.valid_until_tick),
                        ..oasis7_game_client_sdk::bounded_wait::BoundedWaitConfig::default()
                    },
                    &mut oasis7_game_client_sdk::bounded_wait::StdWaitClock::new(),
                    || self.current_control(),
                )?;
                serde_json::to_value(outcome).map_err(|_| "native wait encoding failed")?
            }
            NativeTaskTool::Observe(_) => {
                let view = self.client.public_view()?;
                json!({"read_version":view.version(),"logical_tick":view.logical_tick(),"observation":view.raw_projection()})
            }
            NativeTaskTool::Industry(_) => self.client.industry()?,
            NativeTaskTool::Capabilities(_) => self.client.capabilities()?,
            NativeTaskTool::QuoteBuild(v) => match self
                .client
                .quote_build_outcome(operation, &v.site, &v.factory, &v.kind)?
            {
                BuildQuoteOutcome::Quote(quoted) => {
                    decision_required = quoted.quote.rejection.is_some();
                    serde_json::to_value(quoted).map_err(|_| "native quote encoding failed")?
                }
                BuildQuoteOutcome::Denied(denied) => {
                    decision_required = true;
                    json!({"status":"selection_rejected","reason":denied.reason,
                        "no_action_submitted":true,"next":"read_capabilities_and_choose_authorized_factory",
                        "verified_quote_denial":denied})
                }
                BuildQuoteOutcome::Original(original) => original,
            },
            NativeTaskTool::QuoteSchedule(v) => self
                .client
                .quote_schedule(operation, &v.factory, &v.recipe, v.batches)?,
            NativeTaskTool::Build(v) => {
                let result = self.client.build(operation, &v.site, &v.factory, &v.kind)?;
                effect = Some(state(&result));
                serde_json::to_value(result).map_err(|_| "native result encoding failed")?
            }
            NativeTaskTool::Schedule(v) => {
                let result = self
                    .client
                    .schedule(operation, &v.factory, &v.recipe, v.batches)?;
                effect = Some(state(&result));
                serde_json::to_value(result).map_err(|_| "native result encoding failed")?
            }
            NativeTaskTool::ScheduleEssential(v) => {
                let result = self.client.submit_action(
                    operation,
                    Action::ScheduleEssentialRecipe {
                        requester_agent_id: self.client.agent.clone(),
                        factory_id: v.factory.clone(),
                        recipe_id: v.recipe.clone(),
                        batches: v.batches,
                        obligation_id: v.obligation.clone(),
                    },
                )?;
                effect = Some(state(&result));
                serde_json::to_value(result).map_err(|_| "native result encoding failed")?
            }
            NativeTaskTool::WorldRule(v) => {
                let result = self.client.submit_action(
                    operation,
                    Action::WorldRule {
                        actor_id: self.client.agent.clone(),
                        request_id: v.request.clone(),
                        command: v.command.clone(),
                    },
                )?;
                effect = Some(state(&result));
                serde_json::to_value(result).map_err(|_| "native result encoding failed")?
            }
            NativeTaskTool::SiteBeacon(v) => {
                let result = self.client.site_beacon(operation, &v.command)?;
                effect = Some(state(&result));
                serde_json::to_value(result).map_err(|_| "native result encoding failed")?
            }
            NativeTaskTool::Move(v) => {
                let [x, y, z] = v.to;
                let result = self.client.submit_action(
                    operation,
                    Action::MoveAgent {
                        agent_id: self.client.agent.clone(),
                        to: GeoPos::new(x, y, z),
                    },
                )?;
                effect = Some(state(&result));
                serde_json::to_value(result).map_err(|_| "native result encoding failed")?
            }
            NativeTaskTool::Transfer(v) => {
                let priority = match v.priority.as_str() {
                    "standard" => MaterialTransitPriority::Standard,
                    "urgent" => MaterialTransitPriority::Urgent,
                    _ => return Err("invalid native priority".into()),
                };
                let result = self.client.submit_action(
                    operation,
                    Action::TransferMaterial {
                        requester_agent_id: self.client.agent.clone(),
                        from_ledger: MaterialLedgerId::try_from(v.from.clone())
                            .map_err(|_| "invalid source ledger")?,
                        to_ledger: MaterialLedgerId::try_from(v.to.clone())
                            .map_err(|_| "invalid destination ledger")?,
                        kind: v.material.clone(),
                        amount: v.amount,
                        distance_km: v.distance_km,
                        priority: Some(priority),
                        route_id: None,
                        route_ids: v.routes.clone(),
                        auto_reroute: false,
                    },
                )?;
                effect = Some(state(&result));
                serde_json::to_value(result).map_err(|_| "native result encoding failed")?
            }
            NativeTaskTool::Abort(_) => {
                let observed = self
                    .client
                    .terminate_context(
                        operation,
                        &self.initial_fence()?,
                        ContextTermination::Abort,
                    )?
                    .ok_or("original context outcome unavailable")?;
                effect = Some(lifecycle_state(observed.disposition));
                serde_json::to_value(
                    observed
                        .response
                        .ok_or("original context outcome unavailable")?,
                )
                .map_err(|_| "native result encoding failed")?
            }
        };
        Ok(NativeTaskToolResult {
            value,
            effect,
            decision_required,
        })
    }
}

fn execute_sdk_wait_with_clock<C, R>(
    ticks: u32,
    expected_fence: &GameTaskFenceV1,
    valid_until_tick: u64,
    config: &oasis7_game_client_sdk::bounded_wait::BoundedWaitConfig,
    clock: &mut C,
    mut read_control: R,
) -> Result<oasis7_game_client_sdk::bounded_wait::BoundedWaitOutcome, String>
where
    C: oasis7_game_client_sdk::bounded_wait::WaitClock,
    R: FnMut() -> Result<NativeTaskControl, String>,
{
    let mut cfg = config.clone();
    cfg.valid_until_tick = Some(valid_until_tick);
    oasis7_game_client_sdk::bounded_wait::run_bounded_wait_with_clock(
        ticks,
        &cfg,
        Some(expected_fence),
        clock,
        || {
            let current = read_control()?;
            let task_active = current.fence.task_status == GameTaskStatusV1::Active;
            Ok(oasis7_game_client_sdk::bounded_wait::BoundedWaitSnapshot {
                logical_tick: current.logical_tick,
                fence: Some(current.fence),
                task_active,
            })
        },
        || false,
    )
    .map_err(|error| error.to_string())
}

#[cfg(test)]
mod expiry_tests {
    use super::*;
    #[test]
    fn sdk_wait_returns_structured_reached_false_on_stalled_world() {
        struct FakeClock(Duration);
        impl oasis7_game_client_sdk::bounded_wait::WaitClock for FakeClock {
            fn now_elapsed(&self) -> Duration {
                self.0
            }
            fn sleep(&mut self, duration: Duration) {
                self.0 += duration;
            }
        }
        let fence = GameTaskFenceV1 {
            world_id: "world.test".into(),
            genesis_digest: "00".repeat(32),
            branch_id: "main".into(),
            reorg_epoch: oasis7_agent_api::game::DecimalU64(0),
            agent_id: "agent.1".into(),
            owner_binding: "owner.1".into(),
            owner_generation: oasis7_agent_api::game::DecimalU64(1),
            owner_public_key: "11".repeat(32),
            task_id: "task.1".into(),
            task_revision: oasis7_agent_api::game::DecimalU64(1),
            task_status: GameTaskStatusV1::Active,
            latest_goal_revision: oasis7_agent_api::game::DecimalU64(1),
            active_goal_revision: oasis7_agent_api::game::DecimalU64(1),
            active_goal_reference: None,
            executor_epoch: oasis7_agent_api::game::DecimalU64(1),
            executor_binding: None,
        };
        let cfg = oasis7_game_client_sdk::bounded_wait::BoundedWaitConfig {
            max_reads: 4,
            initial_backoff_ms: 50,
            max_backoff_ms: 200,
            timeout: Duration::from_secs(10),
            valid_until_tick: Some(100),
        };
        let mut clock = FakeClock(Duration::ZERO);
        let outcome = execute_sdk_wait_with_clock(3, &fence, 100, &cfg, &mut clock, || {
            Ok(NativeTaskControl {
                fence: fence.clone(),
                logical_tick: 10,
            })
        })
        .expect("stalled wait returns structured outcome");
        assert!(!outcome.reached);
        assert_eq!(outcome.start_tick, 10);
        assert_eq!(outcome.current_tick, 10);
        assert_eq!(outcome.target_tick, 13);
        assert_eq!(outcome.reads_used, 4);
        assert_eq!(
            outcome.stop_reason,
            oasis7_game_client_sdk::bounded_wait::BoundedWaitStopReason::MaxReadsReached
        );
    }
    #[test]
    fn only_committed_fixed_expiry_outcome_is_skippable_on_restart() {
        assert_eq!(
            lifecycle_state(OperationDisposition::ContextTerminated {
                reason: "context_expired".into()
            }),
            NativeTaskRecovery::ContextRetired
        );
        for reason in [
            "executor_aborted",
            "provider_failed",
            "transport_exhausted",
            "unknown",
        ] {
            assert_eq!(
                lifecycle_state(OperationDisposition::ContextTerminated {
                    reason: reason.into()
                }),
                NativeTaskRecovery::Aborted
            );
        }
        for state in [
            NativeTaskRecovery::Pending,
            NativeTaskRecovery::Rejected,
            NativeTaskRecovery::Expired,
        ] {
            assert_eq!(
                lifecycle_state(match state {
                    NativeTaskRecovery::Pending => OperationDisposition::Unknown,
                    NativeTaskRecovery::Rejected => OperationDisposition::Rejected {
                        reason: oasis7_client_api::world_service::WorldServiceErrorKind::Conflict
                    },
                    NativeTaskRecovery::Expired => OperationDisposition::Expired,
                    _ => unreachable!(),
                }),
                state
            );
        }
    }
}

#[cfg(all(test, unix))]
#[path = "native_task_sdk_abort_tests.rs"]
mod abort_tests;
