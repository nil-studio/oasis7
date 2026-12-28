//! ViewerRuntimeLiveServer and HeadlessCanonicalProviderHost conformance suites over loopback WorldService.
pub(super) use oasis7_runtime::{Action, World as RuntimeWorld, WorldState};
pub(super) use oasis7_world_service::client::{
    RemoteWorldServiceClient, WorldServiceClientConfig, WorldServicePort,
};
pub(super) use oasis7_world_service::*;
pub(super) use std::fs;
pub(super) use std::io::{Read, Write};
pub(super) use std::net::{TcpListener, TcpStream};
pub(super) use std::path::{Path, PathBuf};
pub(super) use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
pub(super) use std::thread;
pub(super) use std::time::{Duration, Instant};

static NEXT_TEMP_DIR_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub(super) fn exact_test_path(suffix: &str) -> String {
    let prefix = module_path!().split_once("::").unwrap().1;
    format!("{prefix}::{suffix}")
}

pub(super) fn temp_dir(prefix: &str) -> PathBuf {
    let seq = NEXT_TEMP_DIR_ID.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "oasis7-rh-{prefix}-{}-{seq}-{nanos}",
        std::process::id()
    ))
}

pub(super) fn publish_marker(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let seq = NEXT_TEMP_DIR_ID.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let stage = path.with_extension(format!("staging-{}-{seq}-{nanos}", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&stage)?;
    let result = (|| {
        file.write_all(bytes)?;
        drop(file);
        fs::rename(&stage, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&stage);
    }
    result
}

pub(super) fn private_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    fs::write(path, bytes).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub(super) fn observe_admission_counts(
    root: &Path,
    label: &str,
) -> Result<serde_json::Value, String> {
    fs::write(
        root.join(format!("admission-observe-{label}")),
        b"actual parent counters",
    )
    .map_err(|e| e.to_string())?;
    let path = root.join(format!("admission-observed-{label}.json"));
    let deadline = Instant::now() + Duration::from_secs(1);
    while !path.exists() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    let value = serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    println!("fresh_admission_boundary label={label} actual_counts={value}");
    Ok(value)
}

pub(super) fn commit_request(
    driver: &mut loopback_world_service_ops::WorldHistoryState,
    _height: u64,
    request: Option<SubmitIntentRequest<WorldServicePayloadV1>>,
) {
    let identity = driver.identity.clone();
    loopback_world_service_ops::commit_request(driver, &identity, request);
}

pub(super) fn cognition_request(fixture: &Fixture) -> SubmitIntentRequest<WorldServicePayloadV1> {
    use oasis7_runtime::{RuntimeCognitionCommitRequestV1, RuntimeCognitionResponseArtifactV1};
    let world = fixture.driver.lock().unwrap().execution_world.clone();
    let digest =
        |label: &str| oasis7_agent_api::h_v1("oasis7.test.qa-conformance.v1", &label).to_string();
    let request = RuntimeCognitionCommitRequestV1 {
        agent_id: "agent-a".into(),
        agent_session_id: "qa-session".into(),
        agent_turn_id: "qa-turn".into(),
        decision_request_id: "qa-cognition".into(),
        retry_seq: 1,
        transport_attempt: 1,
        request_digest: digest("request"),
        observation_digest: digest("observation"),
        context_digest: digest("context"),
        capability_snapshot_hash: oasis7_agent_api::h_v1(
            "oasis7.runtime.manifest.v1",
            &world.capability_authorization_root(),
        )
        .to_string(),
        authority_context_hash: oasis7_agent_api::h_v1(
            "oasis7.runtime.authority-context.v1",
            &world.capability_authorization_root(),
        )
        .to_string(),
        captured_base_binding: world.current_cognition_base_binding().unwrap(),
    };
    let mut response_artifact = RuntimeCognitionResponseArtifactV1 {
        schema_version: 1,
        context_discriminator: RuntimeCognitionResponseArtifactV1::CONTEXT_DISCRIMINATOR.into(),
        context_version: RuntimeCognitionResponseArtifactV1::CONTEXT_VERSION,
        agent_session_id: request.agent_session_id.clone(),
        agent_turn_id: request.agent_turn_id.clone(),
        decision_request_id: request.decision_request_id.clone(),
        retry_seq: request.retry_seq,
        transport_attempt: request.transport_attempt,
        request_digest: request.request_digest.clone(),
        response_digest: digest("response"),
        artifact_digest: String::new(),
    };
    response_artifact.refresh_artifact_digest();
    let payload = WorldServicePayloadV1::Cognition(
        sign_read_request(
            "cognition",
            CognitionIntentV1 {
                request,
                action: Action::MoveAgent {
                    agent_id: "agent-a".into(),
                    to: oasis7_agent_api::world_action::GeoPos::new(1, 1, 0),
                },
                response_artifact,
                delegation_generation: 1,
                task_fence: None,
                causal_proposal: Some(CognitionCausalProposalV1 {
                    expected_consequence: serde_json::json!({"provenance":"agent_explanation_unverified", "prediction":"reach destination"}),
                    stakes: serde_json::json!({"provenance":"agent_explanation_unverified", "summary":"travel cost"}),
                    alternative: serde_json::json!({"provenance":"agent_explanation_unverified", "alternatives":["wait"]}),
                    reason: Some("move towards goal".into()),
                    evidence_refs: vec![digest("observation"), digest("memory")],
                    correction_refs: vec!["correction:qa-public".into()],
                    dissent: Some("waiting is safer".into()),
                }),
            },
            &hex::encode([8u8; 32]),
        )
        .unwrap(),
    );
    fixture.request(payload)
}

mod scenario_resource {
    pub(super) use super::loopback_world_service::ScenarioResourcePermit;
}

#[path = "qa_conformance/application_act_recovery.rs"]
mod application_act_recovery;
#[path = "qa_conformance/application_admission.rs"]
mod application_admission;
#[path = "qa_conformance/application_admission_boundaries.rs"]
mod application_admission_boundaries;
#[path = "qa_conformance/application_completion.rs"]
mod application_completion;
#[path = "qa_conformance/application_fairness.rs"]
mod application_fairness;
#[path = "qa_conformance/application_feedback_ack_recovery.rs"]
mod application_feedback_ack_recovery;
#[path = "qa_conformance/application_feedback_ack_write_failure.rs"]
mod application_feedback_ack_write_failure;
#[path = "qa_conformance/application_fresh.rs"]
mod application_fresh;
#[path = "qa_conformance/application_harness_hosted.rs"]
mod application_harness;
#[path = "qa_conformance/application_hosted.rs"]
mod application_hosted;
#[path = "qa_conformance/application_hosted_final_budget.rs"]
mod application_hosted_final_budget;
#[path = "qa_conformance/application_hosted_final_budget_clock.rs"]
mod application_hosted_final_budget_clock;
#[path = "qa_conformance/application_hosted_final_budget_recovery.rs"]
mod application_hosted_final_budget_recovery;
#[path = "qa_conformance/application_hosted_final_budget_write_failure.rs"]
mod application_hosted_final_budget_write_failure;
#[path = "qa_conformance/application_hosted_known_failure.rs"]
mod application_hosted_known_failure;
#[path = "qa_conformance/application_hosted_resume_rejection.rs"]
mod application_hosted_resume_rejection;
#[path = "qa_conformance/application_hosted_resume_rejection_recovery.rs"]
mod application_hosted_resume_rejection_recovery;
#[path = "qa_conformance/application_hosted_resume_rejection_write_failure.rs"]
mod application_hosted_resume_rejection_write_failure;
#[path = "qa_conformance/application_hosted_resume_write_failure.rs"]
mod application_hosted_resume_write_failure;
#[path = "qa_conformance/application_hosted_transport_recovery.rs"]
mod application_hosted_transport_recovery;
#[path = "qa_conformance/application_hosted_unpublished_cadence.rs"]
mod application_hosted_unpublished_cadence;
#[path = "qa_conformance/application_hosted_wait.rs"]
mod application_hosted_wait;
#[path = "qa_conformance/application_hosted_wait_capture_crash.rs"]
mod application_hosted_wait_capture_crash;
#[path = "qa_conformance/application_hosted_wait_crash.rs"]
mod application_hosted_wait_crash;
#[path = "qa_conformance/application_hosted_wait_recovery.rs"]
mod application_hosted_wait_recovery;
#[path = "qa_conformance/application_hosted_wait_rejection.rs"]
mod application_hosted_wait_rejection;
#[path = "qa_conformance/application_hosted_wait_rejection_recovery.rs"]
mod application_hosted_wait_rejection_recovery;
#[path = "qa_conformance/application_hosted_wait_rejection_write_failure.rs"]
mod application_hosted_wait_rejection_write_failure;
#[path = "qa_conformance/application_hosted_wait_write_failure.rs"]
mod application_hosted_wait_write_failure;
#[path = "qa_conformance/application_hosted_write_failure_harness.rs"]
mod application_hosted_write_failure_harness;
#[path = "qa_conformance/application_memory_authority.rs"]
mod application_memory_authority;
#[path = "qa_conformance/application_memory_recovery.rs"]
mod application_memory_recovery;
#[path = "qa_conformance/application_memory_tamper.rs"]
mod application_memory_tamper;
#[path = "qa_conformance/application_metadata.rs"]
mod application_metadata;
#[path = "qa_conformance/application_process_dispatch.rs"]
mod application_process_dispatch;
#[path = "qa_conformance/application_provider.rs"]
mod application_provider;
#[path = "qa_conformance/application_release.rs"]
mod application_release;
#[path = "qa_conformance/application_sandbox.rs"]
mod application_sandbox;
#[path = "qa_conformance/application_stream_boundaries.rs"]
mod application_stream_boundaries;
#[path = "qa_conformance/application_stream_budget_diagnostics.rs"]
mod application_stream_budget_diagnostics;
#[path = "qa_conformance/application_wake.rs"]
mod application_wake;
#[path = "qa_conformance/application_world_coherence.rs"]
mod application_world_coherence;
#[path = "qa_conformance/checkpoint_service_cleanup.rs"]
mod checkpoint_service_cleanup;
#[path = "qa_conformance/cleanup_deadline.rs"]
mod cleanup_deadline;
#[path = "qa_conformance/hosted_wait_clock.rs"]
mod hosted_wait_clock;
#[path = "qa_conformance/hosted_wait_recovery_delay.rs"]
mod hosted_wait_recovery_delay;
#[path = "qa_conformance/loopback_world_gate.rs"]
mod http_fixture;
#[path = "qa_conformance/loopback_world_service.rs"]
mod loopback_world_service;
#[path = "qa_conformance/loopback_world_service_ops.rs"]
mod loopback_world_service_ops;
#[path = "qa_conformance/provider_metadata.rs"]
mod provider_metadata;
#[path = "qa_conformance/wait_capture_diagnostics.rs"]
mod wait_capture_diagnostics;

use application_harness::{run_isolated_application, run_isolated_application_provider_closure};
use loopback_world_service::Fixture;

#[test]
#[ignore = "child application entrypoint; parent supplies explicit config and OS sandbox"]
fn application_process_probe() {
    application_process_dispatch::run();
}
