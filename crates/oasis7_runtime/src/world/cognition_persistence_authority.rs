use super::super::cognition_persistence_validation::cognition_validation;
use super::{CognitionRuntimeAuthority, World, canonical_runtime_binding_digest};
use crate::cognition::{finality_binding_is_legal, world_state_binding_digest_v1};
use crate::cognition_recovery::RuntimeCognitionBaseBindingV1;
use crate::cognition_scheduler::{CognitionScheduler, SchedulerWakeV1};
use crate::cognition_wake::{AgentContinuation, ContinuationStatusV1};
use crate::error::WorldError;
use oasis7_agent_api::Digest32;
use oasis7_agent_api::RuntimeBindingV1;
use serde_json::Value as JsonValue;

/// Borrow the complete original authority header until its manifest and state
/// digests have been checked at their existing positions.
pub(in crate::world) struct CognitionAuthorityHeader<'a> {
    pub(in crate::world) world_id: &'a str,
    pub(in crate::world) branch_id: &'a str,
    pub(in crate::world) finality_status: &'a str,
    pub(in crate::world) finality_epoch: u64,
    pub(in crate::world) reorg_epoch: u64,
    pub(in crate::world) finality_block_hash: Option<&'a str>,
    binding: &'a serde_json::Map<String, JsonValue>,
}

pub(in crate::world) enum CognitionAuthorityHeaderError<E> {
    Invalid(&'static str),
    Read(E),
}

impl<'a> CognitionAuthorityHeader<'a> {
    pub(in crate::world) fn read<E>(
        cognition: &'a JsonValue,
        configured_world: &str,
        mut pay: impl FnMut(usize, &str) -> Result<(), E>,
    ) -> Result<Self, CognitionAuthorityHeaderError<E>> {
        use CognitionAuthorityHeaderError::{Invalid, Read};
        const INVALID: &str = "runtime_binding_invalid";
        pay(
            cognition.as_object().map_or(0, |object| object.len()),
            "runtime_binding",
        )
        .map_err(Read)?;
        let binding = cognition
            .get("runtime_binding")
            .and_then(JsonValue::as_object)
            .ok_or(Invalid("runtime_binding_missing"))?;
        let mut field =
            |name: &str| -> Result<Option<&'a JsonValue>, CognitionAuthorityHeaderError<E>> {
                pay(binding.len(), name).map_err(Read)?;
                let value = binding.get(name);
                if let Some(text) = value.and_then(JsonValue::as_str) {
                    pay(0, text).map_err(Read)?;
                }
                Ok(value)
            };
        let read_text = |value: Option<&'a JsonValue>| {
            value
                .and_then(JsonValue::as_str)
                .filter(|value| !value.trim().is_empty())
                .ok_or(Invalid(INVALID))
        };
        let read_number =
            |value: Option<&JsonValue>| value.and_then(JsonValue::as_u64).ok_or(Invalid(INVALID));
        let world_id = read_text(field("world_id")?)?;
        let branch_id = read_text(field("branch_id")?)?;
        if configured_world != "unbound" && configured_world != world_id {
            return Err(Invalid("runtime_world_id_mismatch"));
        }
        let finality_status = read_text(field("finality_status")?)?;
        let finality_epoch = read_number(field("finality_epoch")?)?;
        let reorg_epoch = read_number(field("reorg_epoch")?)?;
        let finality_block_hash = match field("finality_block_hash")? {
            None | Some(JsonValue::Null) => None,
            Some(JsonValue::String(hash)) => Some(hash.as_str()),
            _ => return Err(Invalid("recovery_pending")),
        };
        if !finality_binding_is_legal(finality_status, finality_block_hash) {
            return Err(Invalid(INVALID));
        }
        Ok(Self {
            world_id,
            branch_id,
            finality_status,
            finality_epoch,
            reorg_epoch,
            finality_block_hash,
            binding,
        })
    }

    pub(in crate::world) fn matches_manifest<E>(
        &self,
        digest: &str,
        mut pay: impl FnMut(usize, &str) -> Result<(), E>,
    ) -> Result<bool, E> {
        pay(self.binding.len(), "runtime_manifest_hash")?;
        pay(0, digest)?;
        Ok(self
            .binding
            .get("runtime_manifest_hash")
            .and_then(JsonValue::as_str)
            == Some(digest))
    }
}

impl World {
    pub fn current_cognition_base_binding(
        &self,
    ) -> Result<RuntimeCognitionBaseBindingV1, WorldError> {
        let authority = self.current_cognition_runtime_authority()?;
        Ok(self.cognition_runtime_base_binding(&authority))
    }
    pub fn cognition(&self) -> &JsonValue {
        &self.cognition
    }

