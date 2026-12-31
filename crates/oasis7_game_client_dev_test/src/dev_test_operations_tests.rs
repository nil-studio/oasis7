use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};
fn fixture(limit: u64) -> (Config, Scope) {
    let mut entropy = [0; 16];
    getrandom::fill(&mut entropy).unwrap();
    // keep(raw_temp_dir): tests own and remove a canonical private Unix socket directory.
    let root = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("dev-test-op-{}", hex::encode(entropy)));
    std::fs::create_dir(&root).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let config = Config {
        profile: crate::dev_test_service::PROFILE.into(),
        socket: root.join("socket"),
        usage_directory: root,
        grant_id: "stable".into(),
        max_request_bytes: 4096,
        timeout_ms: 100,
        max_calls: limit,
        credentials: vec![],
    };
    let scope = Scope {
        account_ref: "a".into(),
        environment: "e".into(),
        world: "w".into(),
        genesis_digest: "g".into(),
        agent: "agent".into(),
        resource: "r".into(),
        executor: "executor-key".into(),
        fence_digest: "fence".into(),
    };
    (config, scope)
}
fn context() -> Call {
    Call {
        request_id: "context-1".into(),
        arguments: Arguments::Context,
    }
}
fn ledger(config: &Config) -> std::path::PathBuf {
    config
        .usage_directory
        .join(format!("{}.json", usage_key(&config.grant_id, "caller")))
}
#[test]
fn migration_replay_conflict_and_lookup_share_exact_persistent_budget() {
    let (config, scope) = fixture(6);
    std::fs::write(ledger(&config), b"2").unwrap();
    std::fs::set_permissions(ledger(&config), std::fs::Permissions::from_mode(0o600)).unwrap();
    let (first, fresh) = admit(&config, "caller", &scope, &context()).unwrap();
    assert!(fresh);
    let mut restarted = config.clone();
    restarted.socket = config.usage_directory.join("new-socket");
    let (again, fresh) = admit(&restarted, "caller", &scope, &context()).unwrap();
    assert!(!fresh);
    assert_eq!(first.native_context, again.native_context);
    let changed = Call {
        request_id: "context-1".into(),
        arguments: Arguments::Move {
            context_request_id: "context-1".into(),
            to: [1, 0, 0],
        },
    };
    assert_eq!(
        admit(&config, "caller", &scope, &changed).unwrap_err(),
        "request_body_conflict"
    );
    let lookup = Call {
        request_id: "lookup-1".into(),
        arguments: Arguments::Lookup {
            original_request_id: "context-1".into(),
        },
    };
    assert_eq!(
        admit(&config, "caller", &scope, &lookup)
            .unwrap()
            .0
            .native_context,
        first.native_context
    );
    admit_read(&config, "caller").unwrap();
    assert_eq!(
        admit(&config, "caller", &scope, &context()).unwrap_err(),
        "call_limit_exhausted"
    );
    let stored: serde_json::Value =
        serde_json::from_slice(&std::fs::read(ledger(&config)).unwrap()).unwrap();
    assert_eq!(stored["used"], 6);
    assert_eq!(stored["operations"].as_object().unwrap().len(), 2);
    std::fs::remove_dir_all(config.usage_directory).unwrap();
}
#[test]
fn admission_is_durable_before_send_and_failure_cannot_publish_association() {
    let (config, scope) = fixture(8);
    admit_read(&config, "caller").unwrap();
    let before = std::fs::read(ledger(&config)).unwrap();
    let temp = config
        .usage_directory
        .join(format!("{}.pending", usage_key(&config.grant_id, "caller")));
    symlink(ledger(&config), &temp).unwrap();
    assert_eq!(
        admit(&config, "caller", &scope, &context()).unwrap_err(),
        "usage_write_failed"
    );
    assert_eq!(std::fs::read(ledger(&config)).unwrap(), before);
    std::fs::remove_file(temp).unwrap();
    let (original, fresh) = admit(&config, "caller", &scope, &context()).unwrap();
    assert!(fresh);
    let stored: serde_json::Value =
        serde_json::from_slice(&std::fs::read(ledger(&config)).unwrap()).unwrap();
    assert_eq!(stored["used"], 2);
    assert_eq!(
        stored["operations"]["context-1"]["native_context"],
        original.native_context
    );
    std::fs::remove_file(ledger(&config)).unwrap();
    assert_eq!(
        admit(&config, "caller", &scope, &context()).unwrap_err(),
        "usage_record_missing_unknown"
    );
    std::fs::remove_dir_all(config.usage_directory).unwrap();
}
#[test]
fn duplicate_concurrency_and_foreign_context_never_allocate_a_second_action() {
    let (config, scope) = fixture(16);
    let a = config.clone();
    let b = scope.clone();
    let worker = std::thread::spawn(move || admit(&a, "caller", &b, &context()).unwrap().1);
    let fresh = admit(&config, "caller", &scope, &context()).unwrap().1;
    assert_ne!(fresh, worker.join().unwrap());
    let mut other = scope.clone();
    other.account_ref = "b".into();
    let lookup = Call {
        request_id: "bad-read".into(),
        arguments: Arguments::Lookup {
            original_request_id: "context-1".into(),
        },
    };
    assert_eq!(
        admit(&config, "caller", &other, &lookup).unwrap_err(),
        "original_scope_denied"
    );
    let movement = Call {
        request_id: "move-1".into(),
        arguments: Arguments::Move {
            context_request_id: "context-1".into(),
            to: [1, 0, 0],
        },
    };
    assert_eq!(
        admit(&config, "caller", &scope, &movement).unwrap_err(),
        "original_context_unverified"
    );
    // Journal fixture: production only observes identities verified by the SDK authority.
    let control: oasis7_agent_api::game::GameTaskControlV1 = serde_json::from_value(serde_json::json!({"schema_revision":1,"task_id":"task","world_id":"world","genesis_digest":"genesis","branch_id":"main","reorg_epoch":"0","agent_id":"a","owner_binding":"owner","owner_generation":"1","owner_public_key":"07".repeat(32),"task_revision":"3","task_status":"active","latest_goal_revision":"1","active_goal_revision":"1","active_goal_reference":{"goal_revision":"1","goal_ref":"cd".repeat(32),"prepare_operation_id":"goal","publish_operation_id":"publish","activation_committed_height":"2"},"executor_epoch":"1","executor_id":"executor","executor_binding":{"executor_id":"executor","executor_public_key":"07".repeat(32),"delegation_generation":"1","executor_epoch":"1"},"created_operation_id":"create"})).unwrap();
    let identity = serde_json::json!({"schema_revision":1,"fence":oasis7_agent_api::game::GameTaskFenceV1::from_control(&control),"agent_session_id":"session","agent_turn_id":"turn","decision_request_id":"request","retry_seq":1,"transport_attempt":1,"request_commitment":format!("blake3:{}","11".repeat(32)),"context_commitment":format!("blake3:{}","22".repeat(32)),"provider_invocation_commitment":format!("blake3:{}","33".repeat(32)),"valid_until_tick":"16"});
    observe(
        &config,
        "caller",
        &context(),
        serde_json::json!({"context":identity}),
    )
    .unwrap();
    let (action, _) = admit(&config, "caller", &scope, &movement).unwrap();
    let lookup_move = Call {
        request_id: "lookup-move".into(),
        arguments: Arguments::Lookup {
            original_request_id: "move-1".into(),
        },
    };
    let resolved = admit(&config, "caller", &scope, &lookup_move).unwrap().0;
    assert_eq!(resolved.native_action, Some([1, 0, 0]));
    assert_eq!(
        action.native_context,
        admit(&config, "caller", &scope, &context())
            .unwrap()
            .0
            .native_context
    );
    let competing = Call {
        request_id: "move-2".into(),
        arguments: movement.arguments,
    };
    assert_eq!(
        admit(&config, "caller", &scope, &competing).unwrap_err(),
        "context_action_already_reserved"
    );
    let stored: serde_json::Value =
        serde_json::from_slice(&std::fs::read(ledger(&config)).unwrap()).unwrap();
    assert_eq!(stored["used"], 5);
    std::fs::remove_dir_all(config.usage_directory).unwrap();
}
#[test]
fn authorized_context_preserves_full_verified_goal_and_source_binding() {
    use oasis7_agent_api::game::GameTaskFenceV1;
    use oasis7_client_api::world_service::task_context::GoalExecutionSnapshotV1;
    let snapshot: GoalExecutionSnapshotV1 = serde_json::from_slice(include_bytes!(
        "../../oasis7_game_client/testdata/task-context/native-snapshot.json"
    ))
    .unwrap();
    let fence = GameTaskFenceV1::from_control(&snapshot.control);
    let actual = verified_active_goal(&fence, &snapshot).unwrap();
    assert_eq!(
        actual["content"],
        serde_json::to_value(&snapshot.active_goal.owner_proof.request.content).unwrap()
    );
    assert!(actual["content"]["goal_text"].as_str().unwrap().len() > 1000);
    assert_eq!(
        actual["content"]["soft_constraints"],
        serde_json::json!(["actual full constraint"])
    );
    assert_eq!(
        actual["source"]["task_fence"],
        serde_json::to_value(&fence).unwrap()
    );
    assert_eq!(
        actual["source"]["active_goal_reference"],
        serde_json::to_value(&fence.active_goal_reference).unwrap()
    );
    assert_eq!(
        actual["source"]["activation_commit"],
        serde_json::to_value(&snapshot.activation_commit).unwrap()
    );
    let mut other = fence.clone();
    other.agent_id = "other-account-agent".into();
    assert_eq!(
        verified_active_goal(&other, &snapshot),
        Err(Failure::Conflict)
    );
    let mut corrupted = snapshot.clone();
    corrupted
        .active_goal
        .owner_proof
        .request
        .content
        .goal_text
        .push_str("tampered");
    assert_eq!(
        verified_active_goal(&fence, &corrupted),
        Err(Failure::Unavailable)
    );
    let mut missing = serde_json::to_value(snapshot).unwrap();
    missing["active_goal"]
        .as_object_mut()
        .unwrap()
        .remove("owner_proof");
    assert!(serde_json::from_value::<GoalExecutionSnapshotV1>(missing).is_err());
    let (config, scope) = fixture(4);
    admit(&config, "caller", &scope, &context()).unwrap();
    observe(
        &config,
        "caller",
        &context(),
        serde_json::json!({"active_goal":actual,"status":"verified_goal_reply"}),
    )
    .unwrap();
    let stored: serde_json::Value =
        serde_json::from_slice(&std::fs::read(ledger(&config)).unwrap()).unwrap();
    assert!(
        stored["operations"]["context-1"]["last_observation"]
            .get("active_goal")
            .is_none()
    );
    assert_eq!(
        stored["operations"]["context-1"]["last_observation"]["status"],
        "verified_goal_reply"
    );
    std::fs::remove_dir_all(config.usage_directory).unwrap();
}
#[test]
fn restored_history_is_lookup_only_and_each_request_uses_new_grant_budget() {
    let (old, scope) = fixture(8);
    let original = admit(&old, "caller", &scope, &context()).unwrap().0;
    admit_read(&old, "caller").unwrap();
    let (mut current, _) = fixture(3);
    current.grant_id = "explicit-new-recovery-grant".into();
    let lookup = Call {
        request_id: "new-lookup".into(),
        arguments: Arguments::Lookup {
            original_request_id: "context-1".into(),
        },
    };
    let (recovered, fresh) = admit_resolving(&current, "caller", &scope, &lookup, |reference| {
        assert_eq!(reference, "context-1");
        Ok(Some(original.clone()))
    })
    .unwrap();
    assert!(fresh);
    assert_eq!(
        serde_json::to_value(&recovered).unwrap()["historical_lookup_only"],
        true
    );
    assert_eq!(recovered.native_context, original.native_context);
    assert!(matches!(recovered.arguments, Arguments::Lookup { .. }));
    let verified = serde_json::json!({"usable_context":true,"operation":{"outcome":{"status":"committed"}},"context":{"identity":"verified"},"active_goal":{"content":{"goal_text":"full read-only goal"}}});
    let reply = context_reply(&recovered, verified.clone());
    assert_eq!(reply["lookup_only"], true);
    assert_eq!(reply["usable_for_write"], false);
    assert_eq!(reply["usable_context"], false);
    assert_eq!(reply["operation"], verified["operation"]);
    assert_eq!(reply["context"], verified["context"]);
    assert_eq!(reply["active_goal"], verified["active_goal"]);
    let legacy: Original = serde_json::from_value({
        let mut v = serde_json::to_value(&recovered).unwrap();
        v.as_object_mut().unwrap().remove("historical_lookup_only");
        v
    })
    .unwrap();
    assert_eq!(context_reply(&legacy, verified)["lookup_only"], true);

    // Journal-only fixture: execution separately verifies the native identity.
    let template: serde_json::Value = serde_json::from_slice(include_bytes!(
        "../../oasis7_game_client/testdata/task-context/native-snapshot.json"
    ))
    .unwrap();
    let identity = serde_json::json!({
        "schema_revision":2,"authority_mode":"native_executor_v1",
        "native_authorization_root":template["native_authority"]["native_authorization_root"],
        "fence":template["native_authority"]["fence"],
        "agent_session_id":"session","agent_turn_id":"turn","decision_request_id":"request",
        "retry_seq":1,"transport_attempt":1,"request_commitment":format!("blake3:{}","11".repeat(32)),
        "context_commitment":format!("blake3:{}","22".repeat(32)),"provider_invocation_commitment":format!("blake3:{}","33".repeat(32)),"valid_until_tick":"16"
    });
    observe(
        &current,
        "caller",
        &lookup,
        serde_json::json!({"context":identity}),
    )
    .unwrap();
    let observed: serde_json::Value =
        serde_json::from_slice(&std::fs::read(ledger(&current)).unwrap()).unwrap();
    assert!(observed["operations"].get("context-1").is_none());
    assert_eq!(
        observed["operations"]["new-lookup"]["native_context_identity"],
        identity
    );
    let (_, fresh) = admit_resolving(&current, "caller", &scope, &lookup, |_| {
        panic!("local replay must not reread history")
    })
    .unwrap();
    assert!(!fresh);
    for reference in ["context-1", "new-lookup"] {
        let movement = Call {
            request_id: format!("move-{reference}"),
            arguments: Arguments::Move {
                context_request_id: reference.into(),
                to: [1, 0, 0],
            },
        };
        assert!(
            admit_resolving(&current, "caller", &scope, &movement, |_| panic!(
                "Move cannot resolve history"
            ))
            .is_err()
        );
    }
    let mut other = scope.clone();
    other.account_ref = "different-account".into();
    let mut foreign = lookup.clone();
    foreign.request_id = "foreign-lookup".into();
    assert_eq!(
        admit_resolving(&current, "caller", &other, &foreign, |_| Ok(Some(
            original.clone()
        )))
        .unwrap_err(),
        "original_scope_denied"
    );
    let mut final_lookup = lookup.clone();
    final_lookup.request_id = "last-lookup".into();
    admit_resolving(&current, "caller", &scope, &final_lookup, |_| {
        Ok(Some(original.clone()))
    })
    .unwrap();
    assert_eq!(
        admit_resolving(&current, "caller", &scope, &lookup, |_| panic!(
            "quota must reject before history"
        ))
        .unwrap_err(),
        "call_limit_exhausted"
    );
    let stored: serde_json::Value =
        serde_json::from_slice(&std::fs::read(ledger(&current)).unwrap()).unwrap();
    assert_eq!(stored["used"], 3);
    assert!(stored["operations"].get("context-1").is_none());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&std::fs::read(ledger(&old)).unwrap()).unwrap()
            ["used"],
        2
    );
    std::fs::remove_dir_all(old.usage_directory).unwrap();
    std::fs::remove_dir_all(current.usage_directory).unwrap();
}

#[path = "dev_test_operations_poll_recovery_tests.rs"]
mod poll_recovery_tests;
