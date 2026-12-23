//! dark: #10349. Durable outcomes of *already verified* participant control operations.
//!
//! This reducer neither verifies signatures nor admits a player. No active writer
//! calls it. The runtime must refuse nonempty snapshots until every write path
//! checks the same control generation. Never put this table in the participant
//! policy predecessor digest or the evictable service result cache.
use super::participant::ParticipantEntryPolicyV1;
use super::participant_policy::policy_digest;
use super::request_digest;
use oasis7_agent_api::game::GameParticipantReceiptV1;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub mod proof;
#[cfg(test)]
mod tests;
pub mod transaction;

/// Only fingerprints of public device keys and accepted proof references
/// belong here. The authenticated account and issuer are pinned by the row.
pub type Fingerprint = [u8; 32];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub enum ApprovalV1 {
    Single {
        device: Fingerprint,
        handover_id: String,
    },
    AuthenticatedDevice,
}

/// A grant is addressed by the operation id of its creation. There is no
/// generic permission bitset: this slice covers only manual production on one
/// existing task. Task authority and quote approval must still be checked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProductionGrantV1 {
    pub approval: ApprovalV1,
    pub task_id: String,
    pub max_batches: u64,
    pub valid_from: u64,
    pub valid_until: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub enum ControlChangeV1 {
    Grant(ProductionGrantV1),
    Handover {
        grant_id: String,
        device: Fingerprint,
    },
    Consume {
        grant_id: String,
        device: Fingerprint,
        task_id: String,
        batches: u64,
    },
    Revoke {
        grant_id: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlRequestV1 {
    pub operation_id: String,
    pub expected_generation: u64,
    /// Digest of the immutable authorized operation, not a session token.
    pub evidence_digest: Fingerprint,
    pub change: ControlChangeV1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlOutcomeV1 {
    pub committed_tick: u64,
    pub generation: u64,
    pub cumulative_batches: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    request: ControlRequestV1,
    outcome: ControlOutcomeV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct History {
    // The complete receipt commits to the actual Agent, Owner binding,
    // generation, public key and namespace even for imported participants.
    binding_digest: String,
    // This includes the trusted issuer, policy generation and instance epoch.
    policy_digest: String,
    records: Vec<Record>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Usage {
    revoked: bool,
    consumed: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Projection {
    generation: u64,
    current: Option<(String, Fingerprint)>,
    grants: BTreeMap<String, Usage>,
    positions: BTreeMap<String, usize>,
    latest_grant: Option<usize>,
}

/// Only the ordered receipts are persisted. Derived indexes are reconstructed
/// once at decode, never by scanning the history on each command or tick.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct ParticipantControlV1 {
    history: History,
    #[serde(skip)]
    index: Projection,
}

impl<'de> Deserialize<'de> for ParticipantControlV1 {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        History::deserialize(deserializer)?
            .try_into()
            .map_err(serde::de::Error::custom)
    }
}

impl TryFrom<History> for ParticipantControlV1 {
    type Error = String;

    fn try_from(history: History) -> Result<Self, String> {
        if history.records.is_empty() {
            return Err("empty participant control history".into());
        }
        let mut index = Projection::default();
        for (pos, record) in history.records.iter().enumerate() {
            let actual = index.append(
                &history.records[..pos],
                &record.request,
                record.outcome.committed_tick,
            )?;
            if actual != record.outcome {
                return Err("participant control outcome mismatch".into());
            }
        }
        Ok(Self { history, index })
    }
}

pub fn binding_digest(binding: &GameParticipantReceiptV1) -> Result<String, String> {
    request_digest("participant-control-binding-v1", binding)
}

/// Only the currently usable, already committed production scope. Never a
/// capability. Reads do not consume quota, issue a lease or expose past keys.
#[derive(Debug, PartialEq, Eq)]
pub struct CurrentProduction<'a> {
    pub device: Fingerprint,
    pub grant_id: &'a str,
    pub task_id: &'a str,
    pub remaining_batches: u64,
    pub valid_until: u64,
}

pub struct HandoverOffer<'a> {
    pub grant_id: &'a str,
    pub grant: &'a ProductionGrantV1,
    pub remaining_batches: u64,
}

impl ParticipantControlV1 {
    /// Offer only the most recent grant. Never silently fall back to an
    /// earlier permission after a later approval expires or is withdrawn.
    pub fn handover_offer(&self, tick: u64) -> Option<HandoverOffer<'_>> {
        let records = &self.history.records;
        if records.last()?.outcome.committed_tick > tick {
            return None;
        }
        let id = &records.get(self.index.latest_grant?)?.request.operation_id;
        let (grant, generation) = self.index.grant(records, id, tick).ok()?;
        let usage = self.index.grants.get(id)?;
        if usage.revoked || usage.consumed >= grant.max_batches {
            return None;
        }
        if let ApprovalV1::Single { handover_id, .. } = &grant.approval
            && (generation != self.generation() || self.index.positions.contains_key(handover_id))
        {
            return None;
        }
        Some(HandoverOffer {
            grant_id: id,
            grant,
            remaining_batches: grant.max_batches - usage.consumed,
        })
    }

    /// Call after validating the row against the current registration and
    /// policy. The derived indexes are rebuilt on decode. Do not replay all
    /// historical grants to resolve the selected account on every login.
    pub fn current_production(&self, tick: u64) -> Option<CurrentProduction<'_>> {
        let (grant_id, device) = self.index.current.as_ref()?;
        let (grant, _) = self
            .index
            .grant(&self.history.records, grant_id, tick)
            .ok()?;
        // Reuse actual spend admission for one batch, including revocation,
        // expiry, time regression and exhaustion. The simulation is read only.
        let after = self
            .projected_production_spend(
                self.generation(),
                *device,
                grant_id,
                &grant.task_id,
                1,
                tick,
            )
            .ok()?;
        Some(CurrentProduction {
            device: *device,
            grant_id,
            task_id: &grant.task_id,
            remaining_batches: grant.max_batches - (after - 1),
            valid_until: grant.valid_until,
        })
    }

    /// The binding must already have been validated by the participant registry.
    pub fn start(
        binding: &GameParticipantReceiptV1,
        policy: &ParticipantEntryPolicyV1,
        request: ControlRequestV1,
        tick: u64,
    ) -> Result<Self, String> {
        let mut row = Self {
            history: History {
                binding_digest: binding_digest(binding)?,
                policy_digest: policy_digest(policy)?,
                records: Vec::new(),
            },
            index: Projection::default(),
        };
        row.record(request, tick)?;
        row.validate_binding(binding, policy, tick)?;
        Ok(row)
    }

    /// A policy rotation is not permission to install the old controller under
    /// a different issuer. Require explicit reconciliation before activation.
    pub fn validate_binding(
        &self,
        binding: &GameParticipantReceiptV1,
        policy: &ParticipantEntryPolicyV1,
        checkpoint_tick: u64,
    ) -> Result<(), String> {
        if self.history.binding_digest != binding_digest(binding)?
            || self.history.policy_digest != policy_digest(policy)?
            || !binding
                .identity_namespace
                .same_authority(&policy.identity_namespace)
            || policy.identity_namespace.instance_epoch.0
                < binding.identity_namespace.instance_epoch.0
            || binding.world_id != policy.world_id
            || binding.genesis_digest != policy.genesis_digest
            || self
                .history
                .records
                .first()
                .is_none_or(|r| r.outcome.committed_tick < binding.registered_tick.0)
            || self
                .history
                .records
                .last()
                .is_none_or(|r| r.outcome.committed_tick > checkpoint_tick)
        {
            return Err("participant control binding or history mismatch".into());
        }
        Ok(())
    }

    /// The last accepted control generation, not a lease or proof of authority.
    pub fn generation(&self) -> u64 {
        self.index.generation
    }

    /// Check just the current grant. This does not authenticate a command,
    /// debit any quota or authorize a separate production operation. The
    /// eventual atomic commit must recheck against the actual parent.
    pub fn projected_production_spend(
        &self,
        generation: u64,
        device: Fingerprint,
        grant_id: &str,
        task_id: &str,
        batches: u64,
        tick: u64,
    ) -> Result<u64, String> {
        if self.index.generation != generation
            || self
                .history
                .records
                .last()
                .is_none_or(|r| r.outcome.committed_tick > tick)
        {
            return Err("participant control generation or tick mismatch".into());
        }
        self.index.check_spend(
            &self.history.records,
            grant_id,
            device,
            task_id,
            batches,
            tick,
        )
    }

    /// Historical matching must run only after proof verification. This allows
    /// callers to distinguish a retry from an expired *new* operation.
    pub fn recorded(&self, request: &ControlRequestV1) -> Result<Option<ControlOutcomeV1>, String> {
        let Some(pos) = self.index.positions.get(&request.operation_id) else {
            return Ok(None);
        };
        let old = &self.history.records[*pos];
        if old.request != *request {
            return Err("participant control operation conflict".into());
        }
        Ok(Some(old.outcome))
    }

    /// Duplicate delivery returns the historical result, never a fresh lease.
    /// The caller still has to authorize access to this receipt.
    pub fn record(
        &mut self,
        request: ControlRequestV1,
        tick: u64,
    ) -> Result<ControlOutcomeV1, String> {
        if let Some(outcome) = self.recorded(&request)? {
            return Ok(outcome);
        }
        let records = &mut self.history.records;
        let outcome = self.index.append(records, &request, tick)?;
        records.push(Record { request, outcome });
        Ok(outcome)
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 256 && id.trim() == id && !id.contains(char::is_control)
}

impl Projection {
    fn grant<'a>(
        &self,
        records: &'a [Record],
        id: &str,
        tick: u64,
    ) -> Result<(&'a ProductionGrantV1, u64), String> {
        let pos = self
            .positions
            .get(id)
            .ok_or("unknown participant control grant")?;
        let ControlChangeV1::Grant(grant) = &records[*pos].request.change else {
            return Err("participant control reference is not a grant".into());
        };
        if tick < grant.valid_from || tick > grant.valid_until {
            return Err("participant control grant outside validity".into());
        }
        Ok((grant, records[*pos].request.expected_generation))
    }

    fn check_spend(
        &self,
        records: &[Record],
        grant_id: &str,
        device: Fingerprint,
        task_id: &str,
        batches: u64,
        tick: u64,
    ) -> Result<u64, String> {
        let (grant, _) = self.grant(records, grant_id, tick)?;
        if !self
            .current
            .as_ref()
            .is_some_and(|(active, key)| active == grant_id && *key == device)
            || task_id != grant.task_id
            || batches == 0
        {
            return Err("participant control device, task or quantity mismatch".into());
        }
        self.grants
            .get(grant_id)
            .filter(|g| !g.revoked)
            .ok_or("participant control grant absent or revoked")?
            .consumed
            .checked_add(batches)
            .filter(|n| *n <= grant.max_batches)
            .ok_or_else(|| "participant control quota exceeded".into())
    }

    fn usage(&mut self, id: &str) -> Result<&mut Usage, String> {
        self.grants
            .get_mut(id)
            .filter(|usage| !usage.revoked)
            .ok_or_else(|| "participant control grant absent or revoked".into())
    }

    fn successor(&self) -> Result<u64, String> {
        self.generation
            .checked_add(1)
            .ok_or_else(|| "participant control generation exhausted".into())
    }

    /// Check the complete transition before changing any derived state.
    fn append(
        &mut self,
        records: &[Record],
        request: &ControlRequestV1,
        tick: u64,
    ) -> Result<ControlOutcomeV1, String> {
        let id = &request.operation_id;
        if !valid_id(id)
            || request.evidence_digest == [0; 32]
            || self.positions.contains_key(id)
            || self.generation != request.expected_generation
            || records
                .last()
                .is_some_and(|last| tick < last.outcome.committed_tick)
        {
            return Err("participant control operation, generation or tick mismatch".into());
        }
        let cumulative_batches = match &request.change {
            ControlChangeV1::Grant(grant) => {
                if !valid_id(&grant.task_id)
                    || grant.max_batches == 0
                    || grant.valid_from > grant.valid_until
                    || tick > grant.valid_until
                {
                    return Err("invalid participant control grant".into());
                }
                if let ApprovalV1::Single {
                    device,
                    handover_id,
                } = &grant.approval
                    && (*device == [0; 32]
                        || !valid_id(handover_id)
                        || handover_id == id
                        || self.positions.contains_key(handover_id))
                {
                    return Err("invalid single handover target".into());
                }
                self.grants.insert(id.clone(), Usage::default());
                self.latest_grant = Some(records.len());
                0
            }
            ControlChangeV1::Handover { grant_id, device } => {
                let (grant, approval_generation) = self.grant(records, grant_id, tick)?;
                let next = self.successor()?;
                let usage = self.usage(grant_id)?;
                if *device == [0; 32] || usage.consumed >= grant.max_batches {
                    return Err("invalid participant control device or exhausted grant".into());
                }
                if let ApprovalV1::Single {
                    device: target,
                    handover_id,
                } = &grant.approval
                    && (target != device
                        || handover_id != id
                        || request.expected_generation != approval_generation)
                {
                    return Err("single handover target or operation mismatch".into());
                }
                let spent = usage.consumed;
                self.generation = next;
                self.current = Some((grant_id.clone(), *device));
                spent
            }
            ControlChangeV1::Consume {
                grant_id,
                device,
                task_id,
                batches,
            } => {
                let after =
                    self.check_spend(records, grant_id, *device, task_id, *batches, tick)?;
                self.usage(grant_id)?.consumed = after;
                after
            }
            ControlChangeV1::Revoke { grant_id } => {
                let active = self.current.as_ref().is_some_and(|(id, _)| id == grant_id);
                let next = if active {
                    self.successor()?
                } else {
                    self.generation
                };
                let usage = self.usage(grant_id)?;
                usage.revoked = true;
                let spent = usage.consumed;
                if active {
                    self.current = None;
                    self.generation = next;
                }
                spent
            }
        };
        self.positions.insert(id.clone(), records.len());
        Ok(ControlOutcomeV1 {
            committed_tick: tick,
            generation: self.generation,
            cumulative_batches,
        })
    }
}
