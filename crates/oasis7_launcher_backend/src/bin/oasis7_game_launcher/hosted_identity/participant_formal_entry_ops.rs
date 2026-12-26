use super::*;
use oasis7_client_api::world_service::{
    private_goal::PreparedGoalReceiptV1, private_goal_read::GOAL_PREPARE_PATH,
};

impl ParticipantEntry {
    pub(in super::super) fn current_owner_anchor(
        &self,
        tx: &IdentityTransaction<'_>,
        expected: &oasis7_client_api::world_service::FormalReadAnchorRefV1,
    ) -> Result<(), StoreError> {
        let cursor = tx
            .get::<PublicationV1>(&self.publication_key()?)?
            .ok_or_else(unavailable)?;
        if self.formal_verifier.is_none() || &cursor.value.anchor != expected {
            return Err(unavailable());
        }
        cursor.value.validate().map_err(|_| unavailable())
    }
}

impl IdentityService {
    pub(in super::super) fn formal_owner_view(
        &mut self,
        sid: Option<&str>,
        account: &str,
        request: &ParticipantOwnerViewRequestV1,
    ) -> Result<Value, StoreError> {
        self.formal_owner_action(sid, account, request, None)
    }

    pub(super) fn formal_owner_action(
        &mut self,
        sid: Option<&str>,
        account: &str,
        request: &ParticipantOwnerViewRequestV1,
        action: Option<OwnerAction<'_>>,
    ) -> Result<Value, StoreError> {
        let entry = self.participant_entry.as_ref().ok_or_else(unavailable)?;
        let verifier = entry.formal_verifier.as_ref().ok_or_else(unavailable)?;
        let read = &request.read.request;
        read.validate_formal_shape()
            .map_err(|_| reject("invalid_request"))?;
        let anchor = read.formal_anchor.as_ref().ok_or_else(unavailable)?;
        let read_industry = action.is_none()
            && entry.owner_control_enabled
            && request.response_profile == Some(ParticipantOwnerViewProfileV1::OwnerIndustryV1);
        if (!read_industry
            && request.response_profile != Some(ParticipantOwnerViewProfileV1::OwnerControlV1))
            || read.world != entry.trust.world
            || read.min_commit.is_some()
            || read.fixed_commit.is_some()
            || request.read.subject_public_key != request.owner.subject_public_key
            || request.owner.request.account_id != account
        {
            return Err(reject("participant_context_mismatch"));
        }
        let token = session_key(
            &self.config.session_key,
            sid.ok_or_else(|| reject("session_expired"))?,
        );
        let epoch = self.config.rp.identity_instance_epoch;
        let start = Instant::now();
        let current = |tx: &mut IdentityTransaction<'_>| {
            if valid_session(tx, &token, epoch, crate::hosted_identity::now_ms())?
                .0
                .account_id
                != account
            {
                return Err(reject("session_expired"));
            }
            if start.elapsed() >= READ_BUDGET {
                return Err(unavailable());
            }
            let private_scope = match &action {
                Some(OwnerAction::Snapshot(q)) => Some(*q),
                Some(OwnerAction::Context(q, _)) => Some(&q.scope),
                Some(OwnerAction::TaskRead(q)) => Some(&q.scope),
                _ => None,
            };
            if let Some(q) = private_scope
                && tx
                    .get::<PublicationV1>(&entry.publication_key()?)?
                    .is_none_or(|row| row.value != q.publication)
            {
                return Err(unavailable());
            }
            entry.current_owner_anchor(tx, anchor)
        };
        // Neither the request nor the primary can select another publication.
        // Keep both network calls outside the session/cursor transactions.
        self.store.transaction(current)?;
        let path = PARTICIPANT_OWNER_VIEW_PATH;
        let owner_view_limit = if read_industry { 262_144 } else { 65_536 };
        let primary: SignedServiceResponse<ParticipantOwnerControlResponseV1> = entry
            .post_formal_bounded(
                &entry.trust.endpoint,
                &entry.trust.service_public_key,
                path,
                request,
                owner_view_limit,
            )?;
        primary
            .payload
            .validate_formal(request, anchor)
            .map_err(|_| unavailable())?;
        self.store.transaction(current)?;
        let independent: SignedServiceResponse<ParticipantOwnerControlResponseV1> = entry
            .post_formal_bounded(
                &verifier.endpoint,
                &verifier.service_public_key,
                path,
                request,
                owner_view_limit,
            )?;
        if primary.payload != independent.payload {
            return Err(unavailable());
        }
        self.store.transaction(current)?;
        if let Some(action) = &action {
            let result = match action {
                OwnerAction::Snapshot(q) => {
                    entry.current_goal_snapshot(request, q, &primary.payload)?
                }
                OwnerAction::Context(q, create) => {
                    entry.formal_context(request, q, &primary.payload, *create)?
                }
                OwnerAction::TaskRead(q) => entry.formal_task_read(request, q, &primary.payload)?,
                OwnerAction::Prepare(q) => {
                    entry.prepare_first_goal(request, q, &primary.payload)?
                }
                OwnerAction::Submit(q) => {
                    entry.submit_formal_owner(request, q, &primary.payload)?
                }
            };
            self.store.transaction(current)?;
            return Ok(result);
        }
        Ok(json!({"api_version":2,"ok":true,"world_response":primary}))
    }
}

