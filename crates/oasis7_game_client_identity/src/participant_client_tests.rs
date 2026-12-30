use super::*;
use crate::test_support::assert_non_empty_debug_err;
use oasis7_client_storage::private_storage;
use std::{io::Write, net::TcpListener, sync::OnceLock, thread};

fn seed_empty_participant_vaults(c: &ParticipantClientConfig) {
    type VaultFiles = (Vec<u8>, Vec<u8>);
    static TEMPLATES: OnceLock<(VaultFiles, VaultFiles)> = OnceLock::new();
    let (identity_files, owner_files) = TEMPLATES.get_or_init(|| {
        let (_seed_root, seed_cfg) = config("https://identity.example".into());
        IdentityClient::initialize(&seed_cfg.identity, PASSWORD).unwrap();
        ParticipantClient::initialize_owner(&seed_cfg, PASSWORD).unwrap();
        let read_pair = |dir_path: &std::path::Path, key_file: &str| {
            let dir = private_storage::open_root(dir_path).unwrap();
            let verifier = private_storage::read_private(&dir, ".key-verifier-v1", 256).unwrap();
            let envelope = private_storage::read_private(&dir, key_file, 4096).unwrap();
            (verifier, envelope)
        };
        (
            read_pair(
                &seed_cfg.identity.state_directory,
                "login-identity.encrypted-v1",
            ),
            read_pair(
                &seed_cfg.owner_state_directory,
                "owner-control.encrypted-v1",
            ),
        )
    });
    for ((dir_path, key_file), (verifier, envelope)) in [
        (
            (&c.identity.state_directory, "login-identity.encrypted-v1"),
            identity_files,
        ),
        (
            (&c.owner_state_directory, "owner-control.encrypted-v1"),
            owner_files,
        ),
    ] {
        let dir = private_storage::open_root(dir_path).unwrap();
        assert!(private_storage::publish_immutable(&dir, ".key-verifier-v1", verifier).unwrap());
        assert!(private_storage::publish_immutable(&dir, key_file, envelope).unwrap());
    }
}
const PASSWORD: &[u8] = b"synthetic private entry unlock";
struct Directory(PathBuf);
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn config(endpoint: String) -> (Directory, ParticipantClientConfig) {
    let mut random = [0; 16];
    getrandom::fill(&mut random).unwrap();
    let root = Directory(
        std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("participant-sdk-{}", hex::encode(random))),
    );
    std::fs::create_dir(&root.0).unwrap();
    let config = ParticipantClientConfig {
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
        trusted_world_service_key: ws::sign_read_request("public", (), &hex::encode([77; 32]))
            .unwrap()
            .subject_public_key,
        owner_state_directory: root.0.join("owner"),
    };
    (root, config)
}
#[test]
fn owner_login_material_and_originals_are_separate_and_fail_closed() {
    let (_root, c) = config("https://identity.example".into());
    let login = IdentityClient::initialize(&c.identity, PASSWORD).unwrap();
    let owner = ParticipantClient::initialize_owner(&c, PASSWORD).unwrap();
    assert_ne!(login, owner);
    assert_non_empty_debug_err(
        &ParticipantClient::initialize_owner(&c, PASSWORD),
        "ParticipantClient::initialize_owner(&c, PASSWORD)",
    );
    let client = ParticipantClient::new(c.clone(), PASSWORD).unwrap();
    assert_eq!(client.status("op").unwrap().state, "not_started");
    assert!(
        client
            .register("op", "missing-login")
            .unwrap_err()
            .contains("fresh identity login")
    );
    drop(client);
    assert_non_empty_debug_err(
        &ParticipantClient::new(c.clone(), b"wrong synthetic password"),
        "ParticipantClient::new(c.clone(), b\"wrong synthetic password\")",
    );
    std::fs::remove_file(c.owner_state_directory.join("owner-control.encrypted-v1")).unwrap();
    assert_non_empty_debug_err(
        &ParticipantClient::new(c.clone(), PASSWORD),
        "ParticipantClient::new(c.clone(), PASSWORD)",
    );
    assert_eq!(
        IdentityClient::new(c.identity, PASSWORD)
            .unwrap()
            .public_key(),
        login
    );
}
#[test]
fn lost_commit_reply_restarts_with_same_business_original_and_fresh_admission() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (_root, c) = config(format!("http://{}", listener.local_addr().unwrap()));
    seed_empty_participant_vaults(&c);
    let client = ParticipantClient::new(c.clone(), PASSWORD).unwrap();
    client
        .identity
        .store
        .put_original(
            &client.identity.scope,
            "login",
            "login-session",
            &IdentitySession {
                account_id: "account".into(),
                cookie: format!("__Host-oasis7_sid={}", URL_SAFE_NO_PAD.encode([8; 32])),
            },
        )
        .unwrap();
    let world = c.world.clone();
    let server = thread::spawn(move || {
        let mut original: Option<SignedReadRequest<GameParticipantRegisterV1>> = None;
        let mut committed = None;
        let mut authorizations = 0;
        let mut lookup_count = 0;
        let mut owner_views = 0;
        for _ in 0..33 {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut bytes = Vec::new();
            let (path, body) = loop {
                let mut chunk = [0u8; 2048];
                let n = socket.read(&mut chunk).unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&chunk[..n]);
                assert!(bytes.len() < 65536);
                if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&bytes[..end]).to_ascii_lowercase();
                    let length: usize = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .map(|s| s.trim().parse().unwrap())
                        .unwrap_or(0);
                    if bytes.len() >= end + 4 + length {
                        let path = head
                            .lines()
                            .next()
                            .unwrap()
                            .split_whitespace()
                            .nth(1)
                            .unwrap()
                            .to_string();
                        break (
                            path,
                            if length == 0 {
                                Value::Null
                            } else {
                                parse_request::<Value>(&bytes[end + 4..end + 4 + length]).unwrap()
                            },
                        );
                    }
                }
            };
            let reply = if path.ends_with("/session") {
                json!({"api_version":2,"ok":true,"account":{"account_id":"account"}})
            } else if path.ends_with("/capabilities") {
                json!({"api_version":2,"ok":true,"csrf_token":"c".repeat(64)})
            } else if path.ends_with("/participant/owner-view") {
                owner_views += 1;
                if owner_views == 1 {
                    // Settlement exists, but a failed canonical read must not
                    // become ownership confirmation by the orchestration.
                    json!({"api_version":2,"ok":true,"world_response":null})
                } else {
                    let owner = &original.as_ref().unwrap().request;
                    let commit = json!({"world":world,"binding":{"provider_world_id":"world","branch_id":"main","finality_ref":"test","reorg_generation":0,"governing_manifest_ref":"test","authority_generation":1,"permission_generation":1},"position":1,"execution_block_hash":"test-block","state_root_ref":"test-root"});
                    let request: ws::participant_discovery::ParticipantOwnerViewRequestV1 =
                        serde_json::from_value(body.clone()).unwrap();
                    assert_eq!(request.response_profile, Some(ws::participant_discovery::ParticipantOwnerViewProfileV1::OwnerControlV1));
                    let view: ws::participant_discovery::ParticipantOwnerControlViewV1 = serde_json::from_value(json!({"canonical_agent_owner":{"agent_id":"agent","player_id":"binding","public_key":owner.owner_public_key,"world_id":"world","reorg_epoch":0,"canonical_authority":{"branch_id":"main","agent_identity_generation":1},"current_intent_id":null},"game_task_control":null})).unwrap();
                    let response = ws::participant_discovery::ParticipantOwnerControlResponseV1 {
                        schema_revision: 1,
                        world: world.clone(),
                        version: ProjectionVersion {
                            commit: serde_json::from_value(commit).unwrap(),
                            projection_revision: ws::request_digest("projection", &view).unwrap(),
                            visibility_scope: request.read.request.scope_id.clone(),
                        },
                        logical_tick: 1,
                        view,
                    };
                    response.validate(&request).unwrap();
                    let signed = ws::sign_service_response(
                        ws::participant_discovery::PARTICIPANT_OWNER_VIEW_PATH,
                        ws::request_digest(
                            ws::participant_discovery::PARTICIPANT_OWNER_VIEW_PATH,
                            &request,
                        )
                        .unwrap(),
                        response,
                        &hex::encode([77; 32]),
                    )
                    .unwrap();
                    if owner_views == 3 {
                        // A legacy full view cannot bypass the existing 64KiB
                        // client bound merely because the caller requested compact.
                        json!({"api_version":2,"ok":true,"world_response":signed,"legacy_history":"x".repeat(70000)})
                    } else {
                        json!({"api_version":2,"ok":true,"world_response":signed})
                    }
                }
            } else if path.ends_with("/participant/authorize") {
                let owner: SignedReadRequest<GameParticipantRegisterV1> =
                    serde_json::from_value(body).unwrap();
                ws::verify_read_request(GAME_PARTICIPANT_REGISTER_DOMAIN, &owner).unwrap();
                if let Some(old) = &original {
                    assert_eq!(old, &owner);
                } else {
                    original = Some(owner.clone());
                }
                authorizations += 1;
                let mut namespace = owner.request.identity_namespace.clone();
                namespace.instance_epoch = DecimalU64(authorizations);
                let admission=ws::sign_read_request(GAME_PARTICIPANT_ADMISSION_DOMAIN,GameParticipantAdmissionV1{
                    api_rev:1,business_digest:oasis7_client_api::world_service_correlation::participant_business_digest(&owner.request).unwrap(),
                    identity_namespace:namespace,account_id:owner.request.account_id.clone(),world_id:world.world_id.clone(),
                    genesis_digest:world.genesis_digest.clone(),owner_public_key:owner.subject_public_key.clone(),branch_id:"main".into(),reorg_epoch:DecimalU64(0),
                    policy_generation:DecimalU64(1),valid_from_tick:DecimalU64(authorizations),valid_until_tick:DecimalU64(authorizations+10)},&hex::encode([78;32])).unwrap();
                json!({"api_version":2,"ok":true,"phase":"participant_authorized","new_registration_enabled":true,"admission":admission})
            } else {
                let (payload, correlation, path) = if path.ends_with("/participant/submit") {
                    let request: SubmitIntentRequest<WorldServicePayloadV1> =
                        serde_json::from_value(body).unwrap();
                    committed = Some(request.correlation.clone());
                    // Canonical effect happened, but the entire response is lost.
                    drop(socket);
                    continue;
                } else {
                    let lookup: AuthenticatedLookup = serde_json::from_value(body.clone()).unwrap();
                    lookup_count += 1;
                    let correlation =
                        oasis7_client_api::world_service_correlation::derive_correlation(
                            world.clone(),
                            &lookup.original,
                        )
                        .unwrap();
                    (lookup.original, correlation, LOOKUP_PATH)
                };
                let outcome = if let Some(old) = &committed {
                    assert_eq!(old, &correlation);
                    let WorldServicePayloadV1::GameParticipantRegister { owner, .. } = payload
                    else {
                        panic!()
                    };
                    let r = owner.request;
                    IntentOutcome::Committed{commit:Box::new(CommitRef{world:world.clone(),binding:ExecutionBinding{provider_world_id:"world".into(),branch_id:"main".into(),
                        finality_ref:"test".into(),reorg_generation:0,governing_manifest_ref:"test".into(),authority_generation:1,permission_generation:1},position:1,
                        execution_block_hash:"test-block".into(),state_root_ref:"test-root".into()}),receipt:serde_json::to_value(GameParticipantReceiptV1{
                            api_rev:1,imported:false,identity_namespace:r.identity_namespace.clone(),account_id:r.account_id.clone(),world_id:r.world_id.clone(),genesis_digest:r.genesis_digest.clone(),
                            agent_id:"agent".into(),owner_public_key:r.owner_public_key.clone(),owner_binding:"binding".into(),owner_generation:DecimalU64(1),client_operation_id:r.client_operation_id.clone(),
                            business_digest:oasis7_client_api::world_service_correlation::participant_business_digest(&r).unwrap(),registered_tick:DecimalU64(1)}).unwrap()}
                } else {
                    IntentOutcome::Unknown
                };
                let response = IntentResponse {
                    gameplay_submit_tick: None,
                    terminal_recovery_authority: None,
                    contract_version: 1,
                    formal_profile: None,
                    execution_evidence_scope: None,
                    correlation,
                    outcome,
                };
                let signed = ws::sign_service_response(
                    path,
                    ws::request_digest(path, &body).unwrap(),
                    response,
                    &hex::encode([77; 32]),
                )
                .unwrap();
                json!({"api_version":2,"ok":true,"world_response":signed})
            };
            let body = serde_json::to_vec(&reply).unwrap();
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            let written = socket.write_all(&body);
            if body.len() <= 65536 {
                written.unwrap();
            }
        }
        assert_eq!(authorizations, 5);
        assert_eq!(owner_views, 3);
        assert_eq!(lookup_count, 2);
    });
    assert_non_empty_debug_err(
        &client.register("original-op", "login"),
        "client.register(\"original-op\", \"login\")",
    );
    assert_eq!(client.status("original-op").unwrap().state, "unknown");
    drop(client);
    let mut advanced = c;
    advanced.identity_instance_epoch = DecimalU64(2);
    let restarted = ParticipantClient::new(advanced, PASSWORD).unwrap();
    let result = restarted.register("original-op", "login").unwrap();
    assert_eq!(result.agent_id.as_deref(), Some("agent"));
    assert_eq!(result.next_action, "verify_canonical_owner_view");
    assert_ne!(result.state, "confirmed");
    // Feed the actual signed SDK settlement through the cold-entry transition,
    // then perform its real HTTP canonical read. The old confirmed-only guard
    // stopped before this read and could never finish participant admission.
    let error = super::participant_result(&result, "original-op", || {
        restarted.current_owner("original-op", "login").map(|_| ())
    })
    .unwrap_err();
    assert!(error.contains("owner view response malformed"));
    assert_eq!(
        restarted.status("original-op").unwrap().agent_id.as_deref(),
        Some("agent")
    );
    assert!(
        super::participant_result(&result, "original-op", || {
            let current = restarted.current_owner("original-op", "login")?;
            assert_eq!(current.receipt.account_id, "account");
            assert_eq!(current.owner.agent_id, "agent");
            assert_eq!(current.owner.public_key, current.receipt.owner_public_key);
            assert_eq!(current.owner.world_id, "world");
            Ok(())
        })
        .unwrap()
        .is_none()
    );
    assert!(
        restarted
            .current_owner("original-op", "login")
            .err()
            .unwrap()
            .contains("identity response exceeds bound")
    );
    server.join().unwrap();
}

