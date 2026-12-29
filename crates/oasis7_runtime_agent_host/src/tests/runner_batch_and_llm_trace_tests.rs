use super::*;

#[test]
fn agent_runner_batch_query_uses_precommit_snapshot_and_excludes_query_from_durable_intents() {
    let mut kernel =
        super::super::micro_depot_measured_supply::installed_micro_depot_with_measured_supply(
            5, 4, 2,
        );
    let time_before_batch = kernel.time();
    let journal_before_batch = kernel.journal_snapshot();
    let mut runner: AgentRunner<QuoteThenServiceAgent> = AgentRunner::new();
    runner.register(QuoteThenServiceAgent::new("agent-measured"));

    let results = runner.tick_collect_intents_and_commit(&mut kernel, 2);
    assert_eq!(results.len(), 2);
    assert!(matches!(results[0].decision, AgentDecision::Query(_)));
    assert!(results[0].action_result.is_none());
    assert!(results[0].query_result.is_some());
    assert!(matches!(results[1].decision, AgentDecision::Act(_)));
    assert!(results[1].action_result.is_some());
    let report = kernel
        .last_intent_batch_report()
        .expect("one durable service intent committed");
    assert_eq!(
        report.intent_count, 1,
        "query must not become a durable intent"
    );
    assert_eq!(kernel.time(), time_before_batch.saturating_add(1));
    assert_eq!(
        kernel.journal_snapshot().events.len(),
        journal_before_batch.events.len() + 1,
        "only the confirmed service may append history"
    );
    let behavior = &runner.get("agent-measured").expect("registered").behavior;
    assert_eq!(behavior.query_results.len(), 1);
    let query_json = serde_json::to_string(&behavior.query_results[0])
        .expect("serialize pre-commit quote result");
    assert!(query_json.contains("available_units_by_kind"));
    assert!(
        query_json.contains("5"),
        "query must observe stock before service debit"
    );
    assert_eq!(behavior.action_results.len(), 1);
}

#[test]
fn agent_runner_batch_intents_conflict_is_deterministic_and_explainable() {
    let mut kernel = setup_kernel_with_conflict_agents();
    let mut runner: AgentRunner<PatrolAgent> = AgentRunner::new();
    runner.register(PatrolAgent::new("agent-a", vec!["loc-3".to_string()]));
    runner.register(PatrolAgent::new("agent-b", vec!["loc-3".to_string()]));

    let results = runner.tick_collect_intents_and_commit(&mut kernel, 2);
    assert_eq!(results.len(), 2);

    let report = kernel
        .last_intent_batch_report()
        .expect("intent batch report exists");
    assert_eq!(report.intent_count, 2);
    assert_eq!(report.conflicts.len(), 1);
    assert_eq!(report.conflicts[0].conflict_key, "move_to:loc-3");
    assert_eq!(
        report.conflicts[0].winner_action_id,
        report.accepted_action_ids[0]
    );
    assert_eq!(
        report.conflicts[0].loser_action_ids,
        report.rejected_action_ids
    );

    let success_agents: Vec<_> = results
        .iter()
        .filter(|result| result.is_success())
        .map(|result| result.agent_id.clone())
        .collect();
    let failed_agents: Vec<_> = results
        .iter()
        .filter(|result| {
            result
                .action_result
                .as_ref()
                .is_some_and(|r| r.is_rejected())
        })
        .map(|result| result.agent_id.clone())
        .collect();
    assert_eq!(success_agents, vec!["agent-a".to_string()]);
    assert_eq!(failed_agents, vec!["agent-b".to_string()]);

    let rejected = results
        .iter()
        .find(|result| result.agent_id == "agent-b")
        .and_then(|result| result.action_result.as_ref())
        .expect("agent-b has rejected action");
    let reject_reason = rejected.reject_reason().expect("reject reason");
    match reject_reason {
        RejectReason::RuleDenied { notes } => {
            assert!(
                notes
                    .iter()
                    .any(|note| note.contains("intent conflict on key=move_to:loc-3")),
                "missing conflict reason notes: {notes:?}"
            );
        }
        other => panic!("unexpected reject reason: {other:?}"),
    }

    // Replay with same intents should produce the same winner.
    let mut kernel_replay = setup_kernel_with_conflict_agents();
    let mut runner_replay: AgentRunner<PatrolAgent> = AgentRunner::new();
    runner_replay.register(PatrolAgent::new("agent-a", vec!["loc-3".to_string()]));
    runner_replay.register(PatrolAgent::new("agent-b", vec!["loc-3".to_string()]));
    let replay_results = runner_replay.tick_collect_intents_and_commit(&mut kernel_replay, 2);
    let replay_success_agents: Vec<_> = replay_results
        .iter()
        .filter(|result| result.is_success())
        .map(|result| result.agent_id.clone())
        .collect();
    assert_eq!(replay_success_agents, vec!["agent-a".to_string()]);
}

