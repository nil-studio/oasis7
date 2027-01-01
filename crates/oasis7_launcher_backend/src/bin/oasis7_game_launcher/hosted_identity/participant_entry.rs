//! Separate identity admission issuer. Never signs an owner or executor intent.
use super::{
    reject,
    service::{IdentityService, consume_quota, session_key, valid_session},
    store::StoreError,
};
use oasis7_agent_api::game::*;
use oasis7_client_api::world_service::{
    SignedReadRequest, SignedServiceResponse, WorldIdentity, participant_discovery::*,
    request_digest, sign_read_request, verify_service_response,
};
use oasis7_client_api::{
    world_service::{DESCRIBE_PATH, LOOKUP_PATH, SUBMIT_PATH, SubmitIntentRequest, VIEW_JSON_PATH},
    world_service_wire::{AuthenticatedLookup, WorldServicePayloadV1},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{io::Read, time::Duration};
use zeroize::Zeroizing;

fn unavailable() -> StoreError {
    reject("participant_unavailable")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct EntryTrust {
    pub endpoint: String,
    pub service_public_key: String,
    pub world: WorldIdentity,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PolicyOriginalRequest {
    observation_nonce: String,
}

#[path = "participant_binding_read.rs"]
mod binding_read;
#[path = "participant_formal_issuer.rs"]
mod qualification;
#[cfg(test)]
#[path = "participant_read_diagnostics_tests.rs"]
mod read_diagnostics_tests;
#[path = "participant_reservation.rs"]
mod reservation;
#[cfg(test)]
#[path = "participant_entry_tests.rs"]
mod tests;
pub(super) struct ParticipantEntry {
    pub(super) trust: EntryTrust,
    pub(super) owner_control_enabled: bool,
    formal_handover_enabled: bool,
    formal_goal_enabled: bool,
    formal_executor_setup_enabled: bool,
    formal_context_prepare_enabled: bool,
    formal_first_factory_enabled: bool,
    pub(super) executor_control_enabled: bool,
    pub(super) first_owner_generation: Option<u64>,
    formal_verifier: Option<qualification::Verifier>,
    issuer_key: Zeroizing<String>,
    issuer_public_key: String,
    http: reqwest::blocking::Client,
}
impl ParticipantEntry {
    pub(super) fn from_env() -> Result<Option<Self>, String> {
        match std::env::var("OASIS7_HOSTED_PARTICIPANT_ENTRY_ENABLED").as_deref() {
            Err(std::env::VarError::NotPresent) | Ok("0") => return Ok(None),
            Ok("1") => {}
            _ => return Err("participant entry flag must be 0 or 1".into()),
        }
        let config = std::env::var("OASIS7_HOSTED_PARTICIPANT_ENTRY_TRUST")
            .map_err(|_| "participant entry trust required")?;
        let trust: EntryTrust = oasis7_agent_api::game::parse_request(config.as_bytes())
            .map_err(|_| "participant entry trust malformed")?;
        let optional = |name: &str| match std::env::var(name) {
            Ok(value) => Ok(Some(value)),
            Err(std::env::VarError::NotPresent) => Ok(None),
            Err(_) => Err("invalid participant issuer configuration"),
        };
        let mut entry = Self::with_issuer(
            trust,
            optional("OASIS7_HOSTED_PARTICIPANT_ISSUER_PRIVATE_KEY")?.map(Zeroizing::new),
            optional("OASIS7_HOSTED_PARTICIPANT_FIRST_OWNER_PRIVATE_KEY")?.map(Zeroizing::new),
            optional("OASIS7_HOSTED_PARTICIPANT_FIRST_OWNER_PUBLIC_KEY")?,
            optional("OASIS7_HOSTED_PARTICIPANT_FIRST_OWNER_GENERATION")?,
        )?;
        if let Some(config) = optional("OASIS7_HOSTED_PARTICIPANT_FORMAL_VERIFIER")? {
            entry.configure_verifier(&config)?;
        }
        entry.owner_control_enabled =
            match std::env::var("OASIS7_HOSTED_OWNER_CONTROL_ENABLED").as_deref() {
                Err(std::env::VarError::NotPresent) | Ok("0") => false,
                Ok("1") => true,
                _ => return Err("owner control flag must be 0 or 1".into()),
            };
        entry.formal_goal_enabled = match optional("OASIS7_HOSTED_FORMAL_GOAL_ENABLED")?.as_deref()
        {
            None | Some("0") => false,
            Some("1") if entry.owner_control_enabled && entry.formal_verifier.is_some() => true,
            _ => {
                return Err(
                    "formal goals require flag 0 or 1, owner control and a verifier".into(),
                );
            }
        };
        entry.executor_control_enabled =
            match std::env::var("OASIS7_HOSTED_EXECUTOR_CONTROL_ENABLED").as_deref() {
                Err(std::env::VarError::NotPresent) | Ok("0") => false,
                Ok("1") => true,
                _ => return Err("executor control flag must be 0 or 1".into()),
            };
        entry.formal_handover_enabled = match optional("OASIS7_HOSTED_FORMAL_HANDOVER_ENABLED")?.as_deref() {
            None | Some("0") => false,
            Some("1") if entry.owner_control_enabled && entry.executor_control_enabled && entry.formal_verifier.is_some() => true,
            _ => return Err("formal device control requires flag 0 or 1, owner and executor control and verifier".into()),
        };
        entry.formal_executor_setup_enabled = match optional("OASIS7_HOSTED_FORMAL_EXECUTOR_SETUP_ENABLED")?.as_deref() {
            None | Some("0") => false,
            Some("1") if entry.owner_control_enabled && entry.executor_control_enabled && entry.formal_verifier.is_some() => true,
            _ => return Err("formal executor setup requires flag 0 or 1, owner and executor control, and a verifier".into()),
        };
        entry.formal_context_prepare_enabled = match optional(
            "OASIS7_HOSTED_FORMAL_CONTEXT_PREPARE_ENABLED",
        )?
        .as_deref()
        {
            None | Some("0") => false,
            Some("1") if entry.formal_executor_setup_enabled && entry.formal_goal_enabled => true,
            _ => return Err(
                "formal context preparation requires flag 0 or 1, formal goals and executor setup"
                    .into(),
            ),
        };
        entry.formal_first_factory_enabled =
            match optional("OASIS7_HOSTED_FORMAL_FIRST_FACTORY_ENABLED")?.as_deref() {
                None | Some("0") => false,
                Some("1") if entry.formal_context_prepare_enabled => true,
                _ => {
                    return Err(
                        "formal first factory requires flag 0 or 1 and formal context preparation"
                            .into(),
                    );
                }
            };
        Ok(Some(entry))
    }
    pub(super) fn new(trust: EntryTrust, issuer_key: Zeroizing<String>) -> Result<Self, String> {
        Self::validate_origin(&trust.endpoint)?;
        trust.world.validate().map_err(|e| e.to_string())?;
        super::native_key::public_key(&json!({"public_key":trust.service_public_key}))
            .map_err(|_| "invalid participant service key")?;
        let signed = sign_read_request("participant-issuer-selfcheck", (), &issuer_key)?;
        super::native_key::public_key(&json!({"public_key":signed.subject_public_key}))
            .map_err(|_| "invalid participant issuer key")?;
        let http = reqwest::blocking::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(3))
            .connect_timeout(Duration::from_secs(1))
            .build()
            .map_err(|_| "participant transport unavailable")?;
        Ok(Self {
            trust,
            owner_control_enabled: false,
            formal_handover_enabled: false,
            formal_goal_enabled: false,
            formal_executor_setup_enabled: false,
            formal_context_prepare_enabled: false,
            formal_first_factory_enabled: false,
            executor_control_enabled: false,
            first_owner_generation: None,
            formal_verifier: None,
            issuer_key,
            issuer_public_key: signed.subject_public_key,
            http,
        })
    }
    fn validate_origin(endpoint: &str) -> Result<(), String> {
        let url = url::Url::parse(endpoint).map_err(|_| "invalid participant service")?;
        if url.scheme() != "http"
            || url.origin().ascii_serialization() != endpoint
            || !url.host_str().is_some_and(|h| {
                h.parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
            })
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err("participant upstream must be an exact loopback origin".into());
        }
        Ok(())
    }
    fn policy(&self) -> Result<Value, StoreError> {
        let mut nonce = [0u8; 32];
        getrandom::fill(&mut nonce).map_err(|_| reject("participant_unavailable"))?;
        Ok(self.policy_original(hex::encode(nonce))?.1.payload)
    }
    fn policy_original(
        &self,
        observation_nonce: String,
    ) -> Result<
        (
            SignedReadRequest<ParticipantPolicyRequestV1>,
            SignedServiceResponse<Value>,
        ),
        StoreError,
    > {
        // A legacy policy original cannot represent a qualified formal observation.
        if self.formal_verifier.is_some() {
            return Err(reject("participant_unavailable"));
        }
        if observation_nonce.len() != 64
            || !observation_nonce
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(reject("invalid_request"));
        }
        let request = sign_read_request(
            PARTICIPANT_POLICY_PATH,
            ParticipantPolicyRequestV1 {
                contract_version: 1,
                expected_world: self.trust.world.clone(),
                trust_config_ref: self.trust.service_public_key.clone(),
                observation_nonce,
            },
            &self.issuer_key,
        )
        .map_err(|_| reject("participant_unavailable"))?;
        let response = self
            .http
            .post(format!("{}{PARTICIPANT_POLICY_PATH}", self.trust.endpoint))
            .json(&request)
            .send()
            .map_err(|_| reject("participant_unavailable"))?;
        if response.status().as_u16() != 200 {
            return Err(reject("participant_unavailable"));
        }
        let mut bytes = Vec::new();
        response
            .take(65537)
            .read_to_end(&mut bytes)
            .map_err(|_| reject("participant_unavailable"))?;
        if bytes.len() > 65536 {
            return Err(reject("participant_unavailable"));
        }
        let original: Value =
            parse_request(&bytes).map_err(|_| reject("participant_unavailable"))?;
        let response: SignedServiceResponse<Value> = serde_json::from_value(original.clone())
            .map_err(|_| reject("participant_unavailable"))?;
        if serde_json::to_value(&response).map_err(|_| reject("participant_unavailable"))?
            != original
        {
            return Err(reject("participant_unavailable"));
        }
        verify_service_response(
            PARTICIPANT_POLICY_PATH,
            &request_digest(PARTICIPANT_POLICY_PATH, &request)
                .map_err(|_| reject("participant_unavailable"))?,
            &response,
            &self.trust.service_public_key,
        )
        .map_err(|_| reject("participant_unavailable"))?;
        Ok((request, response))
    }
    /// Ordinary control and industry requests cannot act as fallback reads
    /// when either a verifier or a durable formal publication is present.
    pub(super) fn require_ordinary_control(
        &self,
        tx: &mut super::store::IdentityTransaction<'_>,
        read: &oasis7_client_api::world_service::ReadWorldViewRequest,
    ) -> Result<(), StoreError> {
        if read.formal_anchor.is_some() {
            return Err(reject("participant_context_mismatch"));
        }
        self.require_legacy_policy(tx)
    }
    pub(super) fn forward_owner_view(
        &self,
        request: &ParticipantOwnerViewRequestV1,
    ) -> Result<Value, StoreError> {
        match request.response_profile {
            None => self.forward_bound(
                PARTICIPANT_OWNER_VIEW_PATH,
                VIEW_JSON_PATH,
                request,
                &request.read,
            ),
            Some(
                ParticipantOwnerViewProfileV1::OwnerControlV1
                | ParticipantOwnerViewProfileV1::OwnerIndustryV1,
            ) => {
                let reply = self.forward_bound(
                    PARTICIPANT_OWNER_VIEW_PATH,
                    PARTICIPANT_OWNER_VIEW_PATH,
                    request,
                    request,
                )?;
                let response: SignedServiceResponse<ParticipantOwnerControlResponseV1> =
                    serde_json::from_value(reply["world_response"].clone())
                        .map_err(|_| reject("participant_read_response_schema"))?;
                response
                    .payload
                    .validate(request)
                    .map_err(|_| reject("participant_read_response_context"))?;
                Ok(reply)
            }
            Some(ParticipantOwnerViewProfileV1::OwnerSetupV1) => {
                let reply = self.forward_bound(
                    PARTICIPANT_OWNER_VIEW_PATH,
                    PARTICIPANT_OWNER_VIEW_PATH,
                    request,
                    request,
                )?;
                let response: SignedServiceResponse<OwnerSetupObservationV1> =
                    serde_json::from_value(reply["world_response"].clone())
                        .map_err(|_| reject("participant_read_response_schema"))?;
                response
                    .payload
                    .validate(request)
                    .map_err(|_| reject("participant_read_response_context"))?;
                Ok(reply)
            }
        }
    }
    fn forward<Q: Serialize>(&self, path: &str, request: &Q) -> Result<Value, StoreError> {
        if ![SUBMIT_PATH, LOOKUP_PATH].contains(&path) {
            return Err(reject("invalid_request"));
        }
        self.forward_bound(path, path, request, request)
    }
    pub(super) fn forward_bound<Q: Serialize, R: Serialize>(
        &self,
        path: &str,
        response_path: &str,
        request: &Q,
        response_request: &R,
    ) -> Result<Value, StoreError> {
        self.forward_bounded(path, response_path, request, response_request, 262144)
    }
    pub(super) fn forward_bounded<Q: Serialize, R: Serialize>(
        &self,
        path: &str,
        response_path: &str,
        request: &Q,
        response_request: &R,
        maximum: usize,
    ) -> Result<Value, StoreError> {
        use oasis7_client_api::world_service::task_context_projection::*;
        use oasis7_client_api::world_service::{
            private_goal::*, private_goal_read::*, task_context::*, task_factory_quote::*,
            task_recipe_quote::*,
        };
        // Only explicit pure reads expose fixed failure stages. A failed read
        // is not evidence that a world operation is pending or terminal.
        // Mutation, prepare and original-lookup failures remain unknown.
        let failure = |code| {
            if matches!(
                path,
                PARTICIPANT_OWNER_VIEW_PATH
                    | PARTICIPANT_BINDING_PATH
                    | PARTICIPANT_SLOT_PATH
                    | TASK_CONTEXT_READ_PATH
                    | TASK_CONTEXT_LIVE_READ_PATH
                    | CONTEXT_READ_ATTESTED_PATH_V2
                    | TASK_FACTORY_QUOTE_PATH
                    | TASK_RECIPE_QUOTE_PATH
                    | formal_owner_authority::FORMAL_GOAL_SNAPSHOT_PATH
                    | formal_owner_authority::FORMAL_CONTEXT_LOOKUP_PATH
                    | formal_owner_authority::FORMAL_TASK_READ_PATH
                    | TASK_SNAPSHOT_PATH
                    | VIEW_JSON_PATH
                    | DESCRIBE_PATH
                    | GOAL_CURRENT_PATH
                    | PARTICIPANT_STARTER_ELIGIBILITY_PATH
                    | CONTEXT_MOVE_PROJECTION_PATH_V2
            ) {
                reject(code)
            } else {
                StoreError::OutcomeUnknown
            }
        };
        let bytes = serde_json::to_vec(request).map_err(|_| reject("invalid_request"))?;
        if bytes.len() > 65536 {
            return Err(reject("invalid_request"));
        }
        let response = self
            .http
            .post(format!("{}{path}", self.trust.endpoint))
            .header("Content-Type", "application/json")
            .body(bytes)
            .send()
            .map_err(|error| {
                failure(if error.is_timeout() {
                    "participant_read_timeout"
                } else {
                    "participant_read_transport"
                })
            })?;
        if response.status().as_u16() != 200 {
            let status = response.status().as_u16();
            let status_code = match status {
                400 => "upstream_invalid_request",
                403 => "upstream_forbidden",
                409 => "upstream_conflict",
                429 => "rate_limited",
                500..=599 => "upstream_unavailable",
                _ => "participant_read_http_status",
            };
            if status == 403
                && matches!(
                    path,
                    PARTICIPANT_OWNER_VIEW_PATH | SUBMIT_PATH | LOOKUP_PATH
                )
            {
                let mut error = Vec::new();
                response
                    .take(4097)
                    .read_to_end(&mut error)
                    .map_err(|_| failure("participant_read_response_read"))?;
                if error.len() <= 4096
                    && let Ok(value) = parse_request::<Value>(&error)
                    && value["error"].as_str() == Some("participant_owner_mismatch")
                {
                    return Err(reject("participant_owner_mismatch"));
                }
            }
            if path == PARTICIPANT_OWNER_VIEW_PATH {
                return Err(failure(status_code));
            }
            if status == 409 {
                let mut error = Vec::new();
                response
                    .take(4097)
                    .read_to_end(&mut error)
                    .map_err(|_| failure("participant_read_response_read"))?;
                if error.len() <= 4096
                    && let Ok(value) = parse_request::<Value>(&error)
                {
                    let code = value["error"].as_str().unwrap_or("");
                    let quote = path == TASK_RECIPE_QUOTE_PATH || path == TASK_FACTORY_QUOTE_PATH;
                    let allowed = (quote
                        && ["task_quote_base_drift", "task_quote_delivery_drift"].contains(&code))
                        || (matches!(path, TASK_CONTEXT_READ_PATH | TASK_CONTEXT_LIVE_READ_PATH)
                            && code == "task_context_read_delivery_drift");
                    let projection = matches!(
                        path,
                        CONTEXT_PREPARE_ATTESTED_PATH_V2
                            | CONTEXT_READ_ATTESTED_PATH_V2
                            | CONTEXT_MOVE_PROJECTION_PATH_V2
                    );
                    let allowed = allowed
                        || (projection
                            && matches!(
                                code,
                                "context_too_large" | "task_context_read_delivery_drift"
                            ));
                    if allowed {
                        return Ok(
                            json!({"api_version":2,"ok":true,"upstream_read_error":{"status":409,"code":code}}),
                        );
                    }
                }
            }
            return Err(failure(status_code));
        }
        let mut bytes = Vec::new();
        response
            .take(maximum as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| failure("participant_read_response_read"))?;
        if bytes.len() > maximum {
            return Err(failure("participant_read_response_limit"));
        }
        let digest = request_digest(response_path, response_request)
            .map_err(|_| reject("invalid_request"))?;
        macro_rules! verified {
            ($kind:ty) => {{
                let original: Value = parse_bounded_json(&bytes, maximum)
                    .map_err(|_| failure("participant_read_response_decode"))?;
                let response: SignedServiceResponse<$kind> =
                    serde_json::from_value(original.clone())
                        .map_err(|_| failure("participant_read_response_schema"))?;
                let wire = serde_json::to_value(&response)
                    .map_err(|_| failure("participant_read_response_shape"))?;
                if wire != original {
                    return Err(failure("participant_read_response_shape"));
                }
                if response.request_digest != digest {
                    return Err(failure("participant_read_response_context"));
                }
                verify_service_response(
                    response_path,
                    &digest,
                    &response,
                    &self.trust.service_public_key,
                )
                .map_err(|_| failure("participant_read_response_signature"))?;
                wire
            }};
        }
        // Private signatures cover typed CBOR, including typed map keys.
        // Never reinterpret that proof as the normalized JSON view profile.
        let response = match response_path {
            PARTICIPANT_OWNER_VIEW_PATH => {
                // These profiles share this path, but signatures cover their
                // distinct typed CBOR. Select only from the exact request whose
                // digest is being verified, never from the response body.
                let owner_request: ParticipantOwnerViewRequestV1 = serde_json::from_value(
                    serde_json::to_value(response_request)
                        .map_err(|_| reject("invalid_request"))?,
                )
                .map_err(|_| reject("invalid_request"))?;
                match owner_request.response_profile {
                    Some(ParticipantOwnerViewProfileV1::OwnerSetupV1) => {
                        verified!(OwnerSetupObservationV1)
                    }
                    Some(
                        ParticipantOwnerViewProfileV1::OwnerControlV1
                        | ParticipantOwnerViewProfileV1::OwnerIndustryV1,
                    ) => {
                        verified!(ParticipantOwnerControlResponseV1)
                    }
                    None => return Err(reject("invalid_request")),
                }
            }
            SUBMIT_PATH if path == qualification::FORMAL_OWNER_SUBMIT => {
                verified!(oasis7_client_api::world_service::IntentResponse<Value>)
            }
            GOAL_PREPARE_PATH => verified!(PreparedGoalReceiptV1),
            GOAL_CURRENT_PATH => verified!(CurrentGoalResponse),
            TASK_CONTEXT_PREPARE_PATH => verified!(PreparedTaskContextV1),
            TASK_CONTEXT_READ_PATH | TASK_CONTEXT_LIVE_READ_PATH => {
                verified!(CapturedTaskContextV1)
            }
            CONTEXT_PREPARE_ATTESTED_PATH_V2 => verified!(TaskContextPreparedDeliveryV2),
            CONTEXT_READ_ATTESTED_PATH_V2 => verified!(TaskContextCapturedDeliveryV2),
            CONTEXT_MOVE_PROJECTION_PATH_V2 => verified!(TaskContextMoveProjectionV2),
            TASK_SNAPSHOT_PATH => verified!(GoalExecutionSnapshotV1),
            TASK_RECIPE_QUOTE_PATH => verified!(TaskRecipeQuoteResponseV1),
            TASK_FACTORY_QUOTE_PATH => verified!(TaskFactoryQuoteResponseV1),
            _ => verified!(Value),
        };
        Ok(json!({"api_version":2,"ok":true,"world_response":response}))
    }
}

