//! Self-owned autonomous entry, TOFU discovery trust pinning, self-goal
//! updates, and machine-sealed executor client opening with same-account
//! automatic re-login.
//!
//! Keeps `Identity / Owner / Executor` key vaults strictly separated inside a
//! single `0700` state directory sealed by a `0600` CSPRNG machine seal.
//! Excluded from human-delegated `runtime_broker` (`broker-call`) execution.

use crate::cold_entry::{self, ColdEntryPlan, Starter};
use crate::device_client::{Client, ExecutorDeviceConfig};
use crate::identity_client::{
    IDENTITY_PREFIX, IdentityClient, IdentityClientConfig, ParticipantClient,
    ParticipantClientConfig,
};
use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, OpenOptions, OpenOptionsExt};
use oasis7_agent_api::game::{
    DecimalU64, GameTaskFenceV1, GameTaskStatusV1, GoalContentV1, TaskContextAuthorityModeV1,
};
use oasis7_client_api::{
    world_service::{IntentOutcome, WorldIdentity},
    world_service_wire::{SchedulerOperationV1, WorldServicePayloadV1},
};
use oasis7_client_storage::{identity_store::OwnerControlStore, machine_seal, private_storage};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use zeroize::Zeroizing;

#[cfg(test)]
#[path = "self_entry_guard_tests.rs"]
mod guard_tests;
#[path = "self_entry_poll.rs"]
mod poll;
#[cfg(test)]
#[path = "self_entry_tests.rs"]
mod tests;

/// Immutable TOFU discovery pin persisted inside the `0700` self-owned state dir.
pub const TRUST_PIN_FILE: &str = "trust-pin.v1.json";

/// Non-secret self-owned metadata file updated atomically under workflow lock.
pub const SELF_STATE_FILE: &str = "self-state.v1.json";

const SELF_STATE_SCHEMA_REVISION: u32 = 1;
const MAX_SELF_METADATA_BYTES: usize = 65_536;
const DEFAULT_SELF_EXECUTOR_ID: &str = "self-owned-executor";

/// Immutable HTTPS `/entry/discovery` trust pin (TOFU on first init or explicit
/// pin override). Any subsequent drift fails closed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrustPinV1 {
    pub endpoint: String,
    pub audience: String,
    pub identity_service_id: String,
    pub environment_id: String,
    pub identity_instance_epoch: DecimalU64,
    pub world: WorldIdentity,
    pub world_service_public_key: String,
}

impl TrustPinV1 {
    fn validate(&self, test_loopback: bool) -> Result<(), String> {
        validate_endpoint(&self.endpoint, test_loopback)?;
        let audience =
            reqwest::Url::parse(&self.audience).map_err(|_| "invalid self-entry trust audience")?;
        if audience.scheme() != "https"
            || audience.origin().ascii_serialization() != self.audience
            || self.identity_service_id.is_empty()
            || self.identity_service_id.len() > 4096
            || self.environment_id.is_empty()
            || self.environment_id.len() > 4096
            || self.identity_instance_epoch.0 == 0
        {
            return Err("invalid self-entry trust pin".into());
        }
        self.world.validate().map_err(|e| e.to_string())?;
        validate_ed25519_public_key(&self.world_service_public_key)?;
        Ok(())
    }
}

/// Persisted non-secret metadata for a self-owned autonomous agent directory.
/// Contains zero private keys, unlock secrets, or session cookies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelfOwnedState {
    pub schema_revision: u32,
    pub endpoint: String,
    pub account_id: String,
    pub pin: TrustPinV1,
    pub participant_operation_id: String,
    pub active_login_operation_id: String,
    pub active_fence: GameTaskFenceV1,
    pub orchestration_directory: PathBuf,
    pub identity_directory: PathBuf,
    pub owner_directory: PathBuf,
    pub executor_vault_directory: PathBuf,
    pub executor_state_directory: PathBuf,
    pub executor_config_directory: PathBuf,
    #[serde(skip)]
    connect_proxy: Option<String>,
}

impl SelfOwnedState {
    fn identity_config(&self, test_loopback: bool) -> IdentityClientConfig {
        let _ = test_loopback;
        IdentityClientConfig {
            endpoint: self.pin.endpoint.clone(),
            identity_service_id: self.pin.identity_service_id.clone(),
            environment_id: self.pin.environment_id.clone(),
            audience: self.pin.audience.clone(),
            state_directory: self.identity_directory.clone(),
            connect_proxy: self.connect_proxy.clone(),
            #[cfg(test)]
            test_loopback,
        }
    }

    fn participant_config(&self, test_loopback: bool) -> ParticipantClientConfig {
        ParticipantClientConfig {
            identity: self.identity_config(test_loopback),
            identity_instance_epoch: self.pin.identity_instance_epoch,
            world: self.pin.world.clone(),
            trusted_world_service_key: self.pin.world_service_public_key.clone(),
            owner_state_directory: self.owner_directory.clone(),
        }
    }

