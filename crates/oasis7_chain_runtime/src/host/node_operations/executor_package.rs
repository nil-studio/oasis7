use super::{Record, Store, observe, persist, save_result};
use crate::node_lifecycle::actions;

fn package_progress_mut(
    record: &mut Record,
) -> Result<&mut crate::node_lifecycle::package::PackageUpgradeProgressV1, String> {
    record
        .package_upgrade_progress
        .as_mut()
        .ok_or_else(|| "package upgrade progress is missing from the admitted operation".into())
}

fn package_attempt(record: &mut Record, step: &str) -> bool {
    let action_id = record.action_id(step);
    if record
        .action_attempts
        .iter()
        .any(|attempt| attempt == &action_id)
    {
        false
    } else {
        record.action_attempts.push(action_id);
        record.dispatched = true;
        true
    }
}

fn package_reconciling(
    store: &mut Store,
    mut record: Record,
    stage: &str,
    reason: String,
) -> Result<Record, String> {
    record.state = "reconciling".into();
    record.stage = stage.into();
    record.blocker = Some(format!("ORIGINAL_OUTCOME_UNKNOWN: {reason}"));
    persist(store, record)
}

fn refresh_package_transaction(
    record: &mut Record,
    helper_state: crate::node_lifecycle::package::PackageOperationState,
) -> Result<bool, String> {
    let Some((stage, promotion, rollback)) = helper_state else {
        return Ok(false);
    };
    let progress = package_progress_mut(record)?;
    if let Some(existing) = &progress.stage_receipt
        && existing != &stage
    {
        return Err("package helper returned a different immutable stage receipt".into());
    }
    if let Some(existing) = &progress.promotion_receipt
        && Some(existing) != promotion.as_ref()
    {
        return Err("package helper returned a different immutable promotion receipt".into());
    }
    progress.stage_receipt = Some(stage);
    if let Some(promotion) = promotion {
        progress.promotion_receipt = Some(promotion);
    }
    if let Some(existing) = &progress.rollback_receipt
        && Some(existing) != rollback.as_ref()
    {
        return Err("package helper returned a different immutable rollback receipt".into());
    }
    if let Some(rollback) = rollback {
        progress.rollback_receipt = Some(rollback);
    }
    Ok(true)
}

