use std::time::{Duration, Instant};

use cap_std::fs::Dir;
use oasis7_agent_api::game::GoalContentV1;
use oasis7_client_storage::private_storage;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::entry_owner_client::EntryOwnerProgress;

use super::{atomic_replace_private_json, read_private_json, sync_directory};

pub(super) const SELF_PENDING_GOAL_FILE: &str = "pending-self-goal.json";
const PENDING_SELF_GOAL_SCHEMA_REVISION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PendingSelfGoalV1 {
    pub(super) schema_revision: u32,
    pub(super) prepare_operation_id: String,
    pub(super) publish_operation_id: String,
    pub(super) goal: GoalContentV1,
}

impl PendingSelfGoalV1 {
    pub(super) fn new(
        prepare_operation_id: String,
        publish_operation_id: String,
        goal: GoalContentV1,
    ) -> Self {
        Self {
            schema_revision: PENDING_SELF_GOAL_SCHEMA_REVISION,
            prepare_operation_id,
            publish_operation_id,
            goal,
        }
    }

    fn validate(&self) -> Result<(), String> {
        if self.schema_revision != PENDING_SELF_GOAL_SCHEMA_REVISION {
            return Err("unsupported pending self-goal schema revision".into());
        }
        if self.prepare_operation_id.trim().is_empty()
            || self.publish_operation_id.trim().is_empty()
        {
            return Err("invalid pending self-goal operation ids".into());
        }
        self.goal.validate().map_err(str::to_owned)
    }
}

pub(super) fn load_pending_self_goal(dir: &Dir) -> Result<Option<PendingSelfGoalV1>, String> {
    private_storage::private_directory(dir)?;
    match dir.symlink_metadata(SELF_PENDING_GOAL_FILE) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("pending self-goal metadata unavailable".into()),
        Ok(_) => {}
    }
    let pending: PendingSelfGoalV1 = read_private_json(dir, SELF_PENDING_GOAL_FILE)?;
    pending.validate()?;
    Ok(Some(pending))
}

pub(super) fn save_pending_self_goal(dir: &Dir, pending: &PendingSelfGoalV1) -> Result<(), String> {
    pending.validate()?;
    atomic_replace_private_json(dir, SELF_PENDING_GOAL_FILE, pending)
}

pub(super) fn clear_pending_self_goal(dir: &Dir) -> Result<(), String> {
    private_storage::private_directory(dir)?;
    match dir.remove_file(SELF_PENDING_GOAL_FILE) {
        Ok(()) => sync_directory(dir),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err("pending self-goal cleanup failed".into()),
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct SelfPollBudget {
    pub(super) max_polls_per_stage: usize,
    pub(super) max_stage_wait: Duration,
    pub(super) max_total_wait: Duration,
    pub(super) initial_backoff: Duration,
    pub(super) max_backoff: Duration,
}

impl SelfPollBudget {
    pub(super) fn self_entry_default() -> Self {
        #[cfg(test)]
        {
            Self {
                max_polls_per_stage: 8,
                max_stage_wait: Duration::from_secs(2),
                max_total_wait: Duration::from_secs(5),
                initial_backoff: Duration::from_millis(5),
                max_backoff: Duration::from_millis(10),
            }
        }
        #[cfg(not(test))]
        {
            Self {
                max_polls_per_stage: 25,
                max_stage_wait: Duration::from_secs(45),
                max_total_wait: Duration::from_secs(180),
                initial_backoff: Duration::from_secs(1),
                max_backoff: Duration::from_secs(3),
            }
        }
    }

    pub(super) fn self_goal_default() -> Self {
        #[cfg(test)]
        {
            Self {
                max_polls_per_stage: 6,
                max_stage_wait: Duration::from_secs(2),
                max_total_wait: Duration::from_secs(2),
                initial_backoff: Duration::from_millis(5),
                max_backoff: Duration::from_millis(10),
            }
        }
        #[cfg(not(test))]
        {
            Self {
                max_polls_per_stage: 20,
                max_stage_wait: Duration::from_secs(45),
                max_total_wait: Duration::from_secs(45),
                initial_backoff: Duration::from_secs(1),
                max_backoff: Duration::from_secs(3),
            }
        }
    }
}

/// Polls an idempotent multi-stage `self-entry` runner while it reports
/// `state == "pending"`, resetting per-stage wait whenever `stage` advances.
pub(super) fn poll_pending_stages<F>(budget: SelfPollBudget, mut step: F) -> Result<Value, String>
where
    F: FnMut() -> Result<Value, String>,
{
    let total_start = Instant::now();
    let mut stage_start = total_start;
    let mut last_stage: Option<String> = None;
    let mut stage_polls = 0usize;
    let mut backoff = budget.initial_backoff;

    loop {
        let progress = step()?;
        let stage = progress["stage"].as_str().unwrap_or("unknown");
        let state = progress["state"].as_str().unwrap_or("unknown");
        if state != "pending" {
            return Ok(progress);
        }

        if last_stage.as_deref() != Some(stage) {
            last_stage = Some(stage.to_owned());
            stage_start = Instant::now();
            stage_polls = 1;
            backoff = budget.initial_backoff;
        } else {
            stage_polls += 1;
        }

        let total_elapsed = total_start.elapsed();
        let stage_elapsed = stage_start.elapsed();
        if stage_polls >= budget.max_polls_per_stage
            || stage_elapsed >= budget.max_stage_wait
            || total_elapsed >= budget.max_total_wait
        {
            return Ok(progress);
        }

        let remaining_stage = budget.max_stage_wait.saturating_sub(stage_elapsed);
        let remaining_total = budget.max_total_wait.saturating_sub(total_elapsed);
        let sleep_for = backoff.min(remaining_stage).min(remaining_total);
        if sleep_for.is_zero() {
            return Ok(progress);
        }
        std::thread::sleep(sleep_for);
        backoff = backoff.saturating_mul(2).min(budget.max_backoff);
    }
}

/// Polls `publish_prepared_goal` while it reports `state == "pending"`.
pub(super) fn poll_pending_self_goal<F>(
    budget: SelfPollBudget,
    mut step: F,
) -> Result<EntryOwnerProgress, String>
where
    F: FnMut() -> Result<EntryOwnerProgress, String>,
{
    let start = Instant::now();
    let mut polls = 0usize;
    let mut backoff = budget.initial_backoff;

    loop {
        let progress = step()?;
        polls += 1;
        if progress.state != "pending" {
            return Ok(progress);
        }
        let elapsed = start.elapsed();
        if polls >= budget.max_polls_per_stage || elapsed >= budget.max_stage_wait {
            return Ok(progress);
        }
        let remaining = budget.max_stage_wait.saturating_sub(elapsed);
        let sleep_for = backoff.min(remaining);
        if sleep_for.is_zero() {
            return Ok(progress);
        }
        std::thread::sleep(sleep_for);
        backoff = backoff.saturating_mul(2).min(budget.max_backoff);
    }
}
