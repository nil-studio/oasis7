//! Contract tests for `skills/oasis7-play/` progressive disclosure & CLI alignment,
//! plus a deterministic fixed-sequence industrial lifecycle regression covering
//! lock-free observation -> dynamic capability discovery -> long (>16 tick) reasoning
//! -> late write-context acquisition -> action -> bounded wait -> drift replan.

use crate::bounded_wait::{BoundedWaitConfig, BoundedWaitStopReason};
use crate::device_client::Client;
use crate::native_tools::{
    SharedGameplayToolId, ToolSurface, build_catalog_capabilities_metadata, is_cli_only_admin_tool,
};
use crate::task_lifecycle::{
    BaselineDriftReason, SlotReconciliation, TerminalClearReason, WriteContextAcquisition,
    acquire_write_context_checked, read_lock_free_goal_snapshot, reconcile_agent_slot,
};
use crate::task_original_view::OriginalTaskReadProjectionV1;
use oasis7_agent_api::game::{
    DecimalU64, GameTaskFenceV1, TaskContextAuthorityModeV1, TaskContextIdentityV1,
};
use oasis7_agent_api::world_action::{Action, GeoPos};
use oasis7_agent_api::world_quote::{BUILTIN_FACTORY_KIND_IDS, BUILTIN_RECIPE_IDS};
use oasis7_client_api::world_service as authority;
use oasis7_client_api::world_service::task_context::{
    CapturedTaskContextV1, GoalExecutionSnapshotV1, PreparedTaskContextV1,
    TASK_CONTEXT_PREPARE_PATH, TASK_CONTEXT_READ_PATH, TASK_SNAPSHOT_PATH, TaskContextGetV1,
    TaskContextPrepareV1, TaskGoalSnapshotRequestV1, TaskPublicContextV1,
};
use oasis7_client_api::world_service::{
    IntentOutcome, IntentResponse, LOOKUP_PATH, ReadWorldViewRequest, ReadWorldViewResponse,
    SUBMIT_PATH, SignedReadRequest, SubmitIntentRequest, VIEW_JSON_PATH, VIEW_PATH, WorldIdentity,
    request_digest, sign_service_response,
};
use oasis7_client_api::world_service_wire::{
    AuthenticatedLookup, CanonicalIntentResultV1, TaskSchedulerIntentV1, UnsupportedWireVariant,
    WorldServicePayloadV1,
};
use oasis7_client_storage::task_slot_index::TaskSlotScope;
use serde::Serialize;
use serde_json::{Value, json};
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

fn skill_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills/oasis7-play")
}

fn collect_markdown_links(markdown: &str) -> Vec<String> {
    let mut links = Vec::new();
    let bytes = markdown.as_bytes();
    let mut i = 0;
    while i + 2 < bytes.len() {
        if bytes[i] == b']' && bytes[i + 1] == b'(' {
            let start = i + 2;
            if let Some(rel_end) = markdown[start..].find(')') {
                let raw = markdown[start..start + rel_end].trim();
                if !raw.is_empty() {
                    links.push(raw.to_owned());
                }
                i = start + rel_end + 1;
                continue;
            }
        }
        i += 1;
    }
    links
}

fn normalize_relative(base_dir: &Path, rel: &str) -> PathBuf {
    let mut out = base_dir.to_path_buf();
    for comp in Path::new(rel).components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(part) => out.push(part),
            Component::RootDir | Component::Prefix(_) => {}
        }
    }
    out
}

