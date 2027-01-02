use super::{
    execution_bridge::world_service_read::{self, PinnedWorld},
    feedback_submit_api::FeedbackSubmitSigner,
};
use oasis7_node::NodeRuntime;
use oasis7_runtime_world_host::gameplay_service as gameplay;
use oasis7_world_service::*;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    net::TcpStream,
    path::Path,
    sync::{Arc, Mutex},
};

#[path = "world_service_executor_api.rs"]
mod executor_api;
#[path = "membership_operations.rs"]
mod membership_operations;
#[path = "world_service_operations.rs"]
mod operations;
#[path = "world_service_participant_api.rs"]
mod participant_api;
#[path = "world_service_participant_binding.rs"]
mod participant_binding;
#[path = "world_service_private_goal.rs"]
pub mod private_goal;

#[cfg(test)]
std::thread_local! {
    static LAST_SERVICE_ERROR: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

#[cfg(all(test, feature = "test_tier_full"))]
pub(super) fn take_last_service_error() -> Option<String> {
    LAST_SERVICE_ERROR.with(|slot| slot.borrow_mut().take())
}

pub(super) struct Service<'a> {
    restore_context: world_service_read::RestoreContext,
    records: &'a Path,
    storage: &'a Path,
    identity: WorldIdentity,
    signer: &'a FeedbackSubmitSigner,
    runtime: &'a Arc<Mutex<NodeRuntime>>,
    guarded: Option<(
        &'a Path,
        &'a super::controlled_live_config::GuardedReadAuthority,
    )>,
}
impl Service<'_> {
    fn pin(&self, fixed: Option<&CommitRef>) -> Result<PinnedWorld, String> {
        if let Some((config, authority)) = self.guarded {
            world_service_read::pin_guarded(self.records, config, authority, fixed, None)
        } else {
            world_service_read::pin_with_context(
                self.records,
                self.storage,
                &self.identity,
                fixed,
                &self.restore_context,
            )
        }
    }
    fn pin_at_height(&self, height: u64) -> Result<PinnedWorld, String> {
        if let Some((config, authority)) = self.guarded {
            world_service_read::pin_guarded(self.records, config, authority, None, Some(height))
        } else {
            world_service_read::pin_at_height_with_context(
                self.records,
                self.storage,
                &self.identity,
                height,
                &self.restore_context,
            )
        }
    }
    fn signed<Q: Serialize, T: Serialize>(
        &self,
        path: &str,
        request: &Q,
        payload: T,
    ) -> Result<Value, String> {
        serde_json::to_value(sign_service_response(
            path,
            request_digest(path, request)?,
            payload,
            &self.signer.private_key_hex,
        )?)
        .map_err(|e| e.to_string())
    }
    fn scope(
        &self,
        pinned: &PinnedWorld,
        scope: &str,
        key: &str,
    ) -> Result<Option<String>, String> {
        if scope == "public" {
            return Ok(None);
        }
        let agent = scope
            .strip_prefix("agent:")
            .ok_or("unsupported visibility scope")?;
        let generation = if agent_authority::owner_public_key(&pinned.world, agent)? == key {
            0
        } else {
            pinned
                .world
                .capability_revocation_state()
                .agent_signer_delegations
                .get(agent)
                .ok_or("scope delegation unavailable")?
                .generation
        };
        agent_authority::validate_agent_signer(&pinned.world, agent, key, generation)?;
        Ok(Some(agent.into()))
    }
    // Exact settled results remain readable under current Agent signer authority.
    // This authenticates receipt access, not a new write or executor admission.
    fn check_replay_payload(
        &self,
        pinned: &PinnedWorld,
        payload: &WorldServicePayloadV1,
    ) -> Result<(), String> {
        match payload {
            WorldServicePayloadV1::Cognition(signed) => agent_authority::validate_agent_signer(
                &pinned.world,
                &signed.request.request.agent_id,
                &signed.subject_public_key,
                signed.request.delegation_generation,
            ),
            WorldServicePayloadV1::Scheduler(signed) => agent_authority::validate_agent_signer(
                &pinned.world,
                &signed.request.agent_id,
                &signed.subject_public_key,
                signed.request.delegation_generation,
            ),
            WorldServicePayloadV1::GameExecutorControl(signed) => {
                if agent_authority::owner_public_key(&pinned.world, &signed.request.fence.agent_id)?
                    != signed.subject_public_key
                {
                    return Err("executor receipt requires current owner".into());
                }
                Ok(())
            }
            WorldServicePayloadV1::GameNativeDelegation(signed) => {
                oasis7_runtime::service_admission::native_delegation::validate_receipt_owner(
                    &pinned.world,
                    signed,
                )
            }
            WorldServicePayloadV1::GameParticipantRegister { owner, admission } => {
                oasis7_runtime::service_admission::participant::validate_receipt_owner(
                    &pinned.world,
                    owner,
                    admission,
                    &pinned.commit.binding.branch_id,
                    pinned.commit.binding.reorg_generation,
                )
            }
            _ => self.check_payload(pinned, payload),
        }
    }

    fn check_payload(
        &self,
        pinned: &PinnedWorld,
        payload: &WorldServicePayloadV1,
    ) -> Result<(), String> {
        match payload {
            WorldServicePayloadV1::GameStarterClaim(signed) => {
                oasis7_runtime::service_admission::starter::validate_owner(
                    &pinned.world,
                    signed,
                    &pinned.commit.binding.branch_id,
                    pinned.commit.binding.reorg_generation,
                )?;
            }
            WorldServicePayloadV1::GameParticipantRegister { owner, admission } => {
                oasis7_runtime::service_admission::participant::validate_admission(
                    &pinned.world,
                    owner,
                    admission,
                    &pinned.commit.binding.branch_id,
                    pinned.commit.binding.reorg_generation,
                )?;
            }
            WorldServicePayloadV1::GameTaskCreate(signed) => {
                oasis7_world_service::game_task::validate_owner(&pinned.world, signed)?;
            }
            WorldServicePayloadV1::GameExecutorControl(signed) => {
                game_task::validate_executor_owner(&pinned.world, signed)?;
            }
            WorldServicePayloadV1::GameNativeDelegation(signed) => {
                oasis7_runtime::service_admission::native_delegation::validate_owner(
                    &pinned.world,
                    signed,
                )?;
            }
            WorldServicePayloadV1::GameGoalPublish(signed) => {
                game_task::validate_publish_owner(&pinned.world, signed)?;
            }
            WorldServicePayloadV1::GameplayJson(bytes) => {
                gameplay::authenticated_action(&pinned.world, bytes)?;
            }
            WorldServicePayloadV1::SafeAlternative(signed) => {
                oasis7_runtime::service_admission::safe_alternative::validate_owner(
                    &pinned.world,
                    signed,
                )?;
            }
            WorldServicePayloadV1::AgentChat(request) => {
                agent_chat::validate_owner(&pinned.world, request)?
            }
            WorldServicePayloadV1::Cognition(signed) => {
                agent_authority::validate_cognition(&pinned.world, signed)?
            }
            WorldServicePayloadV1::FeedbackAck(signed) => {
                agent_authority::validate_feedback_ack(&pinned.world, signed)?
            }
            WorldServicePayloadV1::Delegation(signed) => {
                agent_authority::validate_delegation(&pinned.world, signed)?
            }
            WorldServicePayloadV1::Scheduler(signed) => {
                verify_read_request("scheduler", signed)?;
                agent_authority::validate_agent_signer(
                    &pinned.world,
                    &signed.request.agent_id,
                    &signed.subject_public_key,
                    signed.request.delegation_generation,
                )?;
            }
        }
        Ok(())
    }
}