// Shared genuine HTTP boundary for history-unavailable participant/owner regressions.
pub(super) fn history_server(
    listener: TcpListener,
    world: WorldIdentity,
    owner_mode: bool,
) -> thread::JoinHandle<()> {
    history_server_with_outcome(
        listener,
        world,
        owner_mode,
        IntentOutcome::HistoryUnavailable,
    )
}

fn history_server_with_outcome(
    listener: TcpListener,
    world: WorldIdentity,
    owner_mode: bool,
    original_outcome: IntentOutcome<Value>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut first_business = None;
        let mut first_lookup = None;
        let mut lookups = 0;
        for _ in 0..if owner_mode { 18 } else { 12 } {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut bytes = Vec::new();
            let (path, body) = loop {
                let mut chunk = [0; 2048];
                let n = socket.read(&mut chunk).unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&chunk[..n]);
                assert!(bytes.len() <= 65536);
                if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    let header = String::from_utf8_lossy(&bytes[..end]).to_ascii_lowercase();
                    let length = header
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length:"))
                        .map(|s| s.trim().parse::<usize>().unwrap())
                        .unwrap_or(0);
                    if bytes.len() >= end + 4 + length {
                        break (
                            header
                                .lines()
                                .next()
                                .unwrap()
                                .split_whitespace()
                                .nth(1)
                                .unwrap()
                                .to_owned(),
                            if length == 0 {
                                Value::Null
                            } else {
                                serde_json::from_slice(&bytes[end + 4..end + 4 + length]).unwrap()
                            },
                        );
                    }
                }
            };
            let reply = if path.ends_with("/session") {
                json!({"api_version":2,"ok":true,"account":{"account_id":"account"}})
            } else if path.ends_with("/capabilities") {
                json!({"api_version":2,"ok":true,"csrf_token":"c".repeat(64)})
            } else if path.ends_with("/participant/authorize") {
                let owner: SignedReadRequest<GameParticipantRegisterV1> =
                    serde_json::from_value(body).unwrap();
                ws::verify_read_request(GAME_PARTICIPANT_REGISTER_DOMAIN, &owner).unwrap();
                if let Some(first) = &first_business {
                    assert_eq!(&owner, first);
                } else {
                    first_business = Some(owner.clone());
                }
                let r = &owner.request;
                let admission=ws::sign_read_request(GAME_PARTICIPANT_ADMISSION_DOMAIN,GameParticipantAdmissionV1 {
                    api_rev:1,business_digest:oasis7_client_api::world_service_correlation::participant_business_digest(r).unwrap(),
                    identity_namespace:r.identity_namespace.clone(),account_id:r.account_id.clone(),world_id:r.world_id.clone(),genesis_digest:r.genesis_digest.clone(),owner_public_key:r.owner_public_key.clone(),
                    branch_id:"main".into(),reorg_epoch:DecimalU64(0),policy_generation:DecimalU64(1),valid_from_tick:DecimalU64(1),valid_until_tick:DecimalU64(16)
                }, &hex::encode([78;32])).unwrap();
                json!({"api_version":2,"ok":true,"phase":"participant_authorized","new_registration_enabled":true,"admission":admission})
            } else {
                // Any submit, owner view, or unrelated new operation is a regression.
                assert!(
                    path.ends_with("/participant/lookup")
                        || (owner_mode && path.ends_with("/entry-owner/control")),
                    "unexpected write/read: {path}"
                );
                let lookup: AuthenticatedLookup = if path.ends_with("/participant/lookup") {
                    serde_json::from_value(body.clone()).unwrap()
                } else {
                    let transport: ws::entry_control::EntryOwnerControlRequestV1 =
                        serde_json::from_value(body).unwrap();
                    let ws::entry_control::EntryOwnerOperationV1::Lookup(lookup) =
                        transport.operation
                    else {
                        panic!("history-unavailable must never submit")
                    };
                    lookup
                };
                let correlation = oasis7_client_api::world_service_correlation::derive_correlation(
                    world.clone(),
                    &lookup.original,
                )
                .unwrap();
                let outcome = if owner_mode && path.ends_with("/participant/lookup") {
                    let r = &first_business.as_ref().unwrap().request;
                    IntentOutcome::Committed { commit: Box::new(CommitRef {world:world.clone(),binding:ExecutionBinding {provider_world_id:"world".into(),branch_id:"main".into(),finality_ref:"test".into(),reorg_generation:0,governing_manifest_ref:"test".into(),authority_generation:1,permission_generation:1},position:1,execution_block_hash:"block".into(),state_root_ref:"root".into()}),
                        receipt:serde_json::to_value(GameParticipantReceiptV1 { api_rev:1,imported:false,identity_namespace:r.identity_namespace.clone(),account_id:r.account_id.clone(),world_id:r.world_id.clone(),genesis_digest:r.genesis_digest.clone(),agent_id:"agent".into(),owner_public_key:r.owner_public_key.clone(),owner_binding:"binding".into(),owner_generation:DecimalU64(1),client_operation_id:r.client_operation_id.clone(),business_digest:oasis7_client_api::world_service_correlation::participant_business_digest(r).unwrap(),registered_tick:DecimalU64(1)}).unwrap() }
                } else {
                    lookups += 1;
                    let value = serde_json::to_value(&lookup).unwrap();
                    if let Some(first) = &first_lookup {
                        assert_eq!(
                            &value, first,
                            "same operation must preserve its exact original"
                        );
                    } else {
                        first_lookup = Some(value);
                    }
                    original_outcome.clone()
                };
                let signed = ws::sign_service_response(
                    LOOKUP_PATH,
                    ws::request_digest(LOOKUP_PATH, &lookup).unwrap(),
                    IntentResponse {
                        gameplay_submit_tick: None,
                        terminal_recovery_authority: None,
                        contract_version: 1,
                        formal_profile: None,
                        execution_evidence_scope: None,
                        correlation,
                        outcome,
                    },
                    &hex::encode([77; 32]),
                )
                .unwrap();
                json!({"api_version":2,"ok":true,"world_response":signed})
            };
            let raw = serde_json::to_vec(&reply).unwrap();
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                raw.len()
            )
            .unwrap();
            socket.write_all(&raw).unwrap();
        }
        assert_eq!(lookups, 2);
    })
}
pub(super) fn history_client(
    endpoint: String,
) -> (impl Drop, ParticipantClientConfig, ParticipantClient) {
    let (root, c) = config(endpoint);
    seed_empty_participant_vaults(&c);
    let client = ParticipantClient::new(c.clone(), PASSWORD).unwrap();
    client
        .identity
        .store
        .put_original(
            &client.identity.scope,
            "login",
            "login-session",
            &IdentitySession {
                account_id: "account".into(),
                cookie: format!("__Host-oasis7_sid={}", URL_SAFE_NO_PAD.encode([8; 32])),
            },
        )
        .unwrap();
    (root, c, client)
}
#[test]
fn participant_signed_history_unavailable_blocks_without_resubmission_or_owner_read() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (_root, c, client) = history_client(format!("http://{}", listener.local_addr().unwrap()));
    let server = history_server(listener, c.world.clone(), false);
    let first = client.register("original-history", "login").unwrap();
    let original: Value = client
        .owner
        .read_original(
            &client.scope,
            "original-history",
            "participant-business-original",
        )
        .unwrap()
        .unwrap();
    // Reconcile exactly the same operation a second time, with the original key/nonce.
    let second = client.register("original-history", "login").unwrap();
    let retained: Value = client
        .owner
        .read_original(
            &client.scope,
            "original-history",
            "participant-business-original",
        )
        .unwrap()
        .unwrap();
    assert_eq!(original, retained);
    server.join().unwrap();
    for progress in [first, second] {
        assert_eq!(progress.state, "blocked");
        assert_eq!(progress.next_action, "restore_original_history");
        let stopped = super::participant_result(&progress, "original-history", || {
            panic!("history unavailable cannot advance via current owner")
        })
        .unwrap()
        .unwrap();
        assert_eq!(stopped["state"], "blocked");
    }
    assert!(
        client
            .owner
            .read_original::<GameParticipantReceiptV1>(
                &client.scope,
                "original-history",
                "participant-settlement"
            )
            .unwrap()
            .is_none()
    );
}

