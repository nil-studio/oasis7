use super::*;
use oasis7_client_api::world_service as authority;
use oasis7_world_service::*;
#[cfg(unix)]
use std::io::Read;
use std::net::TcpListener;
#[path = "canonical_chat_fixture.rs"]
mod fixture;
#[cfg(unix)]
use fixture::private_state_dir;
use fixture::world_fixture;

#[test]
fn owner_context_and_response_reject_foreign_stale_and_changed_authority() {
    let (world, private, identity, commit) = world_fixture();
    let view = agent_chat::owner_view(&world, "agent-0").unwrap().unwrap();
    let key = view.public_key.clone();
    let request = ReadWorldViewRequest {
        observation_nonce: None,
        formal_anchor: None,
        contract_version: 1,
        world: identity,
        scope_id: "agent:agent-0".into(),
        min_commit: Some(commit.clone()),
        fixed_commit: None,
        deadline_unix_ms: None,
    };
    let mut context = OwnerContext {
        signing_domain: VIEW_PATH.into(),
        signing_bytes_hex: hex::encode(authority::signing_bytes(VIEW_PATH, &request).unwrap()),
        request,
        fence: Some(CanonicalAgentOwnerFenceV1::from(&view)),
        expected: ExpectedOwner {
            agent_id: "agent-0".into(),
            player_id: "owner".into(),
            public_key: key.clone(),
            world_id: "canonical-cli-fixture".into(),
            branch_id: "main".into(),
            reorg_epoch: 0,
        },
    };
    let input = ChatInput {
        agent_id: "agent-0",
        player_id: "owner",
        message: "goal",
        private_key_hex: &private,
        public_key_hex: None,
        intent_tick: None,
        intent_seq: None,
    };
    let hello = json!({"world_id":"canonical-cli-fixture"});
    validate_context(&context, &input, &key, 0, &hello).unwrap();
    context.signing_domain = "foreign".into();
    assert_eq!(
        validate_context(&context, &input, &key, 0, &hello),
        Err("owner signing context identity/domain mismatch".into())
    );
    context.signing_domain = VIEW_PATH.into();
    context.signing_bytes_hex.push('0');
    assert_eq!(
        validate_context(&context, &input, &key, 0, &hello),
        Err("owner signing context identity/domain mismatch".into())
    );
    context.signing_bytes_hex.pop();
    assert_eq!(
        validate_context(&context, &input, &key, 1, &hello),
        Err("owner signing context identity/domain mismatch".into())
    );
    assert_eq!(
        validate_context(&context, &input, "foreign", 0, &hello),
        Err("owner signing context identity/domain mismatch".into())
    );
    let version = ProjectionVersion {
        commit,
        projection_revision: "fixture".into(),
        visibility_scope: "agent:agent-0".into(),
    };
    validate_view(&context, &version, &view).unwrap();
    let mut stale = version.clone();
    stale.commit.position = 1;
    assert_eq!(
        validate_view(&context, &stale, &view),
        Err("owner response commit/authority fence mismatch".into())
    );
    let mut foreign = version.clone();
    foreign.commit.world.world_id = "foreign".into();
    assert_eq!(
        validate_view(&context, &foreign, &view),
        Err("owner response commit/authority fence mismatch".into())
    );
    let mut wrong = view.clone();
    wrong.player_id = "foreign".into();
    assert_eq!(
        validate_view(&context, &version, &wrong),
        Err("owner response commit/authority fence mismatch".into())
    );
    let mut wrong = view.clone();
    wrong.canonical_authority.agent_identity_generation += 1;
    assert_eq!(
        validate_view(&context, &version, &wrong),
        Err("owner response commit/authority fence mismatch".into())
    );
    let mut wrong = view.clone();
    wrong.current_intent_id = Some("replacement".into());
    assert_eq!(
        validate_view(&context, &version, &wrong),
        Err("owner response commit/authority fence mismatch".into())
    );
}

