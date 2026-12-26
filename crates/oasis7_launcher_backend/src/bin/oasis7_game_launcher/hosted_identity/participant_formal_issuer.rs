//! Opt-in formal observations for initial reservations, exact grants,
//! discovery and same-owner recovery. The launcher is not a World verifier:
//! it pins a separate loopback verifier that replays the formal history and
//! checks the primary's full signed response against its private registry.
use super::super::store::{IdentityStore, IdentityTransaction};
use super::*;
use formal_issuer::{
    OriginalV1, PIN_PATH, PinRequestV1, PublicationV1, QUALIFY_PATH, QualificationV1, SEAL_PATH,
    SealV1, read_nonce, verify_reply,
};
use oasis7_client_api::world_service::{
    ReadWorldViewRequest, VIEW_PATH, WORLD_SERVICE_CONTRACT_VERSION,
};
use std::time::Instant;

pub(super) const FORMAL_OWNER_SUBMIT: &str = "/v1/world/formal-owner-submit";
use formal_owner_authority::{
    FORMAL_CONTEXT_LOOKUP_PATH, FORMAL_CONTEXT_PREPARE_PATH, FORMAL_GOAL_SNAPSHOT_PATH,
    FormalContextV1, FormalGoalSnapshotV1, FormalTaskReadV1,
};
use oasis7_client_api::world_service::{
    private_goal::{PreparedGoalReceiptV1, SignedGoalPrepareV1},
    private_goal_read::GOAL_PREPARE_PATH,
};
enum OwnerAction<'a> {
    Snapshot(&'a FormalGoalSnapshotV1),
    Context(&'a FormalContextV1, bool),
    TaskRead(&'a FormalTaskReadV1),
    Submit(&'a TaskSubmit),
    Prepare(&'a SignedGoalPrepareV1),
}
type TaskSubmit = SubmitIntentRequest<WorldServicePayloadV1>;

#[path = "participant_device_control.rs"]
mod device_control;

const KIND: &str = "participant_formal_publication";
const READ_BUDGET: Duration = Duration::from_secs(5);
fn unavailable() -> StoreError {
    reject("participant_unavailable")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Verifier {
    endpoint: String,
    service_public_key: String,
    checkpoint_digest: String,
}

struct QualifiedRead {
    started: Instant,
    challenge: SignedReadRequest<PinRequestV1>,
    publication: SignedServiceResponse<PublicationV1>,
}

pub(super) struct PolicyRead {
    pub(super) value: Value,
    key: String,
    formal: Option<QualifiedRead>,
}

impl PolicyRead {
    /// Serialize the cursor update with the existing session and account
    /// checks. A concurrent change requires another verified read, even if
    /// the earlier request returned a numerically higher candidate position.
    pub(super) fn commit(&self, tx: &mut IdentityTransaction<'_>) -> Result<(), StoreError> {
        let existing = tx.get::<PublicationV1>(&self.key)?;
        let Some(read) = &self.formal else {
            return if existing.is_none() {
                Ok(())
            } else {
                Err(unavailable())
            };
        };
        read.check_time()?;
        let next = &read.publication.payload;
        let old = existing.as_ref().map(|r| &r.value);
        if old == Some(next) {
            return Ok(());
        }
        if old != read.challenge.request.previous.as_ref() {
            return Err(unavailable());
        }
        next.check_previous(old).map_err(|_| unavailable())?;
        match existing {
            None => tx.create(&self.key, KIND, None, None, next)?,
            Some(row) => tx.replace(&self.key, row.row_version, KIND, None, None, next)?,
        }
        read.check_time()
    }

    pub(super) fn check_time(&self) -> Result<(), StoreError> {
        if let Some(read) = &self.formal {
            read.check_time()?;
        }
        Ok(())
    }

    pub(super) fn binding(
        &self,
        entry: &ParticipantEntry,
        q: ParticipantBindingRequestV1,
    ) -> Result<ParticipantBindingResponseV1, StoreError> {
        let read = self.formal.as_ref().ok_or_else(unavailable)?;
        let request =
            FormalParticipantRequestV1::binding(read.signed_read(entry)?, q, &entry.issuer_key)
                .map_err(|_| unavailable())?;
        let result = read.observe(entry, &request)?;
        let (
            FormalParticipantQueryV1::Binding(original),
            FormalParticipantObservationV1::Binding(v),
        ) = (&request.query, result)
        else {
            return Err(unavailable());
        };
        v.validate(original).map_err(|_| unavailable())?;
        Ok(v)
    }

    pub(super) fn slot(
        &self,
        entry: &ParticipantEntry,
        q: ParticipantBindingRequestV1,
    ) -> Result<ParticipantSlotStateV1, StoreError> {
        let read = self.formal.as_ref().ok_or_else(unavailable)?;
        let request =
            FormalParticipantRequestV1::slot(read.signed_read(entry)?, q, &entry.issuer_key)
                .map_err(|_| unavailable())?;
        let result = read.observe(entry, &request)?;
        let (FormalParticipantQueryV1::Slot(original), FormalParticipantObservationV1::Slot(v)) =
            (&request.query, result)
        else {
            return Err(unavailable());
        };
        v.validate(original).map_err(|_| unavailable())?;
        if v.state == ParticipantSlotStateV1::Vacant && self.value["policy"]["enabled"] != true {
            return Err(unavailable());
        }
        Ok(v.state)
    }
}

impl ParticipantEntry {
    pub(super) fn current_owner_anchor(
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
    pub(super) fn formal_owner_view(
        &mut self,
        sid: Option<&str>,
        account: &str,
        request: &ParticipantOwnerViewRequestV1,
    ) -> Result<Value, StoreError> {
        self.formal_owner_action(sid, account, request, None)
    }

    fn formal_owner_action(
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
            if valid_session(tx, &token, epoch, super::super::now_ms())?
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
    fn first_goal_task<'a>(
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

    fn prepare_first_goal(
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

    fn current_goal_snapshot(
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

    fn formal_task_read(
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

    fn formal_context(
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
    fn submit_formal_owner(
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

    pub(super) fn configure_verifier(&mut self, config: &str) -> Result<(), String> {
        let verifier: Verifier =
            parse_request(config.as_bytes()).map_err(|_| "invalid formal verifier")?;
        Self::validate_origin(&verifier.endpoint)?;
        let key = &verifier.service_public_key;
        super::super::native_key::public_key(&json!({"public_key":key}))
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

    fn post_formal<Q: Serialize, T: Serialize + serde::de::DeserializeOwned>(
        &self,
        endpoint: &str,
        service_key: &str,
        path: &str,
        request: &Q,
    ) -> Result<SignedServiceResponse<T>, StoreError> {
        self.post_formal_bounded(endpoint, service_key, path, request, 65_536)
    }

    fn post_formal_bounded<Q: Serialize, T: Serialize + serde::de::DeserializeOwned>(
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

    fn publication_key(&self) -> Result<String, StoreError> {
        // Key by World, not issuer or service keys. Rotating any of those pins
        // cannot silently start another history, or re-enable legacy reads.
        Ok(format!(
            "participant-formal:{}",
            request_digest("oasis7.participant-formal-world.v1", &self.trust.world,)
                .map_err(|_| unavailable())?
        ))
    }

    pub(super) fn require_legacy_policy(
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

    pub(super) fn read_policy(&self, store: &mut IdentityStore) -> Result<PolicyRead, StoreError> {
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

impl QualifiedRead {
    fn check_time(&self) -> Result<(), StoreError> {
        if self.started.elapsed() >= READ_BUDGET {
            Err(unavailable())
        } else {
            Ok(())
        }
    }

    fn signed_read(
        &self,
        entry: &ParticipantEntry,
    ) -> Result<SignedReadRequest<ReadWorldViewRequest>, StoreError> {
        sign_read_request(
            VIEW_PATH,
            ReadWorldViewRequest {
                world: entry.trust.world.clone(),
                formal_anchor: Some(self.publication.payload.anchor.clone()),
                observation_nonce: Some(read_nonce(&self.publication).map_err(|_| unavailable())?),
                contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                scope_id: "public".into(),
                min_commit: None,
                fixed_commit: None,
                deadline_unix_ms: None,
            },
            &entry.issuer_key,
        )
        .map_err(|_| unavailable())
    }

    fn observe(
        &self,
        entry: &ParticipantEntry,
        request: &FormalParticipantRequestV1,
    ) -> Result<FormalParticipantObservationV1, StoreError> {
        self.check_time()?;
        let verifier = entry.formal_verifier.as_ref().ok_or_else(unavailable)?;
        let original = OriginalV1 {
            challenge: self.challenge.clone(),
            publication: self.publication.clone(),
            request: request.clone(),
        };
        original
            .verify(&entry.trust.world, &verifier.checkpoint_digest)
            .map_err(|_| unavailable())?;
        let seal: SignedServiceResponse<SealV1> = entry.post_formal(
            &entry.trust.endpoint,
            &entry.trust.service_public_key,
            SEAL_PATH,
            &original,
        )?;
        self.check_time()?;
        let q = QualificationV1 { original, seal };
        let checked: SignedServiceResponse<PublicationV1> = entry.post_formal(
            &verifier.endpoint,
            &verifier.service_public_key,
            QUALIFY_PATH,
            &q,
        )?;
        self.check_time()?;
        if checked.payload != self.publication.payload {
            return Err(unavailable());
        }
        Ok(q.seal.payload.observation)
    }
}

impl PolicyRead {
    pub(super) fn publication(&self) -> Option<&PublicationV1> {
        self.formal.as_ref().map(|read| &read.publication.payload)
    }
}

impl IdentityService {
    pub(in super::super) fn formal_owner_control(
        &mut self,
        sid: Option<&str>,
        account: &str,
        bytes: &[u8],
    ) -> Result<Value, StoreError> {
        use formal_issuer::{OWNER_LOOKUP_PATH, OwnerLookupV1};
        #[derive(Deserialize, Serialize)]
        #[serde(deny_unknown_fields)]
        struct Envelope {
            access: ParticipantOwnerViewRequestV1,
            operation: Operation,
        }
        #[derive(Deserialize, Serialize)]
        #[serde(
            tag = "kind",
            content = "request",
            rename_all = "snake_case",
            deny_unknown_fields
        )]
        enum Operation {
            #[serde(rename = "formal_lookup")]
            Lookup(Box<OwnerLookupV1>),
            #[serde(rename = "formal_task_create")]
            TaskCreate(Box<TaskSubmit>),
            #[serde(rename = "formal_goal_prepare")]
            GoalPrepare(Box<SignedGoalPrepareV1>),
            #[serde(rename = "formal_goal_publish")]
            GoalPublish(Box<TaskSubmit>),
            #[serde(rename = "formal_goal_snapshot")]
            Snapshot(Box<FormalGoalSnapshotV1>),
            #[serde(rename = "formal_context_prepare")]
            ContextPrepare(Box<FormalContextV1>),
            #[serde(rename = "formal_context_lookup")]
            ContextLookup(Box<FormalContextV1>),
            #[serde(rename = "formal_task_read")]
            TaskRead(Box<FormalTaskReadV1>),
            #[serde(rename = "formal_executor_submit")]
            Executor(Box<TaskSubmit>),
            #[serde(rename = "formal_delegation")]
            Delegation(Box<TaskSubmit>),
            #[serde(rename = "formal_executor_bind")]
            Bind(Box<TaskSubmit>),
            #[serde(rename = "formal_native_delegation")]
            Native(Box<TaskSubmit>),
        }
        let envelope: Envelope = parse_request(bytes).map_err(|_| reject("invalid_request"))?;
        if serde_json::to_value(&envelope).map_err(|_| reject("invalid_request"))?
            != parse_request::<Value>(bytes).map_err(|_| reject("invalid_request"))?
        {
            return Err(reject("invalid_request"));
        }
        let Envelope { access, operation } = envelope;
        let entry = self.participant_entry.as_ref().ok_or_else(unavailable)?;
        self.check_participant_subject(&access.owner.request, account, entry)?;
        // Each operation tag admits exactly one payload. A narrower opt-in
        // cannot be used to smuggle a different signed operation.
        let allowed = match &operation {
            Operation::Lookup(_) | Operation::GoalPrepare(_) => true,
            Operation::TaskRead(_) => entry.formal_first_factory_enabled,
            Operation::Executor(s) => {
                entry.formal_first_factory_enabled
                    && matches!(
                        &s.signed_payload,
                        WorldServicePayloadV1::Scheduler(_) | WorldServicePayloadV1::Cognition(_)
                    )
            }
            Operation::ContextPrepare(_) => {
                entry.formal_context_prepare_enabled
                    && entry.formal_executor_setup_enabled
                    && entry.formal_goal_enabled
            }
            Operation::ContextLookup(_) => entry.formal_goal_enabled,
            Operation::Snapshot(_) => {
                entry.formal_executor_setup_enabled && entry.formal_goal_enabled
            }
            Operation::TaskCreate(s) => {
                matches!(&s.signed_payload, WorldServicePayloadV1::GameTaskCreate(_))
            }
            Operation::GoalPublish(s) => {
                entry.formal_goal_enabled
                    && matches!(&s.signed_payload, WorldServicePayloadV1::GameGoalPublish(_))
            }
            Operation::Delegation(s) => {
                entry.formal_executor_setup_enabled
                    && matches!(&s.signed_payload, WorldServicePayloadV1::Delegation(_))
            }
            Operation::Bind(s) => {
                entry.formal_executor_setup_enabled
                    && matches!(
                        &s.signed_payload,
                        WorldServicePayloadV1::GameExecutorControl(_)
                    )
            }
            Operation::Native(s) => {
                entry.formal_executor_setup_enabled
                    && matches!(
                        &s.signed_payload,
                        WorldServicePayloadV1::GameNativeDelegation(_)
                    )
            }
        };
        if !allowed {
            return Err(reject("owner_control_operation_not_allowed"));
        }
        let create = matches!(&operation, Operation::ContextPrepare(_));
        let q = match operation {
            Operation::TaskRead(q) => {
                return self.formal_owner_action(
                    sid,
                    account,
                    &access,
                    Some(OwnerAction::TaskRead(&q)),
                );
            }
            Operation::Lookup(q) => q,
            Operation::ContextPrepare(q) | Operation::ContextLookup(q) => {
                return self.formal_owner_action(
                    sid,
                    account,
                    &access,
                    Some(OwnerAction::Context(&q, create)),
                );
            }
            Operation::Snapshot(q) => {
                return self.formal_owner_action(
                    sid,
                    account,
                    &access,
                    Some(OwnerAction::Snapshot(&q)),
                );
            }
            Operation::GoalPrepare(q) => {
                if !entry.formal_goal_enabled
                    || q.subject_public_key != access.owner.subject_public_key
                    || access.read.request.scope_id != format!("agent:{}", q.request.agent_id)
                    || access.read.request.deadline_unix_ms.is_some()
                {
                    return Err(reject("owner_control_operation_not_allowed"));
                }
                q.verify().map_err(|_| reject("authentication_failed"))?;
                return self.formal_owner_action(
                    sid,
                    account,
                    &access,
                    Some(OwnerAction::Prepare(&q)),
                );
            }
            Operation::TaskCreate(submit)
            | Operation::Executor(submit)
            | Operation::GoalPublish(submit)
            | Operation::Delegation(submit)
            | Operation::Bind(submit)
            | Operation::Native(submit) => {
                submit.validate().map_err(|_| reject("invalid_request"))?;
                let (public, agent) = match &submit.signed_payload {
                    WorldServicePayloadV1::Scheduler(_) | WorldServicePayloadV1::Cognition(_) => {
                        let f = formal_owner_authority::executor_fence(&submit.signed_payload)
                            .map_err(|_| reject("invalid_request"))?;
                        (&f.owner_public_key, &f.agent_id)
                    }
                    WorldServicePayloadV1::GameTaskCreate(signed) => {
                        (&signed.subject_public_key, &signed.request.agent_id)
                    }
                    WorldServicePayloadV1::GameGoalPublish(signed) => {
                        (&signed.subject_public_key, &signed.request.agent_id)
                    }
                    WorldServicePayloadV1::Delegation(signed) => {
                        (&signed.subject_public_key, &signed.request.agent_id)
                    }
                    WorldServicePayloadV1::GameExecutorControl(signed) => {
                        (&signed.subject_public_key, &signed.request.fence.agent_id)
                    }
                    WorldServicePayloadV1::GameNativeDelegation(signed) => {
                        (&signed.subject_public_key, &signed.request.fence.agent_id)
                    }
                    _ => return Err(reject("owner_control_operation_not_allowed")),
                };
                let actual = oasis7_client_api::world_service_correlation::derive_correlation(
                    entry.trust.world.clone(),
                    &submit.signed_payload,
                )
                .map_err(|_| reject("invalid_request"))?;
                if submit.deadline_unix_ms.is_some()
                    || access.read.request.deadline_unix_ms.is_some()
                    || actual != submit.correlation
                    || public != &access.owner.subject_public_key
                    || access.read.request.scope_id != format!("agent:{agent}")
                {
                    return Err(reject("participant_context_mismatch"));
                }
                return self.formal_owner_action(
                    sid,
                    account,
                    &access,
                    Some(OwnerAction::Submit(&submit)),
                );
            }
        };
        // VIEW_JSON_PATH proves role access. VIEW_PATH independently authorizes
        // history for that very same account, agent, nonce and publication.
        if q.read.request != access.read.request
            || q.read.subject_public_key != access.read.subject_public_key
        {
            return Err(reject("participant_context_mismatch"));
        }
        let correlation = q
            .verify(&entry.trust.world)
            .map_err(|_| reject("invalid_request"))?;
        self.formal_owner_view(sid, account, &access)?;
        self.qualified_original(
            sid,
            account,
            OWNER_LOOKUP_PATH,
            &q,
            &q.publication,
            &correlation,
        )
    }

    pub(super) fn formal_registration_lookup(
        &mut self,
        sid: Option<&str>,
        account: &str,
        payload: &Value,
    ) -> Result<Value, StoreError> {
        use formal_issuer::{REGISTRATION_LOOKUP_PATH, RegistrationLookupV1};
        let entry = self.participant_entry.as_ref().ok_or_else(unavailable)?;
        let q: RegistrationLookupV1 =
            serde_json::from_value(payload.clone()).map_err(|_| reject("invalid_request"))?;
        if serde_json::to_value(&q).map_err(|_| reject("invalid_request"))? != *payload {
            return Err(reject("invalid_request"));
        }
        let WorldServicePayloadV1::GameParticipantRegister { owner, .. } = &q.lookup.original
        else {
            return Err(reject("participant_context_mismatch"));
        };
        self.check_participant_subject(&owner.request, account, entry)?;
        let correlation = q
            .verify(&entry.trust.world)
            .map_err(|_| reject("invalid_request"))?;
        self.qualified_original(
            sid,
            account,
            REGISTRATION_LOOKUP_PATH,
            &q,
            &q.publication,
            &correlation,
        )
    }

    fn qualified_original(
        &mut self,
        sid: Option<&str>,
        account: &str,
        path: &str,
        q: &impl Serialize,
        publication: &PublicationV1,
        correlation: &oasis7_client_api::world_service::RequestCorrelation,
    ) -> Result<Value, StoreError> {
        use oasis7_client_api::world_service::{
            FormalReadProfileV1, IntentOutcome, IntentResponse,
        };
        let entry = self.participant_entry.as_ref().ok_or_else(unavailable)?;
        let verifier = entry.formal_verifier.as_ref().ok_or_else(unavailable)?;
        let key = entry.publication_key()?;
        let token = session_key(
            &self.config.session_key,
            sid.ok_or_else(|| reject("session_expired"))?,
        );
        let epoch = self.config.rp.identity_instance_epoch;
        let start = Instant::now();
        let current = |tx: &mut IdentityTransaction<'_>| {
            if valid_session(tx, &token, epoch, super::super::now_ms())?
                .0
                .account_id
                != account
            {
                return Err(reject("session_expired"));
            }
            if start.elapsed() >= READ_BUDGET
                || tx
                    .get::<PublicationV1>(&key)?
                    .is_none_or(|row| &row.value != publication)
            {
                return Err(unavailable());
            }
            Ok(())
        };
        // The browser can only name the cursor persisted by a qualified read.
        // Never hold a transaction across either loopback call.
        self.store.transaction(current)?;
        let primary: SignedServiceResponse<IntentResponse<Value>> = entry.post_formal(
            &entry.trust.endpoint,
            &entry.trust.service_public_key,
            path,
            q,
        )?;
        let observation = &primary.payload;
        observation
            .validate(correlation)
            .map_err(|_| unavailable())?;
        if observation.formal_profile != Some(FormalReadProfileV1::controlled())
            || observation.execution_evidence_scope.is_some()
            || observation.terminal_recovery_authority.is_some()
            || !matches!(
                observation.outcome,
                IntentOutcome::Committed { .. } | IntentOutcome::Rejected { .. }
            )
        {
            return Err(unavailable());
        }
        self.store.transaction(current)?;
        let independent: SignedServiceResponse<IntentResponse<Value>> =
            entry.post_formal(&verifier.endpoint, &verifier.service_public_key, path, q)?;
        if independent.payload != *observation {
            return Err(unavailable());
        }
        self.store.transaction(current)?;
        Ok(json!({"api_version":2,"ok":true,"world_response":primary}))
    }
}