#[test]
fn observation_intel_ttl_uses_cached_view_until_expired() {
    let mut kernel = setup_kernel_with_conflict_agents();
    kernel.set_intel_ttl_ticks(2);

    let initial = kernel.observe("agent-a").expect("initial observation");
    let initial_b_location = initial
        .visible_agents
        .iter()
        .find(|agent| agent.agent_id == "agent-b")
        .map(|agent| agent.location_id.clone())
        .expect("agent-b visible");
    assert_eq!(initial_b_location, "loc-2");

    kernel.submit_action(Action::MoveAgent {
        agent_id: "agent-b".to_string(),
        to: "loc-3".to_string(),
    });
    kernel.step().expect("move agent-b");

    let cached = kernel.observe("agent-a").expect("cached observation");
    let cached_b_location = cached
        .visible_agents
        .iter()
        .find(|agent| agent.agent_id == "agent-b")
        .map(|agent| agent.location_id.clone())
        .expect("agent-b visible");
    assert_eq!(cached_b_location, "loc-2");

    kernel.submit_action(Action::MoveAgent {
        agent_id: "agent-a".to_string(),
        to: "loc-1".to_string(),
    });
    kernel.step().expect("advance tick");

    let refreshed = kernel.observe("agent-a").expect("refreshed observation");
    let refreshed_b_location = refreshed
        .visible_agents
        .iter()
        .find(|agent| agent.agent_id == "agent-b")
        .map(|agent| agent.location_id.clone())
        .expect("agent-b visible");
    assert_eq!(refreshed_b_location, "loc-3");
}

#[test]
fn agent_runner_round_robin() {
    let config = WorldConfig {
        visibility_range_cm: DEFAULT_VISIBILITY_RANGE_CM,
        move_cost_per_km_electricity: 0,
        ..Default::default()
    };
    let mut kernel = WorldKernel::with_config(config);
    for idx in 0..3 {
        kernel.submit_action(Action::RegisterLocation {
            location_id: format!("loc-{idx}"),
            name: format!("loc-{idx}"),
            pos: pos(idx as i64, 0),
            profile: LocationProfile::default(),
        });
        kernel.submit_action(Action::RegisterAgent {
            agent_id: format!("agent-{idx}"),
            location_id: format!("loc-{idx}"),
        });
    }
    kernel.step_until_empty();

    let mut runner: AgentRunner<PatrolAgent> = AgentRunner::new();
    for idx in 0..3 {
        let agent = PatrolAgent::new(format!("agent-{idx}"), vec![format!("loc-{idx}")]);
        runner.register(agent);
    }

    let mut seen = Vec::new();
    for _ in 0..3 {
        let tick = runner.tick(&mut kernel).unwrap();
        seen.push(tick.agent_id);
    }

    assert_eq!(seen, vec!["agent-0", "agent-1", "agent-2"]);
}