#[test]
fn partial_response_survives_timeout_without_losing_signed_frame() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (mut peer, _) = listener.accept().unwrap();
    let mut conn = ViewerConnection {
        reader: BufReader::new(client.try_clone().unwrap()),
        writer: BufWriter::new(client),
        hello_ack: Value::Null,
        pending_line: String::new(),
        endpoint: "fixture".into(),
    };
    peer.write_all(b"{\"type\":\"error\",\"message\":\"preserved")
        .unwrap();
    assert!(matches!(
        conn.read_response(Duration::from_millis(20)).unwrap(),
        ReadResponseOutcome::TimedOut
    ));
    peer.write_all(b"\"}\n").unwrap();
    let ReadResponseOutcome::Response(response) =
        conn.read_response(Duration::from_secs(1)).unwrap()
    else {
        panic!("missing frame")
    };
    assert_eq!(response.raw["message"], "preserved");
}

#[test]
fn canonical_outcomes_require_original_nonce_and_request_agent() {
    let private = hex::encode([73; 32]);
    let chat = build_signed_agent_chat_request(
        "agent-0",
        "owner",
        "goal",
        &private,
        None,
        Some(2),
        Some(3),
    )
    .unwrap();
    let nonce = chat.auth.as_ref().unwrap().nonce;
    let mut ack:oasis7_proto::viewer::AgentChatAck<u64>=serde_json::from_value(json!({"agent_id":"agent-0","accepted_at_tick":2,"message_len":4,"player_id":"owner","intent_tick":2,"intent_seq":3,"auth_nonce":nonce,"intent_id":"committed","accepted_event_seq":1,"status":"accepted"})).unwrap();
    assert!(correlated(&ack, &chat, nonce));
    ack.auth_nonce = Some(nonce - 1);
    assert!(!correlated(&ack, &chat, nonce));
    ack.auth_nonce = Some(nonce);
    ack.intent_seq = Some(4);
    assert!(!correlated(&ack, &chat, nonce));
    let mut error = oasis7_proto::viewer::AgentChatError {
        code: "invalid_scope".into(),
        message: "denied".into(),
        agent_id: Some("agent-0".into()),
    };
    assert!(matching_error(&error, &chat));
    error.agent_id = Some("foreign".into());
    assert!(!matching_error(&error, &chat));
    error.agent_id = None;
    assert!(!matching_error(&error, &chat));
}

#[cfg(unix)]
#[test]
fn pending_artifact_is_private_bounded_and_rejects_symlink_or_unknown_fields() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let (_, private, world, _) = world_fixture();
    let chat = build_signed_agent_chat_request(
        "agent-0",
        "owner",
        "private goal",
        &private,
        None,
        Some(2),
        Some(next_u64_id()),
    )
    .unwrap();
    let state = private_state_dir();
    let path = pending::save_at(&chat, &world, "fixture", &state).unwrap();
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let before = std::fs::read(&path).unwrap();
    pending::load(&path).unwrap();
    let link = path.parent().unwrap().join("link");
    symlink(&path, &link).unwrap();
    let symlink_err = pending::load(&link).err().unwrap();
    assert!(
        symlink_err.to_ascii_lowercase().contains("symbolic link"),
        "unexpected O_NOFOLLOW symlink error: {symlink_err}"
    );
    std::fs::remove_file(link).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        pending::load(&path).err(),
        Some("pending artifact must be an owned private bounded regular file".into())
    );
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let mut raw: Value = serde_json::from_slice(&before).unwrap();
    raw["request"]["private_key_hex"] = json!("accidental secret");
    std::fs::write(&path, serde_json::to_vec(&raw).unwrap()).unwrap();
    assert_eq!(
        pending::load(&path).err(),
        Some("pending artifact contains unknown or noncanonical fields".into())
    );
    std::fs::write(&path, b"\"ACCIDENTAL_PRIVATE_KEY_VALUE\"").unwrap();
    let error = pending::load(&path).err().unwrap();
    assert_eq!(
        error,
        "invalid pending artifact schema; expected saved canonical request"
    );
    assert!(!error.contains("ACCIDENTAL_PRIVATE_KEY_VALUE"));
    std::fs::write(&path, b"{} {}").unwrap();
    assert_eq!(
        pending::load(&path).err(),
        Some("invalid pending artifact JSON".into())
    );
    std::fs::write(&path, vec![b' '; 1024 * 1024 + 1]).unwrap();
    assert_eq!(
        pending::load(&path).err(),
        Some("pending artifact must be an owned private bounded regular file".into())
    );
    std::fs::write(&path, before).unwrap();
    pending::complete(&path).unwrap();
    std::fs::remove_dir_all(state).unwrap();
}

