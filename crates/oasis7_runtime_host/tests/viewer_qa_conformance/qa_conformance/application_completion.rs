//! Functional completion barriers share one bounded isolated-child budget.
//! This budget prevents hangs; it is not an end-to-end latency promise.
use super::*;
use std::io::{Seek, SeekFrom};
use std::process::{Command, Output, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

#[path = "application_completion_launcher_tests.rs"]
mod launcher_tests;

const CHILD_BUDGET: Duration = Duration::from_secs(60);
const DEADLINE_ENV: &str = "PRE2_CONFORMANCE_COMPLETION_DEADLINE_MS";

pub(super) fn child_deadline() -> Instant {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis();
    let remaining = std::env::var(DEADLINE_ENV)
        .ok()
        .map(|value| value.parse::<u128>().expect("parent completion deadline"))
        .map(|deadline| {
            Duration::from_millis(deadline.saturating_sub(now).min(u64::MAX as u128) as u64)
        })
        .unwrap_or(CHILD_BUDGET);
    Instant::now() + remaining.min(CHILD_BUDGET)
}

pub(super) fn run_child(command: &mut Command, root: &std::path::Path) -> Output {
    run_child_phase(command, root, "child")
}

/// Each process in a recovery sequence owns separate, never-truncated logs.
/// The reusable Command retains captured-output semantics after this call.
pub(super) fn run_child_phase(
    command: &mut Command,
    root: &std::path::Path,
    phase: &str,
) -> Output {
    run_child_with_budget(command, root, phase, CHILD_BUDGET)
}

fn run_child_with_budget(
    command: &mut Command,
    root: &std::path::Path,
    phase: &str,
    budget_limit: Duration,
) -> Output {
    assert!(
        !phase.is_empty()
            && phase
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')),
        "completion child phase must be a filename component"
    );
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let inherited = std::env::var(DEADLINE_ENV).ok().map(|value| {
        value
            .parse::<u128>()
            .expect("inherited completion deadline")
    });
    let budget = launcher_budget(now.as_millis(), inherited).min(budget_limit);
    let deadline = Instant::now() + budget;
    let unix_deadline = now + budget;
    command.env(DEADLINE_ENV, unix_deadline.as_millis().to_string());
    let stdout_path = root.join(format!("completion-{phase}.stdout.log"));
    let stderr_path = root.join(format!("completion-{phase}.stderr.log"));
    let open = |path: &std::path::Path| {
        fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(path)
            .unwrap()
    };
    let stdout = open(&stdout_path);
    let stderr = open(&stderr_path);
    // Regular files never wait for inherited pipe descriptors to reach EOF.
    // Retain bounded tails; full logs can be preserved by the parent evidence run.
    command
        .stdout(stdout.try_clone().unwrap())
        .stderr(stderr.try_clone().unwrap());
    let spawned = command.spawn();
    // Command retains configured file handles across spawns. Do not let a
    // subsequent output() silently append to an earlier phase's logs and
    // return empty stdout/stderr instead of the recovery process's output.
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = spawned.expect("isolated completion child");
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            child
                .kill()
                .expect("kill owned isolated child after hard deadline");
            let status = child.wait().unwrap();
            eprintln!(
                "conformance_parent_hard_deadline_exceeded owned_child={} budget_ms={} phase={phase}",
                child.id(),
                budget.as_millis()
            );
            break status;
        }
        thread::sleep(Duration::from_millis(10));
    };
    let output = Output {
        status,
        stdout: retained_output(stdout),
        stderr: retained_output(stderr),
    };
    if let Ok(evidence_dir) = std::env::var("PRE2_CONFORMANCE_EVIDENCE_DIR") {
        let destination = std::path::PathBuf::from(evidence_dir).join(root.file_name().unwrap());
        fs::create_dir_all(&destination).unwrap();
        // Move the complete regular logs without an unbounded read/copy loop.
        for path in [&stdout_path, &stderr_path] {
            fs::rename(path, destination.join(path.file_name().unwrap())).unwrap();
        }
        eprintln!("conformance_full_child_logs={}", destination.display());
    }
    output
}