use oasis7_task_read_api::wire::UNSUPPORTED_REQUEST_FIELD;
pub(crate) use oasis7_task_read_api::wire::parse;
const PUBLIC_SERVICE_UNAVAILABLE: &str = "service request cannot be served";

#[expect(
    clippy::too_many_arguments,
    reason = "Existing status dispatcher carries explicit authority and storage roots."
)]
#[cfg(any(test, feature = "test_tier_required"))]
pub fn maybe_handle(
    stream: &mut TcpStream,
    bytes: &[u8],
    runtime: &Arc<Mutex<NodeRuntime>>,
    method: &str,
    path: &str,
    world_id: &str,
    world_dir: &Path,
    records: &Path,
    storage: &Path,
    signer: &FeedbackSubmitSigner,
) -> Result<bool, String> {
    maybe_handle_with_context(
        stream,
        bytes,
        runtime,
        method,
        path,
        world_id,
        world_dir,
        records,
        storage,
        signer,
        &world_service_read::RestoreContext::default(),
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "Explicit service roots and trusted host context"
)]
pub(super) fn maybe_handle_with_context(
    stream: &mut TcpStream,
    bytes: &[u8],
    runtime: &Arc<Mutex<NodeRuntime>>,
    method: &str,
    path: &str,
    world_id: &str,
    world_dir: &Path,
    records: &Path,
    storage: &Path,
    signer: &FeedbackSubmitSigner,
    restore_context: &world_service_read::RestoreContext,
) -> Result<bool, String> {
    maybe_handle_configured(
        stream,
        bytes,
        runtime,
        method,
        path,
        world_id,
        world_dir,
        records,
        storage,
        signer,
        None,
        restore_context,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "Existing dispatcher authority/storage roots plus explicit engineering policy."
)]
pub(super) fn maybe_handle_with_guarded(
    stream: &mut TcpStream,
    bytes: &[u8],
    runtime: &Arc<Mutex<NodeRuntime>>,
    method: &str,
    path: &str,
    world_id: &str,
    world_dir: &Path,
    records: &Path,
    storage: &Path,
    signer: &FeedbackSubmitSigner,
    guarded: Option<(&Path, &super::controlled_live_config::GuardedReadAuthority)>,
) -> Result<bool, String> {
    maybe_handle_configured(
        stream,
        bytes,
        runtime,
        method,
        path,
        world_id,
        world_dir,
        records,
        storage,
        signer,
        guarded,
        &world_service_read::RestoreContext::default(),
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "Explicit roots, guarded authority and trusted restore context"
)]
fn maybe_handle_configured(
    stream: &mut TcpStream,
    bytes: &[u8],
    runtime: &Arc<Mutex<NodeRuntime>>,
    method: &str,
    path: &str,
    world_id: &str,
    world_dir: &Path,
    records: &Path,
    storage: &Path,
    signer: &FeedbackSubmitSigner,
    guarded: Option<(&Path, &super::controlled_live_config::GuardedReadAuthority)>,
    restore_context: &world_service_read::RestoreContext,
) -> Result<bool, String> {
    if ![
        DESCRIBE_PATH,
        SUBMIT_PATH,
        LOOKUP_PATH,
        TERMINAL_LOOKUP_PATH,
        VIEW_PATH,
        oasis7_client_api::world_service::VIEW_JSON_PATH,
        CHANGES_PATH,
        MEMBERSHIP_PATH,
        participant_api::PARTICIPANT_POLICY_PATH,
        participant_binding::PARTICIPANT_BINDING_PATH,
        participant_binding::PARTICIPANT_SLOT_PATH,
        participant_api::PARTICIPANT_OWNER_VIEW_PATH,
        participant_api::PARTICIPANT_STARTER_ELIGIBILITY_PATH,
        executor_api::EXECUTOR_LOOKUP_PATH,
    ]
    .contains(&path)
    {
        return Ok(false);
    }
    let result = (|| {
        if method != "POST" {
            return Err("world service requires POST".into());
        }
        let body = super::feedback_submit_api::extract_http_json_body(bytes)?;
        let identity = if let Some((config, _)) = guarded {
            let authority = super::controlled_live_config::GuardedAuthority::load(config)?;
            if authority.policy.trust.world_id != world_id {
                return Err("guarded runtime world differs from external policy".into());
            }
            WorldIdentity {
                world_id: authority.policy.trust.world_id,
                genesis_digest: authority.policy.trust.genesis_digest,
            }
        } else {
            world_service_read::identity(world_dir, world_id)?
        };
        let service = Service {
            restore_context: restore_context.clone(),
            records,
            storage,
            identity,
            signer,
            runtime,
            guarded,
        };
        match path {
            DESCRIBE_PATH => operations::describe(&service, parse(body)?),
            participant_binding::PARTICIPANT_BINDING_PATH
            | participant_binding::PARTICIPANT_SLOT_PATH => {
                participant_binding::observe(path, &service, parse(body)?)
            }
            participant_api::PARTICIPANT_POLICY_PATH => {
                participant_api::policy(&service, parse(body)?)
            }
            participant_api::PARTICIPANT_OWNER_VIEW_PATH => {
                participant_api::owner_view(&service, parse(body)?)
            }
            participant_api::PARTICIPANT_STARTER_ELIGIBILITY_PATH => {
                participant_api::starter_eligibility(&service, parse(body)?)
            }
            executor_api::EXECUTOR_LOOKUP_PATH => executor_api::lookup(&service, parse(body)?),
            SUBMIT_PATH => operations::submit(&service, parse(body)?),
            LOOKUP_PATH => operations::lookup(&service, parse(body)?),
            TERMINAL_LOOKUP_PATH => operations::lookup_terminal(&service, parse(body)?),
            VIEW_PATH => operations::view(&service, parse(body)?),
            oasis7_client_api::world_service::VIEW_JSON_PATH => {
                operations::view_json(&service, parse(body)?)
            }
            CHANGES_PATH => operations::changes(&service, parse(body)?),
            MEMBERSHIP_PATH => membership_operations::read(&service, parse(body)?),
            _ => unreachable!(),
        }
    })();
    #[cfg(test)]
    LAST_SERVICE_ERROR.with(|slot| {
        *slot.borrow_mut() = result
            .as_ref()
            .err()
            .map(|reason| reason.chars().take(4096).collect());
    });
    let (status, value) = match result {
        Ok(value) => (200, value),
        Err(reason) if reason == UNSUPPORTED_REQUEST_FIELD => (
            400,
            json!({"error": "unsupported_request_field", "reason": reason}),
        ),
        Err(reason)
            if matches!(
                reason.as_str(),
                "participant current owner mismatch" | "participant owner read scope mismatch"
            ) =>
        {
            (
                403,
                json!({"error": "participant_owner_mismatch", "reason": PUBLIC_SERVICE_UNAVAILABLE}),
            )
        }
        Err(_) => (
            503,
            json!({"error": "world_service_unavailable", "reason": PUBLIC_SERVICE_UNAVAILABLE}),
        ),
    };
    let encoded = serde_json::to_vec(&value).map_err(|e| e.to_string())?;
    super::write_json_response(stream, status, &encoded, false).map_err(|e| e.to_string())?;
    Ok(true)
}