#[cfg(unix)]
#[test]
fn retry_rejects_changed_endpoint_or_foreign_world_before_transport() {
    let (_, private, world, _) = world_fixture();
    let mut chat = build_signed_agent_chat_request(
        "agent-0",
        "owner",
        "goal",
        &private,
        None,
        Some(2),
        Some(next_u64_id()),
    )
    .unwrap();
    chat.world_id = Some(world.world_id.clone());
    chat.reorg_epoch = Some(0);
    chat.authority_scope = Some("player_agent_chat".into());
    chat.canonical_authority = Some(oasis7_proto::viewer::CanonicalAgentChatAuthorityV1 {
        branch_id: "main".into(),
        agent_identity_generation: 1,
    });
    let proof = chat.auth.as_ref().unwrap();
    chat.auth =
        Some(sign_agent_chat_auth_proof(&chat, proof.nonce, &proof.public_key, &private).unwrap());
    let state = private_state_dir();
    let path = pending::save_at(&chat, &world, "original-endpoint", &state).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (mut peer, _) = listener.accept().unwrap();
    let mut conn = ViewerConnection {
        reader: BufReader::new(client.try_clone().unwrap()),
        writer: BufWriter::new(client),
        hello_ack: json!({"capabilities":["canonical_agent_chat_v1"],"world_id":world.world_id}),
        pending_line: String::new(),
        endpoint: "changed-endpoint".into(),
    };
    assert!(
        retry(&mut conn, Duration::from_millis(100), &path)
            .err()
            .unwrap()
            .contains("different Viewer endpoint")
    );
    conn.endpoint = "original-endpoint".into();
    conn.hello_ack["world_id"] = json!("foreign");
    assert!(
        retry(&mut conn, Duration::from_millis(100), &path)
            .err()
            .unwrap()
            .contains("foreign")
    );
    peer.set_read_timeout(Some(Duration::from_millis(20)))
        .unwrap();
    assert!(peer.read(&mut [0; 1]).is_err());
    assert!(path.exists());
    pending::complete(&path).unwrap();
    std::fs::remove_dir_all(state).unwrap();
}

#[test]
fn canonical_owner_key_still_rejects_malformed_and_foreign_keys() {
    let private = hex::encode([73; 32]);
    for (key, expected_reason) in [
        ("zz".to_string(), "owner public key must be valid hex"),
        ("00".repeat(31), "owner public key must be exactly 32 bytes"),
        ("00".repeat(33), "owner public key must be exactly 32 bytes"),
        (
            hex::encode([74; 32]),
            "owner public key does not match local private key",
        ),
    ] {
        assert_eq!(
            owner_public_key(&private, Some(&key)),
            Err(expected_reason.into()),
            "key={key}"
        );
    }
}