    fn executor_device_config(&self, test_loopback: bool) -> ExecutorDeviceConfig {
        ExecutorDeviceConfig {
            authority_mode: Some(TaskContextAuthorityModeV1::NativeExecutorV1),
            identity: self.identity_config(test_loopback),
            login_operation: self.active_login_operation_id.clone(),
            executor_vault_directory: self.executor_vault_directory.clone(),
            service_public_key: self.pin.world_service_public_key.clone(),
            fence: self.active_fence.clone(),
            state_directory: self.executor_state_directory.clone(),
        }
    }

    fn validate_against_pin(&self, pin: &TrustPinV1, test_loopback: bool) -> Result<(), String> {
        if self.schema_revision != SELF_STATE_SCHEMA_REVISION
            || self.pin != *pin
            || self.endpoint != pin.endpoint
            || self.account_id.trim().is_empty()
            || self.account_id.len() > 128
        {
            return Err("action_required: self-owned state differs from pinned trust".into());
        }
        self.pin.validate(test_loopback)?;
        self.active_fence.validate()?;
        if self.active_fence.world_id != pin.world.world_id
            || self.active_fence.genesis_digest != pin.world.genesis_digest
        {
            return Err("action_required: self-owned active fence world drift".into());
        }
        Ok(())
    }
}

/// CLI usage for self-owned autonomous entry and goal updates.
pub(crate) const HELP: &str = "oasis7_game_client self-entry --endpoint <https://...> --state-dir <0700-dir> [--display-name <name>] [--starter claim|skip] --goal <text> [--connect-proxy http://host:port] [--service-public-key <key> | --world-service-public-key <key>]\noasis7_game_client self-goal --state-dir <0700-dir> --goal <text>\noasis7_game_client --self-dir <0700-dir> <command> [options]\nZero-intervention self-owned autonomous mode sealed by local 0600 CSPRNG machine seal (no stdin password, no plan.json). Excluded from human-delegated broker-call.";

/// Request parameters for zero-intervention self-owned autonomous entry.
#[derive(Debug, Clone)]
pub struct SelfEntryRequest {
    pub endpoint: String,
    pub state_dir: PathBuf,
    pub display_name: String,
    pub goal: GoalContentV1,
    pub claim_starter: bool,
    pub executor_id: Option<String>,
    pub explicit_pin: Option<TrustPinV1>,
    pub expected_service_public_key: Option<String>,
    pub connect_proxy: Option<String>,
}

/// Structured result of `self_entry`.
#[derive(Debug, Clone, Serialize)]
pub struct SelfEntryOutcome {
    pub stage: String,
    pub state: String,
    pub next_action: String,
    pub self_state: Option<SelfOwnedState>,
    pub raw_progress: Value,
}

/// Structured result of `self_goal`.
#[derive(Debug, Clone, Serialize)]
pub struct SelfGoalOutcome {
    pub stage: String,
    pub state: String,
    pub prepare_operation_id: String,
    pub publish_operation_id: String,
    pub active_fence: Option<GameTaskFenceV1>,
}

/// Executes or idempotently resumes self-owned autonomous entry using the local
/// `0700/0600` CSPRNG machine seal (zero `plan.json`, zero `stdin` password).
pub fn self_entry(request: SelfEntryRequest) -> Result<SelfEntryOutcome, String> {
    self_entry_inner(request, None, false)
}

pub(crate) fn run_self_entry(args: &[String]) -> Result<(), String> {
    let request = parse_self_entry_args(args)?;
    let outcome = self_entry(request)?;
    crate::device_client::print(&outcome)
}

pub(crate) fn run_self_goal(args: &[String]) -> Result<(), String> {
    let (state_dir, goal) = parse_self_goal_args(args)?;
    let outcome = self_goal(&state_dir, goal)?;
    crate::device_client::print(&outcome)
}

pub(crate) fn parse_self_entry_args(args: &[String]) -> Result<SelfEntryRequest, String> {
    if args.first().map(String::as_str) != Some("self-entry")
        || args.len() < 7
        || !(args.len() - 1).is_multiple_of(2)
    {
        return Err(HELP.into());
    }
    let mut opts = std::collections::BTreeMap::new();
    for pair in args[1..].chunks_exact(2) {
        let key = pair[0].as_str();
        if ![
            "--endpoint",
            "--state-dir",
            "--display-name",
            "--starter",
            "--goal",
            "--service-public-key",
            "--world-service-public-key",
            "--connect-proxy",
        ]
        .contains(&key)
            || opts.insert(key, pair[1].as_str()).is_some()
        {
            return Err("unsupported or duplicate self-entry option".into());
        }
    }
    if opts.contains_key("--service-public-key") && opts.contains_key("--world-service-public-key")
    {
        return Err(
            "specify at most one of --service-public-key or --world-service-public-key".into(),
        );
    }
    let endpoint = opts
        .get("--endpoint")
        .copied()
        .ok_or("missing --endpoint")?
        .to_owned();
    let state_dir = PathBuf::from(
        opts.get("--state-dir")
            .copied()
            .ok_or("missing --state-dir")?,
    );
    let goal_text = opts
        .get("--goal")
        .copied()
        .ok_or("missing --goal")?
        .to_owned();
    let display_name = opts
        .get("--display-name")
        .copied()
        .unwrap_or("self-owned-agent")
        .to_owned();
    let claim_starter = match opts.get("--starter").copied().unwrap_or("claim") {
        "claim" => true,
        "skip" => false,
        _ => return Err("--starter must be claim or skip".into()),
    };
    let expected_service_public_key = opts
        .get("--world-service-public-key")
        .or_else(|| opts.get("--service-public-key"))
        .map(|v| (*v).to_owned());
    if let Some(key) = &expected_service_public_key {
        validate_ed25519_public_key(key)?;
    }
    let goal = GoalContentV1 {
        goal_text,
        soft_constraints: Vec::new(),
    };
    goal.validate().map_err(str::to_owned)?;
    Ok(SelfEntryRequest {
        endpoint,
        state_dir,
        display_name,
        goal,
        claim_starter,
        executor_id: None,
        explicit_pin: None,
        expected_service_public_key,
        connect_proxy: opts.get("--connect-proxy").map(|v| (*v).to_owned()),
    })
}

