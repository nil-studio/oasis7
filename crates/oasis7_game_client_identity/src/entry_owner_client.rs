//! Local owner authority, never a model-facing executor interface.
use super::*;
use oasis7_client_api::world_service::{
    entry_control::EntryOwnerOperationV1,
    private_goal::{self, PreparedGoalReceiptV1, SignedGoalPrepareV1},
    private_goal_read::*,
};

#[cfg(test)]
#[path = "entry_owner_client_tests.rs"]
mod tests;

/// Non-secret progress only. A committed receipt still requires a current
/// canonical read before executing against a task.
#[derive(Clone, Serialize, Deserialize)]
pub struct EntryOwnerProgress {
    pub stage: String,
    pub operation_id: String,
    pub state: String,
    pub next_action: String,
    pub resource_scope: String,
    pub payload_digest: String,
    pub canonical_commit: Option<CommitRef>,
    pub receipt_ref: Option<String>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct OwnerIntentOriginal {
    participant_operation: String,
    resource_scope: String,
    pub(super) payload: WorldServicePayloadV1,
}

#[path = "entry_owner_client_validation.rs"]
mod validation;
#[cfg(test)]
use oasis7_client_api::world_service_wire::{AgentSignerDelegationChangeV1, SchedulerOperationV1};
#[cfg(test)]
use validation::validate_independent_executor_key;
use validation::{
    executor_original_fence, resource_scope, validate_owner_executor_lookup,
    validate_owner_receipt, verify_intent_response,
};

impl ParticipantClient {
    /// Read-only owner recovery after Stop/revoke, including a Suspended task
    /// with no active executor. Never signs, submits or resumes the old action.
    pub fn owner_lookup_executor_original(
        &self,
        participant: &str,
        login: &str,
        operation: &str,
        original: WorldServicePayloadV1,
    ) -> Result<EntryOwnerProgress, String> {
        self.reserve_owner_operation(participant, operation, "executor_original_lookup")?;
        let correlation = oasis7_client_api::world_service_correlation::derive_correlation(
            self.config.world.clone(),
            &original,
        )?;
        let fence = executor_original_fence(&original)?;
        let scope = resource_scope(
            &self.scope,
            &self.config.world,
            &fence.agent_id,
            Some(&fence.task_id),
            fence.owner_generation.0,
        )?;
        let expected = (participant.to_string(), original);
        let saved: (String, WorldServicePayloadV1) = self.owner.put_original(
            &self.scope,
            operation,
            "owner-executor-lookup-original",
            &expected,
        )?;
        if saved != expected {
            return Err("owner executor lookup operation content conflict; retain original".into());
        }
        let current = self.current_owner(participant, login)?;
        let task = current
            .task
            .ok_or("current canonical task unavailable for owner recovery")?;
        let actual = validate_owner_executor_lookup(
            &saved.1,
            &task,
            &hex::encode(self.key.verifying_key().to_bytes()),
            &self.config.world,
        )?;
        if actual != correlation {
            return Err("owner executor lookup correlation changed".into());
        }
        let lookup = AuthenticatedLookup {
            request: LookupIntentRequest {
                contract_version: 1,
                key: correlation.key.clone(),
            },
            original: saved.1,
        };
        let wire: AuthenticatedLookup =
            self.owner
                .put_original(&scope, operation, "owner-executor-lookup-wire", &lookup)?;
        if wire != lookup {
            return Err("owner executor lookup original wire conflict".into());
        }
        let reply = self.owner_control_call(
            participant,
            login,
            EntryOwnerOperationV1::LookupExecutor(wire.clone()),
        )?;
        let response = verify_intent_response(
            &wire,
            LOOKUP_PATH,
            reply,
            &correlation,
            &self.config.trusted_world_service_key,
        )?;
        let (state, next_action, canonical_commit, receipt_ref) = match &response.outcome {
            IntentOutcome::Committed { commit, receipt } => {
                self.owner.put_original(
                    &scope,
                    operation,
                    "owner-executor-lookup-settlement",
                    &response,
                )?;
                (
                    "confirmed",
                    "original_settled_no_executor_resume",
                    Some((**commit).clone()),
                    Some(ws::request_digest(
                        "executor-original-public-receipt/v1",
                        receipt,
                    )?),
                )
            }
            IntentOutcome::Rejected { .. } | IntentOutcome::Expired => (
                "blocked",
                "inspect_original_rejection_no_executor_resume",
                None,
                None,
            ),
            IntentOutcome::Received { .. } | IntentOutcome::Pending => {
                ("pending", "query_exact_original_read_only", None, None)
            }
            IntentOutcome::Unknown => ("unknown", "query_exact_original_read_only", None, None),
            IntentOutcome::HistoryUnavailable => (
                "blocked",
                "inspect_history_availability_retain_original_no_resume",
                None,
                None,
            ),
        };
        Ok(EntryOwnerProgress {
            stage: "executor_original_lookup".into(),
            operation_id: operation.into(),
            state: state.into(),
            next_action: next_action.into(),
            resource_scope: scope,
            payload_digest: correlation.payload_digest,
            canonical_commit,
            receipt_ref,
        })
    }
    pub(super) fn reserve_owner_operation(
        &self,
        participant: &str,
        operation: &str,
        purpose: &str,
    ) -> Result<(), String> {
        validate_operation(operation)?;
        let expected = (participant.to_string(), purpose.to_string());
        let stored = self.owner.put_original(
            &self.scope,
            operation,
            "owner-operation-purpose",
            &expected,
        )?;
        if stored != expected {
            return Err("owner operation purpose or resource conflict".into());
        }
        Ok(())
    }
    /// Explicit creation of a separately encrypted executor vault. Never uses
    /// the owner or login directory and never returns a seed to the caller.
    pub fn initialize_executor(
        &self,
        directory: &std::path::Path,
        passphrase: &[u8],
    ) -> Result<String, String> {
        if !directory.is_absolute()
            || directory.components().any(|c| {
                matches!(
                    c,
                    std::path::Component::CurDir | std::path::Component::ParentDir
                )
            })
            || directory == self.config.owner_state_directory
            || directory == self.config.identity.state_directory
            || directory.canonicalize().ok().is_some_and(|canonical| {
                self.config
                    .owner_state_directory
                    .canonicalize()
                    .ok()
                    .as_ref()
                    == Some(&canonical)
                    || self
                        .config
                        .identity
                        .state_directory
                        .canonicalize()
                        .ok()
                        .as_ref()
                        == Some(&canonical)
            })
        {
            return Err("executor vault must use an independent directory".into());
        }
        let store = oasis7_client_storage::identity_store::ExecutorControlStore::create(
            directory, passphrase,
        )?;
        let public = hex::encode(
            SigningKey::from_bytes(store.executor_seed())
                .verifying_key()
                .to_bytes(),
        );
        self.validate_executor_key(&public)?;
        Ok(public)
    }
    /// Historical evidence only. Does not revalidate ownership, task grant,
    /// branch, goal activation, session, or current executor permission.
    pub fn owner_operation_status(
        &self,
        participant: &str,
        operation: &str,
    ) -> Result<EntryOwnerProgress, String> {
        let Some(original) = self.stored_intent(participant, operation)? else {
            if let Some((bound, payload)) = self
                .owner
                .read_original::<(String, WorldServicePayloadV1)>(
                    &self.scope,
                    operation,
                    "owner-executor-lookup-original",
                )?
            {
                if bound != participant {
                    return Err("executor lookup participant resource conflict".into());
                }
                let correlation = oasis7_client_api::world_service_correlation::derive_correlation(
                    self.config.world.clone(),
                    &payload,
                )?;
                let fence = executor_original_fence(&payload)?;
                let scope = resource_scope(
                    &self.scope,
                    &self.config.world,
                    &fence.agent_id,
                    Some(&fence.task_id),
                    fence.owner_generation.0,
                )?;
                let settled = self.owner.read_original::<IntentResponse<Value>>(
                    &scope,
                    operation,
                    "owner-executor-lookup-settlement",
                )?;
                let (state, next_action, canonical_commit, receipt_ref) =
                    if let Some(settled) = settled {
                        settled.validate(&correlation).map_err(|e| e.to_string())?;
                        let IntentOutcome::Committed { commit, receipt } = settled.outcome else {
                            return Err("invalid historical executor lookup settlement".into());
                        };
                        (
                            "confirmed",
                            "historical_receipt_only_no_current_authority_or_resume",
                            Some(*commit),
                            Some(ws::request_digest(
                                "executor-original-public-receipt/v1",
                                &receipt,
                            )?),
                        )
                    } else {
                        ("unknown", "query_exact_original_read_only", None, None)
                    };
                return Ok(EntryOwnerProgress {
                    stage: "executor_original_lookup".into(),
                    operation_id: operation.into(),
                    state: state.into(),
                    next_action: next_action.into(),
                    resource_scope: scope,
                    payload_digest: correlation.payload_digest,
                    canonical_commit,
                    receipt_ref,
                });
            }
            if let Some((bound, scope, _)) = self
                .owner
                .read_original::<(String, String, SignedGoalPrepareV1)>(
                    &self.scope,
                    operation,
                    "owner-goal-original",
                )?
            {
                if bound != participant {
                    return Err("goal participant resource conflict".into());
                }
                return Ok(EntryOwnerProgress {
                    stage: "goal_prepare".into(),
                    operation_id: operation.into(),
                    state: "unknown".into(),
                    next_action: "reconcile_original_private_prepare".into(),
                    resource_scope: scope,
                    payload_digest: String::new(),
                    canonical_commit: None,
                    receipt_ref: None,
                });
            }
            return Ok(EntryOwnerProgress {
                stage: "owner_control".into(),
                operation_id: operation.into(),
                state: "not_started".into(),
                next_action: "explicit_owner_action_required".into(),
                resource_scope: String::new(),
                payload_digest: String::new(),
                canonical_commit: None,
                receipt_ref: None,
            });
        };
        let correlation = oasis7_client_api::world_service_correlation::derive_correlation(
            self.config.world.clone(),
            &original.payload,
        )?;
        let settled = self.owner.read_original::<IntentResponse<Value>>(
            &original.resource_scope,
            operation,
            "owner-settlement",
        )?;
        let mut canonical_commit = None;
        let mut receipt_ref = None;
        if let Some(settled) = settled {
            settled.validate(&correlation).map_err(|e| e.to_string())?;
            if let IntentOutcome::Committed { commit, receipt } = &settled.outcome {
                let submit = SubmitIntentRequest {
                    contract_version: 1,
                    correlation: correlation.clone(),
                    deadline_unix_ms: None,
                    signed_payload: original.payload.clone(),
                };
                validate_owner_receipt(&submit, commit.position, receipt)?;
                canonical_commit = Some((**commit).clone());
                receipt_ref = Some(ws::request_digest("owner-public-receipt/v1", receipt)?);
            } else {
                return Err("invalid local settlement".into());
            }
        }
        Ok(EntryOwnerProgress {
            stage: correlation.key.operation_domain,
            operation_id: operation.into(),
            state: "unknown".into(),
            next_action: "query_original_and_read_current_canonical_control".into(),
            resource_scope: original.resource_scope,
            payload_digest: correlation.payload_digest,
            canonical_commit,
            receipt_ref,
        })
    }
    pub(super) fn owner_private(&self) -> zeroize::Zeroizing<String> {
        zeroize::Zeroizing::new(hex::encode(self.key.to_bytes()))
    }
    pub(super) fn stored_intent(
        &self,
        participant: &str,
        operation: &str,
    ) -> Result<Option<OwnerIntentOriginal>, String> {
        validate_operation(operation)?;
        let stored = self.owner.read_original::<OwnerIntentOriginal>(
            &self.scope,
            operation,
            "owner-intent-index",
        )?;
        if stored
            .as_ref()
            .is_some_and(|s| s.participant_operation != participant)
        {
            return Err("owner operation resource conflict".into());
        }
        Ok(stored)
    }
    pub(super) fn save_intent(
        &self,
        participant: &str,
        operation: &str,
        agent: &str,
        task: Option<&str>,
        generation: u64,
        payload: WorldServicePayloadV1,
    ) -> Result<OwnerIntentOriginal, String> {
        let resource_scope =
            resource_scope(&self.scope, &self.config.world, agent, task, generation)?;
        let original = OwnerIntentOriginal {
            participant_operation: participant.into(),
            resource_scope,
            payload,
        };
        let saved: OwnerIntentOriginal =
            self.owner
                .put_original(&self.scope, operation, "owner-intent-index", &original)?;
        if saved != original {
            return Err("owner operation content conflict".into());
        }
        Ok(saved)
    }
    pub(super) fn settle_owner_intent(
        &self,
        participant: &str,
        login: &str,
        operation: &str,
        original: &OwnerIntentOriginal,
    ) -> Result<EntryOwnerProgress, String> {
        self.settle_owner_intent_detailed(participant, login, operation, original)
            .map_err(EntryOwnerError::into_message)
    }
    pub(super) fn settle_owner_intent_detailed(
        &self,
        participant: &str,
        login: &str,
        operation: &str,
        original: &OwnerIntentOriginal,
    ) -> Result<EntryOwnerProgress, EntryOwnerError> {
        let correlation = oasis7_client_api::world_service_correlation::derive_correlation(
            self.config.world.clone(),
            &original.payload,
        )?;
        if correlation.key.verified_subject != hex::encode(self.key.verifying_key().to_bytes()) {
            return Err("owner intent subject mismatch".into());
        }
        let lookup = AuthenticatedLookup {
            request: LookupIntentRequest {
                contract_version: 1,
                key: correlation.key.clone(),
            },
            original: original.payload.clone(),
        };
        let submit = SubmitIntentRequest {
            contract_version: 1,
            correlation: correlation.clone(),
            deadline_unix_ms: None,
            signed_payload: original.payload.clone(),
        };
        // Store all fixed wire originals before even the first lookup. Fresh
        // identity admission is transport authorization, never a new business op.
        let wire = (lookup, submit);
        let saved = self.owner.put_original(
            &original.resource_scope,
            operation,
            "owner-wire-original",
            &wire,
        )?;
        if saved != wire {
            return Err("owner operation content conflict".into());
        }
        let (lookup, submit) = saved;
        let reply = self.owner_control_call_detailed(
            participant,
            login,
            EntryOwnerOperationV1::Lookup(lookup.clone()),
        )?;
        let mut response = verify_intent_response(
            &lookup,
            LOOKUP_PATH,
            reply,
            &correlation,
            &self.config.trusted_world_service_key,
        )
        .map_err(EntryOwnerError::Receipt)?;
        if matches!(response.outcome, IntentOutcome::Unknown) {
            let reply = self.owner_control_call_detailed(
                participant,
                login,
                EntryOwnerOperationV1::Submit(submit.clone()),
            )?;
            response = verify_intent_response(
                &submit,
                SUBMIT_PATH,
                reply,
                &correlation,
                &self.config.trusted_world_service_key,
            )
            .map_err(EntryOwnerError::Receipt)?;
        }
        let (state, next) = match &response.outcome {
            IntentOutcome::Committed { commit, receipt } => {
                validate_owner_receipt(&submit, commit.position, receipt)
                    .map_err(EntryOwnerError::Receipt)?;
                self.owner.put_original(
                    &original.resource_scope,
                    operation,
                    "owner-settlement",
                    &response,
                )?;
                ("confirmed", "read_current_canonical_control")
            }
            IntentOutcome::Rejected { .. } | IntentOutcome::Expired => {
                ("blocked", "inspect_original_rejection")
            }
            IntentOutcome::Received { .. } | IntentOutcome::Pending => {
                ("pending", "query_original")
            }
            IntentOutcome::HistoryUnavailable => ("blocked", "restore_original_history"),
            IntentOutcome::Unknown => ("unknown", "query_original"),
        };
        let (canonical_commit, receipt_ref) = match &response.outcome {
            IntentOutcome::Committed { commit, receipt } => (
                Some((**commit).clone()),
                Some(ws::request_digest("owner-public-receipt/v1", receipt)?),
            ),
            _ => (None, None),
        };
        Ok(EntryOwnerProgress {
            stage: correlation.key.operation_domain,
            operation_id: operation.into(),
            state: state.into(),
            next_action: next.into(),
            resource_scope: original.resource_scope.clone(),
            payload_digest: correlation.payload_digest,
            canonical_commit,
            receipt_ref,
        })
    }
    /// Creates a suspended task. Retries reconcile its exact original, including
    /// the captured branch/owner fence, before consulting a newer fence.
    pub fn create_task(
        &self,
        participant: &str,
        login: &str,
        operation: &str,
    ) -> Result<EntryOwnerProgress, String> {
        self.create_task_detailed(participant, login, operation)
            .map_err(EntryOwnerError::into_message)
    }
    #[doc(hidden)]
    pub fn create_task_detailed(
        &self,
        participant: &str,
        login: &str,
        operation: &str,
    ) -> Result<EntryOwnerProgress, EntryOwnerError> {
        self.reserve_owner_operation(participant, operation, "task_create")?;
        if let Some(original) = self.stored_intent(participant, operation)? {
            if !matches!(original.payload, WorldServicePayloadV1::GameTaskCreate(_)) {
                return Err("owner operation purpose conflict".into());
            }
            return self.settle_owner_intent_detailed(participant, login, operation, &original);
        }
        let current = self.current_owner_detailed(participant, login)?;
        if current.task.is_some() {
            return Err("task already exists; read current task instead".into());
        }
        let owner = &current.owner;
        let request = GameTaskCreateV1 {
            api_rev: 1,
            client_operation_id: operation.into(),
            world_id: self.config.world.world_id.clone(),
            genesis_digest: self.config.world.genesis_digest.clone(),
            branch_id: owner.canonical_authority.branch_id.clone(),
            reorg_epoch: DecimalU64(owner.reorg_epoch),
            agent_id: owner.agent_id.clone(),
            owner_binding: owner.player_id.clone(),
            owner_generation: DecimalU64(owner.canonical_authority.agent_identity_generation),
        };
        request.validate()?;
        let payload = WorldServicePayloadV1::GameTaskCreate(ws::sign_read_request(
            GAME_TASK_CREATE_DOMAIN,
            request,
            &self.owner_private(),
        )?);
        let correlation = oasis7_client_api::world_service_correlation::derive_correlation(
            self.config.world.clone(),
            &payload,
        )?;
        let task_id = format!(
            "game-task-{}",
            ws::request_digest("game-task-id", &correlation.key)?
        );
        let original = self.save_intent(
            participant,
            operation,
            &owner.agent_id,
            Some(&task_id),
            owner.canonical_authority.agent_identity_generation,
            payload,
        )?;
        self.settle_owner_intent_detailed(participant, login, operation, &original)
    }
    /// Independent, explicit owner action. The client never chooses funding,
    /// amount, quotas or eligibility, and never treats registration as a gift.
    pub fn claim_starter(
        &self,
        participant: &str,
        login: &str,
        operation: &str,
    ) -> Result<EntryOwnerProgress, String> {
        self.claim_starter_detailed(participant, login, operation)
            .map_err(EntryOwnerError::into_message)
    }
    #[doc(hidden)]
    pub fn claim_starter_detailed(
        &self,
        participant: &str,
        login: &str,
        operation: &str,
    ) -> Result<EntryOwnerProgress, EntryOwnerError> {
        self.reserve_owner_operation(participant, operation, "starter_claim")?;
        if let Some(original) = self.stored_intent(participant, operation)? {
            if !matches!(original.payload, WorldServicePayloadV1::GameStarterClaim(_)) {
                return Err("starter operation purpose conflict".into());
            }
            return self.settle_owner_intent_detailed(participant, login, operation, &original);
        }
        let current = self.current_owner_detailed(participant, login)?;
        let owner = &current.owner;
        let request = GameStarterClaimV1 {
            api_rev: 1,
            client_operation_id: operation.into(),
            world_id: self.config.world.world_id.clone(),
            genesis_digest: self.config.world.genesis_digest.clone(),
            branch_id: owner.canonical_authority.branch_id.clone(),
            reorg_epoch: DecimalU64(owner.reorg_epoch),
            agent_id: owner.agent_id.clone(),
            owner_binding: owner.player_id.clone(),
            owner_generation: DecimalU64(owner.canonical_authority.agent_identity_generation),
        };
        request.validate()?;
        let payload = WorldServicePayloadV1::GameStarterClaim(ws::sign_read_request(
            GAME_STARTER_CLAIM_DOMAIN,
            request,
            &self.owner_private(),
        )?);
        let original = self.save_intent(
            participant,
            operation,
            &owner.agent_id,
            None,
            owner.canonical_authority.agent_identity_generation,
            payload,
        )?;
        self.settle_owner_intent_detailed(participant, login, operation, &original)
    }
    /// Full private content stays in the protected owner outbox and private
    /// gateway. This method never publishes it or activates an executor.
    pub fn prepare_goal(
        &self,
        participant: &str,
        login: &str,
        operation: &str,
        content: GoalContentV1,
    ) -> Result<PreparedGoalReceiptV1, String> {
        self.prepare_goal_detailed(participant, login, operation, content)
            .map_err(EntryOwnerError::into_message)
    }
    #[doc(hidden)]
    pub fn prepare_goal_detailed(
        &self,
        participant: &str,
        login: &str,
        operation: &str,
        content: GoalContentV1,
    ) -> Result<PreparedGoalReceiptV1, EntryOwnerError> {
        validate_operation(operation)?;
        content.validate().map_err(str::to_owned)?;
        let expected_content = content.clone();
        self.reserve_owner_operation(participant, operation, "goal_prepare")?;
        let prior = self
            .owner
            .read_original::<(String, String, SignedGoalPrepareV1)>(
                &self.scope,
                operation,
                "owner-goal-original",
            )?;
        let (bound, scope, original) = if let Some(prior) = prior {
            if prior.0 != participant || prior.2.request.content != content {
                return Err("private goal operation content conflict".into());
            }
            prior
        } else {
            let current = self.current_owner_detailed(participant, login)?;
            let task = current
                .task
                .ok_or("create and confirm task before preparing goal")?;
            let revision = DecimalU64(
                task.latest_goal_revision
                    .0
                    .checked_add(1)
                    .ok_or("goal revision overflow")?,
            );
            let mut nonce = [0u8; 32];
            getrandom::fill(&mut nonce).map_err(|_| "goal nonce unavailable")?;
            let request = GameGoalPrepareV1 {
                api_rev: 1,
                world_id: task.world_id.clone(),
                genesis_digest: task.genesis_digest.clone(),
                task_id: task.task_id.clone(),
                agent_id: task.agent_id.clone(),
                owner_public_key: task.owner_public_key.clone(),
                owner_binding: task.owner_binding.clone(),
                owner_generation: task.owner_generation,
                branch_id: task.branch_id.clone(),
                reorg_epoch: task.reorg_epoch,
                expected_task_revision: task.task_revision,
                expected_latest_goal_revision: task.latest_goal_revision,
                goal_revision: revision,
                client_operation_id: operation.into(),
                client_nonce: hex::encode(nonce),
                goal_digest: game_goal_version_digest(&task.task_id, revision, &content)
                    .map_err(str::to_owned)?,
                content,
            };
            let original = private_goal::sign_goal_prepare(request, &self.owner_private())?;
            let scope = resource_scope(
                &self.scope,
                &self.config.world,
                &task.agent_id,
                Some(&task.task_id),
                task.owner_generation.0,
            )?;
            self.owner.put_original(
                &self.scope,
                operation,
                "owner-goal-original",
                &(participant.to_string(), scope, original),
            )?
        };
        if bound != participant || original.request.content != expected_content {
            return Err("goal resource conflict".into());
        }
        original.verify()?;
        let reply = self.owner_control_call_detailed(
            participant,
            login,
            EntryOwnerOperationV1::PrepareGoal(original.clone()),
        )?;
        let response: SignedServiceResponse<PreparedGoalReceiptV1> = serde_json::from_value(reply)
            .map_err(|_| {
                EntryOwnerError::Receipt("private goal result unknown; retain original".into())
            })?;
        verify_prepare_response(&original, &response, &self.config.trusted_world_service_key)
            .map_err(EntryOwnerError::Receipt)?;
        self.owner
            .put_original(&scope, operation, "owner-prepared-goal", &response)?;
        Ok(response.payload)
    }
    pub fn publish_prepared_goal(
        &self,
        participant: &str,
        login: &str,
        operation: &str,
        prepare_operation: &str,
    ) -> Result<EntryOwnerProgress, String> {
        self.publish_prepared_goal_detailed(participant, login, operation, prepare_operation)
            .map_err(EntryOwnerError::into_message)
    }
    #[doc(hidden)]
    pub fn publish_prepared_goal_detailed(
        &self,
        participant: &str,
        login: &str,
        operation: &str,
        prepare_operation: &str,
    ) -> Result<EntryOwnerProgress, EntryOwnerError> {
        self.reserve_owner_operation(participant, operation, "goal_publish")?;
        let (bound, scope, proof) = self
            .owner
            .read_original::<(String, String, SignedGoalPrepareV1)>(
                &self.scope,
                prepare_operation,
                "owner-goal-original",
            )?
            .ok_or("private goal original missing")?;
        if bound != participant {
            return Err("goal participant resource conflict".into());
        }
        let response = self
            .owner
            .read_original::<SignedServiceResponse<PreparedGoalReceiptV1>>(
                &scope,
                prepare_operation,
                "owner-prepared-goal",
            )?
            .ok_or("goal prepare unknown; reconcile original prepare")?;
        verify_prepare_response(&proof, &response, &self.config.trusted_world_service_key)?;
        let publish = publication(&proof, &response.payload, operation.into())?;
        let expected = WorldServicePayloadV1::GameGoalPublish(ws::sign_read_request(
            GAME_GOAL_PUBLISH_DOMAIN,
            publish,
            &self.owner_private(),
        )?);
        let original = if let Some(original) = self.stored_intent(participant, operation)? {
            if original.payload != expected {
                return Err("goal publication operation conflict".into());
            }
            original
        } else {
            self.save_intent(
                participant,
                operation,
                &proof.request.agent_id,
                Some(&proof.request.task_id),
                proof.request.owner_generation.0,
                expected,
            )?
        };
        self.settle_owner_intent_detailed(participant, login, operation, &original)
    }
}
