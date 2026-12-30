use super::*;
use oasis7_client_api::world_service_wire::{AgentSignerDelegationChangeV1, SchedulerOperationV1};

pub(super) fn resource_scope(
    base: &str,
    world: &WorldIdentity,
    agent: &str,
    task: Option<&str>,
    generation: u64,
) -> Result<String, String> {
    ws::request_digest(
        "entry-owner-resource/v1",
        &(base, world, agent, task, generation),
    )
}

pub(super) fn executor_original_fence(
    original: &WorldServicePayloadV1,
) -> Result<&GameTaskFenceV1, String> {
    let (fence, actor, generation, agent) = match original {
        WorldServicePayloadV1::Cognition(s) if s.request.causal_proposal.is_none() => (
            s.request
                .task_fence
                .as_ref()
                .ok_or("executor original requires task fence")?,
            s.subject_public_key.as_str(),
            s.request.delegation_generation,
            s.request.request.agent_id.as_str(),
        ),
        WorldServicePayloadV1::Scheduler(s) => {
            let context = match &s.request.operation {
                SchedulerOperationV1::TaskProviderPrefix { context }
                | SchedulerOperationV1::TaskProviderFailure { context, .. } => context,
                _ => return Err("owner recovery only queries task executor originals".into()),
            };
            (
                &context.fence,
                s.subject_public_key.as_str(),
                s.request.delegation_generation,
                s.request.agent_id.as_str(),
            )
        }
        _ => return Err("owner recovery cannot submit or query owner/unscoped intents".into()),
    };
    fence.validate()?;
    let binding = fence
        .executor_binding
        .as_ref()
        .ok_or("original executor binding unavailable")?;
    if actor == fence.owner_public_key
        || actor != binding.executor_public_key
        || generation == 0
        || generation != binding.delegation_generation.0
        || agent != fence.agent_id
    {
        return Err(
            "original executor signer or delegation differs from original task fence".into(),
        );
    }
    Ok(fence)
}
pub(super) fn validate_owner_executor_lookup(
    original: &WorldServicePayloadV1,
    current: &GameTaskControlV1,
    owner_public_key: &str,
    world: &WorldIdentity,
) -> Result<RequestCorrelation, String> {
    let correlation =
        oasis7_client_api::world_service_correlation::derive_correlation(world.clone(), original)?;
    let old = executor_original_fence(original)?;
    // Suspended/no-executor is valid for recovery. None of the mutable branch,
    // revision, executor, delegation or lease fences authorize a new submission.
    GameTaskFenceV1::from_control(current).validate()?;
    if current.world_id != world.world_id
        || current.genesis_digest != world.genesis_digest
        || current.owner_public_key != owner_public_key
        || old.world_id != current.world_id
        || old.genesis_digest != current.genesis_digest
        || old.agent_id != current.agent_id
        || old.task_id != current.task_id
        || old.owner_binding != current.owner_binding
        || old.owner_generation != current.owner_generation
        || old.owner_public_key != current.owner_public_key
    {
        return Err(
            "owner executor recovery original belongs to another stable task resource".into(),
        );
    }
    Ok(correlation)
}

pub(super) fn verify_intent_response(
    request: &impl Serialize,
    path: &str,
    value: Value,
    correlation: &RequestCorrelation,
    key: &str,
) -> Result<IntentResponse<Value>, String> {
    let signed: SignedServiceResponse<IntentResponse<Value>> =
        serde_json::from_value(value).map_err(|_| "owner result unknown; retain original")?;
    ws::verify_service_response(path, &ws::request_digest(path, request)?, &signed, key)?;
    signed
        .payload
        .validate(correlation)
        .map_err(|e| e.to_string())?;
    if signed.payload.execution_evidence_scope.is_some() || signed.payload.formal_profile.is_some()
    {
        return Err("owner result requires configured ordinary service profile; formal proof downgrade forbidden".into());
    }
    if let IntentOutcome::Committed { commit, .. } = &signed.payload.outcome
        && commit.world != correlation.key.world
    {
        return Err("owner result world mismatch".into());
    }
    Ok(signed.payload)
}

