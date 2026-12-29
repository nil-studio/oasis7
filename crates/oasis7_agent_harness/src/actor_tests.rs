use super::*;
use crate::authority::test_support::FixtureAuthority;
use oasis7_agent_api::{
    BudgetContractV1, CapabilityInvocationContext, DecisionRequest, DecisionResponse, Digest32,
    ObservationEnvelope, ProviderObservation, RuntimeBindingV1, h_v1,
};
use oasis7_wasm_abi::{
    CapabilityAudience, CapabilityCatalogSnapshot, CapabilityPresenter, CapabilitySubject,
};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const HASH_A: &str = "blake3:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HASH_B: &str = "blake3:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

pub(crate) fn request(
    agent: &str,
    request_id: &str,
    turn_id: &str,
) -> ContinuousAgentRequestContextV1 {
    let subject = CapabilitySubject::Agent {
        agent_id: agent.into(),
        owner_binding: "owner-1".into(),
        generation: 1,
    };
    let presenter = CapabilityPresenter {
        presenter_id: "provider-1".into(),
        presenter_kind: "provider".into(),
        session_id: Some(format!("session-{agent}")),
        attestation_ref: None,
    };
    let audience = CapabilityAudience {
        world_id: "world-1".into(),
        branch_id: "main".into(),
        finality_epoch: 1,
        target_kind: "world".into(),
        target_id: None,
    };
    let catalog = CapabilityCatalogSnapshot {
        snapshot_id: format!("catalog-{agent}"),
        world_id: "world-1".into(),
        world_head: 1,
        branch_id: "main".into(),
        finality_epoch: 1,
        logical_tick: 1,
        module_registry_hash: HASH_A.into(),
        policy_hash: HASH_B.into(),
        revocation_epoch: 0,
        subject: subject.clone(),
        presenter: presenter.clone(),
        audience: audience.clone(),
        entries: Vec::new(),
        valid_until_tick: 10,
    };
    let invocation = CapabilityInvocationContext {
        grant_id: "grant-1".into(),
        subject,
        presenter,
        audience,
        catalog_snapshot_id: format!("catalog-{agent}"),
        module_id: String::new(),
        module_version: String::new(),
        response_nonce: "nonce-1".into(),
    };
    let base_decision_request = DecisionRequest {
        observation: ObservationEnvelope {
            agent_id: agent.into(),
            world_time: 1,
            mode: Default::default(),
            observation_schema_version: "oc_dual_obs_v1".into(),
            action_schema_version: "oc_dual_act_v1".into(),
            environment_class: None,
            fallback_reason: None,
            observation: ProviderObservation::default(),
            recent_event_summary: Vec::new(),
            memory_summary: None,
            action_catalog: Vec::new(),
            module_command_catalog: Vec::new(),
            timeout_budget_ms: 1000,
        },
        provider_config_ref: None,
        agent_profile: None,
        fixture_id: None,
        replay_id: None,
        capability_catalog: Some(catalog.clone()),
        capability_invocation_context: Some(invocation.clone()),
        timeout_budget_ms: 1000,
    };
    let mut request = ContinuousAgentRequestContextV1 {
        base_decision_request,
        context_discriminator: "oasis7.continuous-agent-context".into(),
        context_version: 1,
        protocol_version: "continuous-agent-v1".into(),
        agent_session_id: format!("session-{agent}"),
        agent_turn_id: turn_id.into(),
        decision_request_id: request_id.into(),
        retry_seq: 1,
        transport_attempt: 1,
        agent_subject: agent.into(),
        runtime_binding: RuntimeBindingV1 {
            world_id: "world-1".into(),
            branch_id: "main".into(),
            finality_epoch: 1,
            finality_block_hash: Some(HASH_A.into()),
            finality_status: "verified".into(),
            base_tick: 1,
            base_world_hash: HASH_B.into(),
            reorg_epoch: 0,
            runtime_manifest_hash: HASH_A.into(),
        },
        observation_digest: HASH_A.into(),
        capability_catalog_digest: h_v1("oasis7.cognition.capability-catalog.v1", &catalog),
        capability_invocation_context_digest: h_v1(
            "oasis7.cognition.capability-invocation-context.v1",
            &invocation,
        ),
        memory_snapshot_digest: HASH_A.into(),
        goal_snapshot_digest: HASH_B.into(),
        continuation_digest: HASH_A.into(),
        adapter_protocol_version: "test-adapter-v1".into(),
        budget_contract: BudgetContractV1 {
            max_latency_ms: 1000,
            max_repair_attempts: 0,
            max_model_calls: 1,
            max_tool_calls: 0,
        },
        request_digest: Digest32::default(),
    };
    request.request_digest = request.request_digest();
    request
        .validate_production_lane()
        .expect("test request is valid");
    request
}

fn restore_empty_history(runner: &mut AsyncAgentRunner<Value, Value>) {
    runner
        .restore_feedback_history(&FixtureAuthority::default())
        .expect("empty host history is a successful restore");
}

pub(crate) struct WaitProvider {
    pub(crate) calls: Arc<AtomicUsize>,
    pub(crate) delay: Duration,
}

