use super::*;
#[test]
fn missing_owner_capability_stops_before_any_local_identity_creation() {
    let discovery = serde_json::json!({"phase_capabilities":{"machine_registration":true,"participant_registration":true,"executor_control":true}});
    assert_eq!(
        require_enabled(&discovery),
        Err("unsupported: cold entry phase unavailable; no identity or vault was created".into()),
        "a cold entry must not create keys or register while owner control is absent"
    );
}

use crate::identity_client::IdentityClientConfig;
use oasis7_client_api::world_service::WorldIdentity;
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
};
pub(super) const PASSWORD: &[u8] = b"synthetic cold entry private unlock";
pub(super) struct Directory(PathBuf);
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
pub(super) fn fixture(endpoint: String) -> (Directory, ColdEntryPlan) {
    let root = Directory(
        std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("cold-entry-{}", random_operation().unwrap())),
    );
    let private = private_storage::open_root(&root.0).unwrap();
    drop(private);
    let plan = ColdEntryPlan {
        owner_approved: true,
        entry: ParticipantClientConfig {
            identity: IdentityClientConfig {
                endpoint,
                identity_service_id: "identity".into(),
                environment_id: "test".into(),
                audience: "https://identity.example".into(),
                state_directory: root.0.join("identity"),
                connect_proxy: None,
                test_loopback: true,
            },
            identity_instance_epoch: DecimalU64(1),
            world: WorldIdentity {
                world_id: "world".into(),
                genesis_digest: "genesis".into(),
            },
            trusted_world_service_key: hex::encode(
                SigningKey::from_bytes(&[77; 32]).verifying_key().to_bytes(),
            ),
            owner_state_directory: root.0.join("owner"),
        },
        orchestration_directory: root.0.join("orchestration"),
        executor_vault_directory: root.0.join("executor"),
        executor_state_directory: root.0.join("operations"),
        executor_config_directory: root.0.join("exports"),
        display_name: "Independent cold entry".into(),
        starter: Starter::Claim,
        executor_id: "cold-executor".into(),
        delegation_generation: DecimalU64(1),
        delegation_nonce: DecimalU64(1),
        goal: GoalContentV1 {
            goal_text: "PRIVATE intact target with whitespace  ".into(),
            soft_constraints: vec!["no spending beyond approved plan".into()],
        },
    };
    (root, plan)
}
fn discovery(p: &ColdEntryPlan) -> Value {
    json!({"api_version":2,"ok":true,"schema_revision":1,"identity":{"service_id":"identity","environment_id":"test","instance_epoch":"1"},"world":p.entry.world,"world_service_public_key":p.entry.trusted_world_service_key,"phase_capabilities":{"machine_registration":true,"participant_registration":true,"owner_control":true,"executor_control":true,"complete_cold_entry":false},"runtime_profiles":[]})
}
fn request(stream: &mut std::net::TcpStream) -> (String, String) {
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    let mut data = Vec::new();
    let mut buf = [0; 4096];
    let mut size = None;
    loop {
        let n = stream.read(&mut buf).unwrap();
        assert_ne!(n, 0);
        data.extend_from_slice(&buf[..n]);
        if let Some(offset) = data.windows(4).position(|v| v == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&data[..offset]);
            let length = head
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .map(|v| v.trim().parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            size = Some((offset + 4, length));
        }
        if size.is_some_and(|(offset, n)| data.len() >= offset + n) {
            break;
        }
    }
    let (offset, n) = size.unwrap();
    (
        String::from_utf8_lossy(&data[..offset])
            .lines()
            .next()
            .unwrap()
            .into(),
        String::from_utf8(data[offset..offset + n].to_vec()).unwrap(),
    )
}
fn response(stream: &mut std::net::TcpStream, value: &Value, cookie: bool) {
    let bytes = serde_json::to_vec(value).unwrap();
    let header = if cookie {
        format!(
            "Set-Cookie: __Host-oasis7_pre={}; Secure; HttpOnly; Path=/\r\n",
            URL_SAFE_NO_PAD.encode([8; 32])
        )
    } else {
        String::new()
    };
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n{}Connection: close\r\n\r\n",
        bytes.len(),
        header
    )
    .unwrap();
    stream.write_all(&bytes).unwrap();
}
fn init_server(listener: TcpListener, view: Value) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let (path, _) = request(&mut stream);
        assert!(path.contains("/entry/discovery"));
        response(&mut stream, &view, false);
    })
}
#[test]
fn preflight_binds_every_pin_and_requires_no_unpublished_runtime_claim() {
    let (_d, plan) = fixture("https://identity.example".into());
    let view = discovery(&plan);
    assert!(validate_discovery(&plan, &view).is_ok());
    for path in [
        "/world/genesis_digest",
        "/world/world_id",
        "/world_service_public_key",
        "/identity/instance_epoch",
    ] {
        let mut wrong = view.clone();
        *wrong.pointer_mut(path).unwrap() = json!("different");
        assert_eq!(
            validate_discovery(&plan, &wrong),
            Err("cold entry world, service pin or identity epoch mismatch".into())
        );
    }
    // Discovery epochs are canonical decimal strings. A JSON number must not
    // become acceptable merely because its numeric value matches the pin.
    for epoch in [json!(1), json!("01"), json!("+1"), json!("1 "), Value::Null] {
        let mut wrong = view.clone();
        wrong["identity"]["instance_epoch"] = epoch;
        assert_eq!(
            validate_discovery(&plan, &wrong),
            Err("cold entry world, service pin or identity epoch mismatch".into())
        );
    }
    for capability in [
        "machine_registration",
        "participant_registration",
        "owner_control",
        "executor_control",
    ] {
        let mut wrong = view.clone();
        wrong["phase_capabilities"][capability] = json!(false);
        assert_eq!(
            validate_discovery(&plan, &wrong),
            Err(
                "unsupported: cold entry phase unavailable; no identity or vault was created"
                    .into()
            )
        );
    }
}
#[test]
fn private_plan_rejects_links_permissions_and_overlapping_vaults() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let (d, mut plan) = fixture("https://identity.example".into());
    let dir = private_storage::open_root(&d.0).unwrap();
    private_storage::publish_immutable(&dir, "approved.json", &serde_json::to_vec(&plan).unwrap())
        .unwrap();
    assert!(private_json::<ColdEntryPlan>(&d.0.join("approved.json"), 16384).is_ok());
    symlink("approved.json", d.0.join("symlink.json")).unwrap();
    let Err(symlink_err) = private_json::<ColdEntryPlan>(&d.0.join("symlink.json"), 16384) else {
        panic!("symlink must be rejected");
    };
    assert!(!symlink_err.is_empty());
    std::fs::hard_link(d.0.join("approved.json"), d.0.join("hardlink.json")).unwrap();
    let Err(hardlink_err) = private_json::<ColdEntryPlan>(&d.0.join("approved.json"), 16384) else {
        panic!("hardlink must be rejected");
    };
    assert!(!hardlink_err.is_empty());
    std::fs::remove_file(d.0.join("hardlink.json")).unwrap();
    std::fs::set_permissions(
        d.0.join("approved.json"),
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    let Err(perm_err) = private_json::<ColdEntryPlan>(&d.0.join("approved.json"), 16384) else {
        panic!("group/world-readable file must be rejected");
    };
    assert!(!perm_err.is_empty());
    plan.executor_vault_directory = plan.entry.owner_state_directory.join("child");
    assert_eq!(
        plan.validate(),
        Err(
            "cold entry directories must be absolute independent nonoverlapping private paths"
                .into()
        )
    );
}
#[test]
fn durable_plan_preserves_goal_ids_and_rejects_missing_or_replaced_role_vault() {
    let (d, plan) = fixture("https://identity.example".into());
    initialize_vaults(plan.clone(), PASSWORD).unwrap();
    let (store, original) = open(&plan.orchestration_directory, PASSWORD).unwrap();
    assert_eq!(original.plan.goal, plan.goal);
    let ids = original.operations.clone();
    drop(store);
    let (store, reopened) = open(&plan.orchestration_directory, PASSWORD).unwrap();
    assert_eq!(ids, reopened.operations);
    assert!(execution::verify_keys(&store, &reopened.plan, PASSWORD).is_ok());
    for file in std::fs::read_dir(&plan.orchestration_directory).unwrap() {
        let p = file.unwrap().path();
        if p.is_file() {
            assert!(
                !std::fs::read(p)
                    .unwrap()
                    .windows(14)
                    .any(|b| b == b"PRIVATE intact")
            );
        }
    }
    let keyfile = plan
        .executor_vault_directory
        .join("executor-control.encrypted-v1");
    std::fs::remove_file(keyfile).unwrap();
    {
        let Err(err) = execution::verify_keys(&store, &reopened.plan, PASSWORD) else {
            panic!("missing executor vault file must fail")
        };
        assert!(!err.is_empty());
    }
    assert_eq!(status(&store, &reopened).unwrap()["stage"], "registration");
    assert!(
        !plan
            .executor_config_directory
            .join("executor.json")
            .exists()
    );
    // No deleted role key can be regenerated by opening or resuming the plan.
    assert!(
        !plan
            .executor_vault_directory
            .join("executor-control.encrypted-v1")
            .exists()
    );
    let _ = d;
}
#[test]
fn partial_initialization_is_explicitly_blocked_and_never_rekeys() {
    let (_d, plan) = fixture("https://identity.example".into());
    let store = OwnerControlStore::create(&plan.orchestration_directory, PASSWORD).unwrap();
    let immutable = ImmutablePlan {
        plan: plan.clone(),
        operations: (0..STAGES.len())
            .map(|_| random_operation().unwrap())
            .collect(),
    };
    store.put_original(SCOPE, PLAN, "plan", &immutable).unwrap();
    let partial = status(&store, &immutable).unwrap();
    assert_eq!(partial["state"], "action_required");
    assert!(partial.get("participant_operation_id").is_none());
    assert!(partial.get("active_login_operation_id").is_none());
    {
        let Err(err) = execution::verify_keys(&store, &plan, PASSWORD) else {
            panic!("uninitialized keys must fail")
        };
        assert!(err.contains("action_required"));
    }
    assert!(!plan.entry.identity.state_directory.exists());
}
fn seed_initialized_vaults(plan: &ColdEntryPlan) -> (OwnerControlStore, ImmutablePlan) {
    type RoleFiles = (Vec<u8>, Vec<u8>);
    type RoleKeys = (String, String, String);
    static ROLE_TEMPLATES: std::sync::OnceLock<([RoleFiles; 3], RoleKeys)> =
        std::sync::OnceLock::new();
    let (templates, (identity, owner, executor)) = ROLE_TEMPLATES.get_or_init(|| {
        let (_seed_root, seed_plan) = fixture("https://identity.example".into());
        let identity = IdentityClient::initialize(&seed_plan.entry.identity, PASSWORD).unwrap();
        let owner = ParticipantClient::initialize_owner(&seed_plan.entry, PASSWORD).unwrap();
        let exec_store =
            ExecutorControlStore::create(&seed_plan.executor_vault_directory, PASSWORD).unwrap();
        let executor = hex::encode(
            SigningKey::from_bytes(exec_store.executor_seed())
                .verifying_key()
                .to_bytes(),
        );
        let read_pair = |dir_path: &Path, key_file: &str| {
            let dir = private_storage::open_root(dir_path).unwrap();
            let verifier = private_storage::read_private(&dir, ".key-verifier-v1", 256).unwrap();
            let envelope = private_storage::read_private(&dir, key_file, 4096).unwrap();
            (verifier, envelope)
        };
        let files = [
            read_pair(
                &seed_plan.entry.identity.state_directory,
                "login-identity.encrypted-v1",
            ),
            read_pair(
                &seed_plan.entry.owner_state_directory,
                "owner-control.encrypted-v1",
            ),
            read_pair(
                &seed_plan.executor_vault_directory,
                "executor-control.encrypted-v1",
            ),
        ];
        (files, (identity, owner, executor))
    });
    plan.validate().unwrap();
    let store = OwnerControlStore::create(&plan.orchestration_directory, PASSWORD).unwrap();
    let _lock = store.lock_workflow().unwrap();
    let immutable = ImmutablePlan {
        plan: plan.clone(),
        operations: (0..STAGES.len())
            .map(|_| random_operation().unwrap())
            .collect(),
    };
    store.put_original(SCOPE, PLAN, "plan", &immutable).unwrap();
    for ((dir_path, key_file), (verifier, envelope)) in [
        (
            &plan.entry.identity.state_directory,
            "login-identity.encrypted-v1",
        ),
        (
            &plan.entry.owner_state_directory,
            "owner-control.encrypted-v1",
        ),
        (
            &plan.executor_vault_directory,
            "executor-control.encrypted-v1",
        ),
    ]
    .into_iter()
    .zip(templates.iter())
    {
        let dir = private_storage::open_root(dir_path).unwrap();
        assert!(private_storage::publish_immutable(&dir, ".key-verifier-v1", verifier).unwrap());
        assert!(private_storage::publish_immutable(&dir, key_file, envelope).unwrap());
    }
    private_storage::open_root(&plan.executor_state_directory).unwrap();
    private_storage::open_root(&plan.executor_config_directory).unwrap();
    store
        .put_original(
            SCOPE,
            PLAN,
            "initialized-keys",
            &Keys {
                identity: identity.clone(),
                owner: owner.clone(),
                executor: executor.clone(),
            },
        )
        .unwrap();
    (store, immutable)
}