#[test]
fn skill_entrypoint_is_trimmed_and_follows_progressive_disclosure() {
    let root = skill_root();
    let skill_path = root.join("SKILL.md");
    let skill_bytes = fs::read(&skill_path).expect("skills/oasis7-play/SKILL.md must exist");
    assert!(
        skill_bytes.len() < 15_000,
        "SKILL.md must stay trimmed well below the 30,076-byte baseline (got {} bytes)",
        skill_bytes.len()
    );
    let skill_md = String::from_utf8(skill_bytes).expect("SKILL.md must be valid UTF-8");

    // Zero hardcoded built-in recipe IDs in SKILL.md (must be discovered dynamically via capabilities).
    for recipe in BUILTIN_RECIPE_IDS {
        assert!(
            !skill_md.contains(recipe),
            "SKILL.md must not hardcode recipe ID {recipe}; discover via `capabilities`"
        );
    }

    // Dual entrypoints + core unified loop.
    for required in [
        "self-entry",
        "--self-dir",
        "self-goal",
        "broker-call",
        "--executor-config",
        "--config",
        "goal-snapshot",
        "capabilities",
        "industry",
        "context --operation",
        "replan_required",
        "wait --ticks",
    ] {
        assert!(
            skill_md.contains(required),
            "SKILL.md must document `{required}`"
        );
    }

    // Obsolete #7317 retired-CLI paragraphs must not clutter the main SKILL.md entrypoint.
    assert!(
        !skill_md.contains("#7317") && !skill_md.contains("custody-control-call"),
        "SKILL.md must not retain obsolete #7317 custody-control paragraphs"
    );

    // Every relative Markdown link in SKILL.md and references/*.md must resolve to a committed .md file inside skills/oasis7-play/.
    let mut md_files = vec![skill_path];
    for entry in fs::read_dir(root.join("references")).expect("references directory must exist") {
        let path = entry.unwrap().path();
        if path.extension().and_then(|ext| ext.to_str()) == Some("md") {
            md_files.push(path);
        }
    }
    let canonical_root = root.canonicalize().expect("skill root must canonicalize");
    let mut reference_links_seen = 0usize;
    for md_path in &md_files {
        let content = fs::read_to_string(md_path).expect("markdown file must be readable");
        let parent = md_path.parent().expect("markdown file must have parent");
        for link in collect_markdown_links(&content) {
            if link.starts_with("http://")
                || link.starts_with("https://")
                || link.starts_with('#')
                || link.starts_with('/')
            {
                continue;
            }
            let path_part = link.split('#').next().unwrap_or(&link);
            if path_part.is_empty() {
                continue;
            }
            let resolved = normalize_relative(parent, path_part);
            assert!(
                resolved.is_file(),
                "broken relative Skill link `{link}` in {}",
                md_path.display()
            );
            let canonical_target = resolved
                .canonicalize()
                .expect("resolved link must canonicalize");
            assert!(
                canonical_target.starts_with(&canonical_root),
                "Skill link `{link}` in {} escapes skills/oasis7-play/",
                md_path.display()
            );
            if path_part.starts_with("references/") {
                reference_links_seen += 1;
            }
        }
    }
    assert!(
        reference_links_seen >= 4,
        "SKILL.md must link to progressive-disclosure references/*.md files"
    );
}

#[test]
fn skill_documented_cli_commands_align_with_client_surface() {
    let skill_md = fs::read_to_string(skill_root().join("SKILL.md"))
        .expect("skills/oasis7-play/SKILL.md must exist");

    // Every shared gameplay CLI command must appear in SKILL.md.
    for tool in SharedGameplayToolId::for_surface(ToolSurface::Cli) {
        let cmd = tool
            .cli_command()
            .expect("Cli-surface tool must expose a CLI command");
        assert!(
            skill_md.contains(cmd),
            "SKILL.md missing shared gameplay CLI command `{cmd}`"
        );
    }

    // Core client/entry/recovery commands must also appear in SKILL.md.
    for cmd in [
        "self-entry",
        "self-goal",
        "starter-status",
        "self-grant",
        "starter-claim",
        "--self-dir",
        "broker-call",
        "describe",
        "task",
        "goal-snapshot",
        "context",
        "schedule-essential",
        "world-rule-key",
        "world-rule",
        "recover",
        "lookup",
        "outcome",
    ] {
        assert!(
            skill_md.contains(cmd),
            "SKILL.md missing client command `{cmd}`"
        );
    }

    // Dynamic catalog metadata backs the SKILL.md instruction to discover factories/recipes via `capabilities`.
    let metadata = build_catalog_capabilities_metadata(ToolSurface::Cli);
    assert_eq!(
        metadata["builtin_factory_kinds"],
        json!(BUILTIN_FACTORY_KIND_IDS)
    );
    assert_eq!(metadata["builtin_recipes"], json!(BUILTIN_RECIPE_IDS));

    // Human-delegated tool surfaces must reject self-owned entry commands.
    for admin in [
        "self-entry",
        "self-goal",
        "starter-status",
        "self-grant",
        "starter-claim",
        "--self-dir",
    ] {
        assert!(
            is_cli_only_admin_tool(admin),
            "`{admin}` must remain blocked on human-delegated tool surfaces"
        );
    }
}

