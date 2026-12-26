use super::super::node_lifecycle::{LocalActionRecord, actions, management};
use super::{
    model::{Kind, Record},
    provider::{self, RemoteOutcomeV1, RemoteStepV1},
    store::Store,
};

use super::super::formal_live_runtime::bounded_reason;
#[path = "executor_package.rs"]
mod package_ops;
use package_ops::resume_package_upgrade;
fn persist(store: &mut Store, record: Record) -> Result<Record, String> {
    let revision = record.revision;
    let mut saved = store.cas(record, revision)?;
    if saved.terminal()
        && saved.request.managed_target.is_none()
        && saved.request.kind != Kind::MigrateDataDirectory
        && let Some(action) = saved.results.last().cloned()
    {
        // The action result is durable before any network read. A slow or
        // unavailable proof endpoint cannot erase the original outcome.
        let mut result = super::result::OperationResultV1::collect(&saved)?;
        match super::super::node_lifecycle::operation_read::read_verified_operation_view(
            &saved.request.config,
            &action.target,
        ) {
            Ok(Some(observation)) => {
                if let Err(error) = result.attach_verified_world_view(&saved, &observation) {
                    result.protocol_unavailable_reason = Some(bounded_reason(&error));
                }
            }
            Ok(None) => {
                result.protocol_unavailable_reason =
                    Some("node config has no externally pinned formal public read".into());
            }
            Err(error) => result.protocol_unavailable_reason = Some(bounded_reason(&error)),
        }
        saved.operation_result = Some(result);
        let next_revision = saved.revision;
        saved = store.cas(saved, next_revision)?;
    }
    Ok(saved)
}