fn launcher_budget(now_ms: u128, inherited_deadline_ms: Option<u128>) -> Duration {
    // A nested QA launcher must stop its App child before its own parent can
    // stop it. Keep ten seconds for Node, listeners and fixture-thread cleanup.
    const PARENT_CLEANUP_RESERVE: Duration = Duration::from_secs(10);
    inherited_deadline_ms
        .map(|deadline| {
            Duration::from_millis(deadline.saturating_sub(now_ms).min(u64::MAX as u128) as u64)
                .saturating_sub(PARENT_CLEANUP_RESERVE)
                .min(CHILD_BUDGET)
        })
        .unwrap_or(CHILD_BUDGET)
}

#[test]
fn nested_completion_launcher_preserves_parent_cleanup_budget() {
    assert_eq!(launcher_budget(1000, None), CHILD_BUDGET);
    assert_eq!(launcher_budget(1000, Some(61000)), Duration::from_secs(50));
    assert_eq!(launcher_budget(21000, Some(61000)), Duration::from_secs(30));
    assert_eq!(launcher_budget(60000, Some(61000)), Duration::ZERO);
    assert_eq!(launcher_budget(62000, Some(61000)), Duration::ZERO);
}

fn retained_output(mut file: fs::File) -> Vec<u8> {
    const MAX_RETAINED: u64 = 2 * 1024 * 1024;
    let captured_len = file.metadata().unwrap().len();
    file.seek(SeekFrom::Start(captured_len.saturating_sub(MAX_RETAINED)))
        .unwrap();
    let mut bytes = Vec::new();
    file.take(captured_len.min(MAX_RETAINED))
        .read_to_end(&mut bytes)
        .unwrap();
    eprintln!(
        "conformance_child_output captured_bytes={captured_len} retained_bytes={} retained_blake3={} truncated={}",
        bytes.len(),
        blake3::hash(&bytes),
        captured_len > MAX_RETAINED
    );
    bytes
}

pub(super) fn has_failure(summary: &serde_json::Value) -> bool {
    ["agent_service_pump_error", "hosted_service_memory_failure"]
        .iter()
        .any(|key| !summary[*key].is_null())
        || summary["terminal_states"]["agent-a"]["status"]
            .as_str()
            .is_some_and(|status| status != "committed")
}

pub(super) struct CompletionWatch {
    deadline: Instant,
    started: Instant,
    previous: serde_json::Value,
}
impl CompletionWatch {
    pub(super) fn new() -> Self {
        Self {
            deadline: child_deadline(),
            started: Instant::now(),
            previous: serde_json::Value::Null,
        }
    }
    pub(super) fn finished(&mut self, summary: &serde_json::Value, complete: bool) -> bool {
        self.finished_after_injected_rollback(summary, complete, false)
    }
    pub(super) fn finished_after_injected_rollback(
        &mut self,
        summary: &serde_json::Value,
        complete: bool,
        rollback_observed: bool,
    ) -> bool {
        let progress = serde_json::json!({
            "phase": summary["hosted_service_phase"], "inflight": summary["hosted_service_inflight"],
            "terminal": summary["terminal_states"], "pending_intents": summary["pending_intent_count"],
            "pending_actions": summary["pending_action_count"]
        });
        if progress != self.previous {
            println!(
                "conformance_completion_progress elapsed_ms={} original_phase={progress}",
                self.started.elapsed().as_millis()
            );
            self.previous = progress;
        }
        complete
            || unrecoverable_failure(summary, rollback_observed)
            || Instant::now() >= self.deadline
    }
}

fn injected_unpublished_failure_pending(summary: &serde_json::Value, observed: bool) -> bool {
    observed
        && summary["publication_pending"] == true
        && summary["publication_capture_failed"] == false
        && summary["agent_service_pump_error"]
            == "Agent checkpoint publication failed; original work remains pending without dispatch"
}
fn injected_publication_unpublished_observed() -> bool {
    let Some(expected) = std::env::var_os("PRE2_METADATA_DIR") else {
        return false;
    };
    [
        ("PRE2_WAIT_CLEANUP_FS_ROOT", "wait-cleanup"),
        ("PRE2_RESUME_HANDOFF_FS_ROOT", "resume-handoff"),
    ]
    .iter()
    .any(|(env, prefix)| {
        std::env::var_os(env).is_some_and(|root| {
            root == expected
                && std::path::PathBuf::from(root)
                    .join(format!("{prefix}-unpublished"))
                    .is_file()
        })
    })
}