#[test]
fn participant_nonsettled_progress_preserves_existing_pending_unknown_and_rejection_contracts() {
    let (_root, c, client) = history_client("https://identity.example".into());
    let owner = hex::encode(client.key.verifying_key().to_bytes());
    let request = GameParticipantRegisterV1 {
        api_rev: 1,
        identity_namespace: GameIdentityNamespaceV1 {
            service_id: "identity".into(),
            environment_id: "test".into(),
            instance_epoch: DecimalU64(1),
        },
        account_id: "account".into(),
        world_id: c.world.world_id.clone(),
        genesis_digest: c.world.genesis_digest.clone(),
        owner_public_key: owner,
        owner_key_version: DecimalU64(1),
        client_operation_id: "original".into(),
    };
    for (outcome, state, next) in [
        (IntentOutcome::Unknown, "unknown", "query_original"),
        (IntentOutcome::Pending, "unknown", "query_original"),
        (
            IntentOutcome::Received {
                durability: AdmissionDurability::Volatile,
            },
            "pending",
            "query_original",
        ),
        (
            IntentOutcome::Rejected {
                reason: WorldServiceErrorKind::Conflict,
                rejection_code: None,
            },
            "blocked",
            "inspect_original_rejection",
        ),
        (
            IntentOutcome::Expired,
            "blocked",
            "inspect_original_rejection",
        ),
        (
            IntentOutcome::HistoryUnavailable,
            "blocked",
            "restore_original_history",
        ),
    ] {
        let progress = client.progress("original", &request, &outcome).unwrap();
        assert_eq!(progress.state, state);
        assert_eq!(progress.next_action, next);
        assert!(progress.agent_id.is_none());
    }
    assert_eq!(client.status("original").unwrap().state, "not_started");
}