pub(super) fn resume_package_upgrade(
    store: &mut Store,
    mut record: Record,
) -> Result<Record, String> {
    let request = record
        .request
        .package_upgrade
        .clone()
        .ok_or("package upgrade immutable profile is missing")?;
    let expected = record
        .request
        .expected_instance
        .clone()
        .ok_or("package upgrade exact starting owner is missing")?;
    let operation_id = record.request.operation_id.clone();
    let operation_digest = record.request_digest.clone();

    // Read the helper's original durable transaction before considering any
    // retry. This is the recovery cut if the OperationRecord process died.
    let helper_state = match crate::node_lifecycle::package::query(
        &record.request.config,
        &request,
        &operation_id,
        &operation_digest,
    ) {
        Ok(state) => state,
        Err(error) => {
            return package_reconciling(store, record, "querying_package_stage", error);
        }
    };
    match refresh_package_transaction(&mut record, helper_state.clone()) {
        Ok(true) => {
            package_attempt(&mut record, "stage");
        }
        Ok(false) => {
            record.stage = "staging_package".into();
            record.state = "running".into();
            record.blocker = None;
            package_attempt(&mut record, "stage");
            record = persist(store, record)?;
            let stage_result = crate::node_lifecycle::package::stage(
                &record.request.config,
                &request,
                &operation_id,
                &operation_digest,
                &expected,
            );
            let readback = crate::node_lifecycle::package::query(
                &record.request.config,
                &request,
                &operation_id,
                &operation_digest,
            );
            match readback {
                Ok(Some(transaction)) => {
                    refresh_package_transaction(&mut record, Some(transaction))?;
                }
                Ok(None) => {
                    let reason = stage_result.err().unwrap_or_else(|| {
                        "stage command returned without a durable receipt".into()
                    });
                    return package_reconciling(store, record, "package_stage_unresolved", reason);
                }
                Err(error) => {
                    return package_reconciling(
                        store,
                        record,
                        "package_stage_readback_failed",
                        error,
                    );
                }
            }
            record = persist(store, record)?;
        }
        Err(error) => {
            return package_reconciling(store, record, "package_stage_receipt_conflict", error);
        }
    }

    // Recheck the current runtime pin before any new stage or stop effect.
    // A durable promotion receipt means recovery must instead finish the
    // already-started exact transaction (including rollback on failed start).
    let promotion_already_durable = helper_state
        .as_ref()
        .is_some_and(|(_, promotion, _)| promotion.is_some());
    if !promotion_already_durable
        && let Err(error) = request.validate_current_runtime_pin(&record.request.config)
    {
        return package_reconciling(store, record, "package_runtime_pin_refused", error);
    }

    if package_progress_mut(&mut record)?.stage_receipt.is_none() {
        return package_reconciling(
            store,
            record,
            "package_stage_missing",
            "original package stage has no durable receipt".into(),
        );
    }

    let stop_step = "stop";
    let mut stop_action = match observe(&record, stop_step) {
        Ok(result) => result,
        Err(error) => {
            return package_reconciling(store, record, "querying_exact_stop", error);
        }
    };
    if stop_action.is_none() {
        record.stage = "stopping_exact_owner".into();
        record.state = "running".into();
        record.blocker = None;
        package_attempt(&mut record, stop_step);
        record = persist(store, record)?;
        let binding = match actions::binding(&record.request.config) {
            Ok(binding) => binding,
            Err(error) => {
                return package_reconciling(store, record, "stop_owner_binding_failed", error);
            }
        };
        let stop_result = actions::stop(
            &binding.data_dir,
            &record.action_id(stop_step),
            &expected,
            30_000,
        );
        stop_action = match observe(&record, stop_step) {
            Ok(Some(result)) => Some(result),
            Ok(None) => {
                let reason = stop_result.err().unwrap_or_else(|| {
                    "stop command returned without its exact native receipt".into()
                });
                return package_reconciling(store, record, "exact_stop_unresolved", reason);
            }
            Err(error) => {
                return package_reconciling(store, record, "exact_stop_readback_failed", error);
            }
        };
    } else {
        package_attempt(&mut record, stop_step);
    }
    let stop_action = stop_action.ok_or("exact stop action disappeared after query")?;
    if let Err(error) = super::super::recover::verify_result(&record.request, "stop", &stop_action)
    {
        return package_reconciling(store, record, "exact_stop_receipt_invalid", error);
    }
    save_result(&mut record, stop_action.clone());
    if stop_action.target.state == "unknown" {
        return package_reconciling(
            store,
            record,
            "exact_stop_pending",
            "original exact local stop remains unknown".into(),
        );
    }
    if !matches!(stop_action.target.state.as_str(), "stopped" | "failed")
        || stop_action.target.runtime_pid.is_some()
    {
        return package_reconciling(
            store,
            record,
            "exact_stop_not_terminal",
            "original exact owner is not stopped".into(),
        );
    }
    record = persist(store, record)?;

    let mut helper_state = match crate::node_lifecycle::package::query(
        &record.request.config,
        &request,
        &operation_id,
        &operation_digest,
    ) {
        Ok(Some(state)) => state,
        Ok(None) => {
            return package_reconciling(
                store,
                record,
                "package_stage_disappeared",
                "durable package stage transaction disappeared before promotion".into(),
            );
        }
        Err(error) => return package_reconciling(store, record, "querying_package_stage", error),
    };
    refresh_package_transaction(&mut record, Some(helper_state.clone()))?;
    if helper_state.1.is_none() {
        record.stage = "promoting_staged_package".into();
        record.state = "running".into();
        record.blocker = None;
        package_attempt(&mut record, "promote");
        record = persist(store, record)?;
        let stage = package_progress_mut(&mut record)?
            .stage_receipt
            .clone()
            .ok_or("package stage receipt disappeared")?;
        let promotion_result = crate::node_lifecycle::package::promote(
            &record.request.config,
            &request,
            &operation_id,
            &operation_digest,
            &expected,
            &stage,
            &stop_action,
        );
        helper_state = match crate::node_lifecycle::package::query(
            &record.request.config,
            &request,
            &operation_id,
            &operation_digest,
        ) {
            Ok(Some(state @ (_, Some(_), _))) => state,
            Ok(Some(state)) => {
                let reason = promotion_result
                    .err()
                    .unwrap_or_else(|| "promotion returned without a promoted readback".into());
                refresh_package_transaction(&mut record, Some(state))?;
                return package_reconciling(store, record, "package_promotion_unresolved", reason);
            }
            Ok(None) => {
                let reason = promotion_result
                    .err()
                    .unwrap_or_else(|| "promotion returned without a durable receipt".into());
                return package_reconciling(store, record, "package_promotion_unresolved", reason);
            }
            Err(error) => {
                return package_reconciling(
                    store,
                    record,
                    "package_promotion_readback_failed",
                    error,
                );
            }
        };
    }
    if helper_state.1.is_none() {
        return package_reconciling(
            store,
            record,
            "package_promotion_missing",
            "package helper has no exact promotion receipt".into(),
        );
    }
    refresh_package_transaction(&mut record, Some(helper_state))?;
    package_attempt(&mut record, "promote");
    record = persist(store, record)?;

    let stage_receipt = package_progress_mut(&mut record)?
        .stage_receipt
        .clone()
        .ok_or("package stage receipt disappeared before start")?;
    let promotion_receipt = package_progress_mut(&mut record)?
        .promotion_receipt
        .clone()
        .ok_or("package promotion receipt disappeared before start")?;
    let runtime_artifact = crate::node_lifecycle::package::verified_runtime_artifact(
        &request,
        &operation_id,
        &operation_digest,
        &stage_receipt,
        &promotion_receipt,
    )?;

    let start_action_id = record.action_id("start");
    let mut start_action = match observe(&record, "start") {
        Ok(result) => result,
        Err(error) => return package_reconciling(store, record, "querying_exact_start", error),
    };
    if start_action.is_none() {
        record.stage = "starting_promoted_package".into();
        record.state = "running".into();
        record.blocker = None;
        package_attempt(&mut record, "start");
        record = persist(store, record)?;
        let start_result = actions::start_package(
            &record.request.config,
            &start_action_id,
            record.request.expected_generation,
            promotion_receipt
                .candidate_node_config_digest
                .as_deref()
                .unwrap_or(&record.request.expected_config_digest),
            &runtime_artifact,
        );
        start_action = match observe(&record, "start") {
            Ok(Some(result)) => Some(result),
            Ok(None) => {
                let reason = start_result.err().unwrap_or_else(|| {
                    "start command returned without its exact native receipt".into()
                });
                return package_reconciling(store, record, "exact_start_unresolved", reason);
            }
            Err(error) => {
                return package_reconciling(store, record, "exact_start_readback_failed", error);
            }
        };
    } else {
        package_attempt(&mut record, "start");
    }
    let start_action = start_action.ok_or("exact start action disappeared after query")?;
    let progress = package_progress_mut(&mut record)?.clone();
    if let Err(error) = super::super::recover::verify_package_result(
        &record.request,
        "start",
        &start_action,
        &progress,
    ) {
        return package_reconciling(store, record, "exact_start_receipt_invalid", error);
    }
    save_result(&mut record, start_action.clone());
    if start_action.target.state != "running" {
        if matches!(start_action.target.state.as_str(), "failed" | "stopped") {
            return resume_package_rollback(
                store,
                record,
                &request,
                &expected,
                &stage_receipt,
                &promotion_receipt,
                &start_action,
            );
        }
        return package_reconciling(
            store,
            record,
            "exact_start_pending",
            "original exact start has not read back running".into(),
        );
    }
    if let Err(error) =
        crate::node_lifecycle::package::verify_running_artifact(&start_action, &runtime_artifact)
    {
        return package_reconciling(store, record, "promoted_runtime_readback_mismatch", error);
    }
    record.state = "succeeded".into();
    record.stage = "package_promoted_and_started".into();
    record.blocker = None;
    persist(store, record)
}