/// Wire sample for strict decoding tests only. No owner authority is implied.
#[cfg(test)]
pub(crate) fn owner_view_sample()
-> oasis7_client_api::world_service::participant_discovery::ParticipantOwnerViewRequestV1 {
    let ns = json!({"service_id":"identity","environment_id":"test","instance_epoch":"1"});
    serde_json::from_value(json!({
        "owner":{"request":{"api_rev":1,"client_operation_id":"register","identity_namespace":ns,"account_id":"account","world_id":"world","genesis_digest":"genesis","owner_public_key":"ab".repeat(32),"owner_key_version":"1"},"subject_public_key":"ab".repeat(32),"signature_hex":"00".repeat(64)},
        "admission":{"request":{"api_rev":1,"business_digest":"digest","identity_namespace":ns,"account_id":"account","world_id":"world","genesis_digest":"genesis","owner_public_key":"ab".repeat(32),"branch_id":"main","reorg_epoch":"0","policy_generation":"1","valid_from_tick":"0","valid_until_tick":"100"},"subject_public_key":"cd".repeat(32),"signature_hex":"00".repeat(64)},
        "read":{"request":{"contract_version":1,"observation_nonce":"ef".repeat(32),"world":{"world_id":"world","genesis_digest":"genesis"},"scope_id":"agent:agent","min_commit":null,"fixed_commit":null,"deadline_unix_ms":null},"subject_public_key":"ab".repeat(32),"signature_hex":"00".repeat(64)}
    })).unwrap()
}

