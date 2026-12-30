use super::*;

#[test]
fn expired_ready_context_is_retired_after_all_originals_are_scanned_without_spending_a_turn() {
    let host = Arc::new(FakeHost::new());
    {
        let mut s = host.state.lock().unwrap();
        s.recover
            .insert("operator-run:0".into(), NativeTaskRecovery::Ready);
        s.expired_contexts
            .insert("operator-run:0".into(), NativeTaskRecovery::Settled);
    }
    let report = NativeTaskRunner::new(
        host.clone(),
        provider(vec![vec![call("move", json!({"to":[1,2,3]}))]]),
        config(),
    )
    .unwrap()
    .run()
    .unwrap();
    assert_eq!(report.stop_reason, NativeTaskStopReason::Completed);
    assert_eq!(report.turns_completed, 1);
    assert_eq!(report.model_calls_spent, 1);
    assert_eq!(
        &host.events()[..4],
        [
            "recover:operator-run:0",
            "recover:operator-run:1",
            "recover:operator-run:2",
            "retire:operator-run:0:context_expired"
        ]
    );
    assert!(!host.events().contains(&"prepare:operator-run:0".into()));
}

#[test]
fn later_unknown_original_prevents_even_expired_context_retirement() {
    let host = Arc::new(FakeHost::new());
    {
        let mut s = host.state.lock().unwrap();
        s.recover
            .insert("operator-run:0".into(), NativeTaskRecovery::Ready);
        s.recover
            .insert("operator-run:2".into(), NativeTaskRecovery::Pending);
        s.expired_contexts
            .insert("operator-run:0".into(), NativeTaskRecovery::Settled);
    }
    let report = NativeTaskRunner::new(host.clone(), provider(vec![]), config())
        .unwrap()
        .run()
        .unwrap();
    assert_eq!(report.stop_reason, NativeTaskStopReason::PendingOriginal);
    assert!(
        host.events()
            .iter()
            .all(|event| event.starts_with("recover:"))
    );
}

#[test]
fn uncertain_expiry_cleanup_never_prepares_or_spends_a_model_call() {
    for (result, reason) in [
        (
            NativeTaskRecovery::Pending,
            NativeTaskStopReason::PendingOriginal,
        ),
        (
            NativeTaskRecovery::Rejected,
            NativeTaskStopReason::RejectedOriginal,
        ),
        (
            NativeTaskRecovery::Expired,
            NativeTaskStopReason::ExpiredOriginal,
        ),
        (NativeTaskRecovery::Aborted, NativeTaskStopReason::Aborted),
        (NativeTaskRecovery::Ready, NativeTaskStopReason::HostFailure),
    ] {
        let host = Arc::new(FakeHost::new());
        {
            let mut s = host.state.lock().unwrap();
            s.recover
                .insert("operator-run:0".into(), NativeTaskRecovery::Ready);
            s.expired_contexts.insert("operator-run:0".into(), result);
        }
        let report = NativeTaskRunner::new(host.clone(), provider(vec![]), config())
            .unwrap()
            .run()
            .unwrap();
        assert_eq!(report.stop_reason, reason);
        assert_eq!(report.model_calls_spent, 0);
        assert_eq!(report.turns_completed, 0);
        assert!(
            host.events()
                .iter()
                .all(|event| !event.starts_with("prepare:") && !event.starts_with("reserve:"))
        );
    }
}

#[test]
fn expired_cleanup_cannot_reset_exhausted_model_budget() {
    let host = Arc::new(FakeHost::new());
    let mut c = config();
    c.max_model_calls = 1;
    {
        let mut s = host.state.lock().unwrap();
        s.spent = 1;
        s.recover
            .insert(c.operation_id(0), NativeTaskRecovery::Ready);
        s.expired_contexts
            .insert(c.operation_id(0), NativeTaskRecovery::Settled);
    }
    let report = NativeTaskRunner::new(host.clone(), provider(vec![]), c.clone())
        .unwrap()
        .run()
        .unwrap();
    assert_eq!(report.stop_reason, NativeTaskStopReason::BudgetExhausted);
    assert_eq!(report.model_calls_spent, 1);
    assert_eq!(report.turns_completed, 0);
    assert_eq!(
        host.state.lock().unwrap().recover[&c.operation_id(0)],
        NativeTaskRecovery::ContextRetired
    );
    let before = host.events().len();
    let restarted = NativeTaskRunner::new(host.clone(), provider(vec![]), c)
        .unwrap()
        .run()
        .unwrap();
    assert_eq!(restarted.stop_reason, NativeTaskStopReason::BudgetExhausted);
    assert_eq!(restarted.model_calls_spent, 1);
    assert_eq!(
        &host.events()[before..],
        ["recover:operator-run:0", "recover:operator-run:1"]
    );
}