#[test]
fn owner_signed_invalid_receipt_blocks_cold_entry_without_submitting_or_replacing_original() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (_root, c, client) = history_client(format!("http://{}", listener.local_addr().unwrap()));
    let outcome = IntentOutcome::Committed {
        commit: Box::new(CommitRef {
            world: c.world.clone(),
            binding: ExecutionBinding {
                provider_world_id: "world".into(),
                branch_id: "main".into(),
                finality_ref: "test".into(),
                reorg_generation: 0,
                governing_manifest_ref: "test".into(),
                authority_generation: 1,
                permission_generation: 1,
            },
            position: 1,
            execution_block_hash: "block".into(),
            state_root_ref: "root".into(),
        }),
        receipt: json!({"private_invalid_shape":"not-a-task-receipt"}),
    };
    let server = history_server_with_outcome(listener, c.world.clone(), true, outcome);
    assert_eq!(
        client.register("participant", "login").unwrap().next_action,
        "verify_canonical_owner_view"
    );
    let payload = WorldServicePayloadV1::GameTaskCreate(
        ws::sign_read_request(
            GAME_TASK_CREATE_DOMAIN,
            GameTaskCreateV1 {
                api_rev: 1,
                client_operation_id: "original-task".into(),
                world_id: c.world.world_id.clone(),
                genesis_digest: c.world.genesis_digest.clone(),
                branch_id: "main".into(),
                reorg_epoch: DecimalU64(0),
                agent_id: "agent".into(),
                owner_binding: "binding".into(),
                owner_generation: DecimalU64(1),
            },
            &client.owner_private(),
        )
        .unwrap(),
    );
    client
        .save_intent("participant", "original-task", "agent", None, 1, payload)
        .unwrap();
    let scope = client
        .owner_operation_status("participant", "original-task")
        .unwrap()
        .resource_scope;
    let first = super::owner_result(
        client.create_task_detailed("participant", "login", "original-task"),
        "task",
        "original-task",
    )
    .unwrap();
    assert_eq!(
        first,
        json!({
            "stage": "task", "operation_id": "original-task", "state": "blocked",
            "next_action": "query_original_owner_operation",
            "blocker": "owner_receipt_validation_failed"
        })
    );
    let before: Value = client
        .owner
        .read_original(&scope, "original-task", "owner-wire-original")
        .unwrap()
        .unwrap();
    drop(client);
    let client = ParticipantClient::new(c, PASSWORD).unwrap();
    let second = super::owner_result(
        client.create_task_detailed("participant", "login", "original-task"),
        "task",
        "original-task",
    )
    .unwrap();
    let after: Value = client
        .owner
        .read_original(&scope, "original-task", "owner-wire-original")
        .unwrap()
        .unwrap();
    assert_eq!(first, second);
    assert_eq!(before, after);
    assert!(
        client
            .owner
            .read_original::<IntentResponse<Value>>(&scope, "original-task", "owner-settlement")
            .unwrap()
            .is_none()
    );
    server.join().unwrap();
}