impl ParticipantEntry {
    // Both nodes must agree on a newly created, suspended task. Only the primary
    // receives the private proposal, never the independent verifier.
    pub(super) fn first_goal_task<'a>(
        &self,
        observed: &'a ParticipantOwnerControlResponseV1,
    ) -> Result<&'a GameTaskControlV1, StoreError> {
        let owner = &observed.view.canonical_agent_owner;
        let task = observed
            .view
            .game_task_control
            .as_ref()
            .ok_or_else(unavailable)?;
        if !self.formal_goal_enabled
            || task.schema_revision != 1
            || task.task_status != GameTaskStatusV1::Suspended
            || task.executor_epoch.0 != 0
            || task.executor_id.is_some()
            || task.executor_binding.is_some()
            || task.latest_goal_revision.0 != 0
            || task.active_goal_revision.0 != 0
            || task.active_goal_reference.is_some()
            || task.owner_public_key != owner.public_key
            || task.agent_id != owner.agent_id
            || task.owner_binding != owner.player_id
            || task.world_id != owner.world_id
            || task.genesis_digest != self.trust.world.genesis_digest
            || task.reorg_epoch.0 != owner.reorg_epoch
            || task.branch_id != owner.canonical_authority.branch_id
            || task.owner_generation.0 != owner.canonical_authority.agent_identity_generation
        {
            return Err(reject("owner_control_context_mismatch"));
        }
        Ok(task)
    }

    pub(super) fn prepare_first_goal(
        &self,
        access: &ParticipantOwnerViewRequestV1,
        prepare: &SignedGoalPrepareV1,
        observed: &ParticipantOwnerControlResponseV1,
    ) -> Result<Value, StoreError> {
        #[derive(Serialize)]
        struct Forward<'a> {
            access: &'a ParticipantOwnerViewRequestV1,
            prepare: &'a SignedGoalPrepareV1,
        }
        prepare
            .validate_against(self.first_goal_task(observed)?)
            .map_err(|_| reject("owner_control_context_mismatch"))?;
        let response = self.forward_bound(
            "/v1/world/formal-owner-goal-prepare",
            GOAL_PREPARE_PATH,
            &Forward { access, prepare },
            prepare,
        )?;
        let receipt: PreparedGoalReceiptV1 =
            serde_json::from_value(response["world_response"]["payload"].clone())
                .map_err(|_| StoreError::OutcomeUnknown)?;
        receipt
            .validate_against(prepare)
            .map_err(|_| StoreError::OutcomeUnknown)?;
        Ok(response)
    }

    pub(super) fn current_goal_snapshot(
        &self,
        access: &ParticipantOwnerViewRequestV1,
        request: &FormalGoalSnapshotV1,
        observed: &ParticipantOwnerControlResponseV1,
    ) -> Result<Value, StoreError> {
        use oasis7_client_api::world_service::task_context::{
            GoalExecutionSnapshotV1, TASK_SNAPSHOT_PATH,
        };
        #[derive(Serialize)]
        struct Query<'a> {
            access: &'a ParticipantOwnerViewRequestV1,
            request: &'a FormalGoalSnapshotV1,
        }
        request
            .validate_against(access, observed)
            .map_err(|_| reject("owner_control_context_mismatch"))?;
        let response = self.forward_bounded(
            FORMAL_GOAL_SNAPSHOT_PATH,
            TASK_SNAPSHOT_PATH,
            &Query { access, request },
            &request.snapshot,
            2 * 1024 * 1024,
        )?;
        let payload: GoalExecutionSnapshotV1 =
            serde_json::from_value(response["world_response"]["payload"].clone())
                .map_err(|_| unavailable())?;
        request
            .check_delivery(observed, &payload)
            .map_err(|_| unavailable())?;
        Ok(response)
    }

    pub(super) fn formal_task_read(
        &self,
        access: &ParticipantOwnerViewRequestV1,
        request: &FormalTaskReadV1,
        observed: &ParticipantOwnerControlResponseV1,
    ) -> Result<Value, StoreError> {
        use formal_owner_authority::{FORMAL_TASK_READ_PATH, TaskReadOperationV1::*};
        use oasis7_client_api::world_service::{
            task_context::{MAX_PRIVATE_CONTEXT_BYTES, TASK_CONTEXT_READ_PATH},
            task_factory_quote::TASK_FACTORY_QUOTE_PATH,
            task_recipe_quote::TASK_RECIPE_QUOTE_PATH,
        };
        #[derive(Serialize)]
        struct Query<'a> {
            access: &'a ParticipantOwnerViewRequestV1,
            request: &'a FormalTaskReadV1,
        }
        request
            .validate_against(access, observed)
            .map_err(|_| reject("owner_control_context_mismatch"))?;
        let query = Query { access, request };
        let limit = MAX_PRIVATE_CONTEXT_BYTES;
        match &request.operation {
            Industry => self.forward_bounded(
                FORMAL_TASK_READ_PATH,
                FORMAL_TASK_READ_PATH,
                &query,
                request,
                limit,
            ),
            Context(q) => self.forward_bounded(
                FORMAL_TASK_READ_PATH,
                TASK_CONTEXT_READ_PATH,
                &query,
                q,
                limit,
            ),
            Factory(q) => self.forward_bounded(
                FORMAL_TASK_READ_PATH,
                TASK_FACTORY_QUOTE_PATH,
                &query,
                q,
                limit,
            ),
            Recipe(q) => self.forward_bounded(
                FORMAL_TASK_READ_PATH,
                TASK_RECIPE_QUOTE_PATH,
                &query,
                q,
                limit,
            ),
        }
    }

    pub(super) fn formal_context(
        &self,
        access: &ParticipantOwnerViewRequestV1,
        request: &FormalContextV1,
        observed: &ParticipantOwnerControlResponseV1,
        create: bool,
    ) -> Result<Value, StoreError> {
        use oasis7_client_api::world_service::task_context::{
            MAX_PRIVATE_CONTEXT_BYTES, PreparedTaskContextV1, TASK_CONTEXT_PREPARE_PATH,
        };
        #[derive(Serialize)]
        struct Query<'a> {
            access: &'a ParticipantOwnerViewRequestV1,
            request: &'a FormalContextV1,
        }
        request
            .validate_against(access, observed)
            .map_err(|_| reject("owner_control_context_mismatch"))?;
        let path = if create {
            FORMAL_CONTEXT_PREPARE_PATH
        } else {
            FORMAL_CONTEXT_LOOKUP_PATH
        };
        let response = self.forward_bounded(
            path,
            TASK_CONTEXT_PREPARE_PATH,
            &Query { access, request },
            &request.prepare,
            MAX_PRIVATE_CONTEXT_BYTES,
        )?;
        let record: PreparedTaskContextV1 =
            serde_json::from_value(response["world_response"]["payload"].clone())
                .map_err(|_| unavailable())?;
        request
            .check_delivery(observed, &record)
            .map_err(|_| unavailable())?;
        Ok(response)
    }

    // Only scoped Owner operations can reach the formal node.
    // A volatile receipt is never terminal. Use formal_lookup for settlement.
    pub(super) fn submit_formal_owner(
        &self,
        access: &ParticipantOwnerViewRequestV1,
        submit: &TaskSubmit,
        observed: &ParticipantOwnerControlResponseV1,
    ) -> Result<Value, StoreError> {
        use oasis7_client_api::world_service::{
            AdmissionDurability, FormalReadProfileV1, IntentOutcome, IntentResponse,
        };
        #[derive(Serialize)]
        struct Forward<'a> {
            access: &'a ParticipantOwnerViewRequestV1,
            submit: &'a TaskSubmit,
        }
        match &submit.signed_payload {
            WorldServicePayloadV1::GameTaskCreate(signed) => {
                let task = &signed.request;
                let owner = &observed.view.canonical_agent_owner;
                if observed.view.game_task_control.is_some()
                    || owner.agent_id != task.agent_id
                    || owner.player_id != task.owner_binding
                    || owner.public_key != signed.subject_public_key
                    || owner.world_id != task.world_id
                    || self.trust.world.genesis_digest != task.genesis_digest
                    || owner.reorg_epoch != task.reorg_epoch.0
                    || owner.canonical_authority.branch_id != task.branch_id
                    || owner.canonical_authority.agent_identity_generation
                        != task.owner_generation.0
                {
                    return Err(reject("owner_control_context_mismatch"));
                }
            }
            WorldServicePayloadV1::GameGoalPublish(signed) => {
                let task = self.first_goal_task(observed)?;
                let q = &signed.request;
                q.validate().map_err(|_| reject("invalid_request"))?;
                if q.task_id != task.task_id
                    || q.agent_id != task.agent_id
                    || q.world_id != task.world_id
                    || q.genesis_digest != task.genesis_digest
                    || q.owner_public_key != task.owner_public_key
                    || signed.subject_public_key != task.owner_public_key
                    || q.owner_binding != task.owner_binding
                    || q.owner_generation != task.owner_generation
                    || q.branch_id != task.branch_id
                    || q.reorg_epoch != task.reorg_epoch
                    || q.expected_task_revision != task.task_revision
                    || q.expected_latest_goal_revision != task.latest_goal_revision
                {
                    return Err(reject("owner_control_context_mismatch"));
                }
            }
            payload @ (WorldServicePayloadV1::Cognition(_)
            | WorldServicePayloadV1::Scheduler(_))
                if self.formal_first_factory_enabled =>
            {
                formal_owner_authority::validate_executor_write(observed, payload)
                    .map_err(|_| reject("owner_control_context_mismatch"))?;
            }
            payload if self.formal_executor_setup_enabled => {
                formal_owner_authority::validate_setup(observed, payload)
                    .map_err(|_| reject("owner_control_context_mismatch"))?;
            }
            _ => return Err(reject("owner_control_operation_not_allowed")),
        }
        let response = self.forward_bound(
            FORMAL_OWNER_SUBMIT,
            SUBMIT_PATH,
            &Forward { access, submit },
            submit,
        )?;
        let accepted: IntentResponse<Value> =
            serde_json::from_value(response["world_response"]["payload"].clone())
                .map_err(|_| StoreError::OutcomeUnknown)?;
        accepted
            .validate(&submit.correlation)
            .map_err(|_| StoreError::OutcomeUnknown)?;
        if accepted.formal_profile != Some(FormalReadProfileV1::controlled())
            || accepted.gameplay_submit_tick.is_some()
            || accepted.terminal_recovery_authority.is_some()
            || accepted.execution_evidence_scope.is_some()
            || !matches!(
                accepted.outcome,
                IntentOutcome::Received {
                    durability: AdmissionDurability::Volatile
                }
            )
        {
            return Err(StoreError::OutcomeUnknown);
        }
        Ok(response)
    }

    pub(in super::super) fn configure_verifier(&mut self, config: &str) -> Result<(), String> {
        let verifier: Verifier =
            parse_request(config.as_bytes()).map_err(|_| "invalid formal verifier")?;
        Self::validate_origin(&verifier.endpoint)?;
        let key = &verifier.service_public_key;
        crate::hosted_identity::native_key::public_key(&json!({"public_key":key}))
            .map_err(|_| "invalid formal verifier key")?;
        if self.first_owner_generation.is_none()
            || verifier.endpoint == self.trust.endpoint
            || key.eq_ignore_ascii_case(&self.issuer_public_key)
            || key.eq_ignore_ascii_case(&self.trust.service_public_key)
            || verifier.checkpoint_digest.len() != 64
            || !verifier
                .checkpoint_digest
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        {
            return Err("formal verifier requires independent pins and an exclusive issuer".into());
        }
        self.formal_verifier = Some(verifier);
        Ok(())
    }

    pub(super) fn post_formal<Q: Serialize, T: Serialize + serde::de::DeserializeOwned>(
        &self,
        endpoint: &str,
        service_key: &str,
        path: &str,
        request: &Q,
    ) -> Result<SignedServiceResponse<T>, StoreError> {
        self.post_formal_bounded(endpoint, service_key, path, request, 65_536)
    }

    pub(super) fn post_formal_bounded<Q: Serialize, T: Serialize + serde::de::DeserializeOwned>(
        &self,
        endpoint: &str,
        service_key: &str,
        path: &str,
        request: &Q,
        max_bytes: usize,
    ) -> Result<SignedServiceResponse<T>, StoreError> {
        let response = self
            .http
            .post(format!("{endpoint}{path}"))
            .json(request)
            .send()
            .map_err(|_| unavailable())?;
        if response.status().as_u16() != 200 {
            return Err(unavailable());
        }
        let mut bytes = Vec::new();
        response
            .take(max_bytes as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| unavailable())?;
        if bytes.len() > max_bytes {
            return Err(unavailable());
        }
        let raw: Value = parse_request(&bytes).map_err(|_| unavailable())?;
        let reply: SignedServiceResponse<T> =
            serde_json::from_value(raw.clone()).map_err(|_| unavailable())?;
        if serde_json::to_value(&reply).map_err(|_| unavailable())? != raw {
            return Err(unavailable());
        }
        verify_reply(path, request, &reply, service_key).map_err(|_| unavailable())?;
        Ok(reply)
    }

    pub(super) fn publication_key(&self) -> Result<String, StoreError> {
        // Key by World, not issuer or service keys. Rotating any of those pins
        // cannot silently start another history, or re-enable legacy reads.
        Ok(format!(
            "participant-formal:{}",
            request_digest("oasis7.participant-formal-world.v1", &self.trust.world,)
                .map_err(|_| unavailable())?
        ))
    }

    pub(in super::super) fn require_legacy_policy(
        &self,
        tx: &mut IdentityTransaction<'_>,
    ) -> Result<(), StoreError> {
        if self.formal_verifier.is_some()
            || tx.get::<PublicationV1>(&self.publication_key()?)?.is_some()
        {
            return Err(unavailable());
        }
        Ok(())
    }

    pub(in super::super) fn read_policy(
        &self,
        store: &mut IdentityStore,
    ) -> Result<PolicyRead, StoreError> {
        let key = self.publication_key()?;
        let previous =
            store.transaction(|tx| Ok(tx.get::<PublicationV1>(&key)?.map(|r| r.value)))?;
        let Some(verifier) = &self.formal_verifier else {
            if previous.is_some() {
                return Err(unavailable());
            }
            return Ok(PolicyRead {
                value: self.policy()?,
                key,
                formal: None,
            });
        };
        let started = Instant::now();
        let mut nonce = [0; 32];
        getrandom::fill(&mut nonce).map_err(|_| unavailable())?;
        let challenge = sign_read_request(
            PIN_PATH,
            PinRequestV1 {
                world: self.trust.world.clone(),
                primary: self.trust.service_public_key.clone(),
                verifier: verifier.service_public_key.clone(),
                origin_digest: verifier.checkpoint_digest.clone(),
                previous,
                nonce: hex::encode(nonce),
            },
            &self.issuer_key,
        )
        .map_err(|_| unavailable())?;
        PinRequestV1::verify(&challenge, &self.trust.world, &verifier.checkpoint_digest)
            .map_err(|_| unavailable())?;
        let publication: SignedServiceResponse<PublicationV1> = self.post_formal(
            &verifier.endpoint,
            &verifier.service_public_key,
            PIN_PATH,
            &challenge,
        )?;
        publication
            .payload
            .check_previous(challenge.request.previous.as_ref())
            .map_err(|_| unavailable())?;
        let read = QualifiedRead {
            started,
            challenge,
            publication,
        };
        let request = FormalParticipantRequestV1::policy(
            read.signed_read(self)?,
            ParticipantPolicyRequestV1 {
                contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                expected_world: self.trust.world.clone(),
                trust_config_ref: self.trust.service_public_key.clone(),
                observation_nonce: String::new(),
            },
            &self.issuer_key,
        )
        .map_err(|_| unavailable())?;
        let FormalParticipantObservationV1::Policy(value) = read.observe(self, &request)? else {
            return Err(unavailable());
        };
        if value["authority_source"] != "governed"
            || value["policy"]["generation"].as_u64() != self.first_owner_generation
            || self.first_owner_generation.is_none()
            || value["policy"]["issuer_public_key"] != self.issuer_public_key
            || value["policy"]["registry_complete"] != true
            || value["policy"]["enabled"] != value["available"]
            || !value["available"].is_boolean()
        {
            return Err(unavailable());
        }
        Ok(PolicyRead {
            value,
            key,
            formal: Some(read),
        })
    }
}