#[test]
fn agent_runner_round_robin_skips_not_ready_and_wraps() {
    let mut kernel = WorldKernel::new();
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-1".to_string(),
        name: "base".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    for idx in 0..3 {
        kernel.submit_action(Action::RegisterAgent {
            agent_id: format!("agent-{idx}"),
            location_id: "loc-1".to_string(),
        });
    }
    kernel.step_until_empty();

    let mut runner: AgentRunner<WaitingAgent> = AgentRunner::new();
    for idx in 0..3 {
        runner.register(WaitingAgent::new(format!("agent-{idx}"), 0));
    }
    runner.get_mut("agent-1").unwrap().wait_until = Some(kernel.time().saturating_add(10));

    let mut seen = Vec::new();
    for _ in 0..3 {
        let tick = runner.tick_decide_only(&mut kernel).unwrap();
        seen.push(tick.agent_id);
    }

    assert_eq!(seen, vec!["agent-0", "agent-2", "agent-0"]);
}

#[test]
fn agent_runner_wait_ticks_sets_wait_until() {
    let mut kernel = setup_kernel_with_wait_agent("agent-1");
    let mut runner: AgentRunner<WaitingAgent> = AgentRunner::new();
    runner.register(WaitingAgent::new("agent-1", 2));

    let now = kernel.time();
    let tick = runner.tick(&mut kernel).unwrap();
    assert!(matches!(tick.decision, AgentDecision::WaitTicks(2)));
    assert!(tick.action_result.is_none());

    let registered = runner.get("agent-1").unwrap();
    assert_eq!(registered.wait_until, Some(now.saturating_add(2)));
}

#[test]
fn agent_runner_run_multiple_ticks() {
    let mut kernel = setup_kernel_with_patrol_agent("patrol-1");
    let mut runner: AgentRunner<PatrolAgent> = AgentRunner::new();
    let patrol_agent = PatrolAgent::new("patrol-1", vec!["loc-1".to_string(), "loc-2".to_string()]);
    runner.register(patrol_agent);

    for _ in 0..3 {
        runner.tick(&mut kernel).unwrap();
    }

    let agent = kernel.model().agents.get("patrol-1").unwrap();
    assert!(agent.location_id == "loc-1" || agent.location_id == "loc-2");
}

#[test]
fn agent_runner_unregister() {
    let mut runner: AgentRunner<WaitingAgent> = AgentRunner::new();
    runner.register(WaitingAgent::new("agent-1", 0));
    assert_eq!(runner.agent_count(), 1);

    runner.unregister("agent-1");
    assert_eq!(runner.agent_count(), 0);
}

#[test]
fn registered_agent_is_ready() {
    let mut runner: AgentRunner<WaitingAgent> = AgentRunner::new();
    runner.register(WaitingAgent::new("agent-1", 0));
    let registered = runner.get("agent-1").unwrap();
    assert!(registered.is_ready(1));
}

#[test]
fn agent_quota_enforces_max_actions_and_combined_limits() {
    for quota in [
        AgentQuota::max_actions(1),
        AgentQuota::new(Some(1), Some(1)),
    ] {
        let mut kernel = setup_kernel_with_patrol_agent("patrol-1");
        let mut runner: AgentRunner<PatrolAgent> = AgentRunner::new();
        runner.set_default_quota(Some(quota));
        runner.register(PatrolAgent::new(
            "patrol-1",
            vec!["loc-1".to_string(), "loc-2".to_string()],
        ));
        let tick1 = runner.tick(&mut kernel).unwrap();
        assert!(tick1.has_action());
        assert!(runner.tick(&mut kernel).is_none());
    }
}

#[test]
fn agent_quota_max_decisions() {
    let quota = AgentQuota::max_decisions(1);
    let mut runner: AgentRunner<WaitingAgent> = AgentRunner::new();
    runner.set_default_quota(Some(quota));
    runner.register(WaitingAgent::new("agent-1", 0));
    let mut kernel = setup_kernel_with_wait_agent("agent-1");

    let tick1 = runner.tick(&mut kernel).unwrap();
    assert!(matches!(tick1.decision, AgentDecision::Wait));
    assert!(runner.tick(&mut kernel).is_none());
}

