use super::*;

pub(super) fn validate_pre_seal_state_directory(state_dir: &Path) -> Result<(), String> {
    if !state_dir.is_absolute()
        || state_dir.components().any(|c| {
            matches!(
                c,
                std::path::Component::CurDir | std::path::Component::ParentDir
            )
        })
    {
        return Err(
            "action_required: self-entry --state-dir must be an exact absolute path".into(),
        );
    }
    for delegated_marker in [
        "executor-control.encrypted-v1",
        "owner-control.encrypted-v1",
        "login-identity.encrypted-v1",
        "executor.json",
        ".key-verifier-v1",
    ] {
        if state_dir.join(delegated_marker).symlink_metadata().is_ok() {
            return Err(
                "action_required: self-entry state directory overlaps a standalone or delegated vault/config directory"
                    .into(),
            );
        }
    }
    if state_dir.symlink_metadata().is_ok()
        && state_dir
            .join(machine_seal::SEAL_FILE_NAME)
            .symlink_metadata()
            .is_err()
    {
        let existing_root = private_storage::open_root(state_dir)?;
        for entry in existing_root
            .entries()
            .map_err(|_| "self-entry state directory unreadable")?
        {
            let entry = entry.map_err(|_| "self-entry state directory unreadable")?;
            if entry.file_name().to_str() != Some(TRUST_PIN_FILE) {
                return Err(
                    "action_required: self-entry state directory overlaps a non-empty or unsealed directory"
                        .into(),
                );
            }
        }
    }
    Ok(())
}

pub(super) fn verify_locked_self_role_isolation(
    orchestration_dir: &Path,
    orchestration: &OwnerControlStore,
    immutable: &cold_entry::ImmutablePlan,
    state: &SelfOwnedState,
    seal: &machine_seal::MachineSeal,
) -> Result<(), String> {
    if state.orchestration_directory != orchestration_dir
        || state.identity_directory != immutable.plan.entry.identity.state_directory
        || state.owner_directory != immutable.plan.entry.owner_state_directory
        || state.executor_vault_directory != immutable.plan.executor_vault_directory
        || state.executor_state_directory != immutable.plan.executor_state_directory
        || state.executor_config_directory != immutable.plan.executor_config_directory
        || immutable
            .operations
            .get(2)
            .is_none_or(|op| op != &state.participant_operation_id)
    {
        return Err("action_required: self-owned orchestration directory drift".into());
    }
    let keys = cold_entry::execution::verify_keys(orchestration, &immutable.plan, seal.as_bytes())?;
    let Some(executor_binding) = state.active_fence.executor_binding.as_ref() else {
        return Err("action_required: self-owned active fence missing executor binding".into());
    };
    if state.active_fence.owner_public_key != keys.owner
        || executor_binding.executor_public_key != keys.executor
    {
        return Err(
            "action_required: self-owned active fence differs from sealed role vaults".into(),
        );
    }
    Ok(())
}

pub(super) fn verify_zero_unsettled_write_originals(
    state: &SelfOwnedState,
    seal: &machine_seal::MachineSeal,
    test_loopback: bool,
) -> Result<(), String> {
    let op_dir = private_storage::open_root(&state.executor_state_directory)?;
    if op_dir
        .entries()
        .map_err(|_| "executor operation directory unreadable")?
        .next()
        .is_none()
    {
        return Ok(());
    }
    let client = Client::from_authenticated_config(
        state.executor_device_config(test_loopback),
        seal.as_bytes(),
    )?;
    let originals = client.state.list_write_originals()?;
    let mut open_active_prefixes: BTreeSet<(String, String, String)> = BTreeSet::new();
    let mut settled_active_turns: BTreeSet<(String, String, String)> = BTreeSet::new();

    for original in &originals {
        let response = client.lookup_typed(original).map_err(|_| {
            "blocked: unable to confirm OperationStore write original settlement before self-goal"
                .to_owned()
        })?;
        match &response.outcome {
            IntentOutcome::Received { .. }
            | IntentOutcome::Pending
            | IntentOutcome::Unknown
            | IntentOutcome::HistoryUnavailable => {
                return Err(
                    "blocked: unsettled OperationStore write original exists; recover before self-goal"
                        .into(),
                );
            }
            IntentOutcome::Committed { .. }
            | IntentOutcome::Rejected { .. }
            | IntentOutcome::Expired => (),
        }
        let is_committed = matches!(response.outcome, IntentOutcome::Committed { .. });
        match &original.signed_payload {
            WorldServicePayloadV1::Scheduler(signed) => match &signed.request.operation {
                SchedulerOperationV1::TaskProviderPrefix { context }
                    if is_committed && context.fence == state.active_fence =>
                {
                    open_active_prefixes.insert((
                        context.agent_session_id.clone(),
                        context.agent_turn_id.clone(),
                        context.decision_request_id.clone(),
                    ));
                }
                SchedulerOperationV1::TaskProviderFailure { context, .. }
                    if context.fence == state.active_fence =>
                {
                    settled_active_turns.insert((
                        context.agent_session_id.clone(),
                        context.agent_turn_id.clone(),
                        context.decision_request_id.clone(),
                    ));
                }
                _ => (),
            },
            WorldServicePayloadV1::Cognition(signed)
                if signed.request.task_fence.as_ref() == Some(&state.active_fence) =>
            {
                // Any verified terminal Cognition outcome (Committed, Rejected, or
                // Expired) closes this context; `outcome` itself refuses to close
                // a context once an original action exists.
                settled_active_turns.insert((
                    signed.request.request.agent_session_id.clone(),
                    signed.request.request.agent_turn_id.clone(),
                    signed.request.request.decision_request_id.clone(),
                ));
            }
            _ => (),
        }
    }
    if open_active_prefixes
        .iter()
        .any(|key| !settled_active_turns.contains(key))
    {
        return Err(
            "blocked: open committed TaskProviderPrefix (ContextReady) has no settled Action/Outcome; settle or retire before self-goal"
                .into(),
        );
    }
    Ok(())
}