#[cfg(test)]
mod strict_parser_tests {
    use super::*;
    #[derive(Debug, serde::Deserialize, serde::Serialize)]
    struct KnownOptional {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        optional: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        items: Vec<String>,
        extension: Value,
    }

    #[cfg(unix)]
    #[test]
    fn strict_parsers_keep_error_policy_and_ignored_fields_local_to_each_request() {
        use oasis7_task_read_api::wire::parse_strict;

        let unknown = br#"[{"extension":null,"unrecognized":true}]"#;
        assert_eq!(
            parse::<Vec<KnownOptional>>(unknown).unwrap_err(),
            UNSUPPORTED_REQUEST_FIELD
        );
        assert_eq!(
            parse_strict::<Vec<KnownOptional>>(unknown).unwrap_err(),
            "unsupported request field"
        );
        let valid = br#"[{"extension":{"unrecognized":true}}]"#;
        assert!(parse::<Vec<KnownOptional>>(valid).is_ok());
        assert!(parse_strict::<Vec<KnownOptional>>(valid).is_ok());

        let trailing = br#"[{"extension":null}] true"#;
        assert!(parse::<Vec<KnownOptional>>(trailing).is_err());
        assert_eq!(
            parse_strict::<Vec<KnownOptional>>(trailing).unwrap_err(),
            "invalid trailing JSON request data"
        );
    }

