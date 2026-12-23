#![cfg_attr(not(feature = "test_tier_full"), allow(dead_code, unused_imports))]
use super::super::node_lifecycle::{
    actions, local_io as io,
    tests::{operation_fixture, operation_fixture_with_stop_signal},
};
use super::{
    executor,
    model::{Kind, Record, Request},
    planner,
    store::Store,
};
fn safe_blocker_class(blocker: Option<&str>) -> &'static str {
    let Some(blocker) = blocker else {
        return "none";
    };
    if blocker == "LOCAL_ADMISSION_REJECTED: receiver receipt absent after action" {
        return "receipt_absent_after_action";
    }
    if blocker.starts_with("LOCAL_ADMISSION_REJECTED: exact instance control unavailable:") {
        return "control_query_unavailable";
    }
    if blocker.starts_with("LOCAL_ADMISSION_REJECTED: another process retains") {
        return "owner_lock_unavailable";
    }
    if blocker.starts_with("LOCAL_ADMISSION_REJECTED: stale stop target") {
        return "stale_target";
    }
    for (prefix, class) in [
        (
            "control query request failed:",
            "control_query_write_failed",
        ),
        (
            "control query response failed: control read: kind=WouldBlock",
            "control_query_read_would_block",
        ),
        (
            "control query response failed: control read: kind=TimedOut",
            "control_query_read_timed_out",
        ),
        (
            "control query response failed:",
            "control_query_response_failed",
        ),
        (
            "native action admission writer busy",
            "admission_writer_busy",
        ),
        ("stop target instance missing", "target_missing"),
        (
            "stop target changed before locked admission",
            "target_changed_under_lock",
        ),
        (
            "stop action identity reused with a different target",
            "action_target_conflict",
        ),
        (
            "local action identity payload/instance conflict",
            "action_payload_conflict",
        ),
        (
            "control reply belongs to a different local instance",
            "control_instance_mismatch",
        ),
        (
            "stop receiver action not durably admitted",
            "native_receipt_not_durable",
        ),
    ] {
        if blocker
            .strip_prefix("LOCAL_ADMISSION_REJECTED: ")
            .is_some_and(|detail| detail.starts_with(prefix))
        {
            return class;
        }
    }
    if blocker.starts_with("LOCAL_ADMISSION_REJECTED:") {
        return "local_admission_rejected_other";
    }
    if blocker.starts_with("ORIGINAL_OUTCOME_UNKNOWN:") {
        return "original_outcome_unknown";
    }
    "other"
}

fn safe_stage(stage: &str) -> &'static str {
    match stage {
        "prepared" => "prepared",
        "draining" => "draining",
        "starting" => "starting",
        "stop_verified" => "stop_verified",
        "maintenance_stopped" => "maintenance_stopped",
        "local_process_stopped" => "local_process_stopped",
        _ => "other",
    }
}

#[test]
fn stop_failure_diagnostics_keep_phase_and_redact_untrusted_details() {
    assert_eq!(safe_stage("draining"), "draining");
    for (detail, expected) in [
        (
            "control query response failed: control read: kind=WouldBlock os_code=Some(11)",
            "control_query_read_would_block",
        ),
        (
            "control query response failed: control read: kind=TimedOut os_code=Some(60)",
            "control_query_read_timed_out",
        ),
        (
            "control query response failed: incomplete or oversized control message",
            "control_query_response_failed",
        ),
        (
            "native action admission writer busy",
            "admission_writer_busy",
        ),
        (
            "/private/sensitive/config.json: secret",
            "local_admission_rejected_other",
        ),
    ] {
        assert_eq!(
            safe_blocker_class(Some(&format!("LOCAL_ADMISSION_REJECTED: {detail}"))),
            expected
        );
    }
}