impl DecisionProvider for WaitProvider {
    fn provider_id(&self) -> &str {
        "wait"
    }
    fn decide(
        &mut self,
        request: &ContinuousAgentRequestContextV1,
    ) -> Result<ContinuousAgentResponseContextV1, DecisionProviderError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        thread::sleep(self.delay);
        let base = DecisionResponse::wait("wait");
        let mut response = ContinuousAgentResponseContextV1 {
            base_decision_response: base,
            context_discriminator: request.context_discriminator.clone(),
            context_version: request.context_version,
            agent_session_id: request.agent_session_id.clone(),
            agent_turn_id: request.agent_turn_id.clone(),
            decision_request_id: request.decision_request_id.clone(),
            retry_seq: request.retry_seq,
            transport_attempt: request.transport_attempt,
            request_digest: request.request_digest.clone(),
            response_digest: Default::default(),
        };
        response.response_digest =
            crate::provider::cognition_response_digest(&response.base_decision_response);
        Ok(response)
    }
}

struct GatedWaitProvider {
    calls: Arc<AtomicUsize>,
    release: Arc<(Mutex<usize>, Condvar)>,
}

impl DecisionProvider for GatedWaitProvider {
    fn provider_id(&self) -> &str {
        "wait"
    }
    fn decide(
        &mut self,
        request: &ContinuousAgentRequestContextV1,
    ) -> Result<ContinuousAgentResponseContextV1, DecisionProviderError> {
        let call_index = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        let (lock, cvar) = &*self.release;
        let guard = lock.lock().unwrap();
        let (_guard, timeout) = cvar
            .wait_timeout_while(guard, Duration::from_secs(10), |released| {
                *released < call_index
            })
            .unwrap();
        assert!(!timeout.timed_out(), "gated provider release timed out");
        let mut inner = WaitProvider {
            calls: Arc::new(AtomicUsize::new(0)),
            delay: Duration::ZERO,
        };
        inner.decide(request)
    }
}

#[test]
fn slow_provider_does_not_block_other_actor_progress_and_retry_changes_only_transport() {
    let calls = Arc::new(AtomicUsize::new(0));
    let release = Arc::new((Mutex::new(0usize), Condvar::new()));
    let mut runner = AsyncAgentRunner::<Value, Value>::new(1).unwrap();
    restore_empty_history(&mut runner);
    runner
        .register(
            "agent-a",
            GatedWaitProvider {
                calls: Arc::clone(&calls),
                release: Arc::clone(&release),
            },
        )
        .unwrap();
    runner
        .register(
            "agent-b",
            GatedWaitProvider {
                calls: Arc::clone(&calls),
                release: Arc::clone(&release),
            },
        )
        .unwrap();
    let a = request("agent-a", "request-a", "turn-a");
    let b = request("agent-b", "request-b", "turn-b");
    let turn_a = runner.start_turn(a.clone()).unwrap();
    let turn_b = runner.start_turn(b.clone()).unwrap();
    let start = Instant::now();
    let initial = runner.poll_completed().unwrap();
    assert!(initial.is_empty());
    assert!(start.elapsed() < Duration::from_secs(2));
    {
        let (lock, cvar) = &*release;
        *lock.lock().unwrap() = 2;
        cvar.notify_all();
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut outcomes = Vec::new();
    while outcomes.len() < 2 {
        outcomes.extend(runner.poll_completed().unwrap());
        assert!(Instant::now() < deadline, "provider outcomes should arrive");
        if outcomes.len() < 2 {
            thread::yield_now();
        }
    }
    let outcome_a = outcomes
        .into_iter()
        .find(|outcome| outcome.turn_id == turn_a)
        .unwrap();
    let outcome_b = runner.awaiting_outcome(turn_b).unwrap();
    assert_eq!(outcome_a.feedback, AsyncTurnFeedback::Wait);
    assert_eq!(outcome_b.feedback, AsyncTurnFeedback::Wait);
    let retry = runner.retry_awaiting_turn(turn_a, &a).unwrap();
    assert_eq!(retry, turn_a);
    let retry_request = runner.awaiting_request(turn_a);
    assert!(
        retry_request.is_none(),
        "retry is in flight until provider completion"
    );
    {
        let (lock, cvar) = &*release;
        *lock.lock().unwrap() = 3;
        cvar.notify_all();
    }
    let retry_deadline = Instant::now() + Duration::from_secs(10);
    let result = loop {
        if let Some(outcome) = runner
            .poll_completed()
            .unwrap()
            .into_iter()
            .find(|outcome| outcome.turn_id == turn_a)
        {
            break outcome;
        }
        assert!(
            Instant::now() < retry_deadline,
            "retried provider outcome should arrive"
        );
        thread::yield_now();
    };
    assert_eq!(
        result.request_context.transport_attempt,
        a.transport_attempt + 1
    );
    assert_eq!(result.request_context.request_digest, a.request_digest);
    assert_eq!(result.request_context.retry_seq, a.retry_seq);
    assert_eq!(calls.load(Ordering::SeqCst), 3);
}

#[test]
fn request_identity_mismatch_is_rejected_before_provider_dispatch() {
    let calls = Arc::new(AtomicUsize::new(0));
    let mut runner = AsyncAgentRunner::<Value, Value>::new(1).unwrap();
    restore_empty_history(&mut runner);
    runner
        .register(
            "agent-a",
            WaitProvider {
                calls: Arc::clone(&calls),
                delay: Duration::ZERO,
            },
        )
        .unwrap();
    let mut invalid = request("agent-a", "request-a", "turn-a");
    invalid.agent_subject = "agent-b".into();
    assert!(runner.start_turn(invalid).is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}