#[test]
fn unknown_registration_restart_replays_exact_signed_original_and_stops_same_stage() {
    use oasis7_agent_api::identity::{NativeIdentityChallengeV1, NativeIdentityPurposeV1};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (_d, plan) = fixture("https://identity.example".into());
    let (store, mut immutable) = seed_initialized_vaults(&plan);
    // Only this compiled test injects its loopback transport; the production
    // plan codec keeps rejecting a supplied test_loopback field.
    immutable.plan.entry.identity.endpoint = format!("http://{}", listener.local_addr().unwrap());
    immutable.plan.entry.identity.test_loopback = true;
    let keys = execution::verify_keys(&store, &plan, PASSWORD).unwrap();
    let view = discovery(&plan);
    let op = immutable.operations[0].clone();
    let identity = plan.entry.identity.clone();
    let server = thread::spawn(move || {
        let mut originals = Vec::new();
        for _ in 0..6 {
            let (mut stream, _) = listener.accept().unwrap();
            let (path, body) = request(&mut stream);
            if path.contains("/entry/discovery") {
                response(&mut stream, &view, false);
            } else if path.contains("/capabilities") {
                response(
                    &mut stream,
                    &json!({"api_version":2,"ok":true,"native_key":{"identity_service_id":"identity","environment_id":"test","algorithm":"Ed25519","available":true},"machine_registration":{"available":true},"csrf_token":"a".repeat(64)}),
                    true,
                );
            } else if path.contains("/machine-registration/options") {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_millis() as u64;
                let key: [u8; 32] = hex::decode(&keys.identity).unwrap().try_into().unwrap();
                let nonce = [2; 32];
                let signed = NativeIdentityChallengeV1 {
                    identity_service_id: &identity.identity_service_id,
                    environment_id: &identity.environment_id,
                    audience: &identity.audience,
                    purpose: NativeIdentityPurposeV1::Register,
                    account_context: "",
                    operation_id: &op,
                    public_key: &key,
                    nonce: &nonce,
                    issued_at: now,
                    expires_at: now + 120000,
                }
                .signing_bytes()
                .unwrap();
                response(
                    &mut stream,
                    &json!({"api_version":2,"ok":true,"operation_id":op,"ceremony_id":op,"expires_at":now+120000,"options":{"identity_service_id":identity.identity_service_id,"environment_id":identity.environment_id,"audience":identity.audience,"purpose":"register","account_context":"","operation_id":op,"public_key":keys.identity,"nonce":URL_SAFE_NO_PAD.encode(nonce),"issued_at":now,"expires_at":now+120000,"signed_bytes":URL_SAFE_NO_PAD.encode(signed)}}),
                    false,
                );
            } else {
                assert!(path.contains("/machine-registration/complete"));
                originals.push(body);
                response(
                    &mut stream,
                    &json!({"api_version":2,"ok":true,"phase":"outcome_unknown"}),
                    false,
                );
            }
        }
        assert_eq!(originals.len(), 2);
        assert_eq!(originals[0], originals[1]);
    });
    for _ in 0..2 {
        let result = execution::execute(&store, &immutable, PASSWORD).unwrap();
        assert_eq!(result["stage"], "registration");
        assert_eq!(result["state"], "unknown");
    }
    server.join().unwrap();
    let progress = status(&store, &immutable).unwrap();
    assert_eq!(progress["stage"], "registration");
    assert_eq!(progress["state"], "unknown");
    assert_eq!(
        store
            .read_original::<bool>(SCOPE, &immutable.operations[1], "started")
            .unwrap(),
        None
    );
}

