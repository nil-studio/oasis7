//! Authoritative `StandingPolicyV1` runtime persistence, signed owner control
//! admission, and atomic submission-boundary hard-guardrail enforcement
//! (`DES-WR-IA-013`, `DES-ADOPT-007`).
// dark: #9838

use super::{AgentDelegationDelta, Ledger, World, denied};
use crate::world::OwnerControlHostAuthority;
use crate::world::transition::{DurableCommitConfirmation, PreparedStagedCommit, TransitionReject};
use crate::{MaterialLedgerId, WorldError};
use oasis7_proto::agency_control::AGENCY_CONTROL_REQUEST_TYPE;
use oasis7_proto::player_auth::verify_agency_control_auth_proof;
use oasis7_world_state::standing_policy::{
    StandingPolicyAgencyControlRequestV1, StandingPolicyControlContextV1,
    StandingPolicyControlOperationV1, StandingPolicyControlOutcomeV1, StandingPolicyKeyV1,
    StandingPolicyLifecycleEventV1, StandingPolicyReconciliationReportV1,
    StandingPolicyRequestDispositionV1, StandingPolicySettlementOutcomeV1, StandingPolicyV1,
    apply_standing_policy_owner_operation, settle_standing_policy_request,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const STANDING_POLICY_CONTROL_KEY_PREFIX: &str = "sp:";

// dark: #9838
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StandingPolicyControlDispositionV1 {
    Applied,
    ExactReplay,
    ReadOnlyReconciled,
}

// dark: #9838
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome_kind", rename_all = "snake_case")]
pub enum StandingPolicyPersistedOutcomeV1 {
    Mutated {
        policy: Box<StandingPolicyV1>,
        event: Box<StandingPolicyLifecycleEventV1>,
    },
    Reconciled {
        report: Box<StandingPolicyReconciliationReportV1>,
    },
}

// dark: #9838
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StandingPolicyRuntimeControlResultV1 {
    pub disposition: StandingPolicyControlDispositionV1,
    pub outcome: StandingPolicyPersistedOutcomeV1,
}

// dark: #9838
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StandingPolicyReplayMatchV1 {
    ExactReplay(Box<StandingPolicyRuntimeControlResultV1>),
    IdentityConflict,
    NoMatch,
}

// dark: #9838
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StandingPolicyControlStageV1 {
    Authentication,
    Scope,
    Identity,
    NotFound,
    Revision,
    Apply,
}

// dark: #9838
#[derive(Debug)]
pub struct StandingPolicyControlErrorV1 {
    pub stage: StandingPolicyControlStageV1,
    pub source: WorldError,
}

impl StandingPolicyControlErrorV1 {
    fn at(stage: StandingPolicyControlStageV1, source: WorldError) -> Self {
        Self { stage, source }
    }

    fn denied(stage: StandingPolicyControlStageV1, reason: &str) -> Self {
        Self::at(
            stage,
            WorldError::ResourceBalanceInvalid {
                reason: format!("standing_policy:{reason}"),
            },
        )
    }
}

pub(super) type StandingPolicyAuthorityDigestTupleV1 = (
    u32,
    String,
    String,
    String,
    String,
    String,
    String,
    u64,
    oasis7_world_state::standing_policy::StandingPolicyTargetScopeV1,
    oasis7_world_state::standing_policy::StandingPolicyStopConditionV1,
    oasis7_world_state::standing_policy::PolicyHardGuardrails,
    oasis7_world_state::standing_policy::StandingPolicyStatusV1,
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "record_kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum StandingPolicyLedgerRecord {
    StandingPolicyV1 {
        policy: Box<StandingPolicyV1>,
    },
    StandingPolicyEventV1 {
        world_id: String,
        owner_id: String,
        agent_id: String,
        seq: u64,
        event: Box<StandingPolicyLifecycleEventV1>,
    },
    StandingPolicyControlReplayV1 {
        world_id: String,
        owner_id: String,
        agent_id: String,
        request_id: String,
        command: Box<StandingPolicyControlOperationV1>,
        outcome: Box<StandingPolicyPersistedOutcomeV1>,
    },
}

pub(super) fn policy_denied(reason: impl AsRef<str>) -> WorldError {
    denied(&format!("standing_policy:{}", reason.as_ref()))
}

pub(super) fn state_row_key(canonical_key: &str) -> String {
    format!("sp:state:{canonical_key}")
}

fn event_row_key(canonical_key: &str, ordinal: usize, event_seq: u64) -> String {
    format!("sp:event:{canonical_key}:{event_seq:020}:{ordinal:08}")
}

fn replay_row_key(world_id: &str, owner_id: &str, request_id: &str) -> Result<String, WorldError> {
    let encoded =
        serde_json::to_string(&(world_id, owner_id, request_id)).map_err(WorldError::from)?;
    Ok(format!("sp:replay:{encoded}"))
}

pub(self) fn ledger_material_amount(
    state: &crate::WorldState,
    ledger: &MaterialLedgerId,
    kind: &str,
) -> i64 {
    if let Some(balances) = state.material_ledgers.get(ledger)
        && let Some(amount) = balances.get(kind)
    {
        return *amount;
    }
    if matches!(ledger, MaterialLedgerId::World) {
        return state.materials.get(kind).copied().unwrap_or(0);
    }
    0
}

pub(self) fn recipe_output_units(
    produce: &[oasis7_wasm_abi::MaterialStack],
    target_material_kind: Option<&str>,
) -> u64 {
    produce
        .iter()
        .filter(|stack| {
            target_material_kind.is_none_or(|expected| stack.kind == expected) && stack.amount > 0
        })
        .fold(0_u64, |acc, stack| {
            acc.saturating_add(u64::try_from(stack.amount).unwrap_or(0))
        })
}

impl World {
    pub(crate) fn effective_standing_policy_world_id(&self) -> String {
        if let Some(world_id) = self
            .cognition
            .get("runtime_binding")
            .and_then(|binding| binding.get("world_id"))
            .and_then(Value::as_str)
            .filter(|id| !id.trim().is_empty())
        {
            return world_id.to_string();
        }
        self.world_rule_binding()
            .unwrap_or_else(|| "local-world".to_string())
    }

    pub(super) fn standing_policies_in_ledger_for_agent(
        &self,
        ledger: &Ledger,
        world_id: &str,
        owner_id: &str,
        agent_id: &str,
    ) -> Vec<StandingPolicyV1> {
        let mut policies: Vec<_> = ledger
            .controls
            .values()
            .filter_map(|entry| match entry.as_standing_policy()? {
                StandingPolicyLedgerRecord::StandingPolicyV1 { policy }
                    if policy.world_id == world_id
                        && policy.owner_id == owner_id
                        && policy.agent_id == agent_id =>
                {
                    Some((**policy).clone())
                }
                _ => None,
            })
            .collect();
        policies.sort_by(|left, right| left.policy_id.cmp(&right.policy_id));
        policies
    }

    pub(super) fn insert_policy_and_event_in_ledger(
        ledger: &mut Ledger,
        policy: StandingPolicyV1,
        event: Option<StandingPolicyLifecycleEventV1>,
    ) -> Result<(), WorldError> {
        let canonical_key = policy
            .key()
            .canonical_storage_key()
            .map_err(policy_denied)?;
        if let Some(ev) = event {
            let ordinal = ledger
                .controls
                .keys()
                .filter(|k| k.starts_with("sp:event:"))
                .count();
            let ev_key = event_row_key(&canonical_key, ordinal, policy.last_event_seq);
            ledger.controls.insert(
                ev_key,
                super::controls::ControlLedgerEntry::StandingPolicy(Box::new(
                    StandingPolicyLedgerRecord::StandingPolicyEventV1 {
                        world_id: policy.world_id.clone(),
                        owner_id: policy.owner_id.clone(),
                        agent_id: policy.agent_id.clone(),
                        seq: policy.last_event_seq,
                        event: Box::new(ev),
                    },
                )),
            );
        }
        ledger.controls.insert(
            state_row_key(&canonical_key),
            super::controls::ControlLedgerEntry::StandingPolicy(Box::new(
                StandingPolicyLedgerRecord::StandingPolicyV1 {
                    policy: Box::new(policy),
                },
            )),
        );
        Ok(())
    }

    pub(super) fn save_and_persist_delegation_ledger(
        &mut self,
        ledger: &Ledger,
    ) -> Result<(), WorldError> {
        let commit = PreparedStagedCommit::new(
            super::super::prepared_base_head::WorldPreparedBaseHead::capture(self)?,
            None,
            AgentDelegationDelta {
                encoded_ledger: serde_json::to_value(ledger)?,
            },
        );
        let prev_cognition = self
            .persistence_dir
            .borrow()
            .is_some()
            .then(|| self.cognition.clone());
        commit
            .install_confirmed_unchecked_head(self, DurableCommitConfirmation::Confirmed)
            .map_err(TransitionReject::into_world_error)?;
        if let Err(err) = self.persist_runtime_transaction_if_configured() {
            if let Some(prev) = prev_cognition {
                self.cognition = prev;
            }
            return Err(err);
        }
        Ok(())
    }

    // dark: #9838
    pub fn agent_standing_policies(
        &self,
        agent_id: &str,
    ) -> Result<Vec<StandingPolicyV1>, WorldError> {
        let Some(owner) = self.current_agent_owner(agent_id) else {
            return Ok(Vec::new());
        };
        let ledger = self.delegation_ledger()?;
        let world_id = self.effective_standing_policy_world_id();
        Ok(self.standing_policies_in_ledger_for_agent(
            &ledger,
            &world_id,
            &owner.player_id,
            agent_id,
        ))
    }

    // dark: #9838
    pub fn agent_standing_policy_events(
        &self,
        agent_id: &str,
    ) -> Result<Vec<StandingPolicyLifecycleEventV1>, WorldError> {
        let Some(owner) = self.current_agent_owner(agent_id) else {
            return Ok(Vec::new());
        };
        let ledger = self.delegation_ledger()?;
        let world_id = self.effective_standing_policy_world_id();
        let mut rows: Vec<_> = ledger
            .controls
            .iter()
            .filter_map(|(key, entry)| match entry.as_standing_policy()? {
                StandingPolicyLedgerRecord::StandingPolicyEventV1 {
                    world_id: row_world,
                    owner_id: row_owner,
                    agent_id: row_agent,
                    seq,
                    event,
                } if row_world == &world_id
                    && row_owner == &owner.player_id
                    && row_agent == agent_id =>
                {
                    Some((*seq, key.clone(), (**event).clone()))
                }
                _ => None,
            })
            .collect();
        rows.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
        Ok(rows.into_iter().map(|(_, _, ev)| ev).collect())
    }

    pub(super) fn standing_policies_for_authority_root(
        &self,
        ledger: &Ledger,
        agent_id: &str,
    ) -> Vec<StandingPolicyAuthorityDigestTupleV1> {
        let Some(owner) = self.current_agent_owner(agent_id) else {
            return Vec::new();
        };
        let world_id = self.effective_standing_policy_world_id();
        self.standing_policies_in_ledger_for_agent(ledger, &world_id, &owner.player_id, agent_id)
            .into_iter()
            .map(|p| {
                (
                    p.schema_version,
                    p.world_id,
                    p.owner_id,
                    p.agent_id,
                    p.policy_id,
                    p.bound_grant_id,
                    p.grant_source,
                    p.bound_grant_revision,
                    p.target_scope,
                    p.stop_condition,
                    p.guardrails,
                    p.status,
                )
            })
            .collect()
    }

    fn authenticate_standing_policy_request(
        &self,
        request: &StandingPolicyAgencyControlRequestV1,
        host: &dyn OwnerControlHostAuthority,
    ) -> Result<(String, String), StandingPolicyControlErrorV1> {
        use StandingPolicyControlStageV1 as Stage;
        if request.frame_type != AGENCY_CONTROL_REQUEST_TYPE
            || request.request_id.trim().is_empty()
            || request.request_id.len() > 256
        {
            return Err(StandingPolicyControlErrorV1::denied(
                Stage::Authentication,
                "invalid_request",
            ));
        }
        if let Some(bound_world_id) = self
            .cognition
            .get("runtime_binding")
            .and_then(|binding| binding.get("world_id"))
            .and_then(Value::as_str)
            .filter(|id| !id.trim().is_empty())
            && request.world_id != bound_world_id
        {
            return Err(StandingPolicyControlErrorV1::denied(
                Stage::Authentication,
                "world_id_mismatch",
            ));
        }
        let command_value = serde_json::to_value(&request.command)
            .map_err(|e| StandingPolicyControlErrorV1::at(Stage::Authentication, e.into()))?;
        let proof = request.auth.as_ref().ok_or_else(|| {
            StandingPolicyControlErrorV1::denied(Stage::Authentication, "auth_proof_required")
        })?;
        let verified = verify_agency_control_auth_proof(
            &request.request_id,
            &request.player_id,
            &request.public_key,
            &request.agent_id,
            &request.world_id,
            request.reorg_epoch,
            &command_value,
            proof,
        )
        .map_err(|reason| StandingPolicyControlErrorV1::denied(Stage::Authentication, &reason))?;
        host.validate_registered_owner(
            &verified.player_id,
            &verified.public_key,
            &request.agent_id,
            &request.world_id,
            request.reorg_epoch,
        )
        .map_err(|reason| StandingPolicyControlErrorV1::denied(Stage::Authentication, &reason))?;
        let owner = self.current_agent_owner(&request.agent_id).ok_or_else(|| {
            StandingPolicyControlErrorV1::denied(Stage::Authentication, "owner_source_unavailable")
        })?;
        if owner.player_id != verified.player_id {
            return Err(StandingPolicyControlErrorV1::denied(
                Stage::Authentication,
                "agent_control_forbidden",
            ));
        }
        Ok((verified.player_id, owner.source_id))
    }

    fn match_control_replay_in_ledger(
        ledger: &Ledger,
        replay_key: &str,
        expected_agent_id: &str,
        expected_command: &StandingPolicyControlOperationV1,
    ) -> StandingPolicyReplayMatchV1 {
        let Some(entry) = ledger.controls.get(replay_key) else {
            return StandingPolicyReplayMatchV1::NoMatch;
        };
        let Some(StandingPolicyLedgerRecord::StandingPolicyControlReplayV1 {
            agent_id,
            command,
            outcome,
            ..
        }) = entry.as_standing_policy()
        else {
            return StandingPolicyReplayMatchV1::IdentityConflict;
        };
        if agent_id == expected_agent_id && **command == *expected_command {
            StandingPolicyReplayMatchV1::ExactReplay(Box::new(
                StandingPolicyRuntimeControlResultV1 {
                    disposition: StandingPolicyControlDispositionV1::ExactReplay,
                    outcome: (**outcome).clone(),
                },
            ))
        } else {
            StandingPolicyReplayMatchV1::IdentityConflict
        }
    }

    // dark: #9838
    pub fn signed_standing_policy_control_replay(
        &self,
        request: &StandingPolicyAgencyControlRequestV1,
        host: &dyn OwnerControlHostAuthority,
    ) -> Result<StandingPolicyReplayMatchV1, StandingPolicyControlErrorV1> {
        use StandingPolicyControlStageV1 as Stage;
        let (player_id, _) = self.authenticate_standing_policy_request(request, host)?;
        let ledger = self
            .delegation_ledger()
            .map_err(|e| StandingPolicyControlErrorV1::at(Stage::Apply, e))?;
        let key = replay_row_key(&request.world_id, &player_id, &request.request_id)
            .map_err(|e| StandingPolicyControlErrorV1::at(Stage::Identity, e))?;
        Ok(Self::match_control_replay_in_ledger(
            &ledger,
            &key,
            &request.agent_id,
            &request.command,
        ))
    }

    // dark: #9838
    pub fn apply_signed_standing_policy_control(
        &mut self,
        request: &StandingPolicyAgencyControlRequestV1,
        host: &dyn OwnerControlHostAuthority,
    ) -> Result<StandingPolicyRuntimeControlResultV1, StandingPolicyControlErrorV1> {
        let (player_id, owner_source_id) =
            self.authenticate_standing_policy_request(request, host)?;
        self.apply_authenticated_standing_policy_control(
            &request.world_id,
            &player_id,
            &owner_source_id,
            &request.agent_id,
            &request.request_id,
            &request.command,
        )
    }

    // dark: #9838
    pub fn apply_authenticated_standing_policy_control(
        &mut self,
        world_id: &str,
        owner_id: &str,
        owner_source_id: &str,
        agent_id: &str,
        request_id: &str,
        command: &StandingPolicyControlOperationV1,
    ) -> Result<StandingPolicyRuntimeControlResultV1, StandingPolicyControlErrorV1> {
        use StandingPolicyControlStageV1 as Stage;
        command
            .validate()
            .map_err(|reason| StandingPolicyControlErrorV1::denied(Stage::Scope, reason))?;
        let current_owner = self.current_agent_owner(agent_id).ok_or_else(|| {
            StandingPolicyControlErrorV1::denied(Stage::Authentication, "owner_source_unavailable")
        })?;
        if current_owner.player_id != owner_id || current_owner.source_id != owner_source_id {
            return Err(StandingPolicyControlErrorV1::denied(
                Stage::Authentication,
                "owner_source_changed",
            ));
        }

        let mut ledger = self
            .delegation_ledger()
            .map_err(|e| StandingPolicyControlErrorV1::at(Stage::Apply, e))?;
        let replay_key = replay_row_key(world_id, owner_id, request_id)
            .map_err(|e| StandingPolicyControlErrorV1::at(Stage::Identity, e))?;
        match Self::match_control_replay_in_ledger(&ledger, &replay_key, agent_id, command) {
            StandingPolicyReplayMatchV1::ExactReplay(result) => return Ok(*result),
            StandingPolicyReplayMatchV1::IdentityConflict => {
                return Err(StandingPolicyControlErrorV1::denied(
                    Stage::Identity,
                    "request_id_conflict",
                ));
            }
            StandingPolicyReplayMatchV1::NoMatch => {}
        }

        let policy_key =
            StandingPolicyKeyV1::new(world_id, owner_id, agent_id, command.policy_id());
        let canonical_key = policy_key
            .canonical_storage_key()
            .map_err(|reason| StandingPolicyControlErrorV1::denied(Stage::Identity, &reason))?;
        let existing_policy = ledger
            .controls
            .get(&state_row_key(&canonical_key))
            .and_then(|entry| match entry.as_standing_policy()? {
                StandingPolicyLedgerRecord::StandingPolicyV1 { policy } => Some((**policy).clone()),
                _ => None,
            });

        if let StandingPolicyControlOperationV1::ReconcileOriginalRequest {
            policy_id,
            request_id: target_request_id,
        } = command
        {
            let key = StandingPolicyKeyV1::new(world_id, owner_id, agent_id, policy_id);
            let report = self.reconcile_policy_original_request_in_ledger(
                &mut ledger,
                existing_policy.as_ref(),
                &key,
                target_request_id,
            )?;
            return Ok(StandingPolicyRuntimeControlResultV1 {
                disposition: StandingPolicyControlDispositionV1::ReadOnlyReconciled,
                outcome: StandingPolicyPersistedOutcomeV1::Reconciled {
                    report: Box::new(report),
                },
            });
        }

        let grant_id_lookup = match command {
            StandingPolicyControlOperationV1::CreateStandingPolicy { bound_grant_id, .. } => {
                Some(bound_grant_id.as_str())
            }
            StandingPolicyControlOperationV1::ResumeStandingPolicy {
                updated_bound_grant_id,
                ..
            } => updated_bound_grant_id.as_deref().or_else(|| {
                existing_policy
                    .as_ref()
                    .map(|policy| policy.bound_grant_id.as_str())
            }),
            _ => existing_policy
                .as_ref()
                .map(|policy| policy.bound_grant_id.as_str()),
        };
        let grant_lookup = grant_id_lookup.and_then(|gid| ledger.grants.get(gid));

        let ctx = StandingPolicyControlContextV1 {
            world_id,
            owner_id,
            owner_source_id,
            agent_id,
            current_tick: self.state.time,
            event_seq: self.next_event_id,
            grant_lookup,
        };
        let reducer_outcome =
            apply_standing_policy_owner_operation(existing_policy.as_ref(), &ctx, command)
                .map_err(|reason| {
                    let stage = if reason.contains("not_found") {
                        Stage::NotFound
                    } else if reason.contains("revision_stale") {
                        Stage::Revision
                    } else if reason.contains("already_exists") {
                        Stage::Identity
                    } else {
                        Stage::Scope
                    };
                    StandingPolicyControlErrorV1::denied(stage, &reason)
                })?;

        let persisted_outcome = match reducer_outcome {
            StandingPolicyControlOutcomeV1::Mutated { policy, event } => {
                Self::insert_policy_and_event_in_ledger(
                    &mut ledger,
                    (*policy).clone(),
                    Some((*event).clone()),
                )
                .map_err(|e| StandingPolicyControlErrorV1::at(Stage::Apply, e))?;
                StandingPolicyPersistedOutcomeV1::Mutated { policy, event }
            }
            StandingPolicyControlOutcomeV1::Reconciled(report) => {
                StandingPolicyPersistedOutcomeV1::Reconciled { report }
            }
        };

        ledger.controls.insert(
            replay_key,
            super::controls::ControlLedgerEntry::StandingPolicy(Box::new(
                StandingPolicyLedgerRecord::StandingPolicyControlReplayV1 {
                    world_id: world_id.to_string(),
                    owner_id: owner_id.to_string(),
                    agent_id: agent_id.to_string(),
                    request_id: request_id.to_string(),
                    command: Box::new(command.clone()),
                    outcome: Box::new(persisted_outcome.clone()),
                },
            )),
        );
        self.save_and_persist_delegation_ledger(&ledger)
            .map_err(|e| StandingPolicyControlErrorV1::at(Stage::Apply, e))?;

        Ok(StandingPolicyRuntimeControlResultV1 {
            disposition: StandingPolicyControlDispositionV1::Applied,
            outcome: persisted_outcome,
        })
    }

    fn reconcile_policy_original_request_in_ledger(
        &mut self,
        ledger: &mut Ledger,
        existing_policy: Option<&StandingPolicyV1>,
        expected_key: &StandingPolicyKeyV1,
        target_request_id: &str,
    ) -> Result<StandingPolicyReconciliationReportV1, StandingPolicyControlErrorV1> {
        use StandingPolicyControlStageV1 as Stage;
        let current = existing_policy.ok_or_else(|| {
            StandingPolicyControlErrorV1::denied(Stage::NotFound, "standing_policy_not_found")
        })?;
        if current.key() != *expected_key {
            return Err(StandingPolicyControlErrorV1::denied(
                Stage::Authentication,
                "standing_policy_authority_mismatch",
            ));
        }

        let commit_record = self
            .cognition
            .get("commit_records")
            .and_then(Value::as_array)
            .and_then(|records| {
                records.iter().find(|r| {
                    r.get("decision_request_id").and_then(Value::as_str) == Some(target_request_id)
                })
            });
        let commit_id = commit_record
            .and_then(|r| r.get("commit_id"))
            .and_then(Value::as_str);
        let commit_status = commit_record
            .and_then(|r| r.get("status"))
            .and_then(Value::as_str);
        let is_staged_in_flight = commit_id.is_some_and(|cid| {
            self.cognition
                .get("staged_actions")
                .and_then(Value::as_object)
                .is_some_and(|staged| staged.contains_key(cid))
        }) || commit_status == Some("prepared");

        let receipt = commit_record
            .and_then(|r| r.get("receipt_id"))
            .and_then(Value::as_str)
            .and_then(|rid| ledger.receipts.get(rid))
            .or_else(|| {
                commit_id.and_then(|cid| ledger.receipts.values().find(|r| r.commit_id == cid))
            })
            .cloned();

        let is_aborted = commit_status == Some("aborted");
        let (authoritative_receipt_id, authoritative_disposition) = if let Some(rcpt) = &receipt {
            (
                Some(rcpt.receipt_id.clone()),
                Some(rcpt.disposition.clone()),
            )
        } else if is_staged_in_flight {
            (None, Some("staged_in_flight".to_string()))
        } else if is_aborted {
            (None, Some("aborted_no_effect".to_string()))
        } else {
            (None, Some("not_committed_no_effect".to_string()))
        };

        let mut working = current.clone();
        let mut did_reconcile_unresolved = false;
        if let Some(last_req) = &current.last_submitted_request
            && last_req.request_id == target_request_id
            && matches!(
                last_req.disposition,
                StandingPolicyRequestDispositionV1::OutcomeUnknown
                    | StandingPolicyRequestDispositionV1::Pending
            )
            && !is_staged_in_flight
        {
            let settlement = if let Some(rcpt) = &receipt {
                if rcpt.disposition == "applied" {
                    StandingPolicySettlementOutcomeV1::Applied {
                        receipt_id: rcpt.receipt_id.clone(),
                        settled_delta: last_req.planned_delta,
                    }
                } else {
                    StandingPolicySettlementOutcomeV1::RejectedNoEffect {
                        reason: rcpt
                            .primary_reason
                            .clone()
                            .unwrap_or_else(|| "reconciled_not_applied".to_string()),
                    }
                }
            } else if is_aborted {
                StandingPolicySettlementOutcomeV1::RejectedNoEffect {
                    reason: "reconciled_aborted_no_effect".to_string(),
                }
            } else if matches!(
                last_req.disposition,
                StandingPolicyRequestDispositionV1::OutcomeUnknown
            ) {
                StandingPolicySettlementOutcomeV1::RejectedNoEffect {
                    reason: "reconciled_not_committed_no_effect".to_string(),
                }
            } else {
                // Keep active Pending untouched unless it was explicitly marked OutcomeUnknown.
                return Ok(StandingPolicyReconciliationReportV1 {
                    policy_id: working.policy_id.clone(),
                    request_id: target_request_id.to_string(),
                    policy_status: working.status.clone(),
                    disposition: Some(last_req.disposition.clone()),
                    committed_progress: working.committed_progress().unwrap_or(u64::MAX),
                    settled_progress: working.settled_progress,
                    in_flight_reserved_progress: working.in_flight_reserved_progress,
                    authoritative_receipt_id,
                    authoritative_disposition,
                });
            };
            let (settled_policy, event) = settle_standing_policy_request(
                &working,
                target_request_id,
                settlement,
                self.state.time,
                self.next_event_id,
            )
            .map_err(|reason| StandingPolicyControlErrorV1::denied(Stage::Apply, &reason))?;
            Self::insert_policy_and_event_in_ledger(ledger, settled_policy.clone(), event)
                .map_err(|e| StandingPolicyControlErrorV1::at(Stage::Apply, e))?;
            working = settled_policy;
            did_reconcile_unresolved = true;
        }
        if did_reconcile_unresolved {
            self.save_and_persist_delegation_ledger(ledger)
                .map_err(|e| StandingPolicyControlErrorV1::at(Stage::Apply, e))?;
        }

        let disposition = working
            .last_submitted_request
            .as_ref()
            .filter(|req| req.request_id == target_request_id)
            .map(|req| req.disposition.clone());

        Ok(StandingPolicyReconciliationReportV1 {
            policy_id: working.policy_id.clone(),
            request_id: target_request_id.to_string(),
            policy_status: working.status.clone(),
            disposition,
            committed_progress: working.committed_progress().unwrap_or(u64::MAX),
            settled_progress: working.settled_progress,
            in_flight_reserved_progress: working.in_flight_reserved_progress,
            authoritative_receipt_id,
            authoritative_disposition,
        })
    }

    /// Marks an in-flight submitted request as `OutcomeUnknown`, atomically
    /// escalating the standing policy so subsequent submissions block until
    /// `ReconcileOriginalRequest` resolves the original request identity.
    // dark: #9838
    pub fn mark_standing_policy_request_outcome_unknown(
        &mut self,
        agent_id: &str,
        policy_id: &str,
        request_id: &str,
    ) -> Result<StandingPolicyV1, WorldError> {
        let _ = self
            .current_agent_owner(agent_id)
            .ok_or_else(|| policy_denied("owner_source_unavailable"))?;
        let mut ledger = self.delegation_ledger()?;
        let current = self
            .load_standing_policy_in_ledger(&ledger, agent_id, policy_id)
            .ok_or_else(|| policy_denied("standing_policy_not_found"))?;
        let (updated, event) = settle_standing_policy_request(
            &current,
            request_id,
            StandingPolicySettlementOutcomeV1::MarkOutcomeUnknown,
            self.state.time,
            self.next_event_id,
        )
        .map_err(policy_denied)?;
        Self::insert_policy_and_event_in_ledger(&mut ledger, updated.clone(), event)?;
        self.save_and_persist_delegation_ledger(&ledger)?;
        Ok(updated)
    }
}

#[path = "standing_policy_submission.rs"]
mod submission;