fn unrecoverable_failure(summary: &serde_json::Value, rollback_observed: bool) -> bool {
    let transport_pending = summary["agent_service_pump_error"]
        == "Agent service result could not be applied; original work remains pending"
        && summary["io_lifecycle"]["last_apply_error_class"] == "transport";
    if injected_unpublished_failure_pending(summary, injected_publication_unpublished_observed())
        || transport_pending
        || (rollback_observed
            && summary["agent_service_pump_error"]
                == "Agent service preparation is blocked; original work remains pending")
    {
        // The pump retains and reconciles the original request after transport
        // failure. Keep the same hard deadline and exact completion oracle;
        // response-application, terminal and memory failures still fail closed.
        let mut failure = summary.clone();
        failure["agent_service_pump_error"] = serde_json::Value::Null;
        has_failure(&failure)
    } else {
        has_failure(summary)
    }
}

#[test]
fn observed_injected_rollback_only_allows_its_preparation_error() {
    let mut summary = serde_json::json!({
        "agent_service_pump_error": "Agent service preparation is blocked; original work remains pending"
    });
    assert!(unrecoverable_failure(&summary, false));
    assert!(!unrecoverable_failure(&summary, true));
    summary["terminal_states"] = serde_json::json!({"agent-a": {"status": "rejected"}});
    assert!(unrecoverable_failure(&summary, true));
    summary["terminal_states"] = serde_json::Value::Null;
    summary["hosted_service_memory_failure"] = serde_json::json!("memory failure");
    assert!(unrecoverable_failure(&summary, true));
    summary["hosted_service_memory_failure"] = serde_json::Value::Null;
    summary["agent_service_pump_error"] = serde_json::json!("unexpected error");
    assert!(unrecoverable_failure(&summary, true));
}

#[test]
fn transport_failure_keeps_original_completion_pending() {
    let mut summary = serde_json::json!({
        "agent_service_pump_error": "Agent service result could not be applied; original work remains pending",
        "hosted_service_phase": "act",
        "pending_intent_count": 1,
        "io_lifecycle": {"last_apply_error_class": "transport"}
    });
    assert!(!unrecoverable_failure(&summary, false));
    assert!(!canonical_complete(&summary));
    let mut watch = CompletionWatch::new();
    watch.deadline = Instant::now() + Duration::from_secs(1);
    assert!(!watch.finished(&summary, false));
    watch.deadline = Instant::now();
    assert!(
        watch.finished(&summary, false),
        "transport failure cannot extend the hard deadline"
    );
    summary["io_lifecycle"]["last_apply_error_class"] = serde_json::json!("application");
    assert!(unrecoverable_failure(&summary, false));
    summary["io_lifecycle"]["last_apply_error_class"] = serde_json::Value::Null;
    assert!(unrecoverable_failure(&summary, false));
    summary["io_lifecycle"]["last_apply_error_class"] = serde_json::json!("transport");
    summary["terminal_states"] = serde_json::json!({"agent-a": {"status": "failed"}});
    assert!(unrecoverable_failure(&summary, false));
    summary["terminal_states"] = serde_json::Value::Null;
    summary["hosted_service_memory_failure"] = serde_json::json!("memory failure");
    assert!(unrecoverable_failure(&summary, false));
}

pub(super) fn canonical_complete(summary: &serde_json::Value) -> bool {
    let terminal = &summary["terminal_states"]["agent-a"];
    terminal["status"] == "committed"
        && terminal["request_digest"]
            .as_str()
            .is_some_and(|digest| !digest.is_empty())
        && summary["pending_intent_count"] == 0
        && summary["pending_action_count"] == 0
}

