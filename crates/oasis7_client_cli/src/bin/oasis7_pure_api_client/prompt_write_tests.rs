use super::*;
use oasis7_proto::viewer::PromptControlAck;
use std::net::{TcpListener, TcpStream};
use std::thread;

const AGENT: &str = "prompt-agent";
const PLAYER: &str = "prompt-player";
const EPOCH: &str = "authority-A";
const TIMEOUT: Duration = Duration::from_secs(3);

fn hello(supported: bool, epoch: &str) -> ViewerResponse {
    ViewerResponse::HelloAck {
        server: "oasis7".into(),
        version: VIEWER_PROTOCOL_VERSION,
        min_version: 1,
        max_version: VIEWER_PROTOCOL_VERSION,
        capabilities: supported
            .then(|| PROMPT_CONTROL_RESULT_CAPABILITY.into())
            .into_iter()
            .collect(),
        world_id: "world-A".into(),
        control_profile: ViewerControlProfile::Live,
        authority_epoch: supported.then(|| epoch.into()),
    }
}

fn registration_file(private_key: &str) -> std::path::PathBuf {
    let receipt = ViewerResponse::AuthoritativeRecoveryAck {
        ack: AuthoritativeRecoveryAck {
            status: AuthoritativeRecoveryStatus::SessionRegistered,
            reorg_epoch: 1,
            snapshot_height: 2,
            snapshot_hash: "hash".into(),
            log_cursor: 3,
            stable_batch_id: None,
            player_id: Some(PLAYER.into()),
            agent_id: Some(AGENT.into()),
            session_pubkey: Some(derive_public_key_hex(private_key).unwrap()),
            replaced_by_pubkey: None,
            session_epoch: Some(7),
            binding_epoch: Some(9),
            message: Some("session_registered".into()),
            revoke_reason: None,
            revoked_by: None,
            rollback_receipt: None,
            acknowledged_at_tick: 4,
        },
    };
    let raw = serde_json::to_value(&receipt).unwrap();
    let item = CollectedResponse {
        response: receipt,
        raw,
    };
    let envelope = command_output(&serde_json::to_value(hello(true, EPOCH)).unwrap(), &[item]);
    let path =
        std::env::temp_dir().join(format!("oasis7-prompt-registration-{}.json", next_u64_id()));
    std::fs::write(&path, serde_json::to_vec(&envelope).unwrap()).unwrap();
    path
}

fn request(reader: &mut BufReader<TcpStream>) -> Option<ViewerRequest> {
    let mut line = String::new();
    (reader.read_line(&mut line).unwrap() != 0).then(|| serde_json::from_str(&line).unwrap())
}