    pub(super) fn current_cognition_runtime_authority(
        &self,
    ) -> Result<CognitionRuntimeAuthority, WorldError> {
        let hot = |_, _: &str| Ok::<_, std::convert::Infallible>(());
        let header = CognitionAuthorityHeader::read(
            &self.cognition,
            &self.chain_resource_manifest().world_id,
            hot,
        )
        .map_err(|failure| match failure {
            CognitionAuthorityHeaderError::Invalid(code) => cognition_validation(code),
            CognitionAuthorityHeaderError::Read(never) => match never {},
        })?;
        let runtime_manifest_hash = self.current_manifest_hash()?;
        match header.matches_manifest(&runtime_manifest_hash, hot) {
            Ok(true) => {}
            Ok(false) => return Err(cognition_validation("runtime_manifest_mismatch")),
            Err(never) => match never {},
        }
        Ok(CognitionRuntimeAuthority {
            world_id: header.world_id.to_owned(),
            branch_id: header.branch_id.to_owned(),
            finality_epoch: header.finality_epoch,
            finality_block_hash: header.finality_block_hash.map(str::to_owned),
            finality_status: header.finality_status.to_owned(),
            reorg_epoch: header.reorg_epoch,
            runtime_manifest_hash,
            base_world_hash: self.current_state_root_hash()?,
        })
    }

    pub(super) fn cognition_runtime_base_binding(
        &self,
        authority: &CognitionRuntimeAuthority,
    ) -> RuntimeCognitionBaseBindingV1 {
        RuntimeCognitionBaseBindingV1 {
            world_id: authority.world_id.clone(),
            branch_id: authority.branch_id.clone(),
            finality_epoch: authority.finality_epoch,
            finality_block_hash: authority.finality_block_hash.clone(),
            finality_status: authority.finality_status.clone(),
            base_tick: self.state.time,
            base_world_hash: world_state_binding_digest_v1(
                &authority.world_id,
                &authority.branch_id,
                authority.finality_epoch,
                authority.finality_block_hash.as_deref(),
                &authority.finality_status,
                self.state.time,
                &authority.base_world_hash,
                authority.reorg_epoch,
                &authority.runtime_manifest_hash,
            ),
            reorg_epoch: authority.reorg_epoch,
            runtime_manifest_hash: canonical_runtime_binding_digest(
                &authority.runtime_manifest_hash,
            ),
        }
    }

    pub fn current_cognition_runtime_binding(&self) -> Result<RuntimeBindingV1, WorldError> {
        let authority = self.current_cognition_runtime_authority()?;
        let base = self.cognition_runtime_base_binding(&authority);
        let binding = RuntimeBindingV1 {
            world_id: base.world_id.clone(),
            branch_id: base.branch_id.clone(),
            finality_epoch: base.finality_epoch,
            finality_block_hash: base.finality_block_hash.clone().map(Digest32::from),
            finality_status: base.finality_status.clone(),
            base_tick: base.base_tick,
            base_world_hash: Digest32::from(base.base_world_hash.clone()),
            reorg_epoch: base.reorg_epoch,
            runtime_manifest_hash: Digest32::from(base.runtime_manifest_hash.clone()),
        };
        binding
            .validate()
            .map_err(|error| cognition_validation(error.code()))?;
        Ok(binding)
    }

    /// Expose only validated, non-terminal Runtime continuation records to a
    /// production adapter. The JSON projection remains an internal storage
    /// detail and cannot be used as an authority substitute.
    pub fn active_cognition_continuations(&self) -> Result<Vec<AgentContinuation>, WorldError> {
        self.cognition_continuations_typed()?
            .into_iter()
            .filter(|continuation| {
                !matches!(
                    continuation.status,
                    ContinuationStatusV1::Completed
                        | ContinuationStatusV1::Cancelled
                        | ContinuationStatusV1::Invalidated
                        | ContinuationStatusV1::Expired
                        | ContinuationStatusV1::Rejected
                )
            })
            .map(normalize_cognition_continuation)
            .collect()
    }

    /// Read back one exact durable wake identity from the scheduler and
    /// enforce its World/continuation binding before returning it.
    pub fn cognition_wake_readback(
        &self,
        wake_id: &str,
    ) -> Result<Option<SchedulerWakeV1>, WorldError> {
        if wake_id.trim().is_empty() {
            return Err(cognition_validation("wake_id_invalid"));
        }
        let Some(state) = self
            .cognition
            .get("scheduler_state")
            .filter(|state| !state.is_null())
        else {
            return Ok(None);
        };
        let scheduler_state = self.hydrate_legacy_wake_request_digests(state)?;
        let scheduler = CognitionScheduler::from_snapshot_json(scheduler_state)
            .map_err(|error| cognition_validation(error.code()))?;
        let Some(wake) = scheduler.wake_by_id(wake_id) else {
            return Ok(None);
        };
        self.validate_cognition_wake_binding(&wake)?;
        Ok(Some(wake))
    }
}

/// Normalize one sparse legacy continuation into the typed authority view.
/// Older snapshots omitted the Runtime-issued status digest; deriving it from
/// the durable continuation fields makes that record eligible for identity
/// hydration while leaving the persisted sparse projection unchanged.
fn normalize_cognition_continuation(
    mut continuation: AgentContinuation,
) -> Result<AgentContinuation, WorldError> {
    if continuation.continuation_status_digest.is_none() {
        continuation.refresh_status_digest();
    }
    continuation
        .validate_authoritative()
        .map_err(|error| cognition_validation(error.code()))?;
    Ok(continuation)
}