pub(crate) fn parse_self_goal_args(args: &[String]) -> Result<(PathBuf, GoalContentV1), String> {
    if args.first().map(String::as_str) != Some("self-goal")
        || args.len() != 5
        || !(args.len() - 1).is_multiple_of(2)
    {
        return Err(HELP.into());
    }
    let mut opts = std::collections::BTreeMap::new();
    for pair in args[1..].chunks_exact(2) {
        let key = pair[0].as_str();
        if !["--state-dir", "--goal"].contains(&key) || opts.insert(key, pair[1].as_str()).is_some()
        {
            return Err("unsupported or duplicate self-goal option".into());
        }
    }
    let state_dir = PathBuf::from(
        opts.get("--state-dir")
            .copied()
            .ok_or("missing --state-dir")?,
    );
    let goal = GoalContentV1 {
        goal_text: opts
            .get("--goal")
            .copied()
            .ok_or("missing --goal")?
            .to_owned(),
        soft_constraints: Vec::new(),
    };
    goal.validate().map_err(str::to_owned)?;
    Ok((state_dir, goal))
}

fn self_entry_inner(
    request: SelfEntryRequest,
    audience_override: Option<&str>,
    test_loopback: bool,
) -> Result<SelfEntryOutcome, String> {
    let _ = test_loopback;
    request.goal.validate().map_err(str::to_owned)?;
    if let Some(key) = &request.expected_service_public_key {
        validate_ed25519_public_key(key)?;
    }
    if let Some(proxy) = &request.connect_proxy {
        crate::identity_client::validate_connect_proxy(&request.endpoint, proxy)?;
    }
    let seal = machine_seal::load_or_create(&request.state_dir)?;
    let orchestration_dir = request.state_dir.join("orchestration");
    // Once the encrypted plan exists, all retries retain its original route.
    let existing_plan = if orchestration_dir
        .try_exists()
        .map_err(|_| "self-entry orchestration path unavailable")?
    {
        Some(open_orchestration(
            &orchestration_dir,
            seal.as_bytes(),
            test_loopback,
        )?)
    } else {
        None
    };
    let connect_proxy = match &existing_plan {
        Some((_, immutable)) => {
            let saved = &immutable.plan.entry.identity.connect_proxy;
            if request.connect_proxy.is_some() && &request.connect_proxy != saved {
                return Err("action_required: proxy differs from original self-entry plan".into());
            }
            saved.clone()
        }
        None => request.connect_proxy,
    };
    let pin = pin_or_verify_trust_inner(
        &request.state_dir,
        &request.endpoint,
        request.explicit_pin.as_ref(),
        request.expected_service_public_key.as_deref(),
        connect_proxy.as_deref(),
        audience_override,
        test_loopback,
    )?;

    let identity_dir = request.state_dir.join("identity");
    let owner_dir = request.state_dir.join("owner");
    let executor_vault_dir = request.state_dir.join("executor");
    let executor_state_dir = request.state_dir.join("operations");
    let executor_config_dir = request.state_dir.join("exports");

    if existing_plan.is_none() {
        let executor_id = request
            .executor_id
            .unwrap_or_else(|| DEFAULT_SELF_EXECUTOR_ID.to_owned());
        let plan = ColdEntryPlan {
            owner_approved: true,
            entry: ParticipantClientConfig {
                identity: IdentityClientConfig {
                    endpoint: pin.endpoint.clone(),
                    identity_service_id: pin.identity_service_id.clone(),
                    environment_id: pin.environment_id.clone(),
                    audience: pin.audience.clone(),
                    state_directory: identity_dir.clone(),
                    connect_proxy: connect_proxy.clone(),
                    #[cfg(test)]
                    test_loopback,
                },
                identity_instance_epoch: pin.identity_instance_epoch,
                world: pin.world.clone(),
                trusted_world_service_key: pin.world_service_public_key.clone(),
                owner_state_directory: owner_dir.clone(),
            },
            orchestration_directory: orchestration_dir.clone(),
            executor_vault_directory: executor_vault_dir.clone(),
            executor_state_directory: executor_state_dir.clone(),
            executor_config_directory: executor_config_dir.clone(),
            display_name: request.display_name,
            starter: if request.claim_starter {
                Starter::Claim
            } else {
                Starter::Skip
            },
            executor_id,
            delegation_generation: DecimalU64(1),
            delegation_nonce: DecimalU64(1),
            goal: request.goal,
        };
        cold_entry::initialize(plan, seal.as_bytes())?;
    }

    let (store, immutable) = match existing_plan {
        Some(plan) => plan,
        None => open_orchestration(&orchestration_dir, seal.as_bytes(), test_loopback)?,
    };
    let _lock = store.lock_workflow()?;
    verify_plan_matches_pin(&immutable.plan, &pin)?;

    let allow_skip_blocked_starter = !request.claim_starter;
    let progress = poll::poll_pending_stages(poll::SelfPollBudget::self_entry_default(), || {
        cold_entry::execution::execute_with_starter_override(
            &store,
            &immutable,
            seal.as_bytes(),
            allow_skip_blocked_starter,
        )
    })?;
    let stage = progress["stage"].as_str().unwrap_or("unknown").to_owned();
    let state_str = progress["state"].as_str().unwrap_or("unknown").to_owned();
    let next_action = progress["next_action"]
        .as_str()
        .unwrap_or("reconcile_original")
        .to_owned();

    if stage != "complete" || state_str != "confirmed" {
        return Ok(SelfEntryOutcome {
            stage,
            state: state_str,
            next_action,
            self_state: None,
            raw_progress: progress,
        });
    }

    let account_id: String = store
        .read_original(cold_entry::SCOPE, cold_entry::PLAN, "registered-account")?
        .ok_or("self-entry registered account missing after completion")?;
    let selection = cold_entry::login::selection(&store, &immutable)?;
    let participant = ParticipantClient::new(immutable.plan.entry.clone(), seal.as_bytes())?;
    let current = participant.current_owner(&immutable.operations[2], &selection.active)?;
    let task = current
        .task
        .ok_or("self-entry canonical task unavailable after completion")?;
    let active_fence = GameTaskFenceV1::from_control(&task);
    active_fence.validate()?;
    if active_fence.world_id != pin.world.world_id
        || active_fence.genesis_digest != pin.world.genesis_digest
    {
        return Err("action_required: self-entry canonical task world mismatch".into());
    }

    let self_state = SelfOwnedState {
        schema_revision: SELF_STATE_SCHEMA_REVISION,
        endpoint: pin.endpoint.clone(),
        account_id,
        pin,
        participant_operation_id: immutable.operations[2].clone(),
        active_login_operation_id: selection.active,
        active_fence,
        orchestration_directory: immutable.plan.orchestration_directory.clone(),
        identity_directory: immutable.plan.entry.identity.state_directory.clone(),
        owner_directory: immutable.plan.entry.owner_state_directory.clone(),
        executor_vault_directory: immutable.plan.executor_vault_directory.clone(),
        executor_state_directory: immutable.plan.executor_state_directory.clone(),
        executor_config_directory: immutable.plan.executor_config_directory.clone(),
        connect_proxy,
    };
    let root_dir = private_storage::open_root(&request.state_dir)?;
    atomic_replace_private_json(&root_dir, SELF_STATE_FILE, &self_state)?;

    Ok(SelfEntryOutcome {
        stage,
        state: state_str,
        next_action: "ready_for_self_dir_gameplay".into(),
        self_state: Some(self_state),
        raw_progress: progress,
    })
}