impl ParticipantClient {
    /// Owner-only full private goal subset; never return this to a model-facing
    /// executor as proof of a task grant or context authorization.
    pub fn read_current_goal(
        &self,
        participant: &str,
        login: &str,
    ) -> Result<CurrentGoalResponse, String> {
        self.read_current_goal_detailed(participant, login)
            .map_err(EntryOwnerError::into_message)
    }
    #[doc(hidden)]
    pub fn read_current_goal_detailed(
        &self,
        participant: &str,
        login: &str,
    ) -> Result<CurrentGoalResponse, EntryOwnerError> {
        let current = self.current_owner_detailed(participant, login)?;
        let task = current.task.ok_or("current task unavailable")?;
        let request = ws::sign_read_request(
            GOAL_CURRENT_PATH,
            CurrentGoalRequest {
                schema_revision: 1,
                world: self.config.world.clone(),
                agent_id: task.agent_id.clone(),
                task_id: task.task_id.clone(),
            },
            &self.owner_private(),
        )?;
        let reply = self.owner_control_call_detailed(
            participant,
            login,
            EntryOwnerOperationV1::ReadGoal(request.clone()),
        )?;
        let response: SignedServiceResponse<CurrentGoalResponse> = serde_json::from_value(reply)
            .map_err(|_| EntryOwnerError::Receipt("current private goal malformed".into()))?;
        verify_current_response(&request, &response, &self.config.trusted_world_service_key)
            .map_err(EntryOwnerError::Receipt)?;
        if response.payload.control != task
            || response.payload.read_commit.binding != current.version.commit.binding
            || response.payload.read_commit.position < current.version.commit.position
        {
            return Err(EntryOwnerError::Receipt(
                "current private goal differs from fresh canonical task observation".into(),
            ));
        }
        Ok(response.payload)
    }
    /// Explicit owner authorization. The executor key must come from its own
    /// private vault; neither login nor owner keys are valid delegates.
    pub fn authorize_executor(
        &self,
        participant: &str,
        login: &str,
        operation: &str,
        executor_key: &str,
        generation: u64,
        nonce: u64,
    ) -> Result<EntryOwnerProgress, String> {
        self.authorize_executor_detailed(
            participant,
            login,
            operation,
            executor_key,
            generation,
            nonce,
        )
        .map_err(EntryOwnerError::into_message)
    }
    #[doc(hidden)]
    pub fn authorize_executor_detailed(
        &self,
        participant: &str,
        login: &str,
        operation: &str,
        executor_key: &str,
        generation: u64,
        nonce: u64,
    ) -> Result<EntryOwnerProgress, EntryOwnerError> {
        self.change_executor_authorization(
            participant,
            login,
            operation,
            executor_key,
            (generation, nonce),
            false,
        )
    }
    pub fn revoke_executor(
        &self,
        participant: &str,
        login: &str,
        operation: &str,
        executor_key: &str,
        generation: u64,
        nonce: u64,
    ) -> Result<EntryOwnerProgress, String> {
        self.change_executor_authorization(
            participant,
            login,
            operation,
            executor_key,
            (generation, nonce),
            true,
        )
        .map_err(EntryOwnerError::into_message)
    }
    fn change_executor_authorization(
        &self,
        participant: &str,
        login: &str,
        operation: &str,
        executor_key: &str,
        revision: (u64, u64),
        revoked: bool,
    ) -> Result<EntryOwnerProgress, EntryOwnerError> {
        let (generation, nonce) = revision;
        self.validate_executor_key(executor_key)?;
        self.reserve_owner_operation(participant, operation, "executor_delegation")?;
        if let Some(original) = self.stored_intent(participant, operation)? {
            match &original.payload {
                WorldServicePayloadV1::Delegation(s)
                    if s.request.delegate_public_key == executor_key
                        && s.request.generation == generation
                        && s.request.nonce == nonce
                        && s.request.revoked == revoked => {}
                _ => return Err("delegation operation content conflict".into()),
            };
            return self.settle_owner_intent_detailed(participant, login, operation, &original);
        }
        if generation == 0 {
            return Err("delegation generation must be positive".into());
        }
        let current = self.current_owner_detailed(participant, login)?;
        let o = &current.owner;
        let request = AgentSignerDelegationChangeV1 {
            world_id: self.config.world.world_id.clone(),
            branch_id: o.canonical_authority.branch_id.clone(),
            agent_id: o.agent_id.clone(),
            owner_binding: o.player_id.clone(),
            agent_identity_generation: o.canonical_authority.agent_identity_generation,
            generation,
            delegate_public_key: executor_key.into(),
            revoked,
            nonce,
        };
        let payload = WorldServicePayloadV1::Delegation(ws::sign_read_request(
            "delegation",
            request,
            &self.owner_private(),
        )?);
        let original = self.save_intent(
            participant,
            operation,
            &o.agent_id,
            current.task.as_ref().map(|t| t.task_id.as_str()),
            o.canonical_authority.agent_identity_generation,
            payload,
        )?;
        self.settle_owner_intent_detailed(participant, login, operation, &original)
    }
    pub fn bind_executor(
        &self,
        participant: &str,
        login: &str,
        operation: &str,
        executor_id: &str,
        executor_key: &str,
        generation: u64,
    ) -> Result<EntryOwnerProgress, String> {
        self.bind_executor_detailed(
            participant,
            login,
            operation,
            executor_id,
            executor_key,
            generation,
        )
        .map_err(EntryOwnerError::into_message)
    }
    #[doc(hidden)]
    pub fn bind_executor_detailed(
        &self,
        participant: &str,
        login: &str,
        operation: &str,
        executor_id: &str,
        executor_key: &str,
        generation: u64,
    ) -> Result<EntryOwnerProgress, EntryOwnerError> {
        self.validate_executor_key(executor_key)?;
        self.reserve_owner_operation(participant, operation, "executor_bind")?;
        let requested = GameExecutorOperationV1::Bind {
            executor_id: executor_id.into(),
            executor_public_key: executor_key.into(),
            delegation_generation: DecimalU64(generation),
        };
        if let Some(original) = self.stored_intent(participant, operation)? {
            match &original.payload {
                WorldServicePayloadV1::GameExecutorControl(s)
                    if s.request.operation == requested => {}
                _ => return Err("executor bind operation content conflict".into()),
            };
            return self.settle_owner_intent_detailed(participant, login, operation, &original);
        }
        let current = self.current_owner_detailed(participant, login)?;
        let task = current.task.ok_or("current task unavailable")?;
        let request = GameExecutorControlV1 {
            api_rev: 1,
            client_operation_id: operation.into(),
            fence: GameTaskFenceV1::from_control(&task),
            operation: requested,
        };
        request.validate()?;
        let payload = WorldServicePayloadV1::GameExecutorControl(ws::sign_read_request(
            GAME_EXECUTOR_CONTROL_DOMAIN,
            request,
            &self.owner_private(),
        )?);
        let original = self.save_intent(
            participant,
            operation,
            &task.agent_id,
            Some(&task.task_id),
            task.owner_generation.0,
            payload,
        )?;
        self.settle_owner_intent_detailed(participant, login, operation, &original)
    }
    pub fn stop_executor(
        &self,
        participant: &str,
        login: &str,
        operation: &str,
    ) -> Result<EntryOwnerProgress, String> {
        self.reserve_owner_operation(participant, operation, "executor_stop")?;
        if let Some(original) = self.stored_intent(participant, operation)? {
            match &original.payload {
                WorldServicePayloadV1::GameExecutorControl(s)
                    if s.request.operation == GameExecutorOperationV1::Stop => {}
                _ => return Err("executor stop operation conflict".into()),
            };
            return self.settle_owner_intent(participant, login, operation, &original);
        }
        let current = self.current_owner(participant, login)?;
        let task = current.task.ok_or("current task unavailable")?;
        let request = GameExecutorControlV1 {
            api_rev: 1,
            client_operation_id: operation.into(),
            fence: GameTaskFenceV1::from_control(&task),
            operation: GameExecutorOperationV1::Stop,
        };
        request.validate()?;
        let payload = WorldServicePayloadV1::GameExecutorControl(ws::sign_read_request(
            GAME_EXECUTOR_CONTROL_DOMAIN,
            request,
            &self.owner_private(),
        )?);
        let original = self.save_intent(
            participant,
            operation,
            &task.agent_id,
            Some(&task.task_id),
            task.owner_generation.0,
            payload,
        )?;
        self.settle_owner_intent(participant, login, operation, &original)
    }
    pub(super) fn validate_executor_key(&self, key: &str) -> Result<(), String> {
        validate_independent_executor_key(
            key,
            &hex::encode(self.key.verifying_key().to_bytes()),
            &hex::encode(self.identity.signing_key.verifying_key().to_bytes()),
        )
    }
}

