//! Trusted local owner control. Executor clients never receive this object.
use super::*;
use oasis7_agent_api::game::*;
use oasis7_client_api::{
    world_service::{self as ws, *},
    world_service_wire::{AuthenticatedLookup, WorldServicePayloadV1},
};
use oasis7_client_storage::identity_store::OwnerControlStore;
#[path = "entry_owner_client.rs"]
mod entry_owner_client;
#[path = "entry_owner_delegation.rs"]
mod entry_owner_delegation;
pub use entry_owner_client::EntryOwnerProgress;
/// Preserve failure origin across the trusted Owner path. The existing public
/// APIs still return their original String diagnostics; cold entry consumes
/// this private classification and never exposes those messages.
#[derive(Debug)]
pub enum EntryOwnerError {
    Local(String),
    Http(IdentityHttpError),
    Receipt(String),
    MissingResponse,
    AuthenticationRequired(String),
}

impl From<String> for EntryOwnerError {
    fn from(message: String) -> Self {
        Self::Local(message)
    }
}
impl From<&str> for EntryOwnerError {
    fn from(message: &str) -> Self {
        Self::Local(message.into())
    }
}
impl From<IdentityHttpError> for EntryOwnerError {
    fn from(error: IdentityHttpError) -> Self {
        Self::Http(error)
    }
}
impl EntryOwnerError {
    pub(super) fn into_message(self) -> String {
        match self {
            Self::Local(message)
            | Self::Receipt(message)
            | Self::AuthenticationRequired(message) => message,
            Self::Http(error) => error.into_message(),
            Self::MissingResponse => "owner control outcome unknown; retain original".into(),
        }
    }
    /// Neither blocked nor unknown is a verified terminal business outcome.
    /// These fixed enums contain no server text, original payload or secret.
    pub fn recovery_state(&self) -> (&'static str, &'static str) {
        match self {
            Self::MissingResponse | Self::Http(IdentityHttpError::Transport(_)) => {
                ("unknown", "owner_outcome_unknown")
            }
            Self::Http(IdentityHttpError::HttpStatus { status: 429, .. }) => {
                ("unknown", "owner_rate_limited")
            }
            Self::AuthenticationRequired(_)
            | Self::Http(IdentityHttpError::HttpStatus { status: 401, .. }) => {
                ("action_required", "owner_authentication_required")
            }
            Self::Http(IdentityHttpError::HttpStatus { error_code, .. })
                if error_code == "authentication_failed" =>
            {
                ("action_required", "owner_authentication_required")
            }
            Self::Http(IdentityHttpError::HttpStatus { error_code, .. })
                if error_code == "csrf_failed" =>
            {
                ("blocked", "owner_csrf_failed")
            }
            Self::Http(IdentityHttpError::HttpStatus { error_code, .. })
                if error_code == "origin_rejected" =>
            {
                ("blocked", "owner_origin_rejected")
            }
            Self::Http(IdentityHttpError::HttpStatus { error_code, .. })
                if error_code == "upstream_forbidden" =>
            {
                ("blocked", "owner_upstream_forbidden")
            }
            Self::Http(IdentityHttpError::HttpStatus { status, .. })
                if *status == 202 || *status == 408 =>
            {
                ("unknown", "owner_outcome_unknown")
            }
            Self::Http(IdentityHttpError::HttpStatus { status, .. }) if *status >= 500 => {
                ("unknown", "owner_service_unavailable")
            }
            Self::Http(IdentityHttpError::HttpStatus { .. }) => {
                ("blocked", "owner_request_refused")
            }
            Self::Receipt(_) => ("blocked", "owner_receipt_validation_failed"),
            Self::Local(_) | Self::Http(IdentityHttpError::Other(_)) => {
                ("blocked", "owner_local_or_protocol_failure")
            }
        }
    }
    pub fn participant_recovery_state(&self) -> (&'static str, &'static str) {
        match self {
            Self::MissingResponse | Self::Http(IdentityHttpError::Transport(_)) => {
                ("unknown", "participant_outcome_unknown")
            }
            Self::Http(IdentityHttpError::HttpStatus { status: 429, .. }) => {
                ("unknown", "participant_rate_limited")
            }
            Self::AuthenticationRequired(_)
            | Self::Http(IdentityHttpError::HttpStatus { status: 401, .. }) => {
                ("action_required", "participant_authentication_required")
            }
            Self::Http(IdentityHttpError::HttpStatus { error_code, .. })
                if error_code == "authentication_failed" =>
            {
                ("action_required", "participant_authentication_required")
            }
            Self::Http(IdentityHttpError::HttpStatus { error_code, .. })
                if error_code == "csrf_failed" =>
            {
                ("blocked", "participant_csrf_failed")
            }
            Self::Http(IdentityHttpError::HttpStatus { error_code, .. })
                if error_code == "origin_rejected" =>
            {
                ("blocked", "participant_origin_rejected")
            }
            Self::Http(IdentityHttpError::HttpStatus { error_code, .. })
                if error_code == "upstream_forbidden" =>
            {
                ("blocked", "participant_upstream_forbidden")
            }
            Self::Http(IdentityHttpError::HttpStatus { status, .. })
                if *status == 202 || *status == 408 =>
            {
                ("unknown", "participant_outcome_unknown")
            }
            Self::Http(IdentityHttpError::HttpStatus { status, .. }) if *status >= 500 => {
                ("unknown", "participant_service_unavailable")
            }
            Self::Http(IdentityHttpError::HttpStatus { .. }) => {
                ("blocked", "participant_request_refused")
            }
            Self::Receipt(_) => ("blocked", "participant_receipt_validation_failed"),
            Self::Local(_) | Self::Http(IdentityHttpError::Other(_)) => {
                ("blocked", "participant_local_or_protocol_failure")
            }
        }
    }
    pub fn retry_after_header_secs(&self) -> Option<u64> {
        match self {
            Self::Http(IdentityHttpError::HttpStatus {
                retry_after: Some(duration),
                ..
            }) => Some(duration.as_secs().max(1)),
            _ => None,
        }
    }
}