fn open_orchestration(
    orchestration_dir: &Path,
    password: &[u8],
    test_loopback: bool,
) -> Result<(OwnerControlStore, cold_entry::ImmutablePlan), String> {
    #[cfg(test)]
    if test_loopback {
        return cold_entry::open_with_test_loopback(orchestration_dir, password, true);
    }
    let _ = test_loopback;
    cold_entry::open(orchestration_dir, password)
}

/// Updates the self-owned agent's active goal after verifying zero unsettled
/// `OperationStore` write originals, publishing via the self-owned
/// `OwnerControlStore`, verifying the canonical `GameTaskFenceV1`, and
/// atomically refreshing `SelfOwnedState`.
pub fn self_goal(state_dir: &Path, goal: GoalContentV1) -> Result<SelfGoalOutcome, String> {
    self_goal_inner(state_dir, goal, false)
}

#[cfg(test)]
pub(crate) fn self_goal_with_test_loopback(
    state_dir: &Path,
    goal: GoalContentV1,
    test_loopback: bool,
) -> Result<SelfGoalOutcome, String> {
    self_goal_inner(state_dir, goal, test_loopback)
}

fn self_goal_inner(
    state_dir: &Path,
    goal: GoalContentV1,
    test_loopback: bool,
) -> Result<SelfGoalOutcome, String> {
    goal.validate().map_err(str::to_owned)?;
    let seal = machine_seal::load_existing(state_dir)?;
    let (orchestration, _lock, mut state) =
        open_locked_self_state(state_dir, &seal, test_loopback, true)?;
    ensure_valid_self_session_locked(state_dir, &orchestration, &mut state, &seal, test_loopback)?;

    // 1. Fail closed if any unsettled OperationStore write original exists.
    verify_zero_unsettled_write_originals(&state, &seal, test_loopback)?;

    // 2. Persist or idempotently resume pending self-goal operation IDs before network send.
    let root_dir = private_storage::open_root(state_dir)?;
    let (prepare_op, publish_op) = match poll::load_pending_self_goal(&root_dir)? {
        Some(pending) => {
            if pending.goal != goal {
                return Err(
                    "action_required: pending self-goal exists with different content; resume or settle original self-goal first"
                        .into(),
                );
            }
            (pending.prepare_operation_id, pending.publish_operation_id)
        }
        None => {
            let prepare_op = cold_entry::random_operation()?;
            let publish_op = cold_entry::random_operation()?;
            let pending =
                poll::PendingSelfGoalV1::new(prepare_op.clone(), publish_op.clone(), goal.clone());
            poll::save_pending_self_goal(&root_dir, &pending)?;
            (prepare_op, publish_op)
        }
    };

    // 3. Prepare + publish via the self-owned OwnerControlStore with bounded pending polling.
    let participant =
        ParticipantClient::new(state.participant_config(test_loopback), seal.as_bytes())?;
    participant.prepare_goal(
        &state.participant_operation_id,
        &state.active_login_operation_id,
        &prepare_op,
        goal.clone(),
    )?;
    let progress = poll::poll_pending_self_goal(poll::SelfPollBudget::self_goal_default(), || {
        participant.publish_prepared_goal(
            &state.participant_operation_id,
            &state.active_login_operation_id,
            &publish_op,
            &prepare_op,
        )
    })?;
    if progress.state != "confirmed" {
        return Ok(SelfGoalOutcome {
            stage: progress.stage,
            state: progress.state,
            prepare_operation_id: prepare_op,
            publish_operation_id: publish_op,
            active_fence: None,
        });
    }

    // 4. Verify canonical GameTaskFenceV1 & active goal content, atomically update state, then clear pending record.
    let current = participant.current_owner(
        &state.participant_operation_id,
        &state.active_login_operation_id,
    )?;
    let task = current
        .task
        .ok_or("canonical task unavailable after self-goal publication")?;
    if task.world_id != state.pin.world.world_id
        || task.genesis_digest != state.pin.world.genesis_digest
        || task.task_id != state.active_fence.task_id
        || task.agent_id != state.active_fence.agent_id
        || task.owner_public_key != state.active_fence.owner_public_key
        || task.task_status != GameTaskStatusV1::Active
        || task.active_goal_revision.0 <= state.active_fence.active_goal_revision.0
    {
        return Err("action_required: canonical task fence drift after self-goal".into());
    }
    let read_goal = participant.read_current_goal(
        &state.participant_operation_id,
        &state.active_login_operation_id,
    )?;
    let active = read_goal
        .active_goal
        .ok_or("canonical private goal unavailable after self-goal")?;
    if read_goal.control != task
        || active.owner_proof.request.client_operation_id != prepare_op
        || active.owner_proof.request.content != goal
        || task.active_goal_revision != active.owner_proof.request.goal_revision
    {
        return Err("action_required: canonical goal differs from self-goal original".into());
    }

    let new_fence = GameTaskFenceV1::from_control(&task);
    new_fence.validate()?;
    state.active_fence = new_fence.clone();
    atomic_replace_private_json(&root_dir, SELF_STATE_FILE, &state)?;
    poll::clear_pending_self_goal(&root_dir)?;

    Ok(SelfGoalOutcome {
        stage: "goal_publish".into(),
        state: "confirmed".into(),
        prepare_operation_id: prepare_op,
        publish_operation_id: publish_op,
        active_fence: Some(new_fence),
    })
}