#[test]
fn disabled_discovery_performs_no_vault_creation() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (_d, plan) = fixture(format!("http://{}", listener.local_addr().unwrap()));
    let mut view = discovery(&plan);
    view["phase_capabilities"]["owner_control"] = json!(false);
    let server = init_server(listener, view);
    assert!(
        initialize(plan.clone(), PASSWORD)
            .unwrap_err()
            .contains("unsupported")
    );
    server.join().unwrap();
    for path in [
        &plan.entry.identity.state_directory,
        &plan.entry.owner_state_directory,
        &plan.orchestration_directory,
        &plan.executor_vault_directory,
    ] {
        assert!(!path.exists());
    }
}

#[test]
fn lost_login_cookie_requires_explicit_fresh_id_and_resumes_same_new_original() {
    use oasis7_agent_api::identity::{NativeIdentityChallengeV1, NativeIdentityPurposeV1};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (_d, plan) = fixture("https://identity.example".into());
    let (store, mut immutable) = seed_initialized_vaults(&plan);
    immutable.plan.entry.identity.endpoint = format!("http://{}", listener.local_addr().unwrap());
    immutable.plan.entry.identity.test_loopback = true;
    store
        .put_original(SCOPE, PLAN, "registered-account", &"account".to_string())
        .unwrap();
    let keys = execution::verify_keys(&store, &immutable.plan, PASSWORD).unwrap();
    let view = discovery(&immutable.plan);
    let identity = immutable.plan.entry.identity.clone();
    let old = immutable.operations[1].clone();
    let fresh = random_operation().unwrap();
    let old_server = old.clone();
    let fresh_server = fresh.clone();
    let business = immutable.operations.clone();
    let server = thread::spawn(move || {
        let mut options = 0;
        let mut old_wires = Vec::new();
        let mut new_wires = Vec::new();
        for _ in 0..10 {
            let (mut stream, _) = listener.accept().unwrap();
            let (path, body) = request(&mut stream);
            if path.contains("/entry/discovery") {
                response(&mut stream, &view, false);
            } else if path.contains("/capabilities") {
                response(
                    &mut stream,
                    &json!({"api_version":2,"ok":true,"native_key":{"identity_service_id":"identity","environment_id":"test","algorithm":"Ed25519","available":true},"machine_registration":{"available":true},"csrf_token":"a".repeat(64)}),
                    true,
                );
            } else if path.contains("/native-key/options") {
                let operation = if options == 0 {
                    &old_server
                } else {
                    &fresh_server
                };
                options += 1;
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_millis() as u64;
                let key: [u8; 32] = hex::decode(&keys.identity).unwrap().try_into().unwrap();
                let nonce = [3; 32];
                let signed = NativeIdentityChallengeV1 {
                    identity_service_id: &identity.identity_service_id,
                    environment_id: &identity.environment_id,
                    audience: &identity.audience,
                    purpose: NativeIdentityPurposeV1::Login,
                    account_context: "",
                    operation_id: operation,
                    public_key: &key,
                    nonce: &nonce,
                    issued_at: now,
                    expires_at: now + 120000,
                }
                .signing_bytes()
                .unwrap();
                response(
                    &mut stream,
                    &json!({"api_version":2,"ok":true,"operation_id":operation,"ceremony_id":operation,"expires_at":now+120000,"options":{"identity_service_id":identity.identity_service_id,"environment_id":identity.environment_id,"audience":identity.audience,"purpose":"login","account_context":"","operation_id":operation,"public_key":keys.identity,"nonce":URL_SAFE_NO_PAD.encode(nonce),"issued_at":now,"expires_at":now+120000,"signed_bytes":URL_SAFE_NO_PAD.encode(signed)}}),
                    false,
                );
            } else {
                assert!(path.contains("/native-key/complete"));
                let value: Value = serde_json::from_str(&body).unwrap();
                if value["operation_id"] == old_server {
                    old_wires.push(body);
                    response(
                        &mut stream,
                        &json!({"api_version":2,"ok":true,"phase":if old_wires.len()==1{"unknown"}else{"operation_committed"}}),
                        false,
                    );
                } else {
                    assert_eq!(value["operation_id"], fresh_server);
                    new_wires.push(body);
                    if new_wires.len() == 1 {
                        response(
                            &mut stream,
                            &json!({"api_version":2,"ok":true,"phase":"unknown"}),
                            false,
                        );
                    } else {
                        let bytes=serde_json::to_vec(&json!({"api_version":2,"ok":true,"phase":"authenticated","account":{"account_id":"account"}})).unwrap();
                        write!(stream,"HTTP/1.1 200 OK\r\nContent-Length: {}\r\nSet-Cookie: __Host-oasis7_sid={}; Secure; HttpOnly; Path=/\r\nConnection: close\r\n\r\n",bytes.len(),URL_SAFE_NO_PAD.encode([9;32])).unwrap();
                        stream.write_all(&bytes).unwrap();
                    }
                }
            }
        }
        assert_eq!(old_wires.len(), 2);
        assert_eq!(new_wires.len(), 2);
        assert_eq!(old_wires[0], old_wires[1]);
        assert_eq!(new_wires[0], new_wires[1]);
    });
    let client = IdentityClient::new(immutable.plan.entry.identity.clone(), PASSWORD).unwrap();
    {
        let Err(err) = client.login(&old) else {
            panic!("consumed old login operation must fail")
        };
        assert!(!err.is_empty());
    }
    drop(client);
    let first = login::fresh_login(&store, &immutable, PASSWORD, &fresh).unwrap();
    assert_eq!(first["state"], "unknown");
    let pending_status = status(&store, &immutable).unwrap();
    assert_eq!(pending_status["participant_operation_id"], business[2]);
    assert_eq!(pending_status["active_login_operation_id"], old);
    assert_eq!(pending_status["operation_id"], fresh);
    let blocked = execution::execute(&store, &immutable, PASSWORD).unwrap();
    assert_eq!(blocked["stage"], "login_refresh");
    assert_eq!(blocked["state"], "action_required");
    let second = login::fresh_login(&store, &immutable, PASSWORD, &fresh).unwrap();
    assert_eq!(second["state"], "confirmed");
    server.join().unwrap();
    let selected = login::selection(&store, &immutable).unwrap();
    assert_eq!(selected.active, fresh);
    assert_eq!(selected.pending, None);
    assert_eq!(business, immutable.operations);
    let refreshed_status = status(&store, &immutable).unwrap();
    assert_eq!(refreshed_status["participant_operation_id"], business[2]);
    assert_eq!(refreshed_status["active_login_operation_id"], fresh);
}