#[path = "participant_registration_journal.rs"]
pub(super) mod registration_journal;

impl IdentityService {
    pub(super) fn entry_discovery(&mut self, source: &str, now: u64) -> Result<Value, StoreError> {
        let subject = super::digest(&self.config.session_key, "entry-discovery-source", source);
        self.store
            .transaction(|tx| consume_quota(tx, "entry-discovery", &subject, now, 60_000, 60))?;
        let entry = self.participant_entry.as_ref();
        let policy = entry
            .map(|e| {
                let policy = e.read_policy(&mut self.store)?;
                self.store.transaction(|tx| policy.commit(tx))?;
                let protected = if e.formal_handover_enabled || e.formal_first_factory_enabled {
                    e.device_ready(&policy).unwrap_or_default()
                } else {
                    (false, false)
                };
                Ok::<_, StoreError>((policy.value, protected))
            })
            .transpose()?;
        let view = policy
            .as_ref()
            .map(|(view, _)| view)
            .unwrap_or(&Value::Null);
        let ready = entry.is_some_and(|e| {
            let p = &view["policy"];
            p["registry_complete"] == true
                && p["issuer_public_key"] == e.issuer_public_key
                && p["world_id"] == e.trust.world.world_id
                && p["genesis_digest"] == e.trust.world.genesis_digest
                && p["identity_namespace"]["service_id"]
                    == self.config.namespace.identity_service_id
                && p["identity_namespace"]["environment_id"] == self.config.namespace.environment_id
                && serde_json::from_value::<DecimalU64>(
                    p["identity_namespace"]["instance_epoch"].clone(),
                )
                .is_ok_and(|epoch| epoch.0 == self.config.rp.identity_instance_epoch)
        });
        let formal = ready && entry.is_some_and(|e| e.formal_verifier.is_some());
        let setup = formal && entry.is_some_and(|e| e.formal_executor_setup_enabled);
        let (can_handover, can_build) =
            policy.as_ref().map(|(_, roles)| *roles).unwrap_or_default();
        let handover = formal && can_handover && entry.is_some_and(|e| e.formal_handover_enabled);
        let factory = setup && can_build && entry.is_some_and(|e| e.formal_first_factory_enabled);
        let complete = handover
            && factory
            && entry.is_some_and(|e| e.cold_entry_enabled(view, self.config.registration_enabled));
        Ok(json!({"api_version":2,"ok":true,"schema_revision":1,
            "identity":{"service_id":self.config.namespace.identity_service_id,"environment_id":self.config.namespace.environment_id,"instance_epoch":self.config.rp.identity_instance_epoch.to_string()},
            "world":entry.map(|e|&e.trust.world),"world_service_public_key":entry.map(|e|&e.trust.service_public_key),
            "phase_capabilities":{"formal_participant_lookup":formal,"formal_owner_view":formal,
                "formal_device_control":handover,"formal_handover":handover,
                "formal_goal_publish":formal&&entry.is_some_and(|e|e.owner_control_enabled && e.formal_goal_enabled),
                "formal_owner_industry":formal&&entry.is_some_and(|e|e.owner_control_enabled),
                "formal_delegation":setup,"formal_executor_bind":setup,"formal_native_delegation":setup,
                "formal_goal_snapshot":setup&&entry.is_some_and(|e|e.formal_goal_enabled),
                "formal_context_lookup":formal&&entry.is_some_and(|e|e.owner_control_enabled && e.formal_goal_enabled),
                "formal_first_factory":factory,
                "formal_context_prepare":setup&&entry.is_some_and(|e|e.formal_goal_enabled && e.formal_context_prepare_enabled),
                "formal_task_create":formal&&entry.is_some_and(|e|e.owner_control_enabled),
                "formal_owner_lookup":formal&&entry.is_some_and(|e|e.owner_control_enabled),
                "machine_registration":self.config.open_registration_machine_entry_parity(),
                "participant_registration":ready&&view["available"]==true,"participant_recovery":ready,
                "owner_control":ready&&!formal&&entry.is_some_and(|e|e.owner_control_enabled),
                "executor_control":ready&&!formal&&entry.is_some_and(|e|e.executor_control_enabled),"complete_cold_entry":complete},
            "participant_policy":view,"runtime_profiles":[],"registration_fee":{"state":"no_additional_identity_registration_fee","world_costs":"check_each_authorized_operation"},
            "next_action":"use_only_enabled_phases_and_explicit_local_owner_confirmation"}))
    }
    pub(super) fn participant_route(
        &mut self,
        method: &str,
        path: &str,
        sid: Option<&str>,
        payload: &Value,
        now: u64,
    ) -> Option<Result<Value, StoreError>> {
        #[cfg(test)]
        if path == "/_fixture/resource-basis/owner-view" {
            return Some((|| {
                if method != "POST" {
                    return Err(reject("method_not_allowed"));
                }
                let q: oasis7_client_api::world_service::resource_basis::ParticipantOwnerResourceViewRequestV1 = parse_request(&serde_json::to_vec(payload).map_err(|_| reject("invalid_request"))?).map_err(|_| reject("invalid_request"))?;
                let bytes = self.owner_resource_component(sid, &q, now)?;
                let reply: oasis7_client_api::world_service::resource_basis::NativeResourceEnvelopeV1<oasis7_client_api::world_service::resource_basis::ParticipantOwnerResourceObservationV1> = parse_request(&bytes).map_err(|_| reject("invalid_request"))?;
                serde_json::to_value(reply).map_err(|_| reject("invalid_request"))
            })());
        }
        if path == "/participant/owner-resource-view" {
            // No approved V2 scope/prepaid-once verifier: no environment-only enablement.
            return Some(Err(reject("participant_unavailable")));
        }
        if ![
            "/participant/policy-original",
            "/participant/binding",
            "/participant/device-control",
            "/participant/reservation",
            "/participant/authorize",
            "/participant/submit",
            "/participant/lookup",
            "/participant/owner-view",
            "/participant/starter-eligibility",
        ]
        .contains(&path)
        {
            return None;
        }
        let result = (|| {
            if method != "POST" {
                return Err(reject("method_not_allowed"));
            }
            let (account, _) = self.session(sid, now)?;
            self.store.transaction(|tx| {
                consume_quota(
                    tx,
                    "participant-request",
                    &account.account_id,
                    now,
                    60_000,
                    120,
                )
            })?;
            let entry = self
                .participant_entry
                .as_ref()
                .ok_or_else(|| reject("participant_unavailable"))?;
            if path == "/participant/reservation" {
                return self.participant_reservation(sid, &account.account_id, payload);
            }
            if path == "/participant/device-control" {
                return self.participant_device_control(sid, &account.account_id, payload);
            }
            if path == "/participant/binding" {
                if payload != &json!({}) {
                    return Err(reject("invalid_request"));
                }
                return self.participant_binding(sid, &account.account_id);
            }
            if path == "/participant/policy-original" {
                let request: PolicyOriginalRequest = parse_request(
                    &serde_json::to_vec(payload).map_err(|_| reject("invalid_request"))?,
                )
                .map_err(|_| reject("invalid_request"))?;
                // Another process can persist a formal publication during this read.
                self.store
                    .transaction(|tx| entry.require_legacy_policy(tx))?;
                let (request, response) = entry.policy_original(request.observation_nonce)?;
                self.store.transaction(|tx| {
                    entry.require_legacy_policy(tx)?;
                    valid_session(
                        tx,
                        &session_key(
                            &self.config.session_key,
                            sid.ok_or_else(|| reject("session_expired"))?,
                        ),
                        self.config.rp.identity_instance_epoch,
                        super::now_ms(),
                    )
                    .map(|_| ())
                })?;
                return serde_json::to_value(ParticipantPolicyOriginalV1 { request, response })
                    .map_err(|_| reject("participant_unavailable"));
            }
            if path == "/participant/owner-view" || path == "/participant/starter-eligibility" {
                let request: ParticipantOwnerViewRequestV1 = parse_request(
                    &serde_json::to_vec(payload).map_err(|_| reject("invalid_request"))?,
                )
                .map_err(|_| reject("invalid_request"))?;
                self.check_participant_subject(&request.owner.request, &account.account_id, entry)?;
                if path == "/participant/owner-view" && entry.formal_verifier.is_some() {
                    return self.formal_owner_view(sid, &account.account_id, &request);
                }
                // A removed verifier cannot downgrade an existing formal World.
                let token = session_key(
                    &self.config.session_key,
                    sid.ok_or_else(|| reject("session_expired"))?,
                );
                let epoch = self.config.rp.identity_instance_epoch;
                let current = |tx: &mut super::store::IdentityTransaction<'_>| {
                    entry.require_ordinary_control(tx, &request.read.request)?;
                    let (active, _) = valid_session(tx, &token, epoch, super::now_ms())?;
                    if active.account_id != account.account_id {
                        return Err(reject("session_expired"));
                    }
                    Ok(())
                };
                self.store.transaction(current)?;
                let reply = if path == "/participant/starter-eligibility" {
                    entry.forward_bound(
                        PARTICIPANT_STARTER_ELIGIBILITY_PATH,
                        PARTICIPANT_STARTER_ELIGIBILITY_PATH,
                        &request,
                        &request,
                    )?
                } else {
                    entry.forward_owner_view(&request)?
                };
                self.store.transaction(current)?;
                return Ok(reply);
            }
            if path != "/participant/authorize" {
                let bytes = serde_json::to_vec(payload).map_err(|_| reject("invalid_request"))?;
                if path == "/participant/submit" {
                    let request: SubmitIntentRequest<WorldServicePayloadV1> =
                        parse_request(&bytes).map_err(|_| reject("invalid_request"))?;
                    let WorldServicePayloadV1::GameParticipantRegister { owner, .. } =
                        &request.signed_payload
                    else {
                        return Err(reject("participant_context_mismatch"));
                    };
                    self.check_participant_subject(&owner.request, &account.account_id, entry)?;
                    request.validate().map_err(|_| reject("invalid_request"))?;
                    self.store.transaction(|tx| {
                        valid_session(
                            tx,
                            &session_key(
                                &self.config.session_key,
                                sid.ok_or_else(|| reject("session_expired"))?,
                            ),
                            self.config.rp.identity_instance_epoch,
                            super::now_ms(),
                        )
                        .map(|_| ())
                    })?;
                    return entry.forward(SUBMIT_PATH, &request);
                }
                if entry.formal_verifier.is_some() {
                    return self.formal_registration_lookup(sid, &account.account_id, payload);
                }
                self.store
                    .transaction(|tx| entry.require_legacy_policy(tx))?;
                let request: AuthenticatedLookup =
                    parse_request(&bytes).map_err(|_| reject("invalid_request"))?;
                let WorldServicePayloadV1::GameParticipantRegister { owner, .. } =
                    &request.original
                else {
                    return Err(reject("participant_context_mismatch"));
                };
                self.check_participant_subject(&owner.request, &account.account_id, entry)?;
                request
                    .request
                    .validate()
                    .map_err(|_| reject("invalid_request"))?;
                self.store.transaction(|tx| {
                    valid_session(
                        tx,
                        &session_key(
                            &self.config.session_key,
                            sid.ok_or_else(|| reject("session_expired"))?,
                        ),
                        self.config.rp.identity_instance_epoch,
                        super::now_ms(),
                    )
                    .map(|_| ())
                })?;
                let reply = entry.forward(LOOKUP_PATH, &request)?;
                self.store
                    .transaction(|tx| entry.require_legacy_policy(tx))?;
                return Ok(reply);
            }
            let (owner, applicant) = reservation::parse_authorization(payload)?;
            let r = &owner.request;
            r.validate().map_err(|_| reject("invalid_request"))?;
            let namespace = GameIdentityNamespaceV1 {
                service_id: self.config.namespace.identity_service_id.clone(),
                environment_id: self.config.namespace.environment_id.clone(),
                instance_epoch: DecimalU64(self.config.rp.identity_instance_epoch),
            };
            if r.identity_namespace.service_id != namespace.service_id
                || r.identity_namespace.environment_id != namespace.environment_id
                || r.identity_namespace.instance_epoch.0 > namespace.instance_epoch.0
                || r.account_id != account.account_id
                || r.world_id != entry.trust.world.world_id
                || r.genesis_digest != entry.trust.world.genesis_digest
                || owner.subject_public_key != r.owner_public_key
            {
                return Err(reject("participant_context_mismatch"));
            }
            oasis7_client_api::world_service::private_goal::verify_owner_signature_strict(
                GAME_PARTICIPANT_REGISTER_DOMAIN,
                r,
                &owner.subject_public_key,
                &owner.signature_hex,
            )
            .map_err(|_| reject("authentication_failed"))?;
            let proof = applicant
                .map(|a| a.complete(entry, &namespace, r))
                .transpose()?;
            let business_digest =
                oasis7_client_api::world_service_correlation::participant_business_digest(r)
                    .map_err(|_| reject("invalid_request"))?;
            let policy = entry.read_policy(&mut self.store)?;
            let view = &policy.value;
            let p = &view["policy"];
            let number = |v: &Value| {
                v.as_u64()
                    .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
            };
            let tick =
                number(&view["logical_tick"]).ok_or_else(|| reject("participant_unavailable"))?;
            let window = number(&p["max_grant_ticks"])
                .filter(|v| *v > 0 && *v <= 300)
                .ok_or_else(|| reject("participant_unavailable"))?;
            // A closed policy still authorizes exact existing-binding recovery;
            // canonical validation decides whether a binding already exists.
            if !p["enabled"].is_boolean()
                || p["registry_complete"] != true
                || view["world_id"] != r.world_id
                || view["genesis_digest"] != r.genesis_digest
                || p["world_id"] != r.world_id
                || p["genesis_digest"] != r.genesis_digest
                || p["identity_namespace"]
                    != serde_json::to_value(&namespace)
                        .map_err(|_| reject("participant_unavailable"))?
                || p["issuer_public_key"] != entry.issuer_public_key
            {
                return Err(reject("participant_unavailable"));
            }
            let admission = GameParticipantAdmissionV1 {
                api_rev: 1,
                business_digest: business_digest.clone(),
                identity_namespace: namespace,
                account_id: r.account_id.clone(),
                world_id: r.world_id.clone(),
                genesis_digest: r.genesis_digest.clone(),
                owner_public_key: r.owner_public_key.clone(),
                branch_id: view["branch_id"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| reject("participant_unavailable"))?
                    .into(),
                reorg_epoch: DecimalU64(
                    number(&view["reorg_epoch"])
                        .ok_or_else(|| reject("participant_unavailable"))?,
                ),
                policy_generation: DecimalU64(
                    number(&p["generation"])
                        .filter(|g| *g > 0)
                        .ok_or_else(|| reject("participant_unavailable"))?,
                ),
                valid_from_tick: DecimalU64(tick),
                valid_until_tick: DecimalU64(
                    tick.checked_add(window)
                        .ok_or_else(|| reject("participant_unavailable"))?,
                ),
            };
            let token = session_key(
                &self.config.session_key,
                sid.ok_or_else(|| reject("session_expired"))?,
            );
            let confirmed_owner = if entry.first_owner_generation.is_some() {
                let slot = entry.observe_slot(
                    &policy,
                    &admission.identity_namespace,
                    &r.account_id,
                    &mut self.store,
                    &token,
                )?;
                match slot {
                    ParticipantSlotStateV1::Vacant if proof.is_some() => false,
                    ParticipantSlotStateV1::Bound {
                        owner_key_digest, ..
                    } if participant_owner_key_digest(&r.owner_public_key)
                        .is_ok_and(|digest| digest == owner_key_digest) =>
                    {
                        true
                    }
                    _ => return Err(reject("participant_context_mismatch")),
                }
            } else {
                false
            };
            self.store.transaction(|tx| {
                let checked_at = super::now_ms();
                let current = valid_session(
                    tx,
                    &token,
                    self.config.rp.identity_instance_epoch,
                    checked_at,
                )?;
                if current.0.account_id != r.account_id {
                    return Err(reject("authentication_failed"));
                }
                registration_journal::authorize(
                    tx,
                    entry,
                    r,
                    &business_digest,
                    proof.as_ref(),
                    confirmed_owner,
                )?;
                consume_quota(
                    tx,
                    "participant-grant",
                    &r.account_id,
                    checked_at,
                    60_000,
                    30,
                )?;
                policy.commit(tx)
            })?;
            policy.check_time()?;
            let signed = sign_read_request(
                GAME_PARTICIPANT_ADMISSION_DOMAIN,
                admission,
                &entry.issuer_key,
            )
            .map_err(|_| reject("participant_unavailable"))?;
            Ok(
                json!({"api_version":2,"ok":true,"phase":"participant_authorized","state":"pending","new_registration_enabled":p["enabled"],"admission":signed,"participant_formal_anchor":policy.publication().map(|p|&p.anchor),
                    "owner_lookup_publication":policy.publication().filter(|_| entry.owner_control_enabled),"next_action":"query_original_participant_request"}),
            )
        })();
        Some(result.and_then(|reply| {
            self.session(sid, super::now_ms())?;
            Ok(reply)
        }))
    }
    pub(super) fn check_participant_subject(
        &self,
        r: &GameParticipantRegisterV1,
        account: &str,
        entry: &ParticipantEntry,
    ) -> Result<(), StoreError> {
        r.validate().map_err(|_| reject("invalid_request"))?;
        if r.account_id != account
            || r.identity_namespace.service_id != self.config.namespace.identity_service_id
            || r.identity_namespace.environment_id != self.config.namespace.environment_id
            || r.identity_namespace.instance_epoch.0 > self.config.rp.identity_instance_epoch
            || r.world_id != entry.trust.world.world_id
            || r.genesis_digest != entry.trust.world.genesis_digest
        {
            return Err(reject("participant_context_mismatch"));
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "participant_resource_component.rs"]
mod resource_component;