fn observe(record: &Record, step: &str) -> Result<Option<LocalActionRecord>, String> {
    let binding = actions::binding(&record.request.config)?;
    actions::query(&binding.data_dir, &record.action_id(step))
}
fn save_result(record: &mut Record, result: LocalActionRecord) {
    if let Some(old) = record
        .results
        .iter_mut()
        .find(|r| r.action_id == result.action_id)
    {
        *old = result;
    } else {
        record.results.push(result);
    }
}
/// The Store lock spans admission, external call, and readback. A second CLI
/// cannot dispatch concurrently; process death releases ownership but retains
/// the durable step identity and its original outcome for the next executor.
pub(super) fn resume(
    store: &mut Store,
    id: &str,
    expected_revision: u64,
) -> Result<Record, String> {
    let mut record = store.get(id)?;
    if record.revision != expected_revision {
        return Err("operation CAS revision changed".into());
    }
    if record.terminal() {
        return Ok(record);
    }
    if record.request.kind == Kind::RemoveCriticalReplica {
        return super::healthy_durable_set::resume(store, id, expected_revision);
    }
    if record.request.kind == Kind::ProtectedSignerMigration {
        return super::protected_handoff::resume(store, id, expected_revision);
    }
    if record.request.managed_target.is_some() {
        return resume_remote(store, record);
    }
    if record.request.kind == Kind::PackageUpgrade {
        return resume_package_upgrade(store, record);
    }
    if record.request.kind == Kind::MigrateDataDirectory {
        return resume_migration(store, record);
    }
    let step = if matches!(
        record.request.kind,
        Kind::Stop | Kind::Restart | Kind::MaintenanceStop
    ) && !record
        .results
        .iter()
        .any(|r| r.kind == "stop" && matches!(r.target.state.as_str(), "stopped" | "failed"))
    {
        "stop"
    } else {
        "start"
    };
    record.stage = if step == "stop" {
        "draining"
    } else {
        "starting"
    }
    .into();
    record.state = "reconciling".into();
    record.blocker = None;
    // Always query BEFORE considering a resend, including the first execution.
    let mut observed = match observe(&record, step) {
        Ok(result) => result,
        Err(e) => {
            record.blocker = Some(format!("ORIGINAL_OUTCOME_UNKNOWN: {e}"));
            return persist(store, record);
        }
    };
    if step == "start"
        && observed
            .as_ref()
            .is_some_and(|r| r.target.state == "unknown")
    {
        observed = match actions::reconcile_queued_start(
            &record.request.config,
            &record.action_id(step),
        ) {
            Ok(result) => result,
            Err(error) => {
                record.blocker = Some(format!("ORIGINAL_OUTCOME_UNKNOWN: {error}"));
                return persist(store, record);
            }
        };
    }
    if observed
        .as_ref()
        .is_some_and(|r| r.target.state == "unknown")
    {
        save_result(&mut record, observed.unwrap());
        record.blocker=Some("ORIGINAL_OUTCOME_UNKNOWN: reconcile original local receiver; identity and payload remain fixed".into());
        return persist(store, record);
    }
    if record.recovered
        && observed.is_none()
        && (management::read(&record.request.config, &record.action_id(step))?.is_some()
            || !actions::admission_absent(&record.request.config, &record.action_id(step))?)
    {
        record.state = "reconciling".into();
        record.blocker=Some("ORIGINAL_OUTCOME_UNKNOWN: recovered admission has no native receipt; query only, no resend".into());
        return persist(store, record);
    }
    let result = if let Some(result) = observed {
        result
    } else {
        record.dispatched = true;
        record.state = "running".into();
        record = persist(store, record)?;
        let context = management::ManagementRequestBinding {
            api_version: "oasis7.local-management-request/v1".into(),
            operation_id: record.request.operation_id.clone(),
            step_id: step.into(),
            action_id: record.action_id(step),
            request_digest: record.request_digest.clone(),
            request_json: serde_json::to_string(&record.request).map_err(|e| e.to_string())?,
        };
        if let Err(error) = management::bind(&record.request.config, &context) {
            record.state = "reconciling".into();
            record.blocker = Some(format!(
                "ORIGINAL_OUTCOME_UNKNOWN: management request binding failed: {error}"
            ));
            return persist(store, record);
        }
        let attempt = if step == "stop" {
            let expected = record
                .request
                .expected_instance
                .as_ref()
                .ok_or("stop target missing from admitted plan")?;
            let binding = actions::binding(&record.request.config)?;
            actions::stop(&binding.data_dir, &record.action_id(step), expected, 1000)
        } else {
            actions::start(
                &record.request.config,
                &record.action_id(step),
                record.request.expected_generation,
                &record.request.expected_config_digest,
            )
        };
        // The returned call is not stage evidence: perform original readback.
        match observe(&record, step) {
            Ok(Some(result)) => result,
            Ok(None) => {
                record.state = "blocked".into();
                record.blocker = Some(format!(
                    "LOCAL_ADMISSION_REJECTED: {}",
                    attempt
                        .err()
                        .unwrap_or("receiver receipt absent after action".into())
                ));
                return persist(store, record);
            }
            Err(e) => {
                record.state = "reconciling".into();
                record.blocker = Some(format!("ORIGINAL_OUTCOME_UNKNOWN: {e}"));
                return persist(store, record);
            }
        }
    };
    let state = result.target.state.clone();
    save_result(&mut record, result);
    if state == "unknown" {
        record.state = "reconciling".into();
        record.blocker = Some("ORIGINAL_OUTCOME_UNKNOWN".into());
    } else if step == "stop" && matches!(state.as_str(), "stopped" | "failed") {
        if record.request.kind == Kind::Restart {
            record.state = "running".into();
            record.stage = "stop_verified".into();
        } else if record.request.kind == Kind::MaintenanceStop {
            record.state = "succeeded".into();
            record.stage = "maintenance_stopped".into();
        } else {
            record.state = "succeeded".into();
            record.stage = "local_process_stopped".into();
        }
    } else if step == "start" && state == "running" {
        record.state = "succeeded".into();
        record.stage = "local_process_started".into();
    } else if record.recovered && step == "start" && state == "stopped" {
        record.state = "reconciling".into();
        record.blocker = Some("ORIGINAL_OUTCOME_UNKNOWN: stopped start receipt lacks durable historical start success; query only".into());
    } else if step == "start" && matches!(state.as_str(), "failed" | "stopped") {
        record.state = "failed".into();
        record.blocker = Some("LOCAL_PROCESS_EXITED: preserved exact receiver result".into());
    } else {
        record.state = "reconciling".into();
        record.blocker = Some("ORIGINAL_OUTCOME_UNKNOWN: original receiver pending".into());
    }
    persist(store, record)
}
pub(super) fn cancel(
    store: &mut Store,
    id: &str,
    expected_revision: u64,
) -> Result<Record, String> {
    let mut record = store.get(id)?;
    if record.revision != expected_revision {
        return Err("operation CAS revision changed".into());
    }
    if record.terminal() {
        return Ok(record);
    }
    if record.request.kind == Kind::RemoveCriticalReplica {
        return super::healthy_durable_set::cancel(store, id, expected_revision);
    }
    if record.request.kind == Kind::ProtectedSignerMigration {
        return super::protected_handoff::cancel(store, id, expected_revision);
    }
    record.cancel_requested = true;
    record = persist(store, record)?;
    if record.request.managed_target.is_some() || record.request.kind == Kind::MigrateDataDirectory
    {
        if !record.dispatched {
            record.state = "cancelled".into();
            record.stage = "prepared_cancelled".into();
            record.blocker = None;
        } else {
            record.state = "reconciling".into();
            record.blocker = Some("CANCELLATION_AFTER_DISPATCH: query the original action; cancellation cannot retract systemd or data migration effects".into());
        }
        return persist(store, record);
    }
    if !record.dispatched {
        record.state = "cancelled".into();
        record.stage = "prepared_cancelled".into();
        record.blocker = None;
        return persist(store, record);
    }
    if record.request.kind == Kind::PackageUpgrade {
        record.state = "reconciling".into();
        record.blocker = Some("CANCELLATION_AFTER_PACKAGE_STAGE: package promotion and exact restart continue under the original immutable request".into());
        return persist(store, record);
    }
    // Native local start/termination cannot be retracted once dispatched.
    // Query the original receiver; cancellation never targets another instance
    // or claims to undo a signal, world decision or a broadcast transaction.
    let step = if record.request.kind == Kind::Start
        || (record.request.kind == Kind::Restart
            && record.results.iter().any(|r| {
                r.kind == "stop" && matches!(r.target.state.as_str(), "stopped" | "failed")
            })) {
        "start"
    } else {
        "stop"
    };
    match observe(&record, step) {
        Ok(Some(r)) => save_result(&mut record, r),
        Ok(None) => {
            if record.results.is_empty()
                && actions::admission_absent(&record.request.config, &record.action_id(step))?
            {
                record.state = "cancelled".into();
                record.stage = "no_native_admission_verified".into();
                record.blocker = None;
                return persist(store, record);
            }
        }
        Err(e) => {
            record.blocker = Some(format!("ORIGINAL_OUTCOME_UNKNOWN: {e}"));
        }
    }
    record.state = "reconciling".into();
    record.blocker=Some("CANCELLATION_AFTER_LOCAL_DISPATCH: cancellation cannot retract the original effect; resume queries and completes the admitted goal".into());
    persist(store, record)
}