/// Failure-only diagnostics deliberately exclude identities, credentials and memory.
/// Unknown strings stay classified; the complete private summary is never logged.
pub(super) fn hosted_failure_diagnostic(summary: &serde_json::Value) -> serde_json::Value {
    let phase = match summary["hosted_service_phase"].as_str() {
        Some(
            value @ ("act" | "act_view" | "act_settled_view" | "act_settle" | "handoff_wake"
            | "handoff_view" | "feedback" | "feedback_ack" | "feedback_ack_view"
            | "finalize"),
        ) => value,
        None => "absent",
        Some(_) => "unknown",
    };
    let pump_error = match summary["agent_service_pump_error"].as_str() {
        Some("Agent service result could not be applied; original work remains pending") => {
            "apply_blocked"
        }
        Some("Agent service preparation is blocked; original work remains pending") => {
            "prepare_blocked"
        }
        None => "absent",
        Some(_) => "other",
    };
    let pump_error_detail = match summary["agent_service_pump_error"].as_str() {
        Some(
            "Agent checkpoint scope changed; original publication remains retained for recovery",
        ) => "publication_scope_changed",
        Some(
            "Agent prepared job scope changed; original work remains pending without dispatch",
        ) => "prepared_job_scope_changed",
        Some("Agent checkpoint capture failed; original queued and in-flight batches retained") => {
            "capture_failed"
        }
        Some(
            "Agent checkpoint publication failed; original work remains pending without dispatch",
        ) => "publication_failed",
        Some("Agent publication executor stopped; original batch retained") => {
            "publication_executor_stopped"
        }
        Some("Agent service executor stopped; pending work requires reconciliation") => {
            "service_executor_stopped"
        }
        Some("Agent original checkpoint remains unconfirmed; further preparation fenced") => {
            "unconfirmed"
        }
        Some("Agent checkpoint capture or ticket changed; original batch remains pending") => {
            "completion_ticket_changed"
        }
        Some("Agent service phase identity is unavailable; original work remains pending") => {
            "phase_identity_unavailable"
        }
        Some(
            "Original canonical history is unavailable; restore its verified historical closure before reconciliation",
        ) => "history_unavailable",
        Some(
            "Original canonical intent expired; retained original requires explicit reconciliation",
        ) => "original_expired",
        _ => pump_error,
    };
    // Inspect only fixed fixture marker names, never their private contents.
    let mut injection_markers = serde_json::Map::new();
    if let Some(root) = std::env::var_os("PRE2_METADATA_DIR") {
        let root = std::path::PathBuf::from(root);
        for prefix in [
            "wait-cleanup",
            "wait-capture",
            "resume-handoff",
            "final-budget",
            "resume-rejection",
            "wait-rejection",
        ] {
            for suffix in ["before-persist", "rollback", "failed"] {
                let marker = format!("{prefix}-{suffix}");
                injection_markers.insert(
                    marker.clone(),
                    serde_json::json!(root.join(marker).is_file()),
                );
            }
        }
    }
    let terminal = &summary["terminal_states"]["agent-a"];
    let status = match terminal["status"].as_str() {
        Some(
            value @ ("committed" | "completed" | "rejected" | "failed" | "check_pending"
            | "check_failed"),
        ) => value,
        None => "absent",
        Some(_) => "unknown",
    };
    let io = &summary["io_lifecycle"];
    let mut lifecycle = serde_json::Map::new();
    for field in [
        "queued_count",
        "executing_count",
        "returned_count",
        "consumed_count",
        "applied_count",
        "execute_error_count",
        "apply_error_count",
        "same_phase_launch_count",
        "current_age_us",
        "last_execute_us",
        "max_execute_us",
        "total_execute_us",
        "total_return_to_consume_us",
        "max_return_to_consume_us",
        "max_same_phase_launch_count",
    ] {
        lifecycle.insert(field.into(), serde_json::json!(io[field].as_u64()));
    }
    lifecycle.insert(
        "last_apply_error_phase".into(),
        serde_json::json!(
            io["last_apply_error_phase"]
                .as_str()
                .filter(|value| matches!(
                    *value,
                    "act"
                        | "act_view"
                        | "act_settled_view"
                        | "act_settle"
                        | "feedback"
                        | "feedback_ack"
                        | "feedback_ack_view"
                        | "wait"
                        | "resume"
                        | "handoff_wake"
                        | "handoff_view"
                        | "admission"
                ))
                .unwrap_or("unknown")
        ),
    );
    lifecycle.insert(
        "last_apply_error_class".into(),
        serde_json::json!(
            io["last_apply_error_class"]
                .as_str()
                .filter(|value| matches!(*value, "absent" | "transport" | "application"))
                .unwrap_or("unknown")
        ),
    );
    lifecycle.insert(
        "state".into(),
        serde_json::json!(
            io["state"]
                .as_str()
                .filter(|value| matches!(
                    *value,
                    "queued" | "executing" | "returned" | "consumed" | "applied" | "absent"
                ))
                .unwrap_or("unknown")
        ),
    );
    lifecycle.insert(
        "operation".into(),
        serde_json::json!(
            io["operation"]
                .as_str()
                .filter(|value| matches!(
                    *value,
                    "submit" | "lookup" | "view" | "feedback" | "metadata" | "absent"
                ))
                .unwrap_or("unknown")
        ),
    );
    serde_json::json!({
        "io_lifecycle": lifecycle,
        "phase": phase,
        "pump_error_class": pump_error,
        "pump_error_detail_class": pump_error_detail,
        "publication_ticket": summary["publication_ticket"].as_u64(),
        "publication_pending": summary["publication_pending"].as_bool(),
        "publication_capture_failed": summary["publication_capture_failed"].as_bool(),
        "injection_markers": injection_markers,
        "terminal_status": status,
        "terminal_rejection_present": !terminal["reject_reason"].is_null(),
        "memory_failure_present": !summary["hosted_service_memory_failure"].is_null(),
        "io_inflight": !summary["hosted_service_inflight"].is_null(),
        "native_runner_present": summary["native_runner_present"].as_bool(),
        "native_model_call_count": summary["native_model_call_count"].as_u64(),
        "pending_intent_count": summary["pending_intent_count"].as_u64(),
        "pending_action_count": summary["pending_action_count"].as_u64(),
        "pending_wake_count": summary["pending_wake_ids"].as_array().map(Vec::len),
        "mirrored_lease_count": summary["mirrored_lease_count"].as_u64(),
    })
}

