use super::*;
use std::time::Duration;

struct TraceDiagnosticAgent {
    id: String,
    diagnostics: Option<LlmDecisionDiagnostics>,
    emit_trace: bool,
    decide_sleep_ms: u64,
}

impl TraceDiagnosticAgent {
    fn untraced(id: impl Into<String>, decide_sleep_ms: u64) -> Self {
        Self {
            id: id.into(),
            diagnostics: None,
            emit_trace: false,
            decide_sleep_ms,
        }
    }

    fn without_diagnostics(id: impl Into<String>, decide_sleep_ms: u64) -> Self {
        Self {
            id: id.into(),
            diagnostics: None,
            emit_trace: true,
            decide_sleep_ms,
        }
    }

    fn with_latency(id: impl Into<String>, latency_ms: Option<u64>, decide_sleep_ms: u64) -> Self {
        Self {
            id: id.into(),
            diagnostics: Some(LlmDecisionDiagnostics {
                model: Some("mock-provider".to_string()),
                latency_ms,
                ..LlmDecisionDiagnostics::default()
            }),
            emit_trace: true,
            decide_sleep_ms,
        }
    }
}

impl AgentBehavior for TraceDiagnosticAgent {
    fn agent_id(&self) -> &str {
        &self.id
    }

    fn decide(&mut self, _observation: &Observation) -> AgentDecision {
        if self.decide_sleep_ms > 0 {
            std::thread::sleep(Duration::from_millis(self.decide_sleep_ms));
        }
        AgentDecision::Wait
    }

    fn take_decision_trace(&mut self) -> Option<AgentDecisionTrace> {
        if !self.emit_trace {
            return None;
        }
        Some(AgentDecisionTrace {
            agent_id: self.id.clone(),
            time: 1,
            decision: AgentDecision::Wait,
            llm_input: Some("prompt".to_string()),
            llm_output: Some("completion".to_string()),
            llm_error: None,
            parse_error: None,
            llm_diagnostics: self.diagnostics.clone(),
            llm_effect_intents: vec![],
            llm_effect_receipts: vec![],
            llm_step_trace: vec![],
            llm_prompt_section_trace: vec![],
            llm_chat_messages: vec![],
        })
    }
}

fn setup_kernel_with_registered_agent(agent_id: &str) -> WorldKernel {
    let config = WorldConfig {
        visibility_range_cm: DEFAULT_VISIBILITY_RANGE_CM,
        move_cost_per_km_electricity: 0,
        ..Default::default()
    };
    let mut kernel = WorldKernel::with_config(config);
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-1".to_string(),
        name: "base".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: agent_id.to_string(),
        location_id: "loc-1".to_string(),
    });
    kernel.step_until_empty();
    kernel
}

#[test]
fn runner_marks_runtime_perf_observability_degraded_when_trace_lacks_latency_ms() {
    // O7-REQ-b78cfbf1-0c79-4cc0-ae2c-8e97470b2774: traced decisions lacking
    // `llm_diagnostics` or `llm_diagnostics.latency_ms` must flag the snapshot
    // as observability-degraded rather than blending silently with 0 ms calls.
    let mut kernel = setup_kernel_with_registered_agent("agent-1");
    let mut runner: AgentRunner<TraceDiagnosticAgent> = AgentRunner::new();
    runner.register(TraceDiagnosticAgent::without_diagnostics("agent-1", 2));

    let _ = runner.tick(&mut kernel).expect("tick result");
    let after_missing_block = runner.runtime_perf_snapshot();
    assert!(after_missing_block.observability_degraded);
    assert!(after_missing_block.is_observability_degraded());
    assert_eq!(after_missing_block.llm_diagnostics_missing_latency_total, 1);
    assert_eq!(after_missing_block.llm_api.samples_total, 0);
    assert_eq!(after_missing_block.decision.samples_total, 1);
    assert_eq!(after_missing_block.tick.samples_total, 1);

    // Also cover `llm_diagnostics: Some(..)` with `latency_ms: None` across
    // `tick_decide_only` and `tick_collect_intents_and_commit`.
    let mut kernel = setup_kernel_with_registered_agent("agent-2");
    let mut provider_runner: AgentRunner<TraceDiagnosticAgent> = AgentRunner::new();
    provider_runner.register(TraceDiagnosticAgent::with_latency("agent-2", None, 2));

    let _ = provider_runner
        .tick_decide_only(&mut kernel)
        .expect("decide-only result");
    let batch = provider_runner.tick_collect_intents_and_commit(&mut kernel, 1);
    assert_eq!(batch.len(), 1);

    let degraded = provider_runner.runtime_perf_snapshot();
    assert!(degraded.observability_degraded);
    assert!(degraded.is_observability_degraded());
    assert_eq!(degraded.llm_diagnostics_missing_latency_total, 2);
    assert_eq!(degraded.llm_api.samples_total, 0);
    assert_eq!(
        provider_runner
            .metrics()
            .runtime_perf
            .llm_diagnostics_missing_latency_total,
        2
    );

    provider_runner.reset_runtime_perf();
    let cleared = provider_runner.runtime_perf_snapshot();
    assert!(!cleared.observability_degraded);
    assert!(!cleared.is_observability_degraded());
    assert_eq!(cleared.llm_diagnostics_missing_latency_total, 0);
}

#[test]
fn runner_keeps_observability_healthy_for_untraced_and_explicit_zero_latency_decisions() {
    let mut kernel = setup_kernel_with_registered_agent("rule-agent");
    let mut rule_runner: AgentRunner<TraceDiagnosticAgent> = AgentRunner::new();
    rule_runner.register(TraceDiagnosticAgent::untraced("rule-agent", 1));
    let _ = rule_runner.tick(&mut kernel).expect("rule tick");

    let rule_perf = rule_runner.runtime_perf_snapshot();
    assert!(!rule_perf.observability_degraded);
    assert!(!rule_perf.is_observability_degraded());
    assert_eq!(rule_perf.llm_diagnostics_missing_latency_total, 0);

    let mut kernel = setup_kernel_with_registered_agent("skip-llm-agent");
    let mut zero_llm_runner: AgentRunner<TraceDiagnosticAgent> = AgentRunner::new();
    zero_llm_runner.register(TraceDiagnosticAgent::with_latency(
        "skip-llm-agent",
        Some(0),
        1,
    ));
    let _ = zero_llm_runner
        .tick_decide_only(&mut kernel)
        .expect("explicit zero-latency tick");

    let zero_perf = zero_llm_runner.runtime_perf_snapshot();
    assert!(!zero_perf.observability_degraded);
    assert!(!zero_perf.is_observability_degraded());
    assert_eq!(zero_perf.llm_diagnostics_missing_latency_total, 0);
    assert_eq!(zero_perf.llm_api.samples_total, 0);
}