fn resume_remote(store: &mut Store, mut record: Record) -> Result<Record, String> {
    let step = match record.request.kind {
        Kind::Start => RemoteStepV1::Start,
        Kind::Stop | Kind::MaintenanceStop => RemoteStepV1::Stop,
        Kind::Restart
            if record.remote_results.iter().any(|result| {
                result.step == RemoteStepV1::Stop && result.outcome == RemoteOutcomeV1::Stopped
            }) =>
        {
            RemoteStepV1::Start
        }
        Kind::Restart => RemoteStepV1::Stop,
        _ => return Err("unsupported remote operation kind".into()),
    };
    let action_id = record.action_id(match step {
        RemoteStepV1::Start => "start",
        RemoteStepV1::Stop => "stop",
    });
    record.stage = match step {
        RemoteStepV1::Start => "starting".into(),
        RemoteStepV1::Stop => "draining".into(),
    };
    record.state = "reconciling".into();
    record.blocker = None;
    let observed = match provider::query_record(&record, step) {
        Ok(result) => result,
        Err(error) => {
            record.blocker = Some(format!("ORIGINAL_OUTCOME_UNKNOWN: {error}"));
            return persist(store, record);
        }
    };
    if let Some(receipt) = observed {
        save_remote_result(&mut record, receipt);
        return complete_remote_step(store, record, step);
    }
    if record
        .action_attempts
        .iter()
        .any(|attempt| attempt == &action_id)
    {
        record.blocker = Some("ORIGINAL_OUTCOME_UNKNOWN: remote action has no readable receipt; query only, never blind-redeliver".into());
        return persist(store, record);
    }
    record.action_attempts.push(action_id);
    record.dispatched = true;
    record.state = "running".into();
    record = persist(store, record)?;
    match provider::apply_record(&record, step) {
        Ok(Some(receipt)) => {
            save_remote_result(&mut record, receipt);
            complete_remote_step(store, record, step)
        }
        Ok(None) => {
            record.state = "reconciling".into();
            record.blocker = Some(
                "ORIGINAL_OUTCOME_UNKNOWN: remote helper returned no action receipt; query only"
                    .into(),
            );
            persist(store, record)
        }
        Err(error) => {
            record.state = "reconciling".into();
            record.blocker = Some(format!(
                "ORIGINAL_OUTCOME_UNKNOWN: remote effect reply unavailable: {error}"
            ));
            persist(store, record)
        }
    }
}

fn save_remote_result(record: &mut Record, result: super::provider::RemoteActionReceiptV1) {
    if let Some(old) = record
        .remote_results
        .iter_mut()
        .find(|old| old.action_id == result.action_id)
    {
        *old = result;
    } else {
        record.remote_results.push(result);
    }
}