#[test]
fn control_change_prevents_expired_cleanup_and_existing_action_skips_it() {
    let mut stopped = FakeHost::new();
    stopped.drift = Some("stop");
    stopped.started.store(true, Ordering::SeqCst);
    let host = Arc::new(stopped);
    {
        let mut s = host.state.lock().unwrap();
        s.recover
            .insert("operator-run:0".into(), NativeTaskRecovery::Ready);
        s.expired_contexts
            .insert("operator-run:0".into(), NativeTaskRecovery::Settled);
    }
    let report = NativeTaskRunner::new(host.clone(), provider(vec![]), config())
        .unwrap()
        .run()
        .unwrap();
    assert_eq!(report.stop_reason, NativeTaskStopReason::ControlChanged);
    assert!(
        host.events()
            .iter()
            .all(|event| event.starts_with("recover:"))
    );

    let host = Arc::new(FakeHost::new());
    {
        let mut s = host.state.lock().unwrap();
        s.recover
            .insert("operator-run:0".into(), NativeTaskRecovery::Settled);
        s.expired_contexts
            .insert("operator-run:0".into(), NativeTaskRecovery::Settled);
    }
    let report = NativeTaskRunner::new(host.clone(), provider(vec![]), config())
        .unwrap()
        .run()
        .unwrap();
    assert_eq!(report.turns_completed, 1);
    assert!(
        host.events()
            .iter()
            .all(|event| event.starts_with("recover:"))
    );
}

#[test]
fn stop_during_committed_expiry_cleanup_preserves_receipt_without_entering_next_slot() {
    let mut stopped = FakeHost::new();
    stopped.drift = Some("stop");
    let host = Arc::new(stopped);
    {
        let mut s = host.state.lock().unwrap();
        s.stop_after_retirement = true;
        s.recover
            .insert("operator-run:0".into(), NativeTaskRecovery::Ready);
        s.expired_contexts
            .insert("operator-run:0".into(), NativeTaskRecovery::Settled);
    }
    let report = NativeTaskRunner::new(host.clone(), provider(vec![]), config())
        .unwrap()
        .run()
        .unwrap();
    assert_eq!(report.stop_reason, NativeTaskStopReason::ControlChanged);
    assert_eq!(
        host.state.lock().unwrap().recover["operator-run:0"],
        NativeTaskRecovery::ContextRetired
    );
    assert_eq!(report.model_calls_spent, 0);
    assert_eq!(report.turns_completed, 0);
    assert!(
        host.events()
            .iter()
            .all(|event| !event.starts_with("prepare:") && !event.starts_with("reserve:"))
    );
}