/// Opens `ExecutorGatewayContext`-backed `Client` directly from a self-owned
/// `0700` state directory using its `0600` machine seal (zero `stdin`
/// password). Automatically performs same-account re-login when the session
/// cookie is missing/expired and fails closed on any account or world drift.
pub fn open_self_owned_client(state_dir: &Path) -> Result<Client, String> {
    open_self_owned_client_inner(state_dir, false)
}

#[cfg(test)]
pub(crate) fn open_self_owned_client_with_test_loopback(
    state_dir: &Path,
    test_loopback: bool,
) -> Result<Client, String> {
    open_self_owned_client_inner(state_dir, test_loopback)
}

fn open_self_owned_client_inner(state_dir: &Path, test_loopback: bool) -> Result<Client, String> {
    let seal = machine_seal::load_existing(state_dir)?;
    // Skip redundant /entry/discovery on routine gameplay calls; signed world
    // responses are cryptographically verified against the immutable pin, and
    // live discovery is re-verified whenever auto-relogin triggers.
    let (orchestration, _lock, mut state) =
        open_locked_self_state(state_dir, &seal, test_loopback, false)?;
    ensure_valid_self_session_locked(state_dir, &orchestration, &mut state, &seal, test_loopback)?;
    Client::from_authenticated_config(state.executor_device_config(test_loopback), seal.as_bytes())
}

