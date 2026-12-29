use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::{
    MembershipRevocationDeadLetterReplayPolicyState,
    MembershipRevocationDeadLetterReplayPolicyStore,
    MembershipRevocationDeadLetterReplayScheduleState,
    MembershipRevocationDeadLetterReplayStateStore, normalized_schedule_key,
};
use crate::error::WorldError;

#[derive(Debug, Clone, Default)]
pub struct InMemoryMembershipRevocationDeadLetterReplayStateStore {
    states:
        Arc<Mutex<BTreeMap<(String, String), MembershipRevocationDeadLetterReplayScheduleState>>>,
}

impl InMemoryMembershipRevocationDeadLetterReplayStateStore {
    pub fn new() -> Self {
        Self::default()
    }
}

#[derive(Debug, Clone, Default)]
pub struct InMemoryMembershipRevocationDeadLetterReplayPolicyStore {
    states: Arc<Mutex<BTreeMap<(String, String), MembershipRevocationDeadLetterReplayPolicyState>>>,
}

impl InMemoryMembershipRevocationDeadLetterReplayPolicyStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl MembershipRevocationDeadLetterReplayPolicyStore
    for InMemoryMembershipRevocationDeadLetterReplayPolicyStore
{
    fn load_policy_state(
        &self,
        world_id: &str,
        node_id: &str,
    ) -> Result<MembershipRevocationDeadLetterReplayPolicyState, WorldError> {
        crate::util::load_scoped_state(
            &self.states,
            normalized_schedule_key(world_id, node_id)?,
            "membership revocation dead-letter replay policy state lock poisoned",
        )
    }

    fn save_policy_state(
        &self,
        world_id: &str,
        node_id: &str,
        state: &MembershipRevocationDeadLetterReplayPolicyState,
    ) -> Result<(), WorldError> {
        crate::util::save_scoped_state(
            &self.states,
            normalized_schedule_key(world_id, node_id)?,
            state,
            "membership revocation dead-letter replay policy state lock poisoned",
        )
    }
}

impl MembershipRevocationDeadLetterReplayStateStore
    for InMemoryMembershipRevocationDeadLetterReplayStateStore
{
    fn load_state(
        &self,
        world_id: &str,
        node_id: &str,
    ) -> Result<MembershipRevocationDeadLetterReplayScheduleState, WorldError> {
        crate::util::load_scoped_state(
            &self.states,
            normalized_schedule_key(world_id, node_id)?,
            "membership revocation dead-letter replay state lock poisoned",
        )
    }

    fn save_state(
        &self,
        world_id: &str,
        node_id: &str,
        state: &MembershipRevocationDeadLetterReplayScheduleState,
    ) -> Result<(), WorldError> {
        crate::util::save_scoped_state(
            &self.states,
            normalized_schedule_key(world_id, node_id)?,
            state,
            "membership revocation dead-letter replay state lock poisoned",
        )
    }
}

#[derive(Debug, Clone)]
pub struct FileMembershipRevocationDeadLetterReplayStateStore {
    root_dir: PathBuf,
}

impl FileMembershipRevocationDeadLetterReplayStateStore {
    pub fn new(root_dir: impl Into<PathBuf>) -> Result<Self, WorldError> {
        let root_dir = root_dir.into();
        fs::create_dir_all(&root_dir)?;
        Ok(Self { root_dir })
    }

    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    fn state_path(&self, world_id: &str, node_id: &str) -> Result<PathBuf, WorldError> {
        let (world_id, node_id) = normalized_schedule_key(world_id, node_id)?;
        Ok(self.root_dir.join(format!(
            "{world_id}.{node_id}.revocation-dead-letter-replay-state.json"
        )))
    }
}

#[derive(Debug, Clone)]
pub struct FileMembershipRevocationDeadLetterReplayPolicyStore {
    root_dir: PathBuf,
}

impl FileMembershipRevocationDeadLetterReplayPolicyStore {
    pub fn new(root_dir: impl Into<PathBuf>) -> Result<Self, WorldError> {
        let root_dir = root_dir.into();
        fs::create_dir_all(&root_dir)?;
        Ok(Self { root_dir })
    }

    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    fn state_path(&self, world_id: &str, node_id: &str) -> Result<PathBuf, WorldError> {
        let (world_id, node_id) = normalized_schedule_key(world_id, node_id)?;
        Ok(self.root_dir.join(format!(
            "{world_id}.{node_id}.revocation-dead-letter-replay-policy-state.json"
        )))
    }
}

impl MembershipRevocationDeadLetterReplayStateStore
    for FileMembershipRevocationDeadLetterReplayStateStore
{
    fn load_state(
        &self,
        world_id: &str,
        node_id: &str,
    ) -> Result<MembershipRevocationDeadLetterReplayScheduleState, WorldError> {
        crate::util::read_json_or_default(&self.state_path(world_id, node_id)?)
    }

    fn save_state(
        &self,
        world_id: &str,
        node_id: &str,
        state: &MembershipRevocationDeadLetterReplayScheduleState,
    ) -> Result<(), WorldError> {
        crate::util::write_compact_json_to_path(state, &self.state_path(world_id, node_id)?)
    }
}

impl MembershipRevocationDeadLetterReplayPolicyStore
    for FileMembershipRevocationDeadLetterReplayPolicyStore
{
    fn load_policy_state(
        &self,
        world_id: &str,
        node_id: &str,
    ) -> Result<MembershipRevocationDeadLetterReplayPolicyState, WorldError> {
        crate::util::read_json_or_default(&self.state_path(world_id, node_id)?)
    }

    fn save_policy_state(
        &self,
        world_id: &str,
        node_id: &str,
        state: &MembershipRevocationDeadLetterReplayPolicyState,
    ) -> Result<(), WorldError> {
        crate::util::write_compact_json_to_path(state, &self.state_path(world_id, node_id)?)
    }
}