pub(super) fn validate_independent_executor_key(
    key: &str,
    owner: &str,
    login: &str,
) -> Result<(), String> {
    let bytes: [u8; 32] = hex::decode(key)
        .map_err(|_| "invalid executor key")?
        .try_into()
        .map_err(|_| "invalid executor key")?;
    let public =
        ed25519_dalek::VerifyingKey::from_bytes(&bytes).map_err(|_| "invalid executor key")?;
    if key != hex::encode(bytes) || public.is_weak() || key == owner || key == login {
        return Err("executor requires independent strong canonical public key".into());
    }
    Ok(())
}

pub(super) fn validate_owner_receipt(
    request: &SubmitIntentRequest<WorldServicePayloadV1>,
    height: u64,
    receipt: &Value,
) -> Result<(), String> {
    if let WorldServicePayloadV1::GameStarterClaim(signed) = &request.signed_payload {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct StarterClaim {
            agent_id: String,
            player_id: String,
            public_key: Option<String>,
            #[serde(with = "oasis7_agent_api::decimal_u128_wire")]
            amount: u128,
            claimed_at: u64,
            #[serde(default)]
            source_treasury_bucket_id: Option<String>,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct StarterReceipt {
            claim: StarterClaim,
            #[serde(default)]
            events: Vec<Value>,
        }
        let result: StarterReceipt = serde_json::from_value(receipt.clone())
            .map_err(|_| "starter claim receipt malformed")?;
        let claim = result.claim;
        // Canonical finalizer events may accompany the first claim. They are
        // not a substitute for the exact claim/owner checks and are never
        // interpreted here as an independently proved authority or balance.
        let _ = result.events;
        if claim.agent_id != signed.request.agent_id
            || claim.player_id != signed.request.owner_binding
            || claim.public_key.as_deref() != Some(signed.subject_public_key.as_str())
            || claim.amount == 0
            || claim
                .source_treasury_bucket_id
                .as_ref()
                .is_some_and(|b| b.trim().is_empty() || b.len() > 256)
        {
            return Err("starter claim receipt resource mismatch".into());
        }
        let _ = claim.claimed_at;
        return Ok(());
    }
    if let WorldServicePayloadV1::GameNativeDelegation(signed) = &request.signed_payload {
        return super::entry_owner_delegation::validate_native_delegation_receipt(signed, receipt);
    }
    use oasis7_client_api::legacy_task_results::{
        create_control, executor_receipt, publish_receipt,
    };
    // The original correlation and signed request stay together. Only
    // the derived receipt has the JSON representation used for comparison.
    let expected = match &request.signed_payload {
        WorldServicePayloadV1::GameTaskCreate(_) => serde_json::to_value(create_control(request)?),
        WorldServicePayloadV1::GameGoalPublish(_) => {
            serde_json::to_value(publish_receipt(request, height)?)
        }
        WorldServicePayloadV1::GameExecutorControl(_) => {
            serde_json::to_value(executor_receipt(request)?)
        }
        WorldServicePayloadV1::Delegation(s) => Ok(serde_json::json!({"delegation":s.request})),
        _ => return Err("unsupported owner settlement".into()),
    }
    .map_err(|_| "owner receipt encoding failed")?;
    if receipt != &expected {
        return Err("owner receipt resource mismatch".into());
    }
    Ok(())
}