fn open_locked_self_state(
    state_dir: &Path,
    seal: &machine_seal::MachineSeal,
    test_loopback: bool,
    verify_live_discovery: bool,
) -> Result<(OwnerControlStore, std::fs::File, SelfOwnedState), String> {
    let orchestration_dir = state_dir.join("orchestration");
    let (orchestration, immutable) =
        open_orchestration(&orchestration_dir, seal.as_bytes(), test_loopback)?;
    let lock = orchestration.lock_workflow()?;
    let mut state = load_and_verify_state(state_dir, test_loopback)?;
    verify_plan_matches_pin(&immutable.plan, &state.pin)?;
    if state.orchestration_directory != orchestration_dir
        || state.identity_directory != immutable.plan.entry.identity.state_directory
    {
        return Err("action_required: self-owned orchestration directory drift".into());
    }
    state.connect_proxy = immutable.plan.entry.identity.connect_proxy;
    if verify_live_discovery {
        verify_live_discovery_matches_pin(
            &state.pin,
            state.connect_proxy.as_deref(),
            test_loopback,
        )?;
    }
    Ok((orchestration, lock, state))
}

/// Reads persisted `SelfOwnedState` from `state_dir` without network I/O.
pub fn load_self_owned_state(state_dir: &Path) -> Result<SelfOwnedState, String> {
    let _seal = machine_seal::load_existing(state_dir)?;
    let root_dir = private_storage::open_root(state_dir)?;
    let pin: TrustPinV1 = read_private_json(&root_dir, TRUST_PIN_FILE)?;
    let state: SelfOwnedState = read_private_json(&root_dir, SELF_STATE_FILE)?;
    state.validate_against_pin(&pin, false)?;
    Ok(state)
}

fn load_and_verify_state(state_dir: &Path, test_loopback: bool) -> Result<SelfOwnedState, String> {
    let root_dir = private_storage::open_root(state_dir)?;
    let pin: TrustPinV1 = read_private_json(&root_dir, TRUST_PIN_FILE)?;
    let state: SelfOwnedState = read_private_json(&root_dir, SELF_STATE_FILE)?;
    state.validate_against_pin(&pin, test_loopback)?;
    Ok(state)
}

fn verify_live_discovery_matches_pin(
    pin: &TrustPinV1,
    connect_proxy: Option<&str>,
    test_loopback: bool,
) -> Result<(), String> {
    let live = discover_trust_pin(
        &pin.endpoint,
        Some(&pin.audience),
        connect_proxy,
        test_loopback,
    )?;
    if live != *pin {
        return Err("action_required: entry discovery drifted from immutable trust pin".into());
    }
    Ok(())
}

fn ensure_valid_self_session_locked(
    state_dir: &Path,
    orchestration: &OwnerControlStore,
    state: &mut SelfOwnedState,
    seal: &machine_seal::MachineSeal,
    test_loopback: bool,
) -> Result<(), String> {
    let registered: String = orchestration
        .read_original(cold_entry::SCOPE, cold_entry::PLAN, "registered-account")?
        .ok_or("action_required: original registered account binding missing")?;
    if registered != state.account_id {
        return Err(
            "action_required: self-owned account differs from original registration".into(),
        );
    }
    let identity = IdentityClient::new(state.identity_config(test_loopback), seal.as_bytes())?;
    match identity.current_account(&state.active_login_operation_id) {
        Ok(account_id) => {
            if account_id != state.account_id {
                return Err(
                    "action_required: authenticated account differs from pinned registration"
                        .into(),
                );
            }
            Ok(())
        }
        Err(err) if is_relogin_eligible(&err) => {
            verify_live_discovery_matches_pin(
                &state.pin,
                state.connect_proxy.as_deref(),
                test_loopback,
            )?;
            let new_login_op = cold_entry::random_operation()?;
            let progress = identity.login(&new_login_op)?;
            if progress.state != "confirmed" {
                return Err(format!(
                    "action_required: same-account auto-relogin did not confirm ({})",
                    progress.state
                ));
            }
            if progress.account_id.as_deref() != Some(state.account_id.as_str()) {
                return Err(
                    "action_required: auto-relogin account differs from original registration"
                        .into(),
                );
            }
            let verified = identity.current_account(&new_login_op)?;
            if verified != state.account_id {
                return Err(
                    "action_required: auto-relogin session account differs from original registration"
                        .into(),
                );
            }
            state.active_login_operation_id = new_login_op;
            let root_dir = private_storage::open_root(state_dir)?;
            atomic_replace_private_json(&root_dir, SELF_STATE_FILE, state)?;
            Ok(())
        }
        Err(other) => Err(other),
    }
}

fn is_relogin_eligible(error: &str) -> bool {
    error.starts_with("action_required: explicit fresh identity login")
        || error.starts_with("authentication_failed;")
        || error.starts_with("ceremony_expired;")
}