#[test]
fn received_participant_polls_stay_readonly_across_delayed_commit_and_429_without_reauthorizing_or_resubmitting()
 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (_root, c) = config(format!("http://{}", listener.local_addr().unwrap()));
    seed_empty_participant_vaults(&c);
    let client = ParticipantClient::new(c.clone(), PASSWORD).unwrap();
    let op = URL_SAFE_NO_PAD.encode([42u8; 32]);
    let login_op = URL_SAFE_NO_PAD.encode([43u8; 32]);
    client
        .identity
        .store
        .put_original(
            &client.identity.scope,
            &login_op,
            "login-session",
            &IdentitySession {
                account_id: "account-b1".into(),
                cookie: format!("__Host-oasis7_sid={}", URL_SAFE_NO_PAD.encode([12; 32])),
            },
        )
        .unwrap();
    let world = c.world.clone();
    let server = thread::spawn(move || {
        let mut original_owner: Option<SignedReadRequest<GameParticipantRegisterV1>> = None;
        let mut submitted_correlation: Option<RequestCorrelation> = None;
        let mut authorize_calls = 0usize;
        let mut submit_calls = 0usize;
        let mut lookup_calls = 0usize;
        // 1: authorize (3) + lookup#1 Unknown (3) + submit#1 Received (3) = 9
        // 2: lookup#2 Unknown while volatile in mempool (3) = 3
        // 3: lookup#3 HTTP 429 rate_limited with Retry-After: 7 (3) = 3
        // 4: lookup#4 Committed after cooldown & block commit (3) = 3
        // Total = 18 sockets
        for _ in 0..18 {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut bytes = Vec::new();
            let (path, body) = loop {
                let mut chunk = [0u8; 2048];
                let n = socket.read(&mut chunk).unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&chunk[..n]);
                if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&bytes[..end]).to_ascii_lowercase();
                    let length: usize = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .map(|s| s.trim().parse().unwrap())
                        .unwrap_or(0);
                    if bytes.len() >= end + 4 + length {
                        let path = head
                            .lines()
                            .next()
                            .unwrap()
                            .split_whitespace()
                            .nth(1)
                            .unwrap()
                            .to_string();
                        break (
                            path,
                            if length == 0 {
                                Value::Null
                            } else {
                                parse_request::<Value>(&bytes[end + 4..end + 4 + length]).unwrap()
                            },
                        );
                    }
                }
            };
            let (status, retry_after, reply) = if path.ends_with("/session") {
                (
                    200,
                    None,
                    json!({"api_version":2,"ok":true,"account":{"account_id":"account-b1"}}),
                )
            } else if path.ends_with("/capabilities") {
                (
                    200,
                    None,
                    json!({"api_version":2,"ok":true,"csrf_token":"c".repeat(64)}),
                )
            } else if path.ends_with("/participant/authorize") {
                authorize_calls += 1;
                let owner: SignedReadRequest<GameParticipantRegisterV1> =
                    serde_json::from_value(body).unwrap();
                ws::verify_read_request(GAME_PARTICIPANT_REGISTER_DOMAIN, &owner).unwrap();
                original_owner = Some(owner.clone());
                let admission = ws::sign_read_request(
                    GAME_PARTICIPANT_ADMISSION_DOMAIN,
                    GameParticipantAdmissionV1 {
                        api_rev: 1,
                        business_digest:
                            oasis7_client_api::world_service_correlation::participant_business_digest(
                                &owner.request,
                            )
                            .unwrap(),
                        identity_namespace: owner.request.identity_namespace.clone(),
                        account_id: owner.request.account_id.clone(),
                        world_id: world.world_id.clone(),
                        genesis_digest: world.genesis_digest.clone(),
                        owner_public_key: owner.subject_public_key.clone(),
                        branch_id: "main".into(),
                        reorg_epoch: DecimalU64(0),
                        policy_generation: DecimalU64(1),
                        valid_from_tick: DecimalU64(10),
                        valid_until_tick: DecimalU64(70),
                    },
                    &hex::encode([78; 32]),
                )
                .unwrap();
                (
                    200,
                    None,
                    json!({"api_version":2,"ok":true,"phase":"participant_authorized","new_registration_enabled":true,"admission":admission}),
                )
            } else if path.ends_with("/participant/submit") {
                submit_calls += 1;
                let request: SubmitIntentRequest<WorldServicePayloadV1> =
                    serde_json::from_value(body.clone()).unwrap();
                submitted_correlation = Some(request.correlation.clone());
                let response = IntentResponse {
                    gameplay_submit_tick: None,
                    terminal_recovery_authority: None,
                    contract_version: 1,
                    formal_profile: None,
                    execution_evidence_scope: None,
                    correlation: request.correlation,
                    outcome: IntentOutcome::Received {
                        durability: AdmissionDurability::Volatile,
                    },
                };
                let signed = ws::sign_service_response(
                    SUBMIT_PATH,
                    ws::request_digest(SUBMIT_PATH, &body).unwrap(),
                    response,
                    &hex::encode([77; 32]),
                )
                .unwrap();
                (
                    200,
                    None,
                    json!({"api_version":2,"ok":true,"world_response":signed}),
                )
            } else if path.ends_with("/participant/lookup") {
                lookup_calls += 1;
                let lookup: AuthenticatedLookup = serde_json::from_value(body.clone()).unwrap();
                let correlation = oasis7_client_api::world_service_correlation::derive_correlation(
                    world.clone(),
                    &lookup.original,
                )
                .unwrap();
                let WorldServicePayloadV1::GameParticipantRegister { owner, .. } = &lookup.original
                else {
                    panic!("unexpected lookup payload");
                };
                assert_eq!(Some(owner), original_owner.as_ref());
                if lookup_calls == 3 {
                    (
                        429,
                        Some(7u64),
                        json!({"api_version":2,"ok":false,"error_code":"rate_limited"}),
                    )
                } else {
                    let outcome = if lookup_calls <= 2 {
                        // Lookup #1 is pre-submit Unknown; Lookup #2 is post-Received
                        // while the volatile consensus tx is still queued before commit.
                        IntentOutcome::Unknown
                    } else {
                        assert_eq!(submitted_correlation.as_ref(), Some(&correlation));
                        let r = &owner.request;
                        IntentOutcome::Committed {
                            commit: Box::new(CommitRef {
                                world: world.clone(),
                                binding: ExecutionBinding {
                                    provider_world_id: "world".into(),
                                    branch_id: "main".into(),
                                    finality_ref: "test".into(),
                                    reorg_generation: 0,
                                    governing_manifest_ref: "test".into(),
                                    authority_generation: 1,
                                    permission_generation: 1,
                                },
                                position: 5,
                                execution_block_hash: "test-block-5".into(),
                                state_root_ref: "test-root-5".into(),
                            }),
                            receipt: serde_json::to_value(GameParticipantReceiptV1 {
                                api_rev: 1,
                                imported: false,
                                identity_namespace: r.identity_namespace.clone(),
                                account_id: r.account_id.clone(),
                                world_id: r.world_id.clone(),
                                genesis_digest: r.genesis_digest.clone(),
                                agent_id: "agent-b1".into(),
                                owner_public_key: r.owner_public_key.clone(),
                                owner_binding: "binding-b1".into(),
                                owner_generation: DecimalU64(1),
                                client_operation_id: r.client_operation_id.clone(),
                                business_digest:
                                    oasis7_client_api::world_service_correlation::participant_business_digest(
                                        r,
                                    )
                                    .unwrap(),
                                registered_tick: DecimalU64(12),
                            })
                            .unwrap(),
                        }
                    };
                    let response = IntentResponse {
                        gameplay_submit_tick: None,
                        terminal_recovery_authority: None,
                        contract_version: 1,
                        formal_profile: None,
                        execution_evidence_scope: None,
                        correlation,
                        outcome,
                    };
                    let signed = ws::sign_service_response(
                        LOOKUP_PATH,
                        ws::request_digest(LOOKUP_PATH, &body).unwrap(),
                        response,
                        &hex::encode([77; 32]),
                    )
                    .unwrap();
                    (
                        200,
                        None,
                        json!({"api_version":2,"ok":true,"world_response":signed}),
                    )
                }
            } else {
                panic!("unexpected path: {path}");
            };
            let encoded = serde_json::to_vec(&reply).unwrap();
            let reason = if status == 200 {
                "OK"
            } else {
                "Too Many Requests"
            };
            let retry_header = retry_after
                .map(|secs| format!("Retry-After: {secs}\r\n"))
                .unwrap_or_default();
            write!(
                socket,
                "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\n{retry_header}Connection: close\r\n\r\n",
                encoded.len()
            )
            .unwrap();
            socket.write_all(&encoded).unwrap();
        }
        assert_eq!(authorize_calls, 1, "must never re-authorize after Received");
        assert_eq!(submit_calls, 1, "must never re-submit after Received");
        assert_eq!(lookup_calls, 4);
    });

    // 1. Initial call authorizes once, checks lookup (Unknown), submits once -> Received (pending).
    let first = client.register_detailed(&op, &login_op).unwrap();
    assert_eq!(first.state, "pending");
    assert_eq!(first.next_action, "query_original");
    assert_eq!(first.agent_id, None);

    // 2. Subsequent pending poll while BFT mempool has not committed yet (lookup -> Unknown):
    //    stays read-only (0 extra /participant/authorize, 0 extra /participant/submit) and pending.
    let second = client.register_detailed(&op, &login_op).unwrap();
    assert_eq!(second.state, "pending");
    assert_eq!(second.next_action, "query_original");

    // 3. Rate limit (HTTP 429 + Retry-After: 7) during read-only recovery preserves exact blocker & cooldown.
    let err = client.register_detailed(&op, &login_op).unwrap_err();
    let stop = super::participant_error_stop(err, "participant", &op, "query_original_participant");
    assert_eq!(
        stop,
        json!({
            "stage": "participant",
            "operation_id": op,
            "state": "unknown",
            "blocker": "participant_rate_limited",
            "next_action": "query_original_participant",
            "retry_after_secs": 7
        })
    );

    // 4. Reopen client after cooldown -> delayed BFT commit settles via read-only lookup (0 extra authorize/submit).
    drop(client);
    let reopened = ParticipantClient::new(c, PASSWORD).unwrap();
    let settled = reopened.register_detailed(&op, &login_op).unwrap();
    assert_eq!(settled.state, "pending");
    assert_eq!(settled.agent_id.as_deref(), Some("agent-b1"));
    assert_eq!(settled.next_action, "verify_canonical_owner_view");

    // 5. Subsequent calls after settlement hit 0 network sockets and go straight to verify_canonical_owner_view.
    let cached = reopened.query_original_detailed(&op, &login_op).unwrap();
    assert_eq!(cached, settled);

    server.join().unwrap();
}