fn resume_package_rollback(
    store: &mut Store,
    mut record: Record,
    request: &crate::node_lifecycle::package::PackageUpgradeV1,
    expected: &crate::node_lifecycle::LocalInstance,
    stage: &crate::node_lifecycle::package::PackageStageReceiptV1,
    promotion: &crate::node_lifecycle::package::PackagePromotionReceiptV1,
    failed_start: &crate::node_lifecycle::LocalActionRecord,
) -> Result<Record, String> {
    let operation_id = record.request.operation_id.clone();
    let operation_digest = record.request_digest.clone();
    let rollback_receipt = package_progress_mut(&mut record)?.rollback_receipt.clone();
    if rollback_receipt.is_none() {
        package_attempt(&mut record, "rollback");
        record.state = "running".into();
        record.stage = "restoring_package_preimage".into();
        record.blocker = None;
        record = persist(store, record)?;
        let rollback = crate::node_lifecycle::package::rollback(
            &record.request.config,
            request,
            crate::node_lifecycle::package::RollbackContext {
                operation_id: &operation_id,
                operation_request_digest: &operation_digest,
                expected,
                stage,
                promotion,
                failed_start,
            },
        );
        let receipt = match rollback {
            Ok(receipt) => receipt,
            Err(error) => match crate::node_lifecycle::package::query(
                &record.request.config,
                request,
                &operation_id,
                &operation_digest,
            ) {
                Ok(Some((_, _, Some(receipt)))) => receipt,
                Ok(_) => {
                    return package_reconciling(
                        store,
                        record,
                        "package_rollback_unresolved",
                        error,
                    );
                }
                Err(read_error) => {
                    return package_reconciling(
                        store,
                        record,
                        "package_rollback_readback_failed",
                        format!("{error}; receipt query failed: {read_error}"),
                    );
                }
            },
        };
        package_progress_mut(&mut record)?.rollback_receipt = Some(receipt);
        record.state = "reconciling".into();
        record.stage = "package_rollback_verified_waiting_for_start".into();
        record.blocker = Some(
            "exact prior package and metadata preimage are restored; resume to start that runtime"
                .into(),
        );
        return persist(store, record);
    }

    let rollback_receipt = rollback_receipt.ok_or("package rollback receipt disappeared")?;
    package_attempt(&mut record, "rollback");
    let rollback_artifact = crate::node_lifecycle::package::verified_rollback_runtime_artifact(
        request,
        &operation_id,
        &operation_digest,
        &rollback_receipt,
    )?;
    let rollback_start_step = "rollback-start";
    let rollback_start_action_id = record.action_id(rollback_start_step);
    let mut rollback_start = match observe(&record, rollback_start_step) {
        Ok(result) => result,
        Err(error) => {
            return package_reconciling(store, record, "querying_exact_rollback_start", error);
        }
    };
    if rollback_start.is_none() {
        package_attempt(&mut record, rollback_start_step);
        record.state = "running".into();
        record.stage = "starting_restored_package".into();
        record.blocker = None;
        record = persist(store, record)?;
        let expected_generation = failed_start.target.generation;
        let start_result = actions::start_package(
            &record.request.config,
            &rollback_start_action_id,
            expected_generation,
            rollback_receipt
                .restored_node_config_digest
                .as_deref()
                .unwrap_or(&record.request.expected_config_digest),
            &rollback_artifact,
        );
        rollback_start = match observe(&record, rollback_start_step) {
            Ok(Some(result)) => Some(result),
            Ok(None) => {
                let reason = start_result.err().unwrap_or_else(|| {
                    "restored runtime start returned without its exact native receipt".into()
                });
                return package_reconciling(
                    store,
                    record,
                    "exact_rollback_start_unresolved",
                    reason,
                );
            }
            Err(error) => {
                return package_reconciling(
                    store,
                    record,
                    "exact_rollback_start_readback_failed",
                    error,
                );
            }
        };
    } else {
        package_attempt(&mut record, rollback_start_step);
    }
    let rollback_start = rollback_start.ok_or("exact rollback-start action disappeared")?;
    let progress = package_progress_mut(&mut record)?.clone();
    if let Err(error) = super::super::recover::verify_package_result(
        &record.request,
        rollback_start_step,
        &rollback_start,
        &progress,
    ) {
        return package_reconciling(store, record, "exact_rollback_start_receipt_invalid", error);
    }
    save_result(&mut record, rollback_start.clone());
    if rollback_start.target.state == "running" {
        if let Err(error) = crate::node_lifecycle::package::verify_running_artifact(
            &rollback_start,
            &rollback_artifact,
        ) {
            return package_reconciling(store, record, "restored_runtime_readback_mismatch", error);
        }
        record.state = "failed".into();
        record.stage = "package_promoted_start_failed_rolled_back".into();
        record.blocker = Some(
            "LOCAL_PROCESS_EXITED: promoted package failed; original package/config are restored and the prior runtime is running".into(),
        );
        return persist(store, record);
    }
    if matches!(rollback_start.target.state.as_str(), "failed" | "stopped") {
        record.state = "failed".into();
        record.stage = "package_rollback_start_failed".into();
        record.blocker = Some(
            "LOCAL_PROCESS_EXITED: original package/config were restored, but the exact prior runtime start failed".into(),
        );
        return persist(store, record);
    }
    package_reconciling(
        store,
        record,
        "exact_rollback_start_pending",
        "prior package start has not read back running".into(),
    )
}