#[cfg(unix)]
#[test]
fn durable_state_selection_and_private_root_fail_closed() {
    use std::ffi::OsStr;
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        pending::state_base(
            Some(OsStr::new("/isolated/state")),
            Some(OsStr::new("/home/owner"))
        )
        .unwrap(),
        std::path::PathBuf::from("/isolated/state")
    );
    assert_eq!(
        pending::state_base(None, Some(OsStr::new("/home/owner"))).unwrap(),
        std::path::PathBuf::from("/home/owner/.local/state")
    );
    assert_eq!(
        pending::state_base(None, None),
        Err("durable pending state requires absolute XDG_STATE_HOME or HOME".into())
    );
    assert_eq!(
        pending::state_base(
            Some(OsStr::new("relative")),
            Some(OsStr::new("/home/owner"))
        ),
        Err("XDG_STATE_HOME must be absolute for durable pending state".into())
    );
    assert_eq!(
        pending::state_base(None, Some(OsStr::new("relative"))),
        Err("HOME must be absolute for durable pending state".into())
    );
    let state = private_state_dir();
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (_, private, world, _) = world_fixture();
    let chat = build_signed_agent_chat_request(
        "agent-0",
        "owner",
        "privategoal",
        &private,
        None,
        Some(2),
        Some(next_u64_id()),
    )
    .unwrap();
    let path = pending::save_at(&chat, &world, "fixture", &state).unwrap();
    assert!(path.starts_with(state.join("oasis7/canonical-chat")));
    assert_eq!(
        std::fs::metadata(&state).unwrap().permissions().mode() & 0o777,
        0o755
    );
    assert_eq!(
        std::fs::metadata(state.join("oasis7"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    let overwrite_err = pending::save_at(&chat, &world, "fixture", &state)
        .expect_err("exclusive original path must not overwrite");
    assert!(
        overwrite_err.contains("create private pending directory:"),
        "unexpected duplicate save_at error: {overwrite_err}"
    );
    pending::load(&path).unwrap();
    pending::complete(&path).unwrap();
    std::fs::set_permissions(state.join("oasis7"), std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        pending::save_at(&chat, &world, "fixture", &state),
        Err(
            "pending state requires owned safe directories; private application directories must be 0700"
                .into()
        ),
        "unsafe private app root must be rejected, not chmodded"
    );
    std::fs::remove_dir_all(state.join("oasis7")).unwrap();
    std::os::unix::fs::symlink("/tmp", state.join("oasis7")).unwrap();
    assert_eq!(
        pending::save_at(&chat, &world, "fixture", &state),
        Err("pending state ancestor must be a trusted non-symlink safe directory".into())
    );
    std::fs::remove_dir_all(state).unwrap();
}

#[cfg(unix)]
#[test]
fn durable_state_rejects_existing_ancestor_symlink_and_writable_parent() {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};
    let root = private_state_dir();
    let actual = root.join("actual");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&actual)
        .unwrap();
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(actual.join("state"))
        .unwrap();
    symlink(&actual, root.join("alias")).unwrap();
    let writable = root.join("writable");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&writable)
        .unwrap();
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(writable.join("state"))
        .unwrap();
    std::fs::set_permissions(&writable, std::fs::Permissions::from_mode(0o777)).unwrap();
    let (_, private, world, _) = world_fixture();
    let chat = build_signed_agent_chat_request(
        "agent-0",
        "owner",
        "fixturegoal",
        &private,
        None,
        Some(2),
        Some(next_u64_id()),
    )
    .unwrap();
    let linked = pending::save_at(&chat, &world, "fixture", &root.join("alias/state"));
    let unsafe_parent = pending::save_at(&chat, &world, "fixture", &writable.join("state"));
    for path in [&linked, &unsafe_parent].into_iter().flatten() {
        pending::complete(path).unwrap();
    }
    std::fs::remove_dir_all(root).unwrap();
    assert_eq!(
        linked,
        Err("pending state ancestor must be a trusted non-symlink safe directory".into()),
        "existing owned base must not bypass ancestor symlink rejection"
    );
    assert_eq!(
        unsafe_parent,
        Err("pending state ancestor must be a trusted non-symlink safe directory".into()),
        "existing owned base must not bypass writable ancestor rejection"
    );
}