#[test]
fn lock_free_observation_survives_over_16_ticks_and_replans_on_drift() {
    use oasis7_agent_api::game::DecimalU64;
    use oasis7_client_api::world_service::{CommitRef, ExecutionBinding, WorldIdentity};
    use oasis7_game_client_sdk::task_lifecycle::ObservationBaseline;
    use std::sync::atomic::{AtomicBool, AtomicU64};

    struct LateAcquisitionHost {
        tick: AtomicU64,
        spent: AtomicU64,
        replan_once: AtomicBool,
        events: Mutex<Vec<String>>,
    }
    impl LateAcquisitionHost {
        fn baseline(&self) -> ObservationBaseline {
            ObservationBaseline {
                read_commit: CommitRef {
                    world: WorldIdentity {
                        world_id: "world".into(),
                        genesis_digest: "genesis".into(),
                    },
                    binding: ExecutionBinding {
                        provider_world_id: "world".into(),
                        branch_id: "main".into(),
                        finality_ref: "fin".into(),
                        reorg_generation: 0,
                        governing_manifest_ref: "man".into(),
                        authority_generation: 1,
                        permission_generation: 1,
                    },
                    position: self.tick.load(Ordering::SeqCst),
                    execution_block_hash: "blk".into(),
                    state_root_ref: "root".into(),
                },
                goal_revision: DecimalU64(1),
                native_authorization_root: None,
                fence: fence(),
            }
        }
    }
    impl NativeTaskHost for LateAcquisitionHost {
        fn initialize_run(&self, _: &NativeTaskRunConfig) -> Result<u32, String> {
            Ok(0)
        }
        fn reserve_model_call(&self, _: &NativeTaskRunConfig, _: &str) -> Result<u32, String> {
            Ok(self.spent.fetch_add(1, Ordering::SeqCst) as u32 + 1)
        }
        fn recover(&self, _: &str) -> Result<NativeTaskRecovery, String> {
            Ok(NativeTaskRecovery::Vacant)
        }
        fn settle_exhausted_context(&self, _: &str) -> Result<NativeTaskRecovery, String> {
            Ok(NativeTaskRecovery::Settled)
        }
        fn observe_goal_snapshot(
            &self,
            operation: &str,
        ) -> Result<Option<(NativeTaskContext, ObservationBaseline)>, String> {
            let t = self.tick.load(Ordering::SeqCst);
            self.events.lock().unwrap().push(format!("snapshot:{t}"));
            Ok(Some((
                NativeTaskContext {
                    operation: operation.into(),
                    fence: fence(),
                    valid_until_tick: u64::MAX,
                    model_context: json!({"goal": "reach target", "tick": t}),
                },
                self.baseline(),
            )))
        }
        fn prepare(&self, operation: &str) -> Result<NativeTaskContext, String> {
            let t = self.tick.load(Ordering::SeqCst);
            Ok(NativeTaskContext {
                operation: operation.into(),
                fence: fence(),
                valid_until_tick: t + 16,
                model_context: json!({"goal": "reach target", "tick": t}),
            })
        }
        fn acquire_write_context(
            &self,
            operation: &str,
            baseline: Option<&ObservationBaseline>,
        ) -> Result<NativeTaskPreparation, String> {
            assert!(baseline.is_some());
            let t = self.tick.load(Ordering::SeqCst);
            self.events.lock().unwrap().push(format!("acquire:{t}"));
            if self.replan_once.swap(false, Ordering::SeqCst) {
                return Ok(NativeTaskPreparation::ReplanRequired(
                    json!({"status": "replan_required", "reasons": ["authorization_root_changed"]}),
                ));
            }
            Ok(NativeTaskPreparation::Ready(Box::new(
                self.prepare(operation)?,
            )))
        }
        fn current_control(&self) -> Result<NativeTaskControl, String> {
            Ok(NativeTaskControl {
                fence: fence(),
                logical_tick: self.tick.load(Ordering::SeqCst),
            })
        }
        fn invoke(
            &self,
            context: &NativeTaskContext,
            tool: &NativeTaskTool,
        ) -> Result<NativeTaskToolResult, String> {
            match tool {
                NativeTaskTool::Observe(_) => {
                    // Advance >16 ticks per observation round to verify zero livelock.
                    let next = self.tick.fetch_add(20, Ordering::SeqCst) + 20;
                    self.events.lock().unwrap().push(format!("observe:{next}"));
                    Ok(NativeTaskToolResult {
                        value: json!({"tick": next}),
                        effect: None,
                        decision_required: false,
                    })
                }
                NativeTaskTool::Move(_) => {
                    let t = self.tick.load(Ordering::SeqCst);
                    assert!(context.valid_until_tick != u64::MAX && t <= context.valid_until_tick);
                    self.events.lock().unwrap().push(format!("move:{t}"));
                    Ok(NativeTaskToolResult {
                        value: json!({"moved": true}),
                        effect: Some(NativeTaskRecovery::Settled),
                        decision_required: false,
                    })
                }
                _ => unreachable!(),
            }
        }
    }

    let host = Arc::new(LateAcquisitionHost {
        tick: AtomicU64::new(1),
        spent: AtomicU64::new(0),
        replan_once: AtomicBool::new(true),
        events: Mutex::new(Vec::new()),
    });
    let mut c = config();
    c.max_model_calls = 4;
    let report = NativeTaskRunner::new(
        host.clone(),
        provider(vec![
            vec![call("observe", json!({}))],          // tick 1 -> 21 (>16)
            vec![call("observe", json!({}))],          // tick 21 -> 41 (>32)
            vec![call("move", json!({"to":[1,2,3]}))], // hits ReplanRequired
            vec![call("move", json!({"to":[4,5,6]}))], // acquires fresh 16-tick context & commits
        ]),
        c,
    )
    .unwrap()
    .run()
    .unwrap();

    assert_eq!(report.stop_reason, NativeTaskStopReason::Completed);
    assert_eq!(report.turns_completed, 1);
    assert_eq!(report.model_calls_spent, 4);
    assert_eq!(
        *host.events.lock().unwrap(),
        vec![
            "snapshot:1",
            "observe:21",
            "observe:41",
            "acquire:41",
            "snapshot:41",
            "acquire:41",
            "move:41",
        ]
    );
}
