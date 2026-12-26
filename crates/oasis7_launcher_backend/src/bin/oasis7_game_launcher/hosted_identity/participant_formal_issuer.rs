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
use oasis7_client_api::world_service::private_goal::SignedGoalPrepareV1;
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
#[path = "participant_formal_entry_ops.rs"]
mod entry_ops;

const KIND: &str = "participant_formal_publication";
const READ_BUDGET: Duration = Duration::from_secs(5);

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