#[test]
fn operation_store_real_stop_readback_cas_identity_and_reserved_resources() {
    let (_fixture, config, receiver_cleanup, current) = operation_fixture_with_stop_signal();
    let binding = actions::binding(&config).unwrap();
    let root = binding.data_dir.join("management");
    let request = Request {
        api_version: "oasis7.local-operation/v1".into(),
        operation_id: "stop-one".into(),
        world_id: binding.world_id,
        chain_id: binding.chain_id,
        kind: Kind::Stop,
        config,
        expected_generation: current.generation,
        expected_config_digest: binding.config_digest,
        expected_instance: Some(current.clone()),
        managed_target: None,
        migration: None,
        authorization: None,
        package_upgrade: None,
    };
    let mut store = Store::open(&root).unwrap();
    assert_node_operations_err(&Store::open(&root), "Store::open(&root)");
    let record = store
        .admit(planner::plan(request.clone()).unwrap())
        .unwrap();
    let mut other = request.clone();
    other.operation_id = "stop-two".into();
    assert_node_operations_err(
        &store.admit(planner::plan(other).unwrap()),
        "store.admit(planner::plan(other).unwrap())",
    );
    assert_node_operations_err(
        &executor::resume(&mut store, "stop-one", 9),
        "executor::resume(&mut store, \"stop-one\", 9)",
    );
    let result = executor::resume(&mut store, "stop-one", record.revision).unwrap();
    let stop_succeeded = result.state == "succeeded";
    let phase = safe_stage(&result.stage);
    let blocker_class = safe_blocker_class(result.blocker.as_deref());
    let receiver_cleanup_ok = receiver_cleanup.finish(!stop_succeeded).is_ok();
    assert_eq!(
        result.state,
        "succeeded",
        "phase={phase} blocker_class={blocker_class} dispatched={} native_results={} receiver_cleanup={receiver_cleanup_ok}",
        result.dispatched,
        result.results.len(),
    );
    assert!(receiver_cleanup_ok, "test receiver cleanup failed");
    assert_eq!(result.results[0].target.incarnation, current.incarnation);
    drop(store);
    let mut reopened = Store::open(&root).unwrap();
    let duplicate = reopened
        .admit(planner::plan(request.clone()).unwrap())
        .unwrap();
    assert_eq!(duplicate.revision, result.revision);
    let repeated = executor::resume(&mut reopened, "stop-one", result.revision).unwrap();
    assert_eq!(repeated.results[0].action_id, result.results[0].action_id);
    let mut changed = duplicate.clone();
    changed.request.kind = Kind::Restart;
    changed.request_digest = io::digest(&changed.request).unwrap();
    assert_node_operations_err(&reopened.admit(changed), "reopened.admit(changed)");
}
#[cfg(feature = "test_tier_full")]
#[test]
fn operation_cancel_before_or_without_native_admission_keeps_process_running() {
    let (_fixture, config, handle, current) = operation_fixture();
    let binding = actions::binding(&config).unwrap();
    let root = binding.data_dir.join("management");
    let mut store = Store::open(&root).unwrap();

    for (operation_id, mark_dispatched) in [("cancel-before", false), ("cancel-no-admission", true)]
    {
        let request = Request {
            api_version: "oasis7.local-operation/v1".into(),
            operation_id: operation_id.into(),
            world_id: binding.world_id.clone(),
            chain_id: binding.chain_id.clone(),
            kind: Kind::Stop,
            config: config.clone(),
            expected_generation: current.generation,
            expected_config_digest: binding.config_digest.clone(),
            expected_instance: Some(current.clone()),
            managed_target: None,
            migration: None,
            authorization: None,
            package_upgrade: None,
        };
        let mut record = store.admit(planner::plan(request).unwrap()).unwrap();
        if mark_dispatched {
            record.dispatched = true;
            let rev = record.revision;
            record = store.cas(record, rev).unwrap();
        }
        let cancelled = executor::cancel(&mut store, operation_id, record.revision).unwrap();
        assert_eq!(cancelled.state, "cancelled");
        if mark_dispatched {
            assert_eq!(cancelled.stage, "no_native_admission_verified");
        } else {
            assert!(cancelled.results.is_empty());
        }
        assert_eq!(
            actions::inspect(&binding.data_dir).unwrap()["instance"]["state"],
            "running"
        );
    }

    actions::stop(&binding.data_dir, "cleanup-after-cancel", &current, 2000).unwrap();
    handle.join().unwrap().unwrap();
}