#[test]
fn participant_pending_or_unknown_requires_original_reconciliation_before_canonical_read() {
    use crate::identity_client::ParticipantProgress;
    for (state, next) in [
        ("pending", "query_original"),
        ("unknown", "query_original"),
        ("unknown", "verify_canonical_owner_view"),
        ("blocked", "inspect_original_rejection"),
    ] {
        let progress = ParticipantProgress {
            stage: "participant_binding".into(),
            state: state.into(),
            operation_id: "original".into(),
            account_id: "account".into(),
            agent_id: Some("agent".into()),
            next_action: next.into(),
        };
        let stopped = execution::participant_result(&progress, "original", || {
            panic!("unsettled original must not consult canonical owner")
        })
        .unwrap()
        .unwrap();
        assert_eq!(stopped["state"], state);
        assert_eq!(stopped["next_action"], next);
        assert_eq!(stopped["operation_id"], "original");
    }
}

#[test]
fn completed_historical_status_exposes_only_original_owner_cli_references() {
    let (_d, plan) = fixture("https://identity.example".into());
    let (store, immutable) = seed_initialized_vaults(&plan);
    // This is a local history projection, deliberately not world certification.
    // Reconstruct persisted completed history without any network authority.
    for operation in &immutable.operations {
        store
            .put_original(SCOPE, operation, "confirmed", &true)
            .unwrap();
    }
    let result = status(&store, &immutable).unwrap();
    assert_eq!(
        result,
        json!({
            "stage":"complete", "state":"historically_confirmed",
            "next_action":"fresh_canonical_revalidation_required_before_executor_use",
            "participant_operation_id": immutable.operations[2],
            "active_login_operation_id": immutable.operations[1],
        })
    );
    let original = immutable.operations.clone();
    drop(store);
    let (reopened, immutable) = open(&plan.orchestration_directory, PASSWORD).unwrap();
    assert_eq!(status(&reopened, &immutable).unwrap(), result);
    assert_eq!(immutable.operations, original);
}

