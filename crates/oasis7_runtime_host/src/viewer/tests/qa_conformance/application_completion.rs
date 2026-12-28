//! Functional completion barriers share one bounded isolated-child budget.
use super::*;
use std::io::{Seek, SeekFrom};
use std::process::{Command, Output, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

const CHILD_BUDGET: Duration = Duration::from_secs(60);
const DEADLINE_ENV: &str = "PRE2_CONFORMANCE_COMPLETION_DEADLINE_MS";

pub fn child_deadline() -> Instant {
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

pub fn run_child(command: &mut Command, root: &Path) -> Output {
    run_child_phase(command, root, "child")
}

pub fn run_child_phase(command: &mut Command, root: &Path, phase: &str) -> Output {
    run_child_with_budget(command, root, phase, CHILD_BUDGET)
}

fn run_child_with_budget(
    command: &mut Command,
    root: &Path,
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
    let open = |path: &Path| {
        fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(path)
            .unwrap()
    };
    let stdout = open(&stdout_path);
    let stderr = open(&stderr_path);
    command
        .stdout(stdout.try_clone().unwrap())
        .stderr(stderr.try_clone().unwrap());
    let spawned = command.spawn();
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
        let destination = PathBuf::from(evidence_dir).join(root.file_name().unwrap());
        fs::create_dir_all(&destination).unwrap();
        for path in [&stdout_path, &stderr_path] {
            fs::rename(path, destination.join(path.file_name().unwrap())).unwrap();
        }
        eprintln!("conformance_full_child_logs={}", destination.display());
    }
    output
}

fn launcher_budget(now_ms: u128, inherited_deadline_ms: Option<u128>) -> Duration {
    const PARENT_CLEANUP_RESERVE: Duration = Duration::from_secs(10);
    inherited_deadline_ms
        .map(|deadline| {
            Duration::from_millis(deadline.saturating_sub(now_ms).min(u64::MAX as u128) as u64)
                .saturating_sub(PARENT_CLEANUP_RESERVE)
                .min(CHILD_BUDGET)
        })
        .unwrap_or(CHILD_BUDGET)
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

pub fn has_failure(summary: &serde_json::Value) -> bool {
    ["agent_service_pump_error", "hosted_service_memory_failure"]
        .iter()
        .any(|key| !summary[*key].is_null())
        || summary["terminal_states"]["agent-a"]["status"]
            .as_str()
            .is_some_and(|status| status != "committed")
}

pub struct CompletionWatch {
    deadline: Instant,
    started: Instant,
    previous: serde_json::Value,
}

impl Default for CompletionWatch {
    fn default() -> Self {
        Self::new()
    }
}

impl CompletionWatch {
    pub fn new() -> Self {
        Self {
            deadline: child_deadline(),
            started: Instant::now(),
            previous: serde_json::Value::Null,
        }
    }

    pub fn finished(&mut self, summary: &serde_json::Value, complete: bool) -> bool {
        self.finished_after_injected_rollback(summary, complete, false)
    }

    pub fn finished_after_injected_rollback(
        &mut self,
        summary: &serde_json::Value,
        complete: bool,
        rollback_observed: bool,
    ) -> bool {
        let progress = serde_json::json!({
            "phase": summary["hosted_service_phase"],
            "inflight": summary["hosted_service_inflight"],
            "terminal": summary["terminal_states"],
            "pending_intents": summary["pending_intent_count"],
            "pending_actions": summary["pending_action_count"],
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
                && PathBuf::from(root)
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
        let mut failure = summary.clone();
        failure["agent_service_pump_error"] = serde_json::Value::Null;
        has_failure(&failure)
    } else {
        has_failure(summary)
    }
}

pub fn canonical_complete(summary: &serde_json::Value) -> bool {
    let terminal = &summary["terminal_states"]["agent-a"];
    terminal["status"] == "committed"
        && terminal["request_digest"]
            .as_str()
            .is_some_and(|digest| !digest.is_empty())
        && summary["pending_intent_count"] == 0
        && summary["pending_action_count"] == 0
}

pub fn save_completion(summary: &serde_json::Value) {
    let root = PathBuf::from(std::env::var("PRE2_METADATA_DIR").unwrap());
    fs::write(
        root.join("canonical-completion.json"),
        serde_json::to_vec(summary).unwrap(),
    )
    .unwrap();
}

pub fn verify_canonical_completion_in_world(
    world: &oasis7_runtime::World,
    client: &RemoteWorldServiceClient,
    root: &Path,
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