#[test]
fn rate_limit_policy_actions_per_tick() {
    let policy = RateLimitPolicy::new(1, 2);
    let mut runner: AgentRunner<PatrolAgent> = AgentRunner::new();
    runner.set_rate_limit(Some(policy));
    runner.register(PatrolAgent::new(
        "patrol-1",
        vec!["loc-1".to_string(), "loc-2".to_string()],
    ));
    let mut kernel = setup_kernel_with_patrol_agent("patrol-1");

    let tick1 = runner.tick(&mut kernel).unwrap();
    assert!(tick1.has_action());
    assert!(runner.is_rate_limited("patrol-1", kernel.time()));

    runner.reset_rate_limit("patrol-1");
    assert!(!runner.is_rate_limited("patrol-1", kernel.time()));
}

#[test]
fn rate_limit_state_basic() {
    let policy = RateLimitPolicy::new(1, 2);
    let mut state = RateLimitState::default();

    assert!(!state.is_limited(0, &policy));
    state.record_action(0, &policy);
    assert!(state.is_limited(0, &policy));
    assert!(state.is_limited(1, &policy));
    assert!(!state.is_limited(2, &policy));
}

#[test]
fn rate_limit_state_reset() {
    let policy = RateLimitPolicy::new(1, 2);
    let mut state = RateLimitState::default();
    state.record_action(0, &policy);
    assert!(state.is_limited(1, &policy));

    state.reset();
    assert!(!state.is_limited(1, &policy));
}

#[test]
fn agent_runner_per_agent_quota() {
    let mut kernel = setup_kernel_with_wait_agent("agent-1");
    let mut runner: AgentRunner<WaitingAgent> = AgentRunner::new();
    runner.register_with_quota(
        WaitingAgent::new("agent-1", 0),
        AgentQuota::max_decisions(1),
    );

    let tick1 = runner.tick(&mut kernel).unwrap();
    assert!(matches!(tick1.decision, AgentDecision::Wait));
    assert!(runner.tick(&mut kernel).is_none());
}

#[test]
fn runner_metrics_track_unbounded_and_quota_exhausted_ticks() {
    for (quota, expected_actions, expected_exhausted) in
        [(None, 2, 0), (Some(AgentQuota::max_actions(1)), 1, 1)]
    {
        let mut kernel = setup_kernel_with_patrol_agent("patrol-1");
        let mut runner: AgentRunner<PatrolAgent> = AgentRunner::new();
        runner.set_default_quota(quota);
        runner.register(PatrolAgent::new(
            "patrol-1",
            vec!["loc-1".to_string(), "loc-2".to_string()],
        ));
        runner.tick(&mut kernel);
        runner.tick(&mut kernel);
        let metrics = runner.metrics();
        assert_eq!(metrics.total_ticks, 2);
        assert_eq!(metrics.total_agents, 1);
        assert_eq!(metrics.total_actions, expected_actions);
        assert_eq!(metrics.agents_quota_exhausted, expected_exhausted);
    }
}

#[test]
fn runner_agent_stats() {
    let mut kernel = setup_kernel_with_wait_agent("agent-1");
    let mut runner: AgentRunner<WaitingAgent> = AgentRunner::new();
    runner.register(WaitingAgent::new("agent-1", 0));

    runner.tick(&mut kernel);

    let stats = runner.agent_stats();
    assert_eq!(stats.len(), 1);
    assert_eq!(stats[0].agent_id, "agent-1");
    assert_eq!(stats[0].action_count, 0);
    assert_eq!(stats[0].decision_count, 1);
    assert!(!stats[0].is_quota_exhausted);
    assert_eq!(stats[0].wait_until, None);
}