fn digest(ch: char) -> String {
    format!("blake3:{}", ch.to_string().repeat(64))
}

fn read_http(stream: &mut TcpStream) -> (String, Vec<u8>) {
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut b = [0u8; 1];
        stream.read_exact(&mut b).unwrap();
        head.push(b[0]);
    }
    let head_str = String::from_utf8(head).unwrap();
    let path = head_str.split_whitespace().nth(1).unwrap().to_owned();
    let len: usize = head_str
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse().unwrap())
        })
        .unwrap();
    let mut body = vec![0u8; len];
    stream.read_exact(&mut body).unwrap();
    (path, body)
}

fn write_signed_json<T: Serialize>(
    stream: &mut TcpStream,
    path: &str,
    req: &impl Serialize,
    payload: T,
) {
    let req_digest = request_digest(path, req).unwrap();
    let signed = sign_service_response(path, req_digest, payload, &hex::encode([9; 32])).unwrap();
    let bytes = serde_json::to_vec(&signed).unwrap();
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        bytes.len()
    )
    .unwrap();
    stream.write_all(&bytes).unwrap();
}

fn snapshot_at_tick(
    base: &GoalExecutionSnapshotV1,
    tick: u64,
    bump_task_revision: bool,
) -> GoalExecutionSnapshotV1 {
    let mut snap = base.clone();
    snap.captured_base_binding.base_tick = tick;
    snap.runtime_binding.base_tick = tick;
    if bump_task_revision {
        snap.control.task_revision = DecimalU64(snap.control.task_revision.0 + 1);
    }
    let na = snap.native_authority.as_mut().unwrap();
    na.logical_tick = tick;
    na.valid_until_tick = tick + 16;
    na.fence = GameTaskFenceV1::from_control(&snap.control);
    snap.validate().unwrap();
    snap
}

fn test_client(
    endpoint: String,
    signer_seed: [u8; 32],
    world: WorldIdentity,
    agent: &str,
) -> (crate::test_directory::DirectoryCleanup, Client) {
    let mut nonce = [0u8; 16];
    getrandom::fill(&mut nonce).unwrap();
    let root: PathBuf = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("oasis7-skill-regression-{}", hex::encode(nonce)));
    let cleanup = crate::test_directory::DirectoryCleanup(root.clone());
    let key_hex = hex::encode(signer_seed);
    let public_key = authority::sign_read_request("key", (), &key_hex)
        .unwrap()
        .subject_public_key;
    let mut config = crate::tests::config(endpoint);
    config.expected_world = world.clone();
    config.scope_id = format!("agent:{agent}");
    config.read_private_key_hex = key_hex.clone();
    config.max_response_bytes =
        oasis7_client_api::world_service::task_context::MAX_PRIVATE_CONTEXT_BYTES;
    config.timeout = Duration::from_secs(3);
    let client = Client {
        authority_mode: Some(TaskContextAuthorityModeV1::NativeExecutorV1),
        remote: crate::WorldServiceTaskClient::new(config).unwrap(),
        world,
        agent: agent.to_owned(),
        public_key,
        key_hex: key_hex.into(),
        state: crate::operation_store::OperationStore::open(&root, [31; 32]).unwrap(),
        #[cfg(unix)]
        gateway: None,
    };
    (cleanup, client)
}