    #[test]
    fn strict_parser_preserves_known_null_empty_default_and_opaque_extensions() {
        let parsed: KnownOptional = parse(br#"{"optional":null,"items":[],"extension":{"future":{"required_guarantee":"application-data"}}}"#).unwrap();
        assert!(parsed.optional.is_none());
        assert!(parsed.items.is_empty());
        assert_eq!(
            parsed.extension["future"]["required_guarantee"],
            "application-data"
        );
        let parsed: KnownOptional = parse(br#"{"extension":null}"#).unwrap();
        assert!(parsed.optional.is_none());
        assert!(parsed.items.is_empty());
        let bytes = br#"{"legacy":"unchanged","required_guarantee":"opaque bytes"}"#.to_vec();
        let payload = WorldServicePayloadV1::GameplayJson(bytes.clone());
        let decoded: WorldServicePayloadV1 = parse(&serde_json::to_vec(&payload).unwrap()).unwrap();
        assert_eq!(decoded, WorldServicePayloadV1::GameplayJson(bytes));
    }

    #[test]
    fn strict_parser_rejects_ignored_guarantees_in_wrappers_and_typed_requests() {
        let request = SignedReadRequest {
            request: DescribeWorldRequest {
                contract_version: 1,
                expected_world: WorldIdentity {
                    world_id: "w1".into(),
                    genesis_digest: "genesis".into(),
                },
                trust_config_ref: "configured-key".into(),
            },
            subject_public_key: "subject".into(),
            signature_hex: "signature".into(),
        };
        let original = serde_json::to_value(&request).unwrap();
        for level in [0, 1, 2] {
            let mut changed = original.clone();
            let object = match level {
                0 => &mut changed,
                1 => &mut changed["request"],
                _ => &mut changed["request"]["expected_world"],
            };
            object["required_guarantee"] = json!("multi-validator");
            assert_eq!(
                parse::<SignedReadRequest<DescribeWorldRequest>>(
                    &serde_json::to_vec(&changed).unwrap()
                )
                .unwrap_err(),
                UNSUPPORTED_REQUEST_FIELD
            );
        }
        assert!(
            parse::<SignedReadRequest<DescribeWorldRequest>>(
                &serde_json::to_vec(&original).unwrap()
            )
            .is_ok()
        );
    }
}