#[test]
fn executor_export_requires_exact_native_bytes_on_restart() {
    let (_root, plan) = fixture("https://identity.example".into());
    let snapshot: oasis7_client_api::world_service::task_context::GoalExecutionSnapshotV1 =
        serde_json::from_slice(include_bytes!(
            "../testdata/task-context/native-snapshot.json"
        ))
        .unwrap();
    snapshot.validate().unwrap();
    let fence = oasis7_agent_api::game::GameTaskFenceV1::from_control(&snapshot.control);
    let native = json!({"identity":plan.entry.identity,"login_operation":"login",
        "executor_vault_directory":plan.executor_vault_directory,
        "service_public_key":plan.entry.trusted_world_service_key,
        "state_directory":plan.executor_state_directory,
        "fence":fence,
        "authority_mode":"native_executor_v1"});
    let mut legacy = native.clone();
    legacy.as_object_mut().unwrap().remove("authority_mode");
    let original = serde_json::to_vec_pretty(&legacy).unwrap();
    {
        let directory = private_storage::open_root(&plan.executor_config_directory).unwrap();
        assert!(
            private_storage::publish_immutable(&directory, "executor.json", &original).unwrap()
        );
    }
    for _restart in 0..2 {
        let error = execution::publish_executor_config(
            &plan.executor_config_directory,
            "executor.json",
            &native,
        )
        .unwrap_err();
        assert!(error.starts_with("action_required:"));
        assert_eq!(
            std::fs::read(plan.executor_config_directory.join("executor.json")).unwrap(),
            original
        );
        execution::publish_executor_config(
            &plan.executor_config_directory,
            "new-executor.json",
            &native,
        )
        .unwrap();
    }
    let mut changed = native.clone();
    changed["fence"]["owner_generation"] = json!((fence.owner_generation.0 + 1).to_string());
    let Err(publish_err) = execution::publish_executor_config(
        &plan.executor_config_directory,
        "new-executor.json",
        &changed,
    ) else {
        panic!("mutated immutable executor config must fail");
    };
    assert!(publish_err.contains("action_required"));
    let fresh: Value = serde_json::from_slice(
        &std::fs::read(plan.executor_config_directory.join("new-executor.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(fresh, native);
}

#[test]
fn starter_blocked_stop_preserves_canonical_blocker() {
    let eligibility = json!({
        "schema_revision": 1,
        "agent_id": "agent-1",
        "eligibility": {
            "status": "blocked",
            "blocker": "starter_oc_budget_exhausted"
        }
    });
    let stop = execution::starter_blocked_stop("op-starter-1", &eligibility);
    assert_eq!(stop["stage"], "starter");
    assert_eq!(stop["operation_id"], "op-starter-1");
    assert_eq!(stop["state"], "blocked");
    assert_eq!(stop["next_action"], "inspect_canonical_starter_eligibility");
    assert_eq!(stop["blocker"], "starter_oc_budget_exhausted");
    assert_eq!(stop["eligibility"]["status"], "blocked");
    assert_eq!(
        stop["eligibility"]["blocker"],
        "starter_oc_budget_exhausted"
    );
}

#[test]
fn owner_recovery_error_origin_is_bounded_and_never_advances_unverified_state() {
    use crate::identity_client::{EntryOwnerError, IdentityHttpError};
    let http = |status| {
        EntryOwnerError::Http(IdentityHttpError::HttpStatus {
            status,
            error_code: "private-code".into(),
            retry_after: None,
            message: "private-message".into(),
        })
    };
    for (error, state, blocker, next_action) in [
        (
            EntryOwnerError::Receipt("private-receipt".into()),
            "blocked",
            "owner_receipt_validation_failed",
            "query_original_owner_operation",
        ),
        (
            EntryOwnerError::Local("private-local".into()),
            "blocked",
            "owner_local_or_protocol_failure",
            "query_original_owner_operation",
        ),
        (
            EntryOwnerError::MissingResponse,
            "unknown",
            "owner_outcome_unknown",
            "query_original_owner_operation",
        ),
        (
            EntryOwnerError::Http(IdentityHttpError::Transport("private".into())),
            "unknown",
            "owner_outcome_unknown",
            "query_original_owner_operation",
        ),
        (
            http(503),
            "unknown",
            "owner_service_unavailable",
            "query_original_owner_operation",
        ),
        (
            http(429),
            "unknown",
            "owner_rate_limited",
            "query_original_owner_operation",
        ),
        (
            http(401),
            "action_required",
            "owner_authentication_required",
            "explicit_fresh_login",
        ),
        (
            EntryOwnerError::Http(IdentityHttpError::HttpStatus {
                status: 403,
                error_code: "csrf_failed".into(),
                retry_after: None,
                message: "private-csrf".into(),
            }),
            "blocked",
            "owner_csrf_failed",
            "query_original_owner_operation",
        ),
        (
            EntryOwnerError::Http(IdentityHttpError::HttpStatus {
                status: 403,
                error_code: "origin_rejected".into(),
                retry_after: None,
                message: "private-origin".into(),
            }),
            "blocked",
            "owner_origin_rejected",
            "query_original_owner_operation",
        ),
        (
            EntryOwnerError::Http(IdentityHttpError::HttpStatus {
                status: 403,
                error_code: "upstream_forbidden".into(),
                retry_after: None,
                message: "private-upstream".into(),
            }),
            "blocked",
            "owner_upstream_forbidden",
            "query_original_owner_operation",
        ),
        (
            http(409),
            "blocked",
            "owner_request_refused",
            "query_original_owner_operation",
        ),
    ] {
        let stop = execution::owner_result(Err(error), "starter", "original").unwrap();
        assert_eq!(
            stop,
            json!({"stage":"starter", "operation_id":"original", "state":state, "blocker":blocker, "next_action":next_action})
        );
    }
}

#[test]
fn classify_stage_blocker_maps_bounded_prefixes_without_leaking_server_text() {
    assert_eq!(
        execution::classify_stage_blocker(
            "registration_closed; check session or service policy before retrying",
            "identity_outcome_unknown"
        ),
        "identity_registration_closed"
    );
    assert_eq!(
        execution::classify_stage_blocker(
            "csrf_failed; refresh capabilities or start fresh authentication",
            "identity_outcome_unknown"
        ),
        "identity_csrf_failed"
    );
    assert_eq!(
        execution::classify_stage_blocker(
            "arbitrary transport detail with secret",
            "participant_outcome_unknown"
        ),
        "participant_outcome_unknown"
    );
}

#[test]
fn participant_recovery_error_origin_preserves_rate_limit_and_retry_after() {
    use crate::identity_client::{EntryOwnerError, IdentityHttpError, participant_error_stop};
    let rate_limited = EntryOwnerError::Http(IdentityHttpError::HttpStatus {
        status: 429,
        error_code: "rate_limited".into(),
        retry_after: Some(std::time::Duration::from_secs(12)),
        message: "rate_limited; retain original operation".into(),
    });
    assert_eq!(
        participant_error_stop(
            rate_limited,
            "participant",
            "op-part-1",
            "query_original_participant"
        ),
        json!({
            "stage": "participant",
            "operation_id": "op-part-1",
            "state": "unknown",
            "blocker": "participant_rate_limited",
            "next_action": "query_original_participant",
            "retry_after_secs": 12
        })
    );
    let auth_expired = EntryOwnerError::Http(IdentityHttpError::HttpStatus {
        status: 401,
        error_code: "authentication_failed".into(),
        retry_after: None,
        message: "authentication_failed; explicit fresh login".into(),
    });
    assert_eq!(
        participant_error_stop(
            auth_expired,
            "participant",
            "op-part-1",
            "query_original_participant"
        ),
        json!({
            "stage": "participant",
            "operation_id": "op-part-1",
            "state": "action_required",
            "blocker": "participant_authentication_required",
            "next_action": "explicit_fresh_login"
        })
    );
}
