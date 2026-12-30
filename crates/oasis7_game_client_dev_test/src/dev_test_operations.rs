//! Fixed write tools and one durable transaction for usage and original-operation association.
use crate::dev_test_service::Config;
use serde::Deserialize;
use std::collections::BTreeMap;

pub use oasis7_custody_core::dev_test::usage_key;
pub use oasis7_custody_core::dev_test::{Arguments, Call, Original, Scope};
use oasis7_custody_core::dev_test::{Ledger, valid_id};
#[derive(Deserialize)]
#[serde(untagged)]
enum Stored {
    Legacy(u64),
    Current(Ledger),
}
fn transaction<T>(
    config: &Config,
    caller: &str,
    update: impl FnOnce(&mut Ledger) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    use std::{
        io::{Read, Write},
        os::unix::{
            fs::{MetadataExt, OpenOptionsExt},
            io::AsRawFd,
        },
    };
    let directory = &config.usage_directory;
    let metadata =
        std::fs::symlink_metadata(directory).map_err(|_| "usage_directory_unavailable")?;
    if !metadata.is_dir()
        || metadata.mode() & 0o077 != 0
        || metadata.uid() != unsafe { libc::geteuid() }
    {
        return Err("private_usage_directory_required");
    }
    crate::runtime_broker::trusted_ancestors(&directory.join("ledger"))
        .map_err(|_| "usage_directory_untrusted")?;
    let key = usage_key(&config.grant_id, caller);
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(directory.join(format!("{key}.lock")))
        .map_err(|_| "usage_lock_failed")?;
    loop {
        crate::request_deadline::remaining().map_err(|_| "admission_deadline_exceeded")?;
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            break;
        }
        let error = std::io::Error::last_os_error();
        if !matches!(
            error.kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
        ) {
            return Err("usage_lock_failed");
        }
        let pause = std::time::Duration::from_millis(5);
        let remaining =
            crate::request_deadline::remaining().map_err(|_| "admission_deadline_exceeded")?;
        std::thread::sleep(remaining.map_or(pause, |time| time.min(pause)));
    }
    let path = directory.join(format!("{key}.json"));
    let marker = directory.join(format!("{key}.initialized"));
    let mut ledger = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)
    {
        Ok(file) => {
            let metadata = file.metadata().map_err(|_| "usage_unavailable")?;
            if !metadata.is_file()
                || metadata.uid() != unsafe { libc::geteuid() }
                || metadata.mode() & 0o077 != 0
                || metadata.len() > 4194304
            {
                return Err("invalid_usage_record");
            }
            let mut bytes = Vec::new();
            file.take(4194305)
                .read_to_end(&mut bytes)
                .map_err(|_| "usage_unavailable")?;
            if bytes.len() > 4194304 {
                return Err("invalid_usage_record");
            }
            match serde_json::from_slice::<Stored>(&bytes).map_err(|_| "invalid_usage_record")? {
                Stored::Legacy(used) => Ledger {
                    version: 1,
                    used,
                    operations: BTreeMap::new(),
                },
                Stored::Current(record) if record.version == 1 => record,
                _ => return Err("unsupported_usage_record"),
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if std::fs::symlink_metadata(&marker).is_ok() {
                return Err("usage_record_missing_unknown");
            }
            Ledger {
                version: 1,
                ..Ledger::default()
            }
        }
        Err(_) => return Err("usage_unavailable"),
    };
    crate::request_deadline::remaining().map_err(|_| "admission_deadline_exceeded")?;
    let result = update(&mut ledger)?;
    let bytes = serde_json::to_vec(&ledger).map_err(|_| "usage_encoding_failed")?;
    if bytes.len() > 4194304 {
        return Err("operation_capacity_exhausted");
    }
    // A durable initialization marker precedes the first ledger commit. A crash
    // in that window fails closed; a missing initialized ledger never means zero.
    if std::fs::symlink_metadata(&marker).is_err() {
        let marker_file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&marker)
            .map_err(|_| "usage_marker_failed")?;
        marker_file.sync_all().map_err(|_| "usage_marker_failed")?;
        std::fs::File::open(directory)
            .and_then(|file| file.sync_all())
            .map_err(|_| "usage_marker_failed")?;
    }
    let temp = directory.join(format!("{key}.pending"));
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&temp)
        .map_err(|_| "usage_write_failed")?;
    file.write_all(&bytes)
        .and_then(|_| file.sync_all())
        .map_err(|_| "usage_write_failed")?;
    std::fs::rename(temp, path).map_err(|_| "usage_write_failed")?;
    std::fs::File::open(directory)
        .and_then(|file| file.sync_all())
        .map_err(|_| "usage_write_failed")?;
    Ok(result)
}
pub(crate) fn admit_read(config: &Config, caller: &str) -> Result<(), &'static str> {
    admit_read_checked(config, caller, || Ok(config.max_calls))
}
pub(crate) fn admit_read_checked(
    config: &Config,
    caller: &str,
    current_limit: impl FnOnce() -> Result<u64, &'static str>,
) -> Result<(), &'static str> {
    transaction(config, caller, |ledger| {
        if ledger.used >= current_limit()? {
            return Err("call_limit_exhausted");
        }
        ledger.used += 1;
        Ok(())
    })
}
/// Replay never allocates or sends: it returns the same recorded native identity.
#[cfg(test)]
pub(crate) fn admit(
    config: &Config,
    caller: &str,
    scope: &Scope,
    call: &Call,
) -> Result<(Original, bool), &'static str> {
    admit_resolving(config, caller, scope, call, |_| Ok(None))
}
pub fn admit_resolving(
    config: &Config,
    caller: &str,
    scope: &Scope,
    call: &Call,
    mut history: impl FnMut(&str) -> Result<Option<Original>, &'static str>,
) -> Result<(Original, bool), &'static str> {
    if !valid_id(&call.request_id) {
        return Err("invalid_request_id");
    }
    transaction(config, caller, |ledger| {
        ledger.admit(
            &config.grant_id,
            caller,
            scope,
            call,
            config.max_calls,
            &mut history,
        )
    })
}
pub fn observe(
    config: &Config,
    caller: &str,
    call: &Call,
    observation: serde_json::Value,
) -> Result<(), &'static str> {
    transaction(config, caller, |ledger| ledger.observe(call, observation))
}

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    Conflict,
    Unavailable,
}
impl From<String> for Failure {
    fn from(_: String) -> Self {
        Self::Unavailable
    }
}
fn verified_active_goal(
    fence: &oasis7_agent_api::game::GameTaskFenceV1,
    snapshot: &oasis7_client_api::world_service::task_context::GoalExecutionSnapshotV1,
) -> Result<serde_json::Value, Failure> {
    snapshot.validate().map_err(|_| Failure::Unavailable)?;
    if &oasis7_agent_api::game::GameTaskFenceV1::from_control(&snapshot.control) != fence {
        return Err(Failure::Conflict);
    }
    Ok(serde_json::json!({
        "content": snapshot.active_goal.owner_proof.request.content,
        "source": {
            "task_fence": fence,
            "active_goal_reference": snapshot.control.active_goal_reference,
            "owner_public_key": snapshot.active_goal.owner_proof.request.owner_public_key,
            "read_commit": snapshot.read_commit,
            "activation_commit": snapshot.activation_commit,
        }
    }))
}
fn context_observation(
    operation: &str,
    response: oasis7_client_api::world_service::IntentResponse<serde_json::Value>,
    captured: Result<oasis7_client_api::world_service::task_context::CapturedTaskContextV1, String>,
) -> serde_json::Value {
    if let Ok(captured) = captured
        && let Ok(goal) = verified_active_goal(
            &captured.prepared.identity.fence,
            &captured.prepared.snapshot,
        )
    {
        return serde_json::json!({
            "native_context":operation,"operation":response,
            "usable_context":true,"context_state":"verified",
            "context":captured.prepared.identity,"active_goal":goal,
            "actor_observation":captured.prepared.snapshot.actor_observation,
            "native_authority":captured.current_public_context.native_authority,
        });
    }
    // The canonical operation result is independent from current private-context
    // usability. Expiry/unavailable goal proof cannot erase a known commit.
    serde_json::json!({"native_context":operation,"operation":response,
        "usable_context":false,"context_state":"unavailable"})
}
fn context_reply(original: &Original, mut value: serde_json::Value) -> serde_json::Value {
    // Old journal entries lacking provenance are conservatively query-only.
    if original.historical_lookup_only && matches!(original.arguments, Arguments::Lookup { .. }) {
        value["lookup_only"] = serde_json::json!(true);
        value["usable_for_write"] = serde_json::json!(false);
        value["usable_context"] = serde_json::json!(false);
        value["context_state"] = serde_json::json!("historical_lookup_only");
    }
    value
}
fn verify_cached(
    client: &crate::device_client::Client,
    original: &Original,
    request: &oasis7_client_api::world_service::SubmitIntentRequest<
        oasis7_client_api::world_service_wire::WorldServicePayloadV1,
    >,
) -> Result<(), Failure> {
    use crate::operation_store::ClientStateKind;
    use oasis7_client_api::world_service_wire::{SchedulerOperationV1, WorldServicePayloadV1};
    if client.world.world_id != original.scope.world
        || client.world.genesis_digest != original.scope.genesis_digest
        || client.agent != original.scope.agent
        || client.public_key != original.scope.executor
    {
        return Err(Failure::Conflict);
    }
    if let WorldServicePayloadV1::Cognition(signed) = &request.signed_payload {
        let target = match &original.arguments {
            Arguments::Move { to, .. } => {
                if original
                    .native_action
                    .is_some_and(|expected| expected != *to)
                {
                    return Err(Failure::Conflict);
                }
                *to
            }
            _ => original.native_action.ok_or(Failure::Unavailable)?,
        };
        let expected = oasis7_agent_api::world_action::Action::MoveAgent {
            agent_id: original.scope.agent.clone(),
            to: oasis7_agent_api::world_action::GeoPos::new(target[0], target[1], target[2]),
        };
        if signed.request.action != expected {
            return Err(Failure::Conflict);
        }
    } else if original.native_kind == "action" {
        return Err(Failure::Conflict);
    }
    let prefix = client
        .cached_intent(ClientStateKind::Prefix, &original.native_context)?
        .ok_or(Failure::Unavailable)?;
    let WorldServicePayloadV1::Scheduler(signed) = &prefix.signed_payload else {
        return Err(Failure::Conflict);
    };
    let SchedulerOperationV1::TaskProviderPrefix { context } = &signed.request.operation else {
        return Err(Failure::Conflict);
    };
    if let Some(identity) = &original.native_context_identity {
        if identity != context {
            return Err(Failure::Conflict);
        }
    } else if original.native_kind == "action" {
        return Err(Failure::Unavailable);
    }
    let fence =
        blake3::hash(&serde_json::to_vec(&context.fence).map_err(|_| Failure::Unavailable)?)
            .to_hex()
            .to_string();
    if fence != original.scope.fence_digest
        || context.fence.agent_id != original.scope.agent
        || context
            .fence
            .executor_binding
            .as_ref()
            .is_none_or(|binding| binding.executor_public_key != original.scope.executor)
    {
        return Err(Failure::Conflict);
    }
    let prepare = client
        .state
        .read_client_state(ClientStateKind::Prepare, &original.native_context)?
        .ok_or(Failure::Unavailable)?;
    let crate::operation_store::ClientStateV1::ContextPrepare(prepare) = prepare else {
        return Err(Failure::Conflict);
    };
    if prepare.subject_public_key != original.scope.executor
        || prepare.request.client_operation_id != original.native_context
        || prepare.request.fence != context.fence
    {
        return Err(Failure::Conflict);
    }
    if let WorldServicePayloadV1::Cognition(signed) = &request.signed_payload {
        let cognition = &signed.request;
        let identity = &cognition.request;
        if cognition.task_fence.as_ref() != Some(&context.fence)
            || identity.agent_id != context.fence.agent_id
            || identity.agent_session_id != context.agent_session_id
            || identity.agent_turn_id != context.agent_turn_id
            || identity.decision_request_id != context.decision_request_id
            || identity.retry_seq != context.retry_seq
            || identity.transport_attempt != context.transport_attempt
            || identity.request_digest != context.request_commitment
            || identity.context_digest != context.context_commitment
        {
            return Err(Failure::Conflict);
        }
    } else if request != &prefix {
        return Err(Failure::Conflict);
    }
    Ok(())
}