fn complete_remote_step(
    store: &mut Store,
    mut record: Record,
    step: RemoteStepV1,
) -> Result<Record, String> {
    let action_id = record.action_id(match step {
        RemoteStepV1::Start => "start",
        RemoteStepV1::Stop => "stop",
    });
    let observed = record
        .remote_results
        .iter()
        .find(|receipt| receipt.action_id == action_id)
        .cloned()
        .ok_or("remote receipt disappeared")?;
    match observed.outcome {
        RemoteOutcomeV1::Running if step == RemoteStepV1::Start => {
            let instance = observed
                .instance
                .as_ref()
                .ok_or("running receipt omitted instance")?;
            if instance.generation
                != record
                    .request
                    .expected_generation
                    .checked_add(1)
                    .ok_or("generation overflow")?
                || instance.action_id != action_id
                || instance.config_digest != record.request.expected_config_digest
                || instance.state != "running"
            {
                record.state = "reconciling".into();
                record.blocker = Some("ORIGINAL_OUTCOME_UNKNOWN: remote running receipt does not match the requested next generation".into());
            } else {
                record.state = "succeeded".into();
                record.stage = "remote_process_started".into();
                record.blocker = None;
            }
        }
        RemoteOutcomeV1::Stopped if step == RemoteStepV1::Stop => {
            let expected = record
                .request
                .expected_instance
                .as_ref()
                .ok_or("remote stop target missing")?;
            let instance = observed
                .instance
                .as_ref()
                .ok_or("stopped receipt omitted instance")?;
            if instance.incarnation != expected.incarnation
                || instance.action_id != expected.action_id
                || instance.generation != expected.generation
                || instance.config_digest != expected.config_digest
                || !matches!(instance.state.as_str(), "stopped" | "failed")
            {
                record.state = "reconciling".into();
                record.blocker = Some(
                    "ORIGINAL_OUTCOME_UNKNOWN: remote stop receipt changed exact instance".into(),
                );
            } else if record.request.kind == Kind::Restart {
                record.state = "running".into();
                record.stage = "stop_verified".into();
                record.blocker = None;
            } else {
                record.state = "succeeded".into();
                record.stage = if record.request.kind == Kind::MaintenanceStop {
                    "maintenance_stopped"
                } else {
                    "remote_process_stopped"
                }
                .into();
                record.blocker = None;
            }
        }
        RemoteOutcomeV1::Rejected => {
            record.state = "failed".into();
            record.blocker = observed
                .blocker
                .or_else(|| Some("REMOTE_ACTION_REJECTED".into()));
        }
        _ => {
            record.state = "reconciling".into();
            record.blocker = observed.blocker.or_else(|| {
                Some("ORIGINAL_OUTCOME_UNKNOWN: remote action remains pending; query only".into())
            });
        }
    }
    persist(store, record)
}

fn resume_migration(store: &mut Store, mut record: Record) -> Result<Record, String> {
    let destination = record
        .request
        .migration
        .as_ref()
        .ok_or("migration source/destination missing")?
        .destination
        .clone();
    let expected = record
        .request
        .expected_instance
        .clone()
        .ok_or("exact migration instance missing")?;
    let action_id = record.action_id("migration");
    if record
        .action_attempts
        .iter()
        .any(|attempt| attempt == &action_id)
    {
        match super::super::node_lifecycle::migration::query_data_directory_migration(
            &record.request.config,
            &destination,
            &record.request.operation_id,
            &record.request_digest,
            &expected,
        ) {
            Ok(Some(receipt)) => {
                record.migration_receipt = Some(receipt);
                record.state = "succeeded".into();
                record.stage = "data_directory_migrated_source_preserved".into();
                record.blocker = None;
            }
            Ok(None) => {
                record.state = "reconciling".into();
                record.blocker = Some("ORIGINAL_OUTCOME_UNKNOWN: migration dispatch was persisted without a source intent; query only, no copy retry".into());
            }
            Err(error) => {
                record.state = "reconciling".into();
                record.blocker = Some(error);
            }
        }
        return persist(store, record);
    }
    let capacity = super::super::node_lifecycle::migration::plan_data_directory_migration(
        &record.request.config,
        &destination,
    )?;
    record.migration_capacity_plan = Some(capacity.clone());
    if let Some(blocker) = capacity.blocker() {
        record.state = "blocked".into();
        record.stage = if blocker == "CAPACITY_INSUFFICIENT" {
            "capacity_insufficient"
        } else {
            "source_size_limit"
        }
        .into();
        record.blocker = Some(blocker.into());
        return persist(store, record);
    }
    record.state = "running".into();
    record.stage = "migrating_data_directory".into();
    record.blocker = None;
    record.dispatched = true;
    record.action_attempts.push(action_id);
    record = persist(store, record)?;
    match super::super::node_lifecycle::migration::migrate_data_directory(
        &record.request.config,
        &destination,
        &record.request.operation_id,
        &record.request_digest,
        &expected,
    ) {
        Ok(receipt) => {
            record.migration_receipt = Some(receipt);
            record.state = "succeeded".into();
            record.stage = "data_directory_migrated_source_preserved".into();
            record.blocker = None;
        }
        Err(error) => {
            record.state = "reconciling".into();
            record.blocker = Some(error);
        }
    }
    persist(store, record)
}