fn verify_zero_unsettled_write_originals(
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

/// Discovers `/entry/discovery` and persists or verifies the immutable TOFU
/// trust pin in `state_dir/trust-pin.v1.json`.
pub fn pin_or_verify_trust(
    state_dir: &Path,
    endpoint: &str,
    explicit_pin: Option<&TrustPinV1>,
) -> Result<TrustPinV1, String> {
    pin_or_verify_trust_inner(state_dir, endpoint, explicit_pin, None, None, None, false)
}

#[cfg(test)]
pub(crate) fn pin_or_verify_trust_with_test_loopback(
    state_dir: &Path,
    endpoint: &str,
    explicit_pin: Option<&TrustPinV1>,
    audience_override: Option<&str>,
    test_loopback: bool,
) -> Result<TrustPinV1, String> {
    pin_or_verify_trust_inner(
        state_dir,
        endpoint,
        explicit_pin,
        None,
        None,
        audience_override,
        test_loopback,
    )
}

fn pin_or_verify_trust_inner(
    state_dir: &Path,
    endpoint: &str,
    explicit_pin: Option<&TrustPinV1>,
    expected_service_public_key: Option<&str>,
    connect_proxy: Option<&str>,
    audience_override: Option<&str>,
    test_loopback: bool,
) -> Result<TrustPinV1, String> {
    let dir = private_storage::open_root(state_dir)?;
    match dir.symlink_metadata(Path::new(TRUST_PIN_FILE)) {
        Ok(_) => {
            let pinned: TrustPinV1 = read_private_json(&dir, TRUST_PIN_FILE)?;
            pinned.validate(test_loopback)?;
            if pinned.endpoint != endpoint {
                return Err("action_required: endpoint differs from immutable trust pin".into());
            }
            if let Some(expected_key) = expected_service_public_key
                && pinned.world_service_public_key != expected_key
            {
                return Err(
                    "action_required: service public key differs from immutable TOFU pin".into(),
                );
            }
            if let Some(explicit) = explicit_pin
                && explicit != &pinned
            {
                return Err(
                    "action_required: explicit trust pin differs from immutable TOFU pin".into(),
                );
            }
            let live = discover_trust_pin(
                &pinned.endpoint,
                Some(&pinned.audience),
                connect_proxy,
                test_loopback,
            )?;
            if live != pinned {
                return Err(
                    "action_required: entry discovery drifted from immutable trust pin".into(),
                );
            }
            Ok(pinned)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            // Never silently create a TOFU pin inside an already-initialized
            // directory (only the machine seal itself may pre-exist).
            for entry in dir
                .entries()
                .map_err(|_| "self-entry state directory unreadable")?
            {
                let entry = entry.map_err(|_| "self-entry state directory unreadable")?;
                if entry.file_name().to_str() != Some(machine_seal::SEAL_FILE_NAME) {
                    return Err(
                        "action_required: trust pin missing in initialized self-entry directory"
                            .into(),
                    );
                }
            }
            let discovered =
                discover_trust_pin(endpoint, audience_override, connect_proxy, test_loopback)?;
            if let Some(expected_key) = expected_service_public_key
                && discovered.world_service_public_key != expected_key
            {
                return Err(
                    "action_required: entry discovery service public key differs from explicit pin"
                        .into(),
                );
            }
            if let Some(explicit) = explicit_pin {
                explicit.validate(test_loopback)?;
                if explicit != &discovered {
                    return Err(
                        "action_required: entry discovery differs from explicit trust pin".into(),
                    );
                }
            }
            let bytes =
                serde_json::to_vec_pretty(&discovered).map_err(|_| "trust pin encoding failed")?;
            if bytes.len() > MAX_SELF_METADATA_BYTES {
                return Err("trust pin exceeds size bound".into());
            }
            private_storage::publish_immutable(&dir, TRUST_PIN_FILE, &bytes)?;
            let winner: TrustPinV1 = read_private_json(&dir, TRUST_PIN_FILE)?;
            if winner != discovered {
                return Err("action_required: concurrent trust pin mismatch".into());
            }
            Ok(winner)
        }
        Err(_) => Err("trust pin filesystem operation failed".into()),
    }
}

fn discover_trust_pin(
    endpoint: &str,
    audience_override: Option<&str>,
    connect_proxy: Option<&str>,
    test_loopback: bool,
) -> Result<TrustPinV1, String> {
    validate_endpoint(endpoint, test_loopback)?;
    let client = crate::identity_client::hosted_http_client(endpoint, connect_proxy)?;
    let pending = client.get(format!("{endpoint}{IDENTITY_PREFIX}/entry/discovery"));
    let response = crate::request_deadline::bound(pending, Duration::from_secs(10))?
        .send()
        .map_err(|_| "entry discovery unavailable")?;
    if response.status() != reqwest::StatusCode::OK {
        return Err("entry discovery unavailable".into());
    }
    let mut bytes = Vec::new();
    response
        .take(MAX_SELF_METADATA_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "entry discovery unavailable")?;
    if bytes.len() > MAX_SELF_METADATA_BYTES {
        return Err("entry discovery exceeds bound".into());
    }
    let value: Value =
        oasis7_agent_api::game::parse_request(&bytes).map_err(|_| "invalid entry discovery")?;
    if value["api_version"] != 2
        || value["ok"] != true
        || value["schema_revision"] != 1
        || !value["phase_capabilities"].is_object()
        || !value["runtime_profiles"].is_array()
    {
        return Err("entry discovery schema mismatch".into());
    }
    for phase in [
        "machine_registration",
        "participant_registration",
        "owner_control",
        "executor_control",
    ] {
        if value["phase_capabilities"][phase] != true {
            return Err("unsupported: entry discovery missing required phase capability".into());
        }
    }
    let identity_service_id = value["identity"]["service_id"]
        .as_str()
        .ok_or("entry discovery missing identity service_id")?
        .to_owned();
    let environment_id = value["identity"]["environment_id"]
        .as_str()
        .ok_or("entry discovery missing identity environment_id")?
        .to_owned();
    let epoch_str = value["identity"]["instance_epoch"]
        .as_str()
        .ok_or("entry discovery missing identity instance_epoch")?;
    let epoch: u64 = epoch_str
        .parse()
        .map_err(|_| "entry discovery invalid identity instance_epoch")?;
    let world: WorldIdentity = serde_json::from_value(value["world"].clone())
        .map_err(|_| "entry discovery invalid world identity")?;
    let world_service_public_key = value["world_service_public_key"]
        .as_str()
        .ok_or("entry discovery missing world_service_public_key")?
        .to_owned();

    let audience = match audience_override {
        Some(a) => a.to_owned(),
        None => endpoint.to_owned(),
    };
    let pin = TrustPinV1 {
        endpoint: endpoint.to_owned(),
        audience,
        identity_service_id,
        environment_id,
        identity_instance_epoch: DecimalU64(epoch),
        world,
        world_service_public_key,
    };
    pin.validate(test_loopback)?;
    Ok(pin)
}

fn verify_plan_matches_pin(plan: &ColdEntryPlan, pin: &TrustPinV1) -> Result<(), String> {
    if plan.entry.identity.endpoint != pin.endpoint
        || plan.entry.identity.audience != pin.audience
        || plan.entry.identity.identity_service_id != pin.identity_service_id
        || plan.entry.identity.environment_id != pin.environment_id
        || plan.entry.identity_instance_epoch != pin.identity_instance_epoch
        || plan.entry.world != pin.world
        || plan.entry.trusted_world_service_key != pin.world_service_public_key
    {
        return Err(
            "action_required: stored cold-entry plan differs from immutable trust pin".into(),
        );
    }
    Ok(())
}

fn validate_endpoint(endpoint: &str, test_loopback: bool) -> Result<(), String> {
    let url = reqwest::Url::parse(endpoint).map_err(|_| "invalid self-entry endpoint")?;
    let loopback = cfg!(test)
        && test_loopback
        && url.scheme() == "http"
        && url.host_str().is_some_and(|h| {
            h.parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
        });
    if (!loopback && url.scheme() != "https")
        || url.origin().ascii_serialization() != endpoint
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("self-entry endpoint must be an exact trusted HTTPS origin".into());
    }
    Ok(())
}