#[cfg(feature = "test_tier_full")]
#[test]
fn operation_cli_tail_help_and_strict_options() {
    assert!(super::run(["plan", "--help"].into_iter()).is_ok());
    assert_node_operations_err(
        &super::run(["resume", "--store", "--id", "x"].into_iter()),
        "super::run([\"resume\", \"--store\", \"--id\", \"x\"].into_iter())",
    );
    assert_node_operations_err(
        &super::run(["validator-replace"].into_iter()),
        "super::run([\"validator-replace\"].into_iter())",
    );
}

#[cfg(feature = "test_tier_full")]
#[test]
fn operation_store_opens_pre_result_v1_records_without_rewriting_their_identity() {
    let (_fixture, config, handle, current) = operation_fixture();
    let binding = actions::binding(&config).unwrap();
    let root = binding.data_dir.join("management-legacy-result");
    let request = Request {
        api_version: "oasis7.local-operation/v1".into(),
        operation_id: "legacy-result-compat".into(),
        world_id: binding.world_id,
        chain_id: binding.chain_id,
        kind: Kind::Stop,
        config: config.clone(),
        expected_generation: current.generation,
        expected_config_digest: binding.config_digest,
        expected_instance: Some(current.clone()),
        managed_target: None,
        migration: None,
        authorization: None,
        package_upgrade: None,
    };
    let record = planner::plan(request).unwrap();
    let mut legacy_record = serde_json::to_value(&record).unwrap();
    legacy_record
        .as_object_mut()
        .unwrap()
        .remove("operation_result");
    io::private_dir(&root).unwrap();
    io::write(
        &root.join("operations.json"),
        &serde_json::json!({
            "api_version": "oasis7.local-operation-store/v1",
            "records": [legacy_record],
        }),
    )
    .unwrap();
    let store = Store::open(&root).unwrap();
    let loaded = store.get("legacy-result-compat").unwrap();
    assert_eq!(loaded.request_digest, record.request_digest);
    assert!(loaded.operation_result.is_none());
    actions::stop(
        &binding.data_dir,
        "cleanup-legacy-result-compat",
        &current,
        2000,
    )
    .unwrap();
    handle.join().unwrap().unwrap();
}