pub fn execute(
    client: &crate::device_client::Client,
    original: &Original,
    fresh: bool,
    deadline: std::time::Instant,
) -> Result<serde_json::Value, Failure> {
    use crate::operation_store::ClientStateKind;
    use oasis7_client_api::world_service::IntentOutcome;
    let operation = &original.native_context;
    if fresh {
        match &original.arguments {
            Arguments::Context => {
                if client
                    .state
                    .read_client_state(ClientStateKind::Prepare, operation)?
                    .is_some()
                    || client
                        .cached_intent(ClientStateKind::Prefix, operation)?
                        .is_some()
                {
                    return Err(Failure::Unavailable);
                }
                let prefix = client.prefix_until(operation, deadline)?;
                verify_cached(client, original, &prefix)?;
                let result = client.submit_and_poll_until(&prefix, deadline)?;
                if matches!(result.outcome, IntentOutcome::Committed { .. }) {
                    return Ok(context_reply(
                        original,
                        context_observation(
                            operation,
                            result,
                            client.captured_until(operation, deadline),
                        ),
                    ));
                }
                return serde_json::to_value(result).map_err(|_| Failure::Unavailable);
            }
            Arguments::Move { to, .. } => {
                if let Some(cached) = client.cached_intent(ClientStateKind::Action, operation)? {
                    verify_cached(client, original, &cached)?;
                    return serde_json::to_value(client.lookup_until(&cached, deadline)?)
                        .map_err(|_| Failure::Unavailable);
                }
                let action = oasis7_agent_api::world_action::Action::MoveAgent {
                    agent_id: client.agent.clone(),
                    to: oasis7_agent_api::world_action::GeoPos::new(to[0], to[1], to[2]),
                };
                let result = client.submit_new_action_until(operation, action, deadline);
                if result.is_err()
                    && let Some(cached) =
                        client.cached_intent(ClientStateKind::Action, operation)?
                {
                    verify_cached(client, original, &cached)?;
                }
                return serde_json::to_value(result?).map_err(|_| Failure::Unavailable);
            }
            Arguments::Lookup { .. } => {}
        }
    }
    let kind = if original.native_kind == "prefix" {
        ClientStateKind::Prefix
    } else {
        ClientStateKind::Action
    };
    let Some(request) = client.cached_intent(kind, operation)? else {
        return Ok(
            serde_json::json!({"status":"unknown","native_context":operation,"next":"retain_original_operation"}),
        );
    };
    verify_cached(client, original, &request)?;
    crate::device_client::Client::check_tool_deadline(Some(deadline))?;
    let response = client.lookup_until(&request, deadline)?;
    if original.native_kind == "prefix"
        && matches!(response.outcome, IntentOutcome::Committed { .. })
    {
        return Ok(context_reply(
            original,
            context_observation(
                operation,
                response,
                client.captured_until(operation, deadline),
            ),
        ));
    }
    serde_json::to_value(response).map_err(|_| Failure::Unavailable)
}

#[cfg(test)]
#[path = "dev_test_operations_tests.rs"]
mod tests;