fn validate_ed25519_public_key(hex_key: &str) -> Result<(), String> {
    if hex_key.len() != 64
        || !hex_key
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("noncanonical world service public key".into());
    }
    let bytes: [u8; 32] = hex::decode(hex_key)
        .map_err(|_| "invalid world service public key")?
        .try_into()
        .map_err(|_| "invalid world service public key")?;
    let vk = ed25519_dalek::VerifyingKey::from_bytes(&bytes)
        .map_err(|_| "invalid world service public key")?;
    if vk.is_weak() {
        return Err("weak world service public key rejected".into());
    }
    Ok(())
}

fn read_private_json<T: serde::de::DeserializeOwned>(dir: &Dir, name: &str) -> Result<T, String> {
    let bytes = Zeroizing::new(private_storage::read_private(
        dir,
        name,
        MAX_SELF_METADATA_BYTES,
    )?);
    oasis7_agent_api::game::parse_request(&bytes)
        .map_err(|_| format!("invalid self-owned metadata file: {name}"))
}

fn atomic_replace_private_json<T: Serialize>(
    dir: &Dir,
    name: &str,
    value: &T,
) -> Result<(), String> {
    private_storage::private_directory(dir)?;
    let bytes =
        serde_json::to_vec_pretty(value).map_err(|_| "self-owned metadata encode failed")?;
    if bytes.len() > MAX_SELF_METADATA_BYTES {
        return Err("self-owned metadata exceeds size bound".into());
    }
    let mut nonce = [0u8; 16];
    getrandom::fill(&mut nonce).map_err(|_| "self-owned metadata randomness unavailable")?;
    let temp = format!(".{name}.{}.tmp", hex::encode(nonce));
    let mut options = OpenOptions::new();
    options
        .write(true)
        .create_new(true)
        .mode(0o600)
        .follow(FollowSymlinks::No);
    let mut file = dir
        .open_with(&temp, &options)
        .map_err(|_| "self-owned metadata temporary creation failed")?;
    let result = (|| -> Result<(), String> {
        file.write_all(&bytes)
            .map_err(|_| "self-owned metadata write failed")?;
        file.sync_all()
            .map_err(|_| "self-owned metadata sync failed")?;
        dir.rename(&temp, dir, name)
            .map_err(|_| "self-owned metadata atomic rename failed")?;
        sync_directory(dir)
    })();
    if result.is_err() {
        let _ = dir.remove_file(&temp);
    }
    result
}

fn sync_directory(dir: &Dir) -> Result<(), String> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .follow(FollowSymlinks::No)
        .custom_flags(libc::O_DIRECTORY);
    dir.open_with(".", &options)
        .map_err(|_| "self-owned directory sync open failed")?
        .sync_all()
        .map_err(|_| "self-owned directory sync failed".into())
}