#[test]
fn hosted_failure_diagnostic_does_not_echo_private_summary() {
    let secret = "PRIVATE_KEY_NONCE_GOAL_MEMORY_PROVIDER_PAYLOAD";
    let mut summary = serde_json::json!({
        "hosted_service_phase": secret, "agent_service_pump_error": secret,
        "terminal_states": {"agent-a": {"status": secret, "reject_reason": secret}},
        "hosted_service_memory_failure": secret, "hosted_service_inflight": secret,
        "native_runner_present": secret, "native_model_call_count": secret,
        "pending_intent_count": secret, "pending_action_count": 3,
        "pending_wake_ids": [secret], "mirrored_lease_count": secret,
        "memory_store": secret, "private_key": secret,
        "publication_ticket": secret, "publication_pending": secret, "publication_capture_failed": secret,
        "io_lifecycle": {"state": secret, "operation": secret, "queued_count": secret,
            "last_apply_error_class": secret, "last_apply_error_phase": secret, "private_payload": secret},
    });
    let diagnostic = hosted_failure_diagnostic(&summary);
    assert_eq!(diagnostic["phase"], "unknown");
    assert_eq!(diagnostic["pump_error_class"], "other");
    assert_eq!(diagnostic["pump_error_detail_class"], "other");
    assert!(diagnostic["publication_ticket"].is_null());
    assert!(diagnostic["publication_pending"].is_null());
    assert!(diagnostic["publication_capture_failed"].is_null());
    assert_eq!(diagnostic["terminal_status"], "unknown");
    assert_eq!(diagnostic["pending_action_count"], 3);
    assert_eq!(diagnostic["pending_wake_count"], 1);
    assert!(diagnostic["pending_intent_count"].is_null());
    let panic = std::panic::catch_unwind(|| panic!("Hosted completion failed: {diagnostic}"))
        .expect_err("exercise the actual assertion diagnostic format");
    let message = panic.downcast_ref::<String>().unwrap();
    assert!(!message.contains(secret));
    assert!(!message.contains("memory_store"));
    assert!(!message.contains("private_key"));
    summary["terminal_states"]["agent-a"]["status"] = serde_json::json!("failed");
    let failed_diagnostic = hosted_failure_diagnostic(&summary);
    assert_eq!(failed_diagnostic["terminal_status"], "failed");
    let failed_message = failed_diagnostic.to_string();
    assert!(!failed_message.contains(secret));
    assert!(!failed_message.contains("memory_store"));
    assert!(!failed_message.contains("private_key"));

    summary["hosted_service_phase"] = serde_json::json!("handoff_wake");
    assert_eq!(hosted_failure_diagnostic(&summary)["phase"], "handoff_wake");
    summary["hosted_service_phase"] = serde_json::json!("handoff_view");
    assert_eq!(hosted_failure_diagnostic(&summary)["phase"], "handoff_view");
}