#[test]
fn prompt_commands_use_negotiated_receipts_and_refuse_unmatched_or_stale_authority() {
    const MISMATCH: Option<&str> = Some("mismatched enhanced Prompt Control receipt");
    for (mode, expected_error) in [
        ("apply", None),
        ("hosted", None),
        ("rollback", None),
        ("uncorrelated", MISMATCH),
        ("wrong-nonce", MISMATCH),
        ("preview-hosted", None),
        ("preview-unsupported", Some("did not negotiate")),
        (
            "preview-restarted",
            Some("from another World or Prompt authority"),
        ),
        (
            "preview-missing-registration",
            Some("--session-receipt-file"),
        ),
        ("preview-missing-id", Some("--request-id")),
        ("preview-missing-version", Some("--expected-version")),
        ("preview-legacy", MISMATCH),
        ("preview-write", MISMATCH),
        ("preview-mutated", MISMATCH),
        ("preview-applied", MISMATCH),
        ("preview-missing-scope", MISMATCH),
        ("preview-wrong-nonce", MISMATCH),
        ("preview-missing-nonce", MISMATCH),
        ("preview-other-agent", MISMATCH),
        ("preview-other-epoch", MISMATCH),
        ("unsupported", Some("did not negotiate")),
        ("restarted", Some("from another World or Prompt authority")),
        ("preview", None),
    ] {
        let preview = mode.starts_with("preview");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut writer, _) = listener.accept().unwrap();
            writer.set_read_timeout(Some(TIMEOUT)).unwrap();
            let mut reader = BufReader::new(writer.try_clone().unwrap());
            let Some(ViewerRequest::HelloV2 { capabilities, .. }) = request(&mut reader) else {
                panic!("expected CLI HelloV2");
            };
            assert!(
                capabilities
                    .iter()
                    .any(|cap| cap == PROMPT_CONTROL_RESULT_CAPABILITY)
            );
            let supported = !mode.ends_with("unsupported");
            let epoch = if mode.ends_with("restarted") {
                "authority-B"
            } else {
                EPOCH
            };
            writeln!(
                writer,
                "{}",
                serde_json::to_string(&hello(supported, epoch)).unwrap()
            )
            .unwrap();
            if !supported
                || epoch != EPOCH
                || matches!(
                    mode,
                    "preview-missing-registration"
                        | "preview-missing-id"
                        | "preview-missing-version"
                )
            {
                assert!(
                    request(&mut reader).is_none(),
                    "refused command must send no prompt request"
                );
                return;
            }
            let Some(ViewerRequest::PromptControl { command }) = request(&mut reader) else {
                panic!("expected signed prompt request");
            };
            assert_eq!(
                matches!(&*command, PromptControlCommand::Preview { .. }),
                preview
            );
            let mut ack = PromptControlAck::default_legacy();
            ack.agent_id = AGENT.into();
            let nonce = match *command {
                PromptControlCommand::Apply { request }
                | PromptControlCommand::Preview { request } => {
                    let intent = if preview {
                        PromptControlAuthIntent::Preview
                    } else {
                        PromptControlAuthIntent::Apply
                    };
                    verify_prompt_control_apply_auth_proof(
                        intent,
                        &request,
                        request.auth.as_ref().unwrap(),
                    )
                    .unwrap();
                    assert_eq!(
                        request.short_term_goal_override,
                        Some(Some("specific goal".into()))
                    );
                    assert_eq!(request.request_id.as_deref(), Some("prompt-original"));
                    assert_eq!(request.expected_authority_epoch.as_deref(), Some(EPOCH));
                    assert_eq!(request.session_epoch, Some(7));
                    assert_eq!(request.binding_epoch, Some(9));
                    assert_eq!(request.expected_version, Some(11));
                    assert_eq!(request.updated_by.as_deref(), Some(PLAYER));
                    if mode.ends_with("hosted") {
                        let grant = request.strong_auth_grant.as_ref().expect("issued grant");
                        let issuer_public = derive_public_key_hex(&"31".repeat(32)).unwrap();
                        verify_hosted_prompt_control_apply_strong_auth_grant(
                            intent,
                            &request,
                            grant,
                            &issuer_public,
                            150,
                        )
                        .unwrap();
                    } else {
                        assert!(request.strong_auth_grant.is_none());
                    }
                    request.auth.unwrap().nonce
                }
                PromptControlCommand::Rollback { request } => {
                    assert_eq!(mode, "rollback");
                    verify_prompt_control_rollback_auth_proof(
                        &request,
                        request.auth.as_ref().unwrap(),
                    )
                    .unwrap();
                    assert_eq!(request.expected_authority_epoch.as_deref(), Some(EPOCH));
                    assert_eq!(request.to_version, 4);
                    ack.operation = PromptControlOperation::Rollback;
                    ack.rolled_back_to_version = Some(4);
                    request.auth.unwrap().nonce
                }
            };
            if preview {
                ack.preview = true;
                ack.mutation_count = Some(0);
                ack.applied_scope = Some(PromptControlApplicationScope::None);
                ack.persistence_scope = Some(PromptControlApplicationScope::None);
                ack.sync_scope = Some(PromptControlApplicationScope::None);
            }
            if mode != "preview-legacy" {
                ack.request_id = Some(
                    if mode == "uncorrelated" {
                        "another-request"
                    } else {
                        "prompt-original"
                    }
                    .into(),
                );
                ack.authority_epoch = Some(EPOCH.into());
                ack.session_epoch = Some(7);
                ack.binding_epoch = Some(9);
                ack.expected_version = Some(11);
                ack.player_id = Some(PLAYER.into());
                ack.status = Some(if preview {
                    PromptControlResultStatus::Accepted
                } else {
                    PromptControlResultStatus::Applied
                });
            }
            match mode {
                "preview-write" => ack.preview = false,
                "preview-mutated" => ack.mutation_count = Some(1),
                "preview-applied" => ack.status = Some(PromptControlResultStatus::Applied),
                "preview-missing-scope" => ack.persistence_scope = None,
                "preview-other-agent" => ack.agent_id = "someone-else".into(),
                "preview-other-epoch" => ack.binding_epoch = Some(10),
                _ => {}
            }
            let mut response =
                serde_json::to_value(ViewerResponse::PromptControlAck { ack }).unwrap();
            if mode != "preview-missing-nonce" {
                response["request_auth_nonce"] =
                    json!(nonce ^ u64::from(mode.ends_with("wrong-nonce")));
            }
            writeln!(writer, "{response}").unwrap();
        });

        let private_key = "2a".repeat(32);
        let path = registration_file(&private_key);
        let subcommand = match mode {
            _ if preview => "prompt-preview",
            "rollback" => "prompt-rollback",
            _ => "prompt-apply",
        };
        let mut args: Vec<String> = [
            "--addr",
            &addr.to_string(),
            subcommand,
            "--agent-id",
            AGENT,
            "--player-id",
            PLAYER,
            "--private-key-hex",
            &private_key,
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        if mode != "preview-missing-id" {
            args.extend(["--request-id", "prompt-original"].map(str::to_owned));
        }
        if mode != "preview-missing-version" {
            args.extend(["--expected-version", "11"].map(str::to_owned));
        }
        if mode != "preview-missing-registration" {
            args.extend(["--session-receipt-file", path.to_str().unwrap()].map(str::to_owned));
        }
        let patch = if mode == "rollback" {
            ["--to-version", "4"]
        } else {
            ["--short-term-goal", "specific goal"]
        };
        args.extend(patch.map(str::to_owned));
        let grant_path = mode.ends_with("hosted").then(|| {
            let grant_path = path.with_extension("grant.json");
            let issuer_private = "31".repeat(32);
            let issuer_public = derive_public_key_hex(&issuer_private).unwrap();
            let player_public = derive_public_key_hex(&private_key).unwrap();
            let grant = sign_hosted_prompt_control_strong_auth_grant(
                if preview {
                    "prompt_control_preview"
                } else {
                    "prompt_control_apply"
                },
                PLAYER,
                &player_public,
                AGENT,
                100,
                200,
                &issuer_public,
                &issuer_private,
            )
            .unwrap();
            std::fs::write(&grant_path, serde_json::to_vec(&grant).unwrap()).unwrap();
            args.extend([
                "--strong-auth-grant-file".into(),
                grant_path.to_str().unwrap().into(),
            ]);
            grant_path
        });
        let result = execute(parse_cli(&mut ArgCursor { args, pos: 0 }).unwrap());
        std::fs::remove_file(path).unwrap();
        if let Some(grant_path) = grant_path {
            std::fs::remove_file(grant_path).unwrap();
        }
        server.join().unwrap();
        if let Some(error) = expected_error {
            assert!(result.unwrap_err().contains(error), "{mode}");
        } else {
            result.unwrap();
        }
    }
}