#[cfg(unix)]
#[test]
fn timeout_recovery_and_finish_report_failures_retain_artifact_until_reported() {
    use std::net::Shutdown;
    use std::sync::mpsc;
    use std::thread;

    struct FailingWriter {
        flush_only: bool,
    }

    impl Write for FailingWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if self.flush_only {
                Ok(bytes.len())
            } else {
                Err(std::io::Error::other("simulated write failure"))
            }
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::Error::other("simulated flush failure"))
        }
    }

    let (world, private, identity, commit) = world_fixture();
    let view = agent_chat::owner_view(&world, "agent-0").unwrap().unwrap();
    let key = view.public_key.clone();
    let seq = next_u64_id();
    let mut chat = build_signed_agent_chat_request(
        "agent-0",
        "owner",
        "goal",
        &private,
        None,
        Some(2),
        Some(seq),
    )
    .unwrap();
    chat.world_id = Some(identity.world_id.clone());
    chat.reorg_epoch = Some(0);
    chat.authority_scope = Some("player_agent_chat".into());
    chat.canonical_authority = Some(oasis7_proto::viewer::CanonicalAgentChatAuthorityV1 {
        branch_id: "main".into(),
        agent_identity_generation: 1,
    });
    let nonce = chat.auth.as_ref().unwrap().nonce;
    chat.auth = Some(sign_agent_chat_auth_proof(&chat, nonce, &key, &private).unwrap());

    let state = private_state_dir();
    let path = pending::save_at(&chat, &identity, "mock-viewer", &state).unwrap();

    let make_conn = |world_id: &str| {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (peer, _) = listener.accept().unwrap();
        let conn = ViewerConnection {
            reader: BufReader::new(client.try_clone().unwrap()),
            writer: BufWriter::new(client),
            hello_ack: json!({
                "capabilities": ["canonical_agent_chat_v1"],
                "world_id": world_id,
            }),
            pending_line: String::new(),
            endpoint: "mock-viewer".into(),
        };
        (conn, peer)
    };

    let (mut timeout_conn, mut timeout_peer) = make_conn(&identity.world_id);
    let expected_chat = chat.clone();
    let (hold_tx, hold_rx) = mpsc::channel::<()>();
    let timeout_server = thread::spawn(move || {
        let mut reader = BufReader::new(timeout_peer.try_clone().unwrap());
        let mut line = String::new();
        assert!(reader.read_line(&mut line).unwrap() > 0);
        let req: ViewerRequest = serde_json::from_str(line.trim_end()).unwrap();
        assert_eq!(
            req,
            ViewerRequest::AgentChat {
                request: expected_chat,
            }
        );
        let pending_ack = json!({
            "type": "agent_chat_ack",
            "ack": {
                "agent_id": "agent-0",
                "accepted_at_tick": 2,
                "message_len": 4,
                "player_id": "owner",
                "intent_tick": 2,
                "intent_seq": seq,
                "auth_nonce": nonce,
                "status": "pending"
            }
        });
        writeln!(timeout_peer, "{pending_ack}").unwrap();
        timeout_peer.flush().unwrap();
        let _ = hold_rx.recv();
    });
    let timeout_err = match submit_original(
        &mut timeout_conn,
        Instant::now() + Duration::from_millis(120),
        chat.clone(),
        Vec::new(),
        &path,
    ) {
        Ok(_) => panic!("pending ACK must time out without committed receipt"),
        Err(err) => err,
    };
    let _ = hold_tx.send(());
    timeout_server.join().unwrap();
    assert!(
        timeout_err.contains("canonical chat outcome not committed before deadline")
            && timeout_err.contains(&path.display().to_string()),
        "{timeout_err}"
    );
    assert!(path.exists());
    assert_eq!(pending::load(&path).unwrap().request, chat);

    let (mut retry_conn, mut retry_peer) = make_conn(&identity.world_id);
    let expected_chat = chat.clone();
    let read_request = ReadWorldViewRequest {
        observation_nonce: None,
        formal_anchor: None,
        contract_version: 1,
        world: identity.clone(),
        scope_id: "agent:agent-0".into(),
        min_commit: Some(commit),
        fixed_commit: None,
        deadline_unix_ms: None,
    };
    let signing_bytes_hex =
        hex::encode(authority::signing_bytes(VIEW_PATH, &read_request).unwrap());
    let fence = CanonicalAgentOwnerFenceV1::from(&view);
    let world_id = identity.world_id.clone();
    let owner_key = key.clone();
    let retry_server = thread::spawn(move || {
        let mut reader = BufReader::new(retry_peer.try_clone().unwrap());
        let mut next_request = || -> ViewerRequest {
            let mut line = String::new();
            assert!(reader.read_line(&mut line).unwrap() > 0);
            serde_json::from_str(line.trim_end()).unwrap()
        };

        assert!(matches!(
            next_request(),
            ViewerRequest::AuthoritativeRecovery {
                command: AuthoritativeRecoveryCommand::ReconnectSync { .. }
            }
        ));
        let recovery_ack = json!({
            "type": "authoritative_recovery_ack",
            "ack": {
                "status": "catch_up_ready",
                "reorg_epoch": 0,
                "snapshot_height": 2,
                "snapshot_hash": "fixture",
                "log_cursor": 0,
                "player_id": "owner",
                "agent_id": "agent-0",
                "session_pubkey": owner_key,
                "acknowledged_at_tick": 2
            }
        });
        writeln!(retry_peer, "{recovery_ack}").unwrap();
        retry_peer.flush().unwrap();

        assert_eq!(next_request(), ViewerRequest::RequestSnapshot);
        let snapshot = json!({
            "type": "snapshot",
            "snapshot": {
                "time": 2,
                "config": {},
                "model": {}
            }
        });
        writeln!(retry_peer, "{snapshot}").unwrap();
        retry_peer.flush().unwrap();

        assert_eq!(
            next_request(),
            ViewerRequest::RequestCanonicalAgentOwnerReadContext {
                agent_id: "agent-0".into(),
            }
        );
        let owner_context = json!({
            "type": "canonical_agent_owner_read_context",
            "context": {
                "request": read_request,
                "fence": fence,
                "expected": {
                    "agent_id": "agent-0",
                    "player_id": "owner",
                    "public_key": owner_key,
                    "world_id": world_id,
                    "branch_id": "main",
                    "reorg_epoch": 0
                },
                "signing_domain": VIEW_PATH,
                "signing_bytes_hex": signing_bytes_hex
            }
        });
        writeln!(retry_peer, "{owner_context}").unwrap();
        retry_peer.flush().unwrap();

        assert_eq!(
            next_request(),
            ViewerRequest::AgentChat {
                request: expected_chat,
            }
        );
        let committed_ack = json!({
            "type": "agent_chat_ack",
            "ack": {
                "agent_id": "agent-0",
                "accepted_at_tick": 2,
                "message_len": 4,
                "player_id": "owner",
                "intent_tick": 2,
                "intent_seq": seq,
                "auth_nonce": nonce,
                "intent_id": "committed-intent",
                "accepted_event_seq": 1,
                "status": "accepted"
            }
        });
        writeln!(retry_peer, "{committed_ack}").unwrap();
        retry_peer.flush().unwrap();
    });

    let outcome = match retry(&mut retry_conn, Duration::from_secs(2), &path) {
        Ok(outcome) => outcome,
        Err(err) => panic!("shipped retry failed: {err}"),
    };
    retry_server.join().unwrap();
    assert!(
        path.exists(),
        "ACK alone must retain pending artifact until finish_report succeeds"
    );

    let clone_outcome = |src: &ChatOutcome| ChatOutcome {
        responses: src
            .responses
            .iter()
            .map(|item| CollectedResponse {
                response: item.response.clone(),
                raw: item.raw.clone(),
            })
            .collect(),
        artifact: src.artifact.clone(),
    };

    retry_conn
        .writer
        .get_ref()
        .shutdown(Shutdown::Both)
        .unwrap();
    let snap_err = finish_report(
        &mut retry_conn,
        clone_outcome(&outcome),
        true,
        Duration::from_secs(1),
        &mut Vec::new(),
    )
    .unwrap_err();
    assert!(
        snap_err.contains("canonical chat committed;")
            && snap_err.contains(&path.display().to_string()),
        "{snap_err}"
    );
    assert!(path.exists());

    let write_err = finish_report(
        &mut retry_conn,
        clone_outcome(&outcome),
        false,
        Duration::from_secs(1),
        &mut FailingWriter { flush_only: false },
    )
    .unwrap_err();
    assert!(
        write_err.contains("canonical chat committed; write output failed:")
            && write_err.contains(&path.display().to_string()),
        "{write_err}"
    );
    assert!(path.exists());

    let flush_err = finish_report(
        &mut retry_conn,
        clone_outcome(&outcome),
        false,
        Duration::from_secs(1),
        &mut FailingWriter { flush_only: true },
    )
    .unwrap_err();
    assert!(
        flush_err.contains("canonical chat committed; flush output failed:")
            && flush_err.contains(&path.display().to_string()),
        "{flush_err}"
    );
    assert!(path.exists());
    assert_eq!(pending::load(&path).unwrap().request, chat);

    let mut rendered = Vec::new();
    finish_report(
        &mut retry_conn,
        outcome,
        false,
        Duration::from_secs(1),
        &mut rendered,
    )
    .unwrap();
    assert!(!path.exists());
    let report: Value = serde_json::from_slice(&rendered).unwrap();
    assert_eq!(report["hello_ack"]["world_id"], identity.world_id);
    std::fs::remove_dir_all(state).unwrap();
}