#[test]
fn expired_volatile_received_renews_admission_for_same_business_original_without_livelock() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (_root, c) = config(format!("http://{}", listener.local_addr().unwrap()));
    seed_empty_participant_vaults(&c);
    let client = ParticipantClient::new(c.clone(), PASSWORD).unwrap();
    let op = URL_SAFE_NO_PAD.encode([51u8; 32]);
    let login_op = URL_SAFE_NO_PAD.encode([52u8; 32]);
    client
        .identity
        .store
        .put_original(
            &client.identity.scope,
            &login_op,
            "login-session",
            &IdentitySession {
                account_id: "account-volatile-exp".into(),
                cookie: format!("__Host-oasis7_sid={}", URL_SAFE_NO_PAD.encode([15; 32])),
            },
        )
        .unwrap();
    let world = c.world.clone();
    let server = thread::spawn(move || {
        let mut original_owner: Option<SignedReadRequest<GameParticipantRegisterV1>> = None;
        let mut authorize_calls = 0usize;
        let mut submit_calls = 0usize;
        let mut lookup_calls = 0usize;
        // Run 1 (register_detailed slot 0): authorize#1 (3) + lookup#1 Unknown (3) + submit#1 Received(Volatile) (3) = 9
        // Run 2 (query_original_detailed slot 0): lookup#2 Expired (3) = 3
        // Run 3 (register_detailed slot 1): authorize#2 (3) + lookup#3 Unknown (3) + submit#2 Committed (3) = 9
        for _ in 0..21 {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut bytes = Vec::new();
            let (path, body) = loop {
                let mut chunk = [0u8; 2048];
                let n = socket.read(&mut chunk).unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&chunk[..n]);
                if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&bytes[..end]).to_ascii_lowercase();
                    let length: usize = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .map(|s| s.trim().parse().unwrap())
                        .unwrap_or(0);
                    if bytes.len() >= end + 4 + length {
                        let path = head
                            .lines()
                            .next()
                            .unwrap()
                            .split_whitespace()
                            .nth(1)
                            .unwrap()
                            .to_string();
                        break (
                            path,
                            if length == 0 {
                                Value::Null
                            } else {
                                parse_request::<Value>(&bytes[end + 4..end + 4 + length]).unwrap()
                            },
                        );
                    }
                }
            };
            let reply = if path.ends_with("/session") {
                json!({"api_version":2,"ok":true,"account":{"account_id":"account-volatile-exp"}})
            } else if path.ends_with("/capabilities") {
                json!({"api_version":2,"ok":true,"csrf_token":"e".repeat(64)})
            } else if path.ends_with("/participant/authorize") {
                authorize_calls += 1;
                let owner: SignedReadRequest<GameParticipantRegisterV1> =
                    serde_json::from_value(body).unwrap();
                ws::verify_read_request(GAME_PARTICIPANT_REGISTER_DOMAIN, &owner).unwrap();
                if let Some(prev) = &original_owner {
                    assert_eq!(
                        prev, &owner,
                        "must retain exact immutable business original"
                    );
                } else {
                    original_owner = Some(owner.clone());
                }
                let base_tick = if authorize_calls == 1 { 10u64 } else { 100u64 };
                let admission = ws::sign_read_request(
                    GAME_PARTICIPANT_ADMISSION_DOMAIN,
                    GameParticipantAdmissionV1 {
                        api_rev: 1,
                        business_digest:
                            oasis7_client_api::world_service_correlation::participant_business_digest(
                                &owner.request,
                            )
                            .unwrap(),
                        identity_namespace: owner.request.identity_namespace.clone(),
                        account_id: owner.request.account_id.clone(),
                        world_id: world.world_id.clone(),
                        genesis_digest: world.genesis_digest.clone(),
                        owner_public_key: owner.subject_public_key.clone(),
                        branch_id: "main".into(),
                        reorg_epoch: DecimalU64(0),
                        policy_generation: DecimalU64(1),
                        valid_from_tick: DecimalU64(base_tick),
                        valid_until_tick: DecimalU64(base_tick + 30),
                    },
                    &hex::encode([78; 32]),
                )
                .unwrap();
                json!({"api_version":2,"ok":true,"phase":"participant_authorized","new_registration_enabled":true,"admission":admission})
            } else if path.ends_with("/participant/lookup") {
                lookup_calls += 1;
                let lookup: AuthenticatedLookup = serde_json::from_value(body.clone()).unwrap();
                let correlation = oasis7_client_api::world_service_correlation::derive_correlation(
                    world.clone(),
                    &lookup.original,
                )
                .unwrap();
                let outcome = if lookup_calls == 2 {
                    IntentOutcome::Expired
                } else {
                    IntentOutcome::Unknown
                };
                let response = IntentResponse {
                    gameplay_submit_tick: None,
                    terminal_recovery_authority: None,
                    contract_version: 1,
                    formal_profile: None,
                    execution_evidence_scope: None,
                    correlation,
                    outcome,
                };
                let signed = ws::sign_service_response(
                    LOOKUP_PATH,
                    ws::request_digest(LOOKUP_PATH, &body).unwrap(),
                    response,
                    &hex::encode([77; 32]),
                )
                .unwrap();
                json!({"api_version":2,"ok":true,"world_response":signed})
            } else if path.ends_with("/participant/submit") {
                submit_calls += 1;
                let request: SubmitIntentRequest<WorldServicePayloadV1> =
                    serde_json::from_value(body.clone()).unwrap();
                let WorldServicePayloadV1::GameParticipantRegister { owner, .. } =
                    &request.signed_payload
                else {
                    panic!("unexpected submit payload");
                };
                assert_eq!(Some(owner), original_owner.as_ref());
                let outcome = if submit_calls == 1 {
                    IntentOutcome::Received {
                        durability: AdmissionDurability::Volatile,
                    }
                } else {
                    let r = &owner.request;
                    IntentOutcome::Committed {
                        commit: Box::new(CommitRef {
                            world: world.clone(),
                            binding: ExecutionBinding {
                                provider_world_id: "world".into(),
                                branch_id: "main".into(),
                                finality_ref: "test".into(),
                                reorg_generation: 0,
                                governing_manifest_ref: "test".into(),
                                authority_generation: 1,
                                permission_generation: 1,
                            },
                            position: 9,
                            execution_block_hash: "test-block-9".into(),
                            state_root_ref: "test-root-9".into(),
                        }),
                        receipt: serde_json::to_value(GameParticipantReceiptV1 {
                            api_rev: 1,
                            imported: false,
                            identity_namespace: r.identity_namespace.clone(),
                            account_id: r.account_id.clone(),
                            world_id: r.world_id.clone(),
                            genesis_digest: r.genesis_digest.clone(),
                            agent_id: "agent-recovered".into(),
                            owner_public_key: r.owner_public_key.clone(),
                            owner_binding: "binding-recovered".into(),
                            owner_generation: DecimalU64(1),
                            client_operation_id: r.client_operation_id.clone(),
                            business_digest:
                                oasis7_client_api::world_service_correlation::participant_business_digest(
                                    r,
                                )
                                .unwrap(),
                            registered_tick: DecimalU64(101),
                        })
                        .unwrap(),
                    }
                };
                let response = IntentResponse {
                    gameplay_submit_tick: None,
                    terminal_recovery_authority: None,
                    contract_version: 1,
                    formal_profile: None,
                    execution_evidence_scope: None,
                    correlation: request.correlation,
                    outcome,
                };
                let signed = ws::sign_service_response(
                    SUBMIT_PATH,
                    ws::request_digest(SUBMIT_PATH, &body).unwrap(),
                    response,
                    &hex::encode([77; 32]),
                )
                .unwrap();
                json!({"api_version":2,"ok":true,"world_response":signed})
            } else {
                panic!("unexpected path: {path}");
            };
            let encoded = serde_json::to_vec(&reply).unwrap();
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                encoded.len()
            )
            .unwrap();
            socket.write_all(&encoded).unwrap();
        }
        assert_eq!(authorize_calls, 2);
        assert_eq!(submit_calls, 2);
        assert_eq!(lookup_calls, 3);
    });

    let first = client.register_detailed(&op, &login_op).unwrap();
    assert_eq!(first.state, "pending");
    assert_eq!(first.next_action, "query_original");

    let after_expire = client.query_original_detailed(&op, &login_op).unwrap();
    assert_eq!(after_expire.state, "unknown");
    assert_eq!(after_expire.next_action, "query_original");

    let recovered = client.register_detailed(&op, &login_op).unwrap();
    assert_eq!(recovered.state, "pending");
    assert_eq!(recovered.agent_id.as_deref(), Some("agent-recovered"));
    assert_eq!(recovered.next_action, "verify_canonical_owner_view");

    server.join().unwrap();
}