pub use entry_owner_delegation::{
    DEFAULT_SELF_GRANT_VALID_TICKS, MAX_SELF_GRANT_VALID_TICKS, SELF_GRANT_ALLOWED_ACTIONS,
    validate_self_grant_params,
};
#[cfg(test)]
#[path = "participant_client_tests.rs"]
mod tests;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParticipantClientConfig {
    pub identity: IdentityClientConfig,
    pub identity_instance_epoch: DecimalU64,
    pub world: WorldIdentity,
    pub trusted_world_service_key: String,
    pub owner_state_directory: PathBuf,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParticipantProgress {
    pub stage: String,
    pub state: String,
    pub operation_id: String,
    pub account_id: String,
    pub agent_id: Option<String>,
    pub next_action: String,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct ParticipantOwnerObservation {
    pub receipt: GameParticipantReceiptV1,
    pub owner: oasis7_proto::viewer::CanonicalAgentOwnerFenceV1,
    pub version: ProjectionVersion,
    pub logical_tick: u64,
    pub task: Option<GameTaskControlV1>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct ParticipantOwnerIndustryObservation {
    pub receipt: GameParticipantReceiptV1,
    pub owner: oasis7_proto::viewer::CanonicalAgentOwnerFenceV1,
    pub version: ProjectionVersion,
    pub logical_tick: u64,
    pub task: Option<GameTaskControlV1>,
    pub native_delegation_source_id: String,
    pub native_delegation_authorizations:
        Vec<oasis7_agent_api::world_quote::AgentDelegationAuthorizationV1>,
    pub ordinary_starter: oasis7_agent_api::world_action::OrdinaryStarterStatusV1,
}
pub struct ParticipantClient {
    identity: IdentityClient,
    owner: OwnerControlStore,
    key: SigningKey,
    config: ParticipantClientConfig,
    scope: String,
}
impl ParticipantClient {
    #[doc(hidden)]
    pub fn validate(config: &ParticipantClientConfig) -> Result<(), String> {
        http::validate_config(&config.identity)?;
        config.world.validate().map_err(|e| e.to_string())?;
        let bytes: [u8; 32] = hex::decode(&config.trusted_world_service_key)
            .map_err(|_| "invalid service key")?
            .try_into()
            .map_err(|_| "invalid service key")?;
        let key =
            ed25519_dalek::VerifyingKey::from_bytes(&bytes).map_err(|_| "invalid service key")?;
        if key.is_weak()
            || config.identity_instance_epoch.0 == 0
            || config.owner_state_directory == config.identity.state_directory
        {
            return Err("invalid participant trust or key isolation".into());
        }
        Ok(())
    }
    /// Explicit local creation only; separate random owner material and directory.
    pub fn initialize_owner(
        config: &ParticipantClientConfig,
        passphrase: &[u8],
    ) -> Result<String, String> {
        Self::validate(config)?;
        let owner = OwnerControlStore::create(&config.owner_state_directory, passphrase)?;
        Ok(hex::encode(
            SigningKey::from_bytes(owner.owner_seed())
                .verifying_key()
                .to_bytes(),
        ))
    }
    pub fn new(config: ParticipantClientConfig, passphrase: &[u8]) -> Result<Self, String> {
        Self::validate(&config)?;
        let identity = IdentityClient::new(config.identity.clone(), passphrase)?;
        let owner = OwnerControlStore::open(&config.owner_state_directory, passphrase)?;
        let key = SigningKey::from_bytes(owner.owner_seed());
        if key.verifying_key() == identity.signing_key.verifying_key() {
            return Err("owner must differ from login key".into());
        }
        let scope = ws::request_digest(
            "participant-client-trust",
            &(
                &identity.scope,
                &config.world,
                &config.trusted_world_service_key,
            ),
        )?;
        Ok(Self {
            identity,
            owner,
            key,
            config,
            scope,
        })
    }
    fn authorized_call(
        &self,
        login_operation: &str,
        path: &str,
        body: &Value,
    ) -> Result<Value, String> {
        self.authorized_call_detailed(login_operation, path, body)
            .map_err(EntryOwnerError::into_message)
    }
    fn authorized_call_detailed(
        &self,
        login_operation: &str,
        path: &str,
        body: &Value,
    ) -> Result<Value, EntryOwnerError> {
        validate_operation(login_operation)?;
        let session = self
            .identity
            .store
            .read_original::<IdentitySession>(
                &self.identity.scope,
                login_operation,
                "login-session",
            )?
            .ok_or_else(|| {
                EntryOwnerError::AuthenticationRequired(
                    "action_required: explicit fresh identity login".into(),
                )
            })?;
        let encoded_body =
            serde_json::to_string(body).map_err(|_| "participant request encoding failed")?;
        for attempt in 0..2 {
            let mut original = OriginalRequest {
                path: "/session".into(),
                cookie: session.cookie.clone(),
                csrf: String::new(),
                body: String::new(),
            };
            let (current, _) = self
                .identity
                .call_detailed("GET", "/session", Some(&original))?;
            if current["account"]["account_id"] != session.account_id {
                return Err("identity session subject changed".into());
            }
            original.path = "/capabilities".into();
            let (caps, _) = self
                .identity
                .call_detailed("GET", "/capabilities", Some(&original))?;
            original.csrf = caps["csrf_token"]
                .as_str()
                .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                .ok_or("identity CSRF unavailable")?
                .into();
            original.path = path.into();
            original.body = encoded_body.clone();
            match self.identity.call_detailed("POST", path, Some(&original)) {
                Ok((v, _)) => return Ok(v),
                Err(IdentityHttpError::HttpStatus {
                    status: 403,
                    ref error_code,
                    ..
                }) if attempt == 0 && error_code == "csrf_failed" => continue,
                Err(err) => return Err(EntryOwnerError::from(err)),
            }
        }
        Err("identity CSRF retry exhausted".into())
    }
}

const MAX_RECEIVED_ATTEMPTS: usize = 16;
const VOLATILE_RECEIVED_READONLY_GRACE_MS: u64 = 60_000;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct ParticipantStoredWireV1 {
    identity_instance_epoch: DecimalU64,
    valid_until_tick: DecimalU64,
    received_at_unix_ms: u64,
    correlation: RequestCorrelation,
    lookup: AuthenticatedLookup,
}

impl ParticipantClient {
    fn ensure_business_original(
        &self,
        operation: &str,
        login_operation: &str,
    ) -> Result<SignedReadRequest<GameParticipantRegisterV1>, EntryOwnerError> {
        validate_operation(operation)?;
        let session = self
            .identity
            .store
            .read_original::<IdentitySession>(
                &self.identity.scope,
                login_operation,
                "login-session",
            )?
            .ok_or_else(|| {
                EntryOwnerError::AuthenticationRequired(
                    "action_required: explicit fresh identity login".into(),
                )
            })?;
        let request = GameParticipantRegisterV1 {
            api_rev: 1,
            client_operation_id: operation.into(),
            identity_namespace: GameIdentityNamespaceV1 {
                service_id: self.config.identity.identity_service_id.clone(),
                environment_id: self.config.identity.environment_id.clone(),
                instance_epoch: self.config.identity_instance_epoch,
            },
            account_id: session.account_id,
            world_id: self.config.world.world_id.clone(),
            genesis_digest: self.config.world.genesis_digest.clone(),
            owner_public_key: hex::encode(self.key.verifying_key().to_bytes()),
            owner_key_version: DecimalU64(1),
        };
        request.validate()?;
        if let Some(old) = self
            .owner
            .read_original::<SignedReadRequest<GameParticipantRegisterV1>>(
                &self.scope,
                operation,
                "participant-business-original",
            )?
        {
            let mut expected = request.clone();
            expected.identity_namespace.instance_epoch =
                old.request.identity_namespace.instance_epoch;
            if old.request != expected
                || old.subject_public_key != request.owner_public_key
                || old.request.identity_namespace.instance_epoch.0
                    > self.config.identity_instance_epoch.0
            {
                return Err("participant original content conflict".into());
            }
            ws::private_goal::verify_owner_signature_strict(
                GAME_PARTICIPANT_REGISTER_DOMAIN,
                &old.request,
                &old.subject_public_key,
                &old.signature_hex,
            )?;
            Ok(old)
        } else {
            let private = zeroize::Zeroizing::new(hex::encode(self.key.to_bytes()));
            let signed =
                ws::sign_read_request(GAME_PARTICIPANT_REGISTER_DOMAIN, request, &private)?;
            let winner: SignedReadRequest<GameParticipantRegisterV1> = self.owner.put_original(
                &self.scope,
                operation,
                "participant-business-original",
                &signed,
            )?;
            if winner != signed {
                return Err("participant original content conflict".into());
            }
            Ok(winner)
        }
    }

    fn verify_stored_wire(
        &self,
        owner: &SignedReadRequest<GameParticipantRegisterV1>,
        stored: &ParticipantStoredWireV1,
    ) -> Result<(), EntryOwnerError> {
        let WorldServicePayloadV1::GameParticipantRegister {
            owner: saved_owner,
            admission: saved_admission,
        } = &stored.lookup.original
        else {
            return Err("participant stored lookup payload mismatch".into());
        };
        let derived = oasis7_client_api::world_service_correlation::derive_correlation(
            self.config.world.clone(),
            &stored.lookup.original,
        )?;
        if saved_owner != owner
            || stored.identity_instance_epoch != self.config.identity_instance_epoch
            || saved_admission.request.valid_until_tick != stored.valid_until_tick
            || derived != stored.correlation
            || stored.lookup.request.key != stored.correlation.key
        {
            return Err("participant stored lookup binding mismatch".into());
        }
        Ok(())
    }

    fn settled_progress(
        &self,
        operation: &str,
        r: &GameParticipantRegisterV1,
    ) -> Result<Option<ParticipantProgress>, EntryOwnerError> {
        let Some(settled) = self.owner.read_original::<GameParticipantReceiptV1>(
            &self.scope,
            operation,
            "participant-settlement",
        )?
        else {
            return Ok(None);
        };
        self.validate_participant_receipt(r, &self.config.world, &settled)?;
        Ok(Some(ParticipantProgress {
            stage: "participant_binding".into(),
            state: "pending".into(),
            operation_id: operation.into(),
            account_id: r.account_id.clone(),
            agent_id: Some(settled.agent_id),
            next_action: "verify_canonical_owner_view".into(),
        }))
    }

    fn active_received_attempt(
        &self,
        operation: &str,
        owner: &SignedReadRequest<GameParticipantRegisterV1>,
    ) -> Result<(Option<(usize, ParticipantStoredWireV1)>, usize), EntryOwnerError> {
        for slot in 0..MAX_RECEIVED_ATTEMPTS {
            let stage = format!("participant-received-attempt-{slot}");
            let Some(received) = self.owner.read_original::<ParticipantStoredWireV1>(
                &self.scope,
                operation,
                &stage,
            )?
            else {
                return Ok((None, slot));
            };
            let expired_stage = format!("participant-expired-attempt-{slot}");
            let is_expired =
                self.owner
                    .read_original::<bool>(&self.scope, operation, &expired_stage)?
                    == Some(true);
            if is_expired || received.identity_instance_epoch != self.config.identity_instance_epoch
            {
                continue;
            }
            self.verify_stored_wire(owner, &received)?;
            return Ok((Some((slot, received)), slot + 1));
        }
        Err("participant volatile recovery attempts exhausted; inspect world finality".into())
    }

    fn record_received_attempt(
        &self,
        operation: &str,
        slot: usize,
        wire: &ParticipantStoredWireV1,
    ) -> Result<(), EntryOwnerError> {
        if slot >= MAX_RECEIVED_ATTEMPTS {
            return Err(
                "participant volatile recovery attempts exhausted; inspect world finality".into(),
            );
        }
        let stage = format!("participant-received-attempt-{slot}");
        let _ = self
            .owner
            .put_original(&self.scope, operation, &stage, wire)?;
        Ok(())
    }

    fn mark_received_attempt_expired(
        &self,
        operation: &str,
        slot: usize,
    ) -> Result<(), EntryOwnerError> {
        let stage = format!("participant-expired-attempt-{slot}");
        let _ = self
            .owner
            .put_original(&self.scope, operation, &stage, &true)?;
        Ok(())
    }

    fn fetch_verified_admission(
        &self,
        login_operation: &str,
        owner: &SignedReadRequest<GameParticipantRegisterV1>,
    ) -> Result<(bool, SignedReadRequest<GameParticipantAdmissionV1>), EntryOwnerError> {
        let reply = self.authorized_call_detailed(
            login_operation,
            "/participant/authorize",
            &serde_json::to_value(owner).map_err(|_| "participant original encoding failed")?,
        )?;
        if reply["phase"] != "participant_authorized" {
            return Err("participant authorization unavailable".into());
        }
        let registration_enabled = reply["new_registration_enabled"]
            .as_bool()
            .ok_or("participant policy availability missing")?;
        let admission: SignedReadRequest<GameParticipantAdmissionV1> =
            serde_json::from_value(reply["admission"].clone())
                .map_err(|_| EntryOwnerError::Receipt("participant admission malformed".into()))?;
        let a = &admission.request;
        let r = &owner.request;
        if a.identity_namespace.service_id != r.identity_namespace.service_id
            || a.identity_namespace.environment_id != r.identity_namespace.environment_id
            || a.identity_namespace.instance_epoch != self.config.identity_instance_epoch
            || a.account_id != r.account_id
            || a.world_id != r.world_id
            || a.genesis_digest != r.genesis_digest
            || a.owner_public_key != r.owner_public_key
            || a.business_digest
                != oasis7_client_api::world_service_correlation::participant_business_digest(r)?
        {
            return Err(EntryOwnerError::Receipt(
                "participant authorization binding mismatch".into(),
            ));
        }
        oasis7_client_api::world_service::private_goal::verify_owner_signature_strict(
            GAME_PARTICIPANT_ADMISSION_DOMAIN,
            a,
            &admission.subject_public_key,
            &admission.signature_hex,
        )
        .map_err(EntryOwnerError::Receipt)?;
        Ok((registration_enabled, admission))
    }

    /// Read-only participant recovery for an already-authorized original.
    /// Never calls `/participant/authorize` or `/participant/submit`.
    pub fn query_original(
        &self,
        operation: &str,
        login_operation: &str,
    ) -> Result<ParticipantProgress, String> {
        self.query_original_detailed(operation, login_operation)
            .map_err(EntryOwnerError::into_message)
    }

    #[doc(hidden)]
    pub fn query_original_detailed(
        &self,
        operation: &str,
        login_operation: &str,
    ) -> Result<ParticipantProgress, EntryOwnerError> {
        let owner = self.ensure_business_original(operation, login_operation)?;
        let r = &owner.request;
        if let Some(settled) = self.settled_progress(operation, r)? {
            return Ok(settled);
        }
        let (active_received, next_received_slot) =
            self.active_received_attempt(operation, &owner)?;
        if let Some((slot, received)) = active_received {
            let observed = self.world_call_detailed(
                login_operation,
                "/participant/lookup",
                LOOKUP_PATH,
                &received.lookup,
                &received.correlation,
            )?;
            if matches!(observed.outcome, IntentOutcome::Expired) {
                self.mark_received_attempt_expired(operation, slot)?;
                return Ok(ParticipantProgress {
                    stage: "participant_binding".into(),
                    state: "unknown".into(),
                    operation_id: operation.into(),
                    account_id: r.account_id.clone(),
                    agent_id: None,
                    next_action: "query_original".into(),
                });
            }
            if matches!(observed.outcome, IntentOutcome::Unknown) {
                return Ok(ParticipantProgress {
                    stage: "participant_binding".into(),
                    state: "pending".into(),
                    operation_id: operation.into(),
                    account_id: r.account_id.clone(),
                    agent_id: None,
                    next_action: "query_original".into(),
                });
            }
            return self.progress_detailed(operation, r, &observed.outcome);
        }
        let first_stage = format!(
            "participant-first-wire-epoch-{}-slot-{next_received_slot}",
            self.config.identity_instance_epoch.0
        );
        let Some(first) = self.owner.read_original::<ParticipantStoredWireV1>(
            &self.scope,
            operation,
            &first_stage,
        )?
        else {
            return Ok(ParticipantProgress {
                stage: "participant_binding".into(),
                state: "unknown".into(),
                operation_id: operation.into(),
                account_id: r.account_id.clone(),
                agent_id: None,
                next_action: "query_original".into(),
            });
        };
        self.verify_stored_wire(&owner, &first)?;
        let observed = self.world_call_detailed(
            login_operation,
            "/participant/lookup",
            LOOKUP_PATH,
            &first.lookup,
            &first.correlation,
        )?;
        if matches!(observed.outcome, IntentOutcome::Expired) {
            self.record_received_attempt(operation, next_received_slot, &first)?;
            self.mark_received_attempt_expired(operation, next_received_slot)?;
            return Ok(ParticipantProgress {
                stage: "participant_binding".into(),
                state: "unknown".into(),
                operation_id: operation.into(),
                account_id: r.account_id.clone(),
                agent_id: None,
                next_action: "query_original".into(),
            });
        }
        if matches!(observed.outcome, IntentOutcome::Received { .. }) {
            let mut recorded = first;
            recorded.received_at_unix_ms = http::now_ms();
            self.record_received_attempt(operation, next_received_slot, &recorded)?;
        }
        self.progress_detailed(operation, r, &observed.outcome)
    }

    /// Creates one immutable business original before any possible submission.
    /// Every invocation queries its original key before an exact retry, and
    /// once `Received` is acknowledged, subsequent polls stay strictly read-only
    /// unless a signed service proof establishes the volatile admission window
    /// expired without committing.
    pub fn register(
        &self,
        operation: &str,
        login_operation: &str,
    ) -> Result<ParticipantProgress, String> {
        self.register_detailed(operation, login_operation)
            .map_err(EntryOwnerError::into_message)
    }

    #[doc(hidden)]
    pub fn register_detailed(
        &self,
        operation: &str,
        login_operation: &str,
    ) -> Result<ParticipantProgress, EntryOwnerError> {
        let owner = self.ensure_business_original(operation, login_operation)?;
        let r = &owner.request;
        if let Some(settled) = self.settled_progress(operation, r)? {
            return Ok(settled);
        }
        let (active_received, mut next_received_slot) =
            self.active_received_attempt(operation, &owner)?;
        let mut preverified_admission: Option<(
            bool,
            SignedReadRequest<GameParticipantAdmissionV1>,
        )> = None;
        let mut skip_post_authorize_lookup = false;

        if let Some((slot, received)) = active_received {
            let observed = self.world_call_detailed(
                login_operation,
                "/participant/lookup",
                LOOKUP_PATH,
                &received.lookup,
                &received.correlation,
            )?;
            match &observed.outcome {
                IntentOutcome::Expired => {
                    self.mark_received_attempt_expired(operation, slot)?;
                    next_received_slot = slot + 1;
                    skip_post_authorize_lookup = true;
                }
                IntentOutcome::Unknown => {
                    if http::now_ms()
                        < received
                            .received_at_unix_ms
                            .saturating_add(VOLATILE_RECEIVED_READONLY_GRACE_MS)
                    {
                        return Ok(ParticipantProgress {
                            stage: "participant_binding".into(),
                            state: "pending".into(),
                            operation_id: operation.into(),
                            account_id: r.account_id.clone(),
                            agent_id: None,
                            next_action: "query_original".into(),
                        });
                    }
                    let (enabled, fresh_admission) =
                        self.fetch_verified_admission(login_operation, &owner)?;
                    if fresh_admission.request.valid_from_tick.0 <= received.valid_until_tick.0 {
                        return Ok(ParticipantProgress {
                            stage: "participant_binding".into(),
                            state: "pending".into(),
                            operation_id: operation.into(),
                            account_id: r.account_id.clone(),
                            agent_id: None,
                            next_action: "query_original".into(),
                        });
                    }
                    // Canonical world logical_tick has passed `received.valid_until_tick`.
                    // Re-check `/participant/lookup` once so a commit at `<= valid_until_tick`
                    // between our initial lookup and `/participant/authorize` is never missed.
                    let rechecked = self.world_call_detailed(
                        login_operation,
                        "/participant/lookup",
                        LOOKUP_PATH,
                        &received.lookup,
                        &received.correlation,
                    )?;
                    if !matches!(
                        rechecked.outcome,
                        IntentOutcome::Unknown | IntentOutcome::Expired
                    ) {
                        return self.progress_detailed(operation, r, &rechecked.outcome);
                    }
                    self.mark_received_attempt_expired(operation, slot)?;
                    next_received_slot = slot + 1;
                    preverified_admission = Some((enabled, fresh_admission));
                    skip_post_authorize_lookup = true;
                }
                other => return self.progress_detailed(operation, r, other),
            }
        } else {
            while next_received_slot < MAX_RECEIVED_ATTEMPTS {
                let first_stage = format!(
                    "participant-first-wire-epoch-{}-slot-{next_received_slot}",
                    self.config.identity_instance_epoch.0
                );
                let Some(first) = self.owner.read_original::<ParticipantStoredWireV1>(
                    &self.scope,
                    operation,
                    &first_stage,
                )?
                else {
                    break;
                };
                self.verify_stored_wire(&owner, &first)?;
                let observed = self.world_call_detailed(
                    login_operation,
                    "/participant/lookup",
                    LOOKUP_PATH,
                    &first.lookup,
                    &first.correlation,
                )?;
                match &observed.outcome {
                    IntentOutcome::Expired => {
                        self.record_received_attempt(operation, next_received_slot, &first)?;
                        self.mark_received_attempt_expired(operation, next_received_slot)?;
                        next_received_slot += 1;
                    }
                    IntentOutcome::Unknown => {
                        skip_post_authorize_lookup = true;
                        break;
                    }
                    _ => {
                        if matches!(observed.outcome, IntentOutcome::Received { .. }) {
                            let mut recorded = first;
                            recorded.received_at_unix_ms = http::now_ms();
                            self.record_received_attempt(operation, next_received_slot, &recorded)?;
                        }
                        return self.progress_detailed(operation, r, &observed.outcome);
                    }
                }
            }
        }
        if next_received_slot >= MAX_RECEIVED_ATTEMPTS {
            return Err(
                "participant volatile recovery attempts exhausted; inspect world finality".into(),
            );
        }

        let (registration_enabled, admission) = match preverified_admission {
            Some(pair) => pair,
            None => self.fetch_verified_admission(login_operation, &owner)?,
        };
        let valid_until_tick = admission.request.valid_until_tick;
        let payload = WorldServicePayloadV1::GameParticipantRegister {
            owner: owner.clone(),
            admission,
        };
        let correlation = oasis7_client_api::world_service_correlation::derive_correlation(
            self.config.world.clone(),
            &payload,
        )?;
        let stage = format!(
            "participant-attempt-{}",
            ws::request_digest("admission-original", &payload)?.trim_start_matches("blake3:")
        );
        let original: WorldServicePayloadV1 =
            self.owner
                .put_original(&self.scope, operation, &stage, &payload)?;
        if original != payload {
            return Err("participant transport original conflict".into());
        }
        let lookup = AuthenticatedLookup {
            request: LookupIntentRequest {
                contract_version: 1,
                key: correlation.key.clone(),
            },
            original: payload.clone(),
        };
        let submit = SubmitIntentRequest {
            contract_version: 1,
            correlation: correlation.clone(),
            deadline_unix_ms: None,
            signed_payload: payload,
        };
        let originals: (
            AuthenticatedLookup,
            SubmitIntentRequest<WorldServicePayloadV1>,
        ) = self.owner.put_original(
            &self.scope,
            operation,
            &format!("wire-{}", stage),
            &(lookup, submit),
        )?;
        let mut stored_wire = ParticipantStoredWireV1 {
            identity_instance_epoch: self.config.identity_instance_epoch,
            valid_until_tick,
            received_at_unix_ms: 0,
            correlation: correlation.clone(),
            lookup: originals.0.clone(),
        };
        let first_stage = format!(
            "participant-first-wire-epoch-{}-slot-{next_received_slot}",
            self.config.identity_instance_epoch.0
        );
        let _ = self
            .owner
            .put_original(&self.scope, operation, &first_stage, &stored_wire)?;
        if !skip_post_authorize_lookup {
            let observed = self.world_call_detailed(
                login_operation,
                "/participant/lookup",
                LOOKUP_PATH,
                &originals.0,
                &correlation,
            )?;
            if !matches!(observed.outcome, IntentOutcome::Unknown) {
                if matches!(observed.outcome, IntentOutcome::Received { .. }) {
                    stored_wire.received_at_unix_ms = http::now_ms();
                    self.record_received_attempt(operation, next_received_slot, &stored_wire)?;
                }
                return self.progress_detailed(operation, r, &observed.outcome);
            }
        }
        if !registration_enabled {
            return Ok(ParticipantProgress {
                stage: "participant_binding".into(),
                state: "blocked".into(),
                operation_id: operation.into(),
                account_id: r.account_id.clone(),
                agent_id: None,
                next_action: "await_authorized_registration".into(),
            });
        }
        let response = self.world_call_detailed(
            login_operation,
            "/participant/submit",
            SUBMIT_PATH,
            &originals.1,
            &correlation,
        )?;
        if matches!(response.outcome, IntentOutcome::Received { .. }) {
            stored_wire.received_at_unix_ms = http::now_ms();
            self.record_received_attempt(operation, next_received_slot, &stored_wire)?;
        }
        self.progress_detailed(operation, r, &response.outcome)
    }
    /// Historical local evidence only; never current authorization or ownership.
    pub fn status(&self, operation: &str) -> Result<ParticipantProgress, String> {
        validate_operation(operation)?;
        let original = self
            .owner
            .read_original::<SignedReadRequest<GameParticipantRegisterV1>>(
                &self.scope,
                operation,
                "participant-business-original",
            )?;
        let settled = self.owner.read_original::<GameParticipantReceiptV1>(
            &self.scope,
            operation,
            "participant-settlement",
        )?;
        Ok(ParticipantProgress {
            stage: "participant_binding".into(),
            state: if original.is_some() {
                "unknown"
            } else {
                "not_started"
            }
            .into(),
            operation_id: operation.into(),
            account_id: original.map(|r| r.request.account_id).unwrap_or_default(),
            agent_id: settled.map(|r| r.agent_id),
            next_action: "revalidate_session_and_query_original".into(),
        })
    }
    fn access(
        &self,
        operation: &str,
        login: &str,
    ) -> Result<
        (
            ws::participant_discovery::ParticipantOwnerViewRequestV1,
            GameParticipantReceiptV1,
        ),
        String,
    > {
        self.access_detailed(operation, login)
            .map_err(EntryOwnerError::into_message)
    }
    fn access_detailed(
        &self,
        operation: &str,
        login: &str,
    ) -> Result<
        (
            ws::participant_discovery::ParticipantOwnerViewRequestV1,
            GameParticipantReceiptV1,
        ),
        EntryOwnerError,
    > {
        validate_operation(operation)?;
        let owner = self
            .owner
            .read_original::<SignedReadRequest<GameParticipantRegisterV1>>(
                &self.scope,
                operation,
                "participant-business-original",
            )?
            .ok_or("participant original missing; reconcile original identity")?;
        let receipt = self
            .owner
            .read_original::<GameParticipantReceiptV1>(
                &self.scope,
                operation,
                "participant-settlement",
            )?
            .ok_or("participant settlement unknown; query original")?;
        let reply = self.authorized_call_detailed(
            login,
            "/participant/authorize",
            &serde_json::to_value(&owner).map_err(|_| "participant original malformed")?,
        )?;
        let admission: SignedReadRequest<GameParticipantAdmissionV1> =
            serde_json::from_value(reply["admission"].clone())
                .map_err(|_| "participant admission missing")?;
        let mut nonce = [0u8; 32];
        getrandom::fill(&mut nonce).map_err(|_| "owner observation randomness unavailable")?;
        let read_request = ReadWorldViewRequest {
            contract_version: 1,
            observation_nonce: Some(hex::encode(nonce)),
            formal_anchor: None,
            world: self.config.world.clone(),
            scope_id: format!("agent:{}", receipt.agent_id),
            min_commit: None,
            fixed_commit: None,
            deadline_unix_ms: None,
        };
        let private = zeroize::Zeroizing::new(hex::encode(self.key.to_bytes()));
        let read = ws::sign_read_request(VIEW_JSON_PATH, read_request, &private)?;
        let request = ws::participant_discovery::ParticipantOwnerViewRequestV1 {
            owner,
            admission,
            read,
            response_profile: None,
        };
        Ok((request, receipt))
    }
    pub(super) fn owner_control_call(
        &self,
        participant_operation: &str,
        login: &str,
        operation: ws::entry_control::EntryOwnerOperationV1,
    ) -> Result<Value, String> {
        self.owner_control_call_detailed(participant_operation, login, operation)
            .map_err(EntryOwnerError::into_message)
    }
    pub(super) fn owner_control_call_detailed(
        &self,
        participant_operation: &str,
        login: &str,
        operation: ws::entry_control::EntryOwnerOperationV1,
    ) -> Result<Value, EntryOwnerError> {
        let (mut access, _) = self.access_detailed(participant_operation, login)?;
        access.response_profile =
            Some(ws::participant_discovery::ParticipantOwnerViewProfileV1::OwnerControlV1);
        let request = ws::entry_control::EntryOwnerControlRequestV1 { access, operation };
        let digest = ws::request_digest("entry-owner-transport-original", &request)?;
        let request: ws::entry_control::EntryOwnerControlRequestV1 = self.owner.put_original(
            &self.scope,
            participant_operation,
            &format!("owner-control-{}", digest.trim_start_matches("blake3:")),
            &request,
        )?;
        let reply = self.authorized_call_detailed(
            login,
            "/entry-owner/control",
            &serde_json::to_value(request).map_err(|_| "owner request encoding failed")?,
        )?;
        if reply["world_response"].is_null() {
            return Err(EntryOwnerError::MissingResponse);
        }
        Ok(reply["world_response"].clone())
    }
    fn owner_view_with_profile(
        &self,
        operation: &str,
        login: &str,
        profile: ws::participant_discovery::ParticipantOwnerViewProfileV1,
    ) -> Result<
        (
            GameParticipantReceiptV1,
            ws::participant_discovery::ParticipantOwnerControlResponseV1,
        ),
        String,
    > {
        self.owner_view_with_profile_detailed(operation, login, profile)
            .map_err(EntryOwnerError::into_message)
    }
    fn owner_view_with_profile_detailed(
        &self,
        operation: &str,
        login: &str,
        profile: ws::participant_discovery::ParticipantOwnerViewProfileV1,
    ) -> Result<
        (
            GameParticipantReceiptV1,
            ws::participant_discovery::ParticipantOwnerControlResponseV1,
        ),
        EntryOwnerError,
    > {
        let (mut request, receipt) = self.access_detailed(operation, login)?;
        request.response_profile = Some(profile);
        let reply = self.authorized_call_detailed(
            login,
            "/participant/owner-view",
            &serde_json::to_value(&request).map_err(|_| "owner view request encoding failed")?,
        )?;
        let response: SignedServiceResponse<
            ws::participant_discovery::ParticipantOwnerControlResponseV1,
        > = serde_json::from_value(reply["world_response"].clone())
            .map_err(|_| "owner view response malformed")?;
        ws::verify_service_response(
            ws::participant_discovery::PARTICIPANT_OWNER_VIEW_PATH,
            &ws::request_digest(
                ws::participant_discovery::PARTICIPANT_OWNER_VIEW_PATH,
                &request,
            )?,
            &response,
            &self.config.trusted_world_service_key,
        )?;
        response.payload.validate(&request)?;
        let fence = &response.payload.view.canonical_agent_owner;
        let binding = &response.payload.version.commit.binding;
        if fence.agent_id != receipt.agent_id
            || fence.public_key != receipt.owner_public_key
            || fence.world_id != receipt.world_id
            || fence.player_id != receipt.owner_binding
            || fence.canonical_authority.agent_identity_generation != receipt.owner_generation.0
            || fence.canonical_authority.branch_id != binding.branch_id
            || fence.reorg_epoch != binding.reorg_generation
        {
            return Err("canonical owner observation differs from binding".into());
        }
        if response
            .payload
            .view
            .game_task_control
            .as_ref()
            .is_some_and(|t| {
                t.agent_id != fence.agent_id
                    || t.owner_public_key != fence.public_key
                    || t.owner_binding != receipt.owner_binding
                    || t.world_id != receipt.world_id
                    || t.genesis_digest != receipt.genesis_digest
                    || t.owner_generation.0 != receipt.owner_generation.0
                    || t.branch_id != binding.branch_id
                    || t.reorg_epoch.0 != binding.reorg_generation
            })
        {
            return Err("task control differs from owner observation".into());
        }
        Ok((receipt, response.payload))
    }
    pub fn current_owner(
        &self,
        operation: &str,
        login: &str,
    ) -> Result<ParticipantOwnerObservation, String> {
        self.current_owner_detailed(operation, login)
            .map_err(EntryOwnerError::into_message)
    }
    #[doc(hidden)]
    pub fn current_owner_detailed(
        &self,
        operation: &str,
        login: &str,
    ) -> Result<ParticipantOwnerObservation, EntryOwnerError> {
        let (receipt, payload) = self.owner_view_with_profile_detailed(
            operation,
            login,
            ws::participant_discovery::ParticipantOwnerViewProfileV1::OwnerControlV1,
        )?;
        Ok(ParticipantOwnerObservation {
            receipt,
            owner: payload.view.canonical_agent_owner,
            version: payload.version,
            logical_tick: payload.logical_tick,
            task: payload.view.game_task_control,
        })
    }
    pub fn current_owner_industry(
        &self,
        operation: &str,
        login: &str,
    ) -> Result<ParticipantOwnerIndustryObservation, String> {
        let (receipt, payload) = self.owner_view_with_profile(
            operation,
            login,
            ws::participant_discovery::ParticipantOwnerViewProfileV1::OwnerIndustryV1,
        )?;
        let native_delegation_source_id = payload
            .view
            .native_delegation_source_id
            .ok_or("owner industry view missing native_delegation_source_id")?;
        let native_delegation_authorizations = payload
            .view
            .native_delegation_authorizations
            .ok_or("owner industry view missing native_delegation_authorizations")?;
        let ordinary_starter = payload
            .view
            .ordinary_starter
            .ok_or("owner industry view missing ordinary_starter")?;
        Ok(ParticipantOwnerIndustryObservation {
            receipt,
            owner: payload.view.canonical_agent_owner,
            version: payload.version,
            logical_tick: payload.logical_tick,
            task: payload.view.game_task_control,
            native_delegation_source_id,
            native_delegation_authorizations,
            ordinary_starter,
        })
    }
    pub fn starter_eligibility(&self, operation: &str, login: &str) -> Result<Value, String> {
        self.starter_eligibility_detailed(operation, login)
            .map_err(EntryOwnerError::into_message)
    }
    #[doc(hidden)]
    pub fn starter_eligibility_detailed(
        &self,
        operation: &str,
        login: &str,
    ) -> Result<Value, EntryOwnerError> {
        let (request, receipt) = self.access_detailed(operation, login)?;
        let reply = self.authorized_call_detailed(
            login,
            "/participant/starter-eligibility",
            &serde_json::to_value(&request).map_err(|_| "starter request encoding failed")?,
        )?;
        if reply["world_response"].is_null() {
            return Err(EntryOwnerError::MissingResponse);
        }
        let response: SignedServiceResponse<Value> =
            serde_json::from_value(reply["world_response"].clone()).map_err(|_| {
                EntryOwnerError::Receipt("starter eligibility response malformed".into())
            })?;
        let path = ws::participant_discovery::PARTICIPANT_STARTER_ELIGIBILITY_PATH;
        ws::verify_service_response(
            path,
            &ws::request_digest(path, &request)?,
            &response,
            &self.config.trusted_world_service_key,
        )
        .map_err(EntryOwnerError::Receipt)?;
        let commit: CommitRef = serde_json::from_value(response.payload["commit"].clone())
            .map_err(|_| EntryOwnerError::Receipt("starter eligibility commit malformed".into()))?;
        commit
            .validate()
            .map_err(|e| EntryOwnerError::Receipt(e.to_string()))?;
        if commit.world != self.config.world
            || response.payload["world"]
                != serde_json::to_value(&self.config.world)
                    .map_err(|_| "starter world malformed")?
            || response.payload["agent_id"] != receipt.agent_id
            || !matches!(
                response.payload["eligibility"]["status"].as_str(),
                Some("claimed" | "eligible" | "blocked")
            )
        {
            return Err(EntryOwnerError::Receipt(
                "starter eligibility resource mismatch".into(),
            ));
        }
        Ok(response.payload)
    }
    fn world_call_detailed<Q: Serialize>(
        &self,
        login: &str,
        route: &str,
        path: &str,
        request: &Q,
        correlation: &RequestCorrelation,
    ) -> Result<IntentResponse<Value>, EntryOwnerError> {
        let reply = self.authorized_call_detailed(
            login,
            route,
            &serde_json::to_value(request).map_err(|_| "participant encoding failed")?,
        )?;
        if reply["world_response"].is_null() {
            return Err(EntryOwnerError::MissingResponse);
        }
        let signed: SignedServiceResponse<IntentResponse<Value>> =
            serde_json::from_value(reply["world_response"].clone()).map_err(|_| {
                EntryOwnerError::Receipt("world outcome unknown; retain original".into())
            })?;
        ws::verify_service_response(
            path,
            &ws::request_digest(path, request)?,
            &signed,
            &self.config.trusted_world_service_key,
        )
        .map_err(EntryOwnerError::Receipt)?;
        signed
            .payload
            .validate(correlation)
            .map_err(|e| EntryOwnerError::Receipt(e.to_string()))?;
        Ok(signed.payload)
    }
    fn validate_participant_receipt(
        &self,
        r: &GameParticipantRegisterV1,
        commit_world: &WorldIdentity,
        receipt: &GameParticipantReceiptV1,
    ) -> Result<(), EntryOwnerError> {
        let mut original = r.clone();
        original.client_operation_id = receipt.client_operation_id.clone();
        let expected_digest =
            oasis7_client_api::world_service_correlation::participant_business_digest(&original)?;
        if *commit_world != self.config.world
            || receipt.identity_namespace != r.identity_namespace
            || receipt.account_id != r.account_id
            || receipt.world_id != r.world_id
            || receipt.genesis_digest != r.genesis_digest
            || receipt.owner_public_key != r.owner_public_key
            || receipt.business_digest != expected_digest
            || receipt.agent_id.is_empty()
            || receipt.owner_generation.0 == 0
        {
            return Err(EntryOwnerError::Receipt(
                "participant receipt binding mismatch".into(),
            ));
        }
        Ok(())
    }
    #[cfg(test)]
    fn progress(
        &self,
        operation: &str,
        r: &GameParticipantRegisterV1,
        outcome: &IntentOutcome<Value>,
    ) -> Result<ParticipantProgress, String> {
        self.progress_detailed(operation, r, outcome)
            .map_err(EntryOwnerError::into_message)
    }
    fn progress_detailed(
        &self,
        operation: &str,
        r: &GameParticipantRegisterV1,
        outcome: &IntentOutcome<Value>,
    ) -> Result<ParticipantProgress, EntryOwnerError> {
        let mut result = ParticipantProgress {
            stage: "participant_binding".into(),
            state: "unknown".into(),
            operation_id: operation.into(),
            account_id: r.account_id.clone(),
            agent_id: None,
            next_action: "query_original".into(),
        };
        match outcome {
            IntentOutcome::Committed { commit, receipt } => {
                let receipt: GameParticipantReceiptV1 = serde_json::from_value(receipt.clone())
                    .map_err(|_| {
                        EntryOwnerError::Receipt("participant receipt malformed".into())
                    })?;
                self.validate_participant_receipt(r, &commit.world, &receipt)?;
                // Signed service settlement is a prerequisite observation. It is
                // not an independently proved world/owner view or task authority.
                self.owner.put_original(
                    &self.scope,
                    operation,
                    "participant-settlement",
                    &receipt,
                )?;
                result.state = "pending".into();
                result.agent_id = Some(receipt.agent_id);
                result.next_action = "verify_canonical_owner_view".into();
            }
            IntentOutcome::Received { .. } => {
                result.state = "pending".into();
            }
            IntentOutcome::HistoryUnavailable => {
                result.state = "blocked".into();
                result.next_action = "restore_original_history".into();
            }
            IntentOutcome::Rejected { .. } | IntentOutcome::Expired => {
                result.state = "blocked".into();
                result.next_action = "inspect_original_rejection".into();
            }
            _ => {}
        }
        Ok(result)
    }
}

fn stage_stopped(stage: &str, operation: &str, state: &str, next: &str) -> Value {
    json!({"stage":stage,"operation_id":operation,"state":state,"next_action":next})
}

/// Participant settlement remains pending until a fresh canonical owner
/// observation succeeds; other non-confirmed results retain the exact original.
#[doc(hidden)]
pub fn participant_result(
    progress: &ParticipantProgress,
    operation: &str,
    canonical_owner: impl FnOnce() -> Result<(), String>,
) -> Result<Option<Value>, String> {
    if progress.state != "confirmed"
        && !(progress.state == "pending" && progress.next_action == "verify_canonical_owner_view")
    {
        return Ok(Some(stage_stopped(
            "participant",
            operation,
            &progress.state,
            &progress.next_action,
        )));
    }
    canonical_owner()?;
    Ok(None)
}

#[doc(hidden)]
pub fn participant_error_stop(
    error: EntryOwnerError,
    stage: &str,
    operation: &str,
    retry: &str,
) -> Value {
    let (state, reason) = error.participant_recovery_state();
    let next = if state == "action_required" {
        "explicit_fresh_login"
    } else {
        retry
    };
    let mut stop = stage_stopped(stage, operation, state, next);
    stop["blocker"] = json!(reason);
    if let Some(secs) = error.retry_after_header_secs() {
        stop["retry_after_secs"] = json!(secs);
    }
    stop
}

#[doc(hidden)]
pub fn owner_error_stop(
    error: EntryOwnerError,
    stage: &str,
    operation: &str,
    retry: &str,
) -> Value {
    let (state, reason) = error.recovery_state();
    let next = if state == "action_required" {
        "explicit_fresh_login"
    } else {
        retry
    };
    let mut stop = stage_stopped(stage, operation, state, next);
    stop["blocker"] = json!(reason);
    if let Some(secs) = error.retry_after_header_secs() {
        stop["retry_after_secs"] = json!(secs);
    }
    stop
}

#[doc(hidden)]
pub fn owner_result(
    result: Result<EntryOwnerProgress, EntryOwnerError>,
    stage: &str,
    operation: &str,
) -> Option<Value> {
    match result {
        Ok(p) if p.state == "confirmed" => None,
        Ok(p) => Some(stage_stopped(stage, operation, &p.state, &p.next_action)),
        Err(error) => Some(owner_error_stop(
            error,
            stage,
            operation,
            "query_original_owner_operation",
        )),
    }
}