#[test]
fn fixed_sequence_lock_free_observe_long_think_late_context_act_bounded_wait_and_drift_replan() {
    let base_snapshot: GoalExecutionSnapshotV1 = serde_json::from_slice(include_bytes!(
        "../testdata/task-context/native-snapshot.json"
    ))
    .unwrap();
    base_snapshot.validate().unwrap();
    let expected_world = base_snapshot.read_commit.world.clone();
    let agent_id = base_snapshot.control.agent_id.clone();
    let scope_id = format!("agent:{agent_id}");

    let logical_tick = Arc::new(AtomicU64::new(2));
    let auto_advance_on_view = Arc::new(AtomicUsize::new(0));
    let bump_revision = Arc::new(AtomicUsize::new(0));
    let prefix_submits = Arc::new(AtomicUsize::new(0));
    let action_submits = Arc::new(AtomicUsize::new(0));
    let seen_paths = Arc::new(Mutex::new(Vec::<String>::new()));
    let stored_prepared = Arc::new(Mutex::new(None::<PreparedTaskContextV1>));
    let stored_prefix = Arc::new(Mutex::new(
        None::<
            SubmitIntentRequest<
                WorldServicePayloadV1<UnsupportedWireVariant, TaskSchedulerIntentV1>,
            >,
        >,
    ));

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());

    let tick_srv = logical_tick.clone();
    let advance_srv = auto_advance_on_view.clone();
    let bump_srv = bump_revision.clone();
    let prefix_cnt = prefix_submits.clone();
    let action_cnt = action_submits.clone();
    let paths_srv = seen_paths.clone();
    let prepared_srv = stored_prepared.clone();
    let prefix_srv = stored_prefix.clone();
    let base_srv = base_snapshot.clone();
    let world_srv = expected_world.clone();
    let scope_srv = scope_id.clone();

    // Expected bounded request budget for the entire fixed sequence:
    //  Step 1 (goal-snapshot): VIEW_JSON + TASK_SNAPSHOT (2)
    //  Step 2 (capabilities): VIEW_PATH (1)
    //  Step 4 (acquire_write_context_checked): VIEW_JSON + TASK_SNAPSHOT + VIEW_JSON + PREPARE + SUBMIT(prefix) + CONTEXT_READ (6)
    //  Step 5 (submit_action + reconcile_agent_slot): CONTEXT_READ + SUBMIT(action) + LOOKUP(action) (3)
    //  Step 6 (wait_ticks(3) advancing +1 tick per poll): 4 x VIEW_JSON (4)
    //  Step 7 (drift acquire_write_context_checked -> ReplanRequired): VIEW_JSON + TASK_SNAPSHOT (2)
    // Total = 18 HTTP requests.
    const EXPECTED_REQUESTS: usize = 18;
    let server = thread::spawn(move || {
        for _ in 0..EXPECTED_REQUESTS {
            let (mut stream, _) = listener.accept().unwrap();
            let (path, body) = read_http(&mut stream);
            paths_srv.lock().unwrap().push(path.clone());

            let cur_tick = tick_srv.load(Ordering::SeqCst);
            let bumped = bump_srv.load(Ordering::SeqCst) > 0;
            let snap = snapshot_at_tick(&base_srv, cur_tick, bumped);

            match path.as_str() {
                VIEW_JSON_PATH => {
                    let req: SignedReadRequest<ReadWorldViewRequest> =
                        serde_json::from_slice(&body).unwrap();
                    let (_, mut view) = crate::verified_task_view::tests::fixture(&scope_srv);
                    view.logical_tick = cur_tick;
                    view.view["state"]["time"] = json!(cur_tick);
                    view.version.commit.world = world_srv.clone();
                    view.version.commit.position = 40 + cur_tick;
                    view.version.commit.binding.provider_world_id = world_srv.world_id.clone();
                    view.version.commit.binding.branch_id = snap.control.branch_id.clone();
                    view.version.commit.binding.reorg_generation = snap.control.reorg_epoch.0;
                    view.continuation.commit = view.version.commit.clone();
                    view.view["game_task_control"] = serde_json::to_value(&snap.control).unwrap();
                    write_signed_json(&mut stream, VIEW_JSON_PATH, &req, view);
                    if advance_srv.load(Ordering::SeqCst) > 0 {
                        tick_srv.fetch_add(1, Ordering::SeqCst);
                    }
                }
                VIEW_PATH => {
                    let req: SignedReadRequest<ReadWorldViewRequest> =
                        serde_json::from_slice(&body).unwrap();
                    let (_, mut view) = crate::verified_task_view::tests::fixture(&scope_srv);
                    view.logical_tick = cur_tick;
                    view.view["state"]["time"] = json!(cur_tick);
                    view.version.commit.world = world_srv.clone();
                    view.version.commit.position = 40 + cur_tick;
                    view.version.commit.binding.provider_world_id = world_srv.world_id.clone();
                    view.version.commit.binding.branch_id = snap.control.branch_id.clone();
                    view.version.commit.binding.reorg_generation = snap.control.reorg_epoch.0;
                    view.continuation.commit = view.version.commit.clone();
                    view.view["state"]["agents"] = json!({});
                    view.view["game_task_control"] = serde_json::to_value(&snap.control).unwrap();
                    let original: ReadWorldViewResponse<OriginalTaskReadProjectionV1> =
                        serde_json::from_value(serde_json::to_value(view).unwrap()).unwrap();
                    write_signed_json(&mut stream, VIEW_PATH, &req, original);
                }
                TASK_SNAPSHOT_PATH => {
                    let req: SignedReadRequest<TaskGoalSnapshotRequestV1> =
                        serde_json::from_slice(&body).unwrap();
                    write_signed_json(&mut stream, TASK_SNAPSHOT_PATH, &req, &snap);
                }
                TASK_CONTEXT_PREPARE_PATH => {
                    let req: SignedReadRequest<TaskContextPrepareV1> =
                        serde_json::from_slice(&body).unwrap();
                    let valid_until_tick = DecimalU64(
                        (snap.captured_base_binding.base_tick + 16)
                            .min(snap.authority_valid_until_tick().unwrap()),
                    );
                    let mut prepared = PreparedTaskContextV1 {
                        schema_revision: snap.schema_revision,
                        prepare_proof: req.clone(),
                        snapshot: snap.clone(),
                        identity: TaskContextIdentityV1 {
                            authority_mode: req.request.authority_mode,
                            native_authorization_root: snap
                                .native_authority
                                .as_ref()
                                .map(|a| a.native_authorization_root.clone()),
                            schema_revision: snap.schema_revision,
                            fence: GameTaskFenceV1::from_control(&snap.control),
                            agent_session_id: "session-seq-1".into(),
                            agent_turn_id: "turn-seq-1".into(),
                            decision_request_id: "req-seq-1".into(),
                            retry_seq: 1,
                            transport_attempt: 1,
                            request_commitment: digest('1'),
                            context_commitment: digest('2'),
                            provider_invocation_commitment: digest('3'),
                            valid_until_tick,
                        },
                        reference_salt: "cc".repeat(32),
                        valid_until_tick,
                    };
                    prepared.identity.request_commitment = prepared
                        .commitment("oasis7/private-task-request/v1")
                        .unwrap();
                    prepared.identity.context_commitment = prepared
                        .commitment("oasis7/private-task-context/v1")
                        .unwrap();
                    prepared.identity.provider_invocation_commitment = prepared
                        .commitment("oasis7/private-task-invocation/v1")
                        .unwrap();
                    prepared.validate_against(&req).unwrap();
                    *prepared_srv.lock().unwrap() = Some(prepared.clone());
                    write_signed_json(&mut stream, TASK_CONTEXT_PREPARE_PATH, &req, prepared);
                }
                SUBMIT_PATH => {
                    let submitted: SubmitIntentRequest<WorldServicePayloadV1> =
                        serde_json::from_slice(&body).unwrap();
                    match &submitted.signed_payload {
                        WorldServicePayloadV1::Scheduler(_) => {
                            prefix_cnt.fetch_add(1, Ordering::SeqCst);
                            let task_prefix: SubmitIntentRequest<
                                WorldServicePayloadV1<
                                    UnsupportedWireVariant,
                                    TaskSchedulerIntentV1,
                                >,
                            > = serde_json::from_slice(&body).unwrap();
                            *prefix_srv.lock().unwrap() = Some(task_prefix);
                        }
                        WorldServicePayloadV1::Cognition(_) => {
                            action_cnt.fetch_add(1, Ordering::SeqCst);
                        }
                        other => panic!("unexpected submitted payload: {other:?}"),
                    }
                    let reply = IntentResponse::<Value> {
                        gameplay_submit_tick: None,
                        terminal_recovery_authority: None,
                        formal_profile: None,
                        execution_evidence_scope: None,
                        contract_version: 1,
                        correlation: submitted.correlation.clone(),
                        outcome: IntentOutcome::Committed {
                            commit: Box::new(snap.read_commit.clone()),
                            receipt: json!({"ok": true}),
                        },
                    };
                    write_signed_json(&mut stream, SUBMIT_PATH, &submitted, reply);
                }
                TASK_CONTEXT_READ_PATH => {
                    let req: SignedReadRequest<TaskContextGetV1> =
                        serde_json::from_slice(&body).unwrap();
                    let prepared = prepared_srv
                        .lock()
                        .unwrap()
                        .clone()
                        .expect("prefix must be prepared before context read");
                    let prefix_req = prefix_srv
                        .lock()
                        .unwrap()
                        .clone()
                        .expect("prefix must be submitted before context read");
                    let capture_commit = prepared.snapshot.read_commit.clone();
                    let captured = CapturedTaskContextV1 {
                        schema_revision: 1,
                        capture_commit: capture_commit.clone(),
                        capture_proof: CanonicalIntentResultV1 {
                            request: prefix_req,
                            action_id: 1,
                            committed_height: capture_commit.position,
                            receipt: json!({"ok": true}),
                            rejected: None,
                        },
                        current_public_context: TaskPublicContextV1 {
                            read_commit: capture_commit,
                            captured_base_binding: prepared.snapshot.captured_base_binding.clone(),
                            provider_authority: prepared.snapshot.provider_authority.clone(),
                            native_authority: prepared.snapshot.native_authority.clone(),
                            actor_observation: prepared.snapshot.actor_observation.clone(),
                        },
                        prepared,
                    };
                    captured.validate_against(&req).unwrap();
                    write_signed_json(&mut stream, TASK_CONTEXT_READ_PATH, &req, captured);
                }
                LOOKUP_PATH => {
                    let lookup: AuthenticatedLookup = serde_json::from_slice(&body).unwrap();
                    let correlation =
                        oasis7_client_api::world_service_correlation::derive_correlation(
                            world_srv.clone(),
                            &lookup.original,
                        )
                        .unwrap();
                    let reply = IntentResponse::<Value> {
                        gameplay_submit_tick: None,
                        terminal_recovery_authority: None,
                        formal_profile: None,
                        execution_evidence_scope: None,
                        contract_version: 1,
                        correlation,
                        outcome: IntentOutcome::Committed {
                            commit: Box::new(snap.read_commit.clone()),
                            receipt: json!({"ok": true}),
                        },
                    };
                    write_signed_json(&mut stream, LOOKUP_PATH, &lookup, reply);
                }
                other => panic!("unexpected path in fixed-sequence regression: {other}"),
            }
        }
    });

    let (_cleanup, client) = test_client(endpoint, [73; 32], expected_world.clone(), &agent_id);
    let scope = TaskSlotScope::new(
        &expected_world.world_id,
        &expected_world.genesis_digest,
        &agent_id,
    )
    .unwrap();

    // 1. Lock-free observation (zero writes, vacant slot).
    let observed = read_lock_free_goal_snapshot(&client).unwrap();
    assert_eq!(prefix_submits.load(Ordering::SeqCst), 0);
    assert!(
        client
            .state
            .lock_task_slot(scope.clone())
            .unwrap()
            .active()
            .is_none()
    );

    // 2. Dynamic capability discovery (built-in factories & recipes live from capabilities).
    let caps = client.capabilities().unwrap();
    assert_eq!(
        caps["builtin_factory_kinds"],
        json!(BUILTIN_FACTORY_KIND_IDS)
    );
    assert_eq!(caps["builtin_recipes"], json!(BUILTIN_RECIPE_IDS));
    assert_eq!(
        caps["wait_bounds"],
        json!({"min_ticks": 1, "max_ticks": 16})
    );

    // 3. Long reasoning delay (> 16 ticks): advance tick from 2 -> 27 without any open write lease.
    logical_tick.store(27, Ordering::SeqCst);

    // 4. Late write-context acquisition succeeds cleanly without manual context_expired retirement.
    let acquisition =
        acquire_write_context_checked(&client, "op-seq-1", Some(&observed.baseline), 1_000)
            .unwrap();
    assert!(
        matches!(acquisition, WriteContextAcquisition::Acquired { .. }),
        "late write-context acquisition after >16 tick reasoning must succeed"
    );
    assert_eq!(prefix_submits.load(Ordering::SeqCst), 1);

    // 5. Submit one physical action and reconcile active slot (clears terminal without RetireExpired).
    let action_reply = client
        .submit_action(
            "op-seq-1",
            Action::MoveAgent {
                agent_id: agent_id.clone(),
                to: GeoPos::new(10, 20, 30),
            },
        )
        .unwrap();
    assert!(matches!(
        action_reply.outcome,
        IntentOutcome::Committed { .. }
    ));
    assert_eq!(action_submits.load(Ordering::SeqCst), 1);
    let reconciliation = reconcile_agent_slot(&client).unwrap();
    assert!(matches!(
        reconciliation,
        SlotReconciliation::ClearedTerminal {
            reason: TerminalClearReason::ActionCommitted,
            ..
        }
    ));
    assert!(
        client
            .state
            .lock_task_slot(scope.clone())
            .unwrap()
            .active()
            .is_none()
    );

    // 6. Bounded read-only wait (`wait --ticks 3`): honest progress, bounded reads, zero writes.
    auto_advance_on_view.store(1, Ordering::SeqCst);
    let wait_outcome = client
        .wait_ticks(
            3,
            Some(&observed.baseline.fence),
            &BoundedWaitConfig {
                max_reads: 8,
                initial_backoff_ms: 1,
                max_backoff_ms: 2,
                timeout: Duration::from_secs(5),
                valid_until_tick: None,
            },
        )
        .unwrap();
    auto_advance_on_view.store(0, Ordering::SeqCst);
    assert!(wait_outcome.reached);
    assert_eq!(
        wait_outcome.stop_reason,
        BoundedWaitStopReason::TargetReached
    );
    assert_eq!(wait_outcome.start_tick, 27);
    assert_eq!(wait_outcome.target_tick, 30);
    assert!(wait_outcome.current_tick >= 30);
    assert!(wait_outcome.reads_used <= 8);

    // 7. Baseline drift before next write-context acquisition returns ReplanRequired without submitting.
    bump_revision.store(1, Ordering::SeqCst);
    let drift_result =
        acquire_write_context_checked(&client, "op-seq-2", Some(&observed.baseline), 2_000)
            .unwrap();
    server.join().unwrap();

    match drift_result {
        WriteContextAcquisition::ReplanRequired { reasons, .. } => {
            assert!(reasons.contains(&BaselineDriftReason::FenceChanged));
        }
        other => panic!(
            "expected ReplanRequired on baseline drift, got {}",
            serde_json::to_string(&other).unwrap()
        ),
    }

    // Quantitative regression invariants: bounded external calls, zero duplicate side effects, clean slot.
    assert_eq!(seen_paths.lock().unwrap().len(), EXPECTED_REQUESTS);
    assert_eq!(prefix_submits.load(Ordering::SeqCst), 1);
    assert_eq!(action_submits.load(Ordering::SeqCst), 1);
    assert!(
        client
            .state
            .lock_task_slot(scope)
            .unwrap()
            .active()
            .is_none()
    );
}