#[test]
fn hosted_failure_diagnostic_classifies_publication_fence_without_freeform_error() {
    let summary = serde_json::json!({
        "agent_service_pump_error": "Agent checkpoint scope changed; original publication remains retained for recovery",
        "publication_ticket": 17, "publication_pending": true, "publication_capture_failed": false,
    });
    let diagnostic = hosted_failure_diagnostic(&summary);
    assert_eq!(diagnostic["pump_error_class"], "other");
    assert_eq!(
        diagnostic["pump_error_detail_class"],
        "publication_scope_changed"
    );
    assert_eq!(diagnostic["publication_ticket"], 17);
    assert_eq!(diagnostic["publication_pending"], true);
    assert_eq!(diagnostic["publication_capture_failed"], false);
    assert!(
        !diagnostic
            .to_string()
            .contains("original publication remains")
    );
}

#[test]
fn observed_unpublished_failure_requires_exact_fixture_fence_and_keeps_deadline() {
    let mut summary = serde_json::json!({
        "agent_service_pump_error": "Agent checkpoint publication failed; original work remains pending without dispatch",
        "publication_pending": true, "publication_capture_failed": false,
    });
    assert!(!injected_unpublished_failure_pending(&summary, false));
    assert!(injected_unpublished_failure_pending(&summary, true));
    summary["publication_pending"] = serde_json::json!(false);
    assert!(!injected_unpublished_failure_pending(&summary, true));
    summary["publication_pending"] = serde_json::json!(true);
    summary["publication_capture_failed"] = serde_json::json!(true);
    assert!(!injected_unpublished_failure_pending(&summary, true));
    summary["publication_capture_failed"] = serde_json::json!(false);
    summary["agent_service_pump_error"] = serde_json::json!(
        "Agent checkpoint capture failed; original queued and in-flight batches retained"
    );
    assert!(!injected_unpublished_failure_pending(&summary, true));
    let mut watch = CompletionWatch::new();
    watch.deadline = Instant::now();
    assert!(watch.finished(&serde_json::Value::Null, false));
}

pub(super) fn save_completion(summary: &serde_json::Value) {
    let root = std::path::PathBuf::from(std::env::var("PRE2_METADATA_DIR").unwrap());
    fs::write(
        root.join("canonical-completion.json"),
        serde_json::to_vec(summary).unwrap(),
    )
    .unwrap();
}

pub(super) fn verify_canonical_completion_in_world(
    world: &oasis7_runtime::World,
    client: &RemoteWorldServiceClient,
    root: &std::path::Path,
) {
    let summary: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("canonical-completion.json")).unwrap()).unwrap();
    assert!(
        canonical_complete(&summary),
        "child canonical completion barrier missing"
    );
    let digest = summary["terminal_states"]["agent-a"]["request_digest"]
        .as_str()
        .unwrap();
    let results = world
        .capability_revocation_state()
        .world_service_results
        .values()
        .filter_map(|value| {
            serde_json::from_value::<wire::CanonicalIntentResultV1>(value.clone()).ok()
        })
        .filter(|result| {
            matches!(
                &result.request.signed_payload,
                WorldServicePayloadV1::Cognition(signed)
                    if signed.request.request.request_digest == digest
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        results.len(),
        1,
        "one canonical Cognition result for original request"
    );
    let result = &results[0];
    assert!(result.rejected.is_none());
    let response = client
        .lookup(
            LookupIntentRequest {
                contract_version: 1,
                key: result.request.correlation.key.clone(),
            },
            result.request.signed_payload.clone(),
        )
        .unwrap();
    let IntentOutcome::Committed { receipt, .. } = response.outcome else {
        panic!("signed Lookup must confirm canonical Cognition receipt");
    };
    assert_eq!(receipt["commit_record"]["request_digest"], digest);
    let mut protected_config = client.config().clone();
    protected_config.scope_id = "agent:agent-a".into();
    let protected = RemoteWorldServiceClient::new(protected_config).unwrap();
    let view = protected
        .read_view(ReadWorldViewRequest {
            observation_nonce: None,
            formal_anchor: None,
            contract_version: 1,
            world: protected.config().expected_world.clone(),
            scope_id: "agent:agent-a".into(),
            min_commit: None,
            fixed_commit: None,
            deadline_unix_ms: None,
        })
        .unwrap();
    assert_eq!(
        view.projection().state.agents["agent-a"].state.pos,
        oasis7_agent_api::world_action::GeoPos::new(2, 2, 0)
    );
    assert!(view.projection().cognition_leases.iter().any(|lease| {
        lease.request_digest == digest
            && lease.status == oasis7_runtime::CognitionLeaseStatusV1::Settled
    }));
    println!(
        "canonical_completion_verified request_digest={digest} committed_height={} exact_lease_settled=true",
        result.committed_height
    );
}