#[test]
fn runner_log_entry_serialization() {
    let entry = RunnerLogEntry {
        tick: 1,
        time: 1,
        kind: RunnerLogKind::ActionExecuted {
            agent_id: "agent-1".to_string(),
            action: Action::MoveAgent {
                agent_id: "agent-1".to_string(),
                to: "loc-1".to_string(),
            },
            success: true,
        },
    };
    let serialized = serde_json::to_string(&entry).unwrap();
    assert!(serialized.contains("agent-1"));
}

#[test]
fn runner_runtime_perf_snapshot_tracks_tick_and_decision_samples() {
    let mut kernel = setup_kernel_with_wait_agent("agent-1");
    let mut runner: AgentRunner<LlmLatencyTraceAgent> = AgentRunner::new();
    runner.register(LlmLatencyTraceAgent::new("agent-1", 2, 6));

    let _ = runner.tick(&mut kernel).expect("tick result");
    let perf = runner.runtime_perf_snapshot();
    assert!(perf.tick.samples_total >= 1);
    assert!(perf.decision.samples_total >= 1);
    assert_ne!(perf.health, RuntimePerfHealth::Unknown);
}

#[test]
fn runner_external_action_execution_duration_updates_perf_snapshot() {
    let mut runner: AgentRunner<WaitingAgent> = AgentRunner::new();
    runner.record_external_action_execution_duration(Duration::from_micros(25_000));

    let perf = runner.runtime_perf_snapshot();
    assert_eq!(perf.action_execution.samples_total, 1);
    assert!(perf.action_execution.p95_ms >= 25.0);
    assert_eq!(perf.bottleneck, RuntimePerfBottleneck::ActionExecution);
}

#[test]
fn runner_runtime_perf_separates_llm_api_from_local_execution() {
    let mut kernel = setup_kernel_with_wait_agent("agent-1");
    let mut runner: AgentRunner<LlmLatencyTraceAgent> = AgentRunner::new();
    runner.register(LlmLatencyTraceAgent::new("agent-1", 200, 220));

    let _ = runner.tick_decide_only(&mut kernel).expect("tick result");
    let perf = runner.runtime_perf_snapshot();
    assert_eq!(perf.llm_api.samples_total, 1);
    assert!(perf.llm_api.p95_ms >= 200.0);
    assert!(perf.decision.samples_total >= 1);
    assert!(perf.tick.samples_total >= 1);
    assert!(perf.decision.p95_ms < perf.llm_api.p95_ms);
    assert!(perf.tick.p95_ms < perf.llm_api.p95_ms);
}

#[test]
fn runner_persists_llm_effect_trace_to_kernel_journal() {
    let mut kernel = setup_kernel_with_patrol_agent("agent-1");
    let mut runner: AgentRunner<TraceEffectAgent> = AgentRunner::new();
    runner.register(TraceEffectAgent::new("agent-1"));

    let _ = runner.tick(&mut kernel).expect("tick result");

    assert_llm_effect_trace_journaled(&kernel, "agent-1");
}

#[test]
fn runner_decide_only_persists_llm_effect_trace_to_kernel_journal() {
    let mut kernel = setup_kernel_with_patrol_agent("agent-1");
    let mut runner: AgentRunner<TraceEffectAgent> = AgentRunner::new();
    runner.register(TraceEffectAgent::new("agent-1"));

    let _ = runner.tick_decide_only(&mut kernel).expect("tick result");

    assert_llm_effect_trace_journaled(&kernel, "agent-1");
}

#[test]
fn runner_batch_collect_persists_llm_effect_trace_to_kernel_journal() {
    let mut kernel = setup_kernel_with_patrol_agent("agent-1");
    let mut runner: AgentRunner<TraceEffectAgent> = AgentRunner::new();
    runner.register(TraceEffectAgent::new("agent-1"));

    let results = runner.tick_collect_intents_and_commit(&mut kernel, 1);
    assert_eq!(results.len(), 1);

    assert_llm_effect_trace_journaled(&kernel, "agent-1");
}