#[cfg(feature = "test_tier_full")]
#[test]
fn operation_timeout_cancel_reconciles_original_effect_then_forward_completes() {
    let (_fixture, config, handle, current) =
        super::super::node_lifecycle::tests::operation_stubborn_fixture();
    let binding = actions::binding(&config).unwrap();
    let root = binding.data_dir.join("management");
    let request = Request {
        api_version: "oasis7.local-operation/v1".into(),
        operation_id: "stop-pending".into(),
        world_id: binding.world_id,
        chain_id: binding.chain_id,
        kind: Kind::Stop,
        config,
        expected_generation: current.generation,
        expected_config_digest: binding.config_digest,
        expected_instance: Some(current.clone()),
        managed_target: None,
        migration: None,
        authorization: None,
        package_upgrade: None,
    };
    let mut store = Store::open(&root).unwrap();
    let record = store.admit(planner::plan(request).unwrap()).unwrap();
    let pending = executor::resume(&mut store, "stop-pending", record.revision).unwrap();
    assert_eq!(pending.state, "reconciling");
    let original_action = pending.results[0].action_id.clone();
    let cancelled = executor::cancel(&mut store, "stop-pending", pending.revision).unwrap();
    assert_eq!(cancelled.state, "reconciling");
    assert!(cancelled.cancel_requested);
    let observed = actions::inspect(&binding.data_dir).unwrap();
    assert_eq!(observed["instance"]["incarnation"], current.incarnation);
    assert_eq!(observed["instance"]["state"], "draining");
    // Cleanup a known unreaped child owned by this live TEST receiver only.
    unsafe {
        libc::kill(current.runtime_pid.unwrap() as i32, libc::SIGKILL);
    }
    handle.join().unwrap().unwrap();
    let completed = executor::resume(&mut store, "stop-pending", cancelled.revision).unwrap();
    assert_eq!(completed.state, "succeeded");
    assert_eq!(completed.results[0].action_id, original_action);
    assert_eq!(completed.results[0].target.incarnation, current.incarnation);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn operation_lost_ledger_query_only_recovery_keeps_original_goal_and_old_instance() {
    // Exec before acquiring lifetime FDs so unrelated harness forks cannot
    // retain this fixture's old owner while it tests an immediate replacement.
    if crate::node_operations::admission_tests::isolate_fork_test() {
        return;
    }
    let (_fixture, config, receiver_cleanup, current) = operation_fixture_with_stop_signal();
    let binding = actions::binding(&config).unwrap();
    let root = binding.data_dir.join("management");
    let request = Request {
        api_version: "oasis7.local-operation/v1".into(),
        operation_id: "recover-old-stop".into(),
        world_id: binding.world_id,
        chain_id: binding.chain_id,
        kind: Kind::Stop,
        config: config.clone(),
        expected_generation: current.generation,
        expected_config_digest: binding.config_digest,
        expected_instance: Some(current.clone()),
        managed_target: None,
        migration: None,
        authorization: None,
        package_upgrade: None,
    };
    let mut store = Store::open(&root).unwrap();
    let admitted = store
        .admit(planner::plan(request.clone()).unwrap())
        .unwrap();
    let stopped = executor::resume(&mut store, &request.operation_id, admitted.revision).unwrap();
    let stopped_ok = stopped.state == "succeeded";
    let phase = safe_stage(&stopped.stage);
    let blocker_class = safe_blocker_class(stopped.blocker.as_deref());
    let receiver_cleanup_ok = receiver_cleanup.finish(!stopped_ok).is_ok();
    assert_eq!(
        stopped.state,
        "succeeded",
        "phase={phase} blocker_class={blocker_class} dispatched={} native_results={} receiver_cleanup={receiver_cleanup_ok}",
        stopped.dispatched,
        stopped.results.len(),
    );
    assert!(receiver_cleanup_ok, "test receiver cleanup failed");
    drop(store);
    std::fs::remove_file(root.join("operations.json")).unwrap();
    let (replacement, next) =
        super::super::node_lifecycle::tests::operation_replacement_receiver(&config);
    let recovered = super::recover::reconstruct(request.clone()).unwrap();
    assert!(recovered.recovered);
    assert_eq!(recovered.state, "succeeded");
    assert_eq!(recovered.results[0].target.incarnation, current.incarnation);
    let mut new_store = Store::open(&root).unwrap();
    let recovered = new_store.admit(recovered).unwrap();
    let repeated =
        executor::resume(&mut new_store, &request.operation_id, recovered.revision).unwrap();
    assert_eq!(repeated.results[0].target.incarnation, current.incarnation);
    assert_eq!(
        actions::inspect(&binding.data_dir).unwrap()["instance"]["incarnation"],
        next.incarnation
    );
    let mut changed = request;
    changed.kind = Kind::Restart;
    assert_node_operations_err(
        &super::recover::reconstruct(changed),
        "super::recover::reconstruct(changed)",
    );
    actions::stop(
        &binding.data_dir,
        "cleanup-after-query-recovery",
        &next,
        2000,
    )
    .unwrap();
    replacement.join().unwrap().unwrap();
}
#[cfg(feature = "test_tier_full")]
#[test]
fn operation_lost_ledger_missing_native_receipt_remains_unknown_without_signal() {
    use super::super::node_lifecycle::management;
    let (_fixture, config, handle, current) = operation_fixture();
    let binding = actions::binding(&config).unwrap();
    let root = binding.data_dir.join("management");
    let request = Request {
        api_version: "oasis7.local-operation/v1".into(),
        operation_id: "recover-unknown".into(),
        world_id: binding.world_id,
        chain_id: binding.chain_id,
        kind: Kind::Stop,
        config: config.clone(),
        expected_generation: current.generation,
        expected_config_digest: binding.config_digest,
        expected_instance: Some(current.clone()),
        managed_target: None,
        migration: None,
        authorization: None,
        package_upgrade: None,
    };
    let admitted = planner::plan(request.clone()).unwrap();
    let context = management::ManagementRequestBinding {
        api_version: "oasis7.local-management-request/v1".into(),
        operation_id: request.operation_id.clone(),
        step_id: "stop".into(),
        action_id: admitted.action_id("stop"),
        request_digest: admitted.request_digest.clone(),
        request_json: serde_json::to_string(&request).unwrap(),
    };
    management::bind(&config, &context).unwrap();
    let recovered = super::recover::reconstruct(request).unwrap();
    assert_eq!(recovered.state, "reconciling");
    assert!(recovered.results.is_empty());
    let mut store = Store::open(&root).unwrap();
    let recovered = store.admit(recovered).unwrap();
    let still_unknown =
        executor::resume(&mut store, &context.operation_id, recovered.revision).unwrap();
    assert_eq!(still_unknown.state, "reconciling");
    assert!(still_unknown.blocker.unwrap().contains("query only"));
    assert!(
        actions::query(&binding.data_dir, &context.action_id)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        actions::inspect(&binding.data_dir).unwrap()["instance"]["state"],
        "running"
    );
    let mut conflicting = context.clone();
    conflicting.request_json = conflicting
        .request_json
        .replace("recover-unknown", "different-request");
    assert_node_operations_err(
        &management::bind(&config, &conflicting),
        "management::bind(&config, &conflicting)",
    );
    actions::stop(
        &binding.data_dir,
        "cleanup-unknown-recovery",
        &current,
        2000,
    )
    .unwrap();
    handle.join().unwrap().unwrap();
}

#[cfg(feature = "test_tier_full")]
#[test]
fn operation_binding_cannot_race_or_retroactively_adopt_native_admission() {
    use super::super::node_lifecycle::management;
    let (_fixture, config, handle, current) = operation_fixture();
    let binding = actions::binding(&config).unwrap();
    let request = Request {
        api_version: "oasis7.local-operation/v1".into(),
        operation_id: "binding-race".into(),
        world_id: binding.world_id,
        chain_id: binding.chain_id,
        kind: Kind::Stop,
        config: config.clone(),
        expected_generation: current.generation,
        expected_config_digest: binding.config_digest,
        expected_instance: Some(current.clone()),
        managed_target: None,
        migration: None,
        authorization: None,
        package_upgrade: None,
    };
    let planned = planner::plan(request.clone()).unwrap();
    let context = management::ManagementRequestBinding {
        api_version: "oasis7.local-management-request/v1".into(),
        operation_id: request.operation_id,
        step_id: "stop".into(),
        action_id: planned.action_id("stop"),
        request_digest: planned.request_digest,
        request_json: serde_json::to_string(&planned.request).unwrap(),
    };
    // An independent admission owner blocks the complete check-and-bind
    // transaction. There is no unlocked interval in which intent can be added.
    let guard = actions::test_admission_lock(&binding.data_dir).unwrap();
    let other_config = config.clone();
    let other_context = context.clone();
    let attempt = std::thread::spawn(move || management::bind(&other_config, &other_context));
    assert!(
        attempt
            .join()
            .unwrap()
            .unwrap_err()
            .contains("admission writer busy")
    );
    assert!(
        management::read(&config, &context.action_id)
            .unwrap()
            .is_none()
    );
    drop(guard);
    // Native admission won first; a later parent goal cannot adopt that effect.
    actions::stop(&binding.data_dir, &context.action_id, &current, 2000).unwrap();
    handle.join().unwrap().unwrap();
    assert!(
        management::bind(&config, &context)
            .unwrap_err()
            .contains("retroactive adoption refused")
    );
    assert!(
        management::read(&config, &context.action_id)
            .unwrap()
            .is_none()
    );
}

#[cfg(feature = "test_tier_full")]
#[test]
fn operation_result_collector_keeps_status_separate_from_protocol_and_runtime_application() {
    use super::result::{OperationOutcomeV1, OperationResultV1};
    let (_fixture, config, handle, current) = operation_fixture();
    let binding = actions::binding(&config).unwrap();
    let request = Request {
        api_version: "oasis7.local-operation/v1".into(),
        operation_id: "result-collector".into(),
        world_id: binding.world_id,
        chain_id: binding.chain_id,
        kind: Kind::Stop,
        config: config.clone(),
        expected_generation: current.generation,
        expected_config_digest: binding.config_digest,
        expected_instance: Some(current.clone()),
        managed_target: None,
        migration: None,
        authorization: None,
        package_upgrade: None,
    };
    let mut store = Store::open(
        &actions::binding(&config)
            .unwrap()
            .data_dir
            .join("management"),
    )
    .unwrap();
    let admitted = store.admit(planner::plan(request).unwrap()).unwrap();
    let stopped = executor::resume(
        &mut store,
        &admitted.request.operation_id,
        admitted.revision,
    )
    .unwrap();
    handle.join().unwrap().unwrap();
    let result = stopped.operation_result.clone().unwrap();
    assert_eq!(result.outcome, OperationOutcomeV1::DeploymentSucceeded);
    assert_eq!(result.protocol, None);
    assert_eq!(result.runtime_applied_commit, None);
    assert_eq!(
        result.instance.as_ref().unwrap().incarnation,
        current.incarnation
    );
    result.validate_record_binding(&stopped).unwrap();
    let _ = OperationResultV1::collect(&stopped).unwrap();
}

#[cfg(feature = "test_tier_full")]
#[test]
fn critical_replica_removal_is_refused_before_any_operation_is_admitted() {
    let (_fixture, config, handle, current) = operation_fixture();
    let binding = actions::binding(&config).unwrap();
    let request = Request {
        api_version: "oasis7.local-operation/v1".into(),
        operation_id: "critical-remove-one".into(),
        world_id: binding.world_id,
        chain_id: binding.chain_id,
        kind: Kind::RemoveCriticalReplica,
        config: config.clone(),
        expected_generation: current.generation,
        expected_config_digest: binding.config_digest,
        expected_instance: Some(current.clone()),
        managed_target: None,
        migration: None,
        authorization: None,
        package_upgrade: None,
    };
    let concurrent = {
        let mut second = request.clone();
        second.operation_id = "critical-remove-two".into();
        // Even the formal request shape must fail without replacement authority.
        second.expected_instance = None;
        std::thread::spawn(move || planner::plan(second))
    };
    let first = planner::plan(request).unwrap_err();
    let second = concurrent.join().unwrap().unwrap_err();
    assert!(
        first.contains("healthy durable-set replacement is an exact local formal-owner operation")
    );
    assert!(second.contains("DURABILITY_WOULD_DROP"));
    assert_eq!(
        actions::inspect(&binding.data_dir).unwrap()["instance"]["state"],
        "running"
    );
    actions::stop(&binding.data_dir, "cleanup-critical-remove", &current, 2000).unwrap();
    handle.join().unwrap().unwrap();
}

#[path = "migration_and_status_tests.rs"]
mod migration_and_status_tests;

fn assert_node_operations_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
