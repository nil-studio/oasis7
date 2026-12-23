//! Prior strict response readers are independent compatibility witnesses.
use super::*;
use crate::world_service::{SignedServiceResponse, verify_service_response};
use serde::de::DeserializeOwned;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyControlView {
    canonical_agent_owner: oasis7_proto::viewer::CanonicalAgentOwnerFenceV1,
    game_task_control: Option<oasis7_agent_api::game::GameTaskControlV1>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyControlResponse {
    schema_revision: u32,
    world: WorldIdentity,
    version: crate::world_service::ProjectionVersion,
    logical_tick: u64,
    view: LegacyControlView,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacySetupResponse {
    api_version: u8,
    control: LegacyControlResponse,
    signer_delegation: Option<crate::world_service_wire::AgentSignerDelegationChangeV1>,
}

fn control() -> ParticipantOwnerControlResponseV1 {
    let view: ParticipantOwnerControlViewV1 = serde_json::from_value(json!({
        "canonical_agent_owner":{"agent_id":"agent","player_id":"owner",
            "public_key":"ab".repeat(32),"world_id":"world","reorg_epoch":0,
            "canonical_authority":{"branch_id":"main","agent_identity_generation":1},
            "current_intent_id":null},"game_task_control":null
    }))
    .unwrap();
    let mut response: ParticipantOwnerControlResponseV1 = serde_json::from_value(json!({
        "schema_revision":1,"world":{"world_id":"world","genesis_digest":"genesis"},
        "version":{"commit":{"world":{"world_id":"world","genesis_digest":"genesis"},
            "binding":{"provider_world_id":"world","branch_id":"main","finality_ref":"test",
                "reorg_generation":0,"governing_manifest_ref":"test","authority_generation":1,"permission_generation":1},
            "position":1,"execution_block_hash":"test-block","state_root_ref":"test-root"},
            "visibility_scope":"agent:agent","projection_revision":"pending"},
        "logical_tick":1,"view":view
    })).unwrap();
    refresh(&mut response);
    response
}
fn refresh(response: &mut ParticipantOwnerControlResponseV1) {
    response.version.projection_revision = request_digest("projection", &response.view).unwrap();
}
fn industry() -> ParticipantOwnerControlResponseV1 {
    let mut response = control();
    response.view.native_delegation_source_id = Some("owner-source".into());
    response.view.native_delegation_authorizations = Some(Vec::new());
    response.view.ordinary_starter =
        Some(oasis7_agent_api::world_action::OrdinaryStarterStatusV1 {
            owner_binding: Some("owner".into()),
            owner_generation: Some(1),
            ..Default::default()
        });
    refresh(&mut response);
    response
}

fn assert_old_wire<T: Serialize, L: Serialize + DeserializeOwned>(
    value: &T,
    request: &ParticipantOwnerViewRequestV1,
) {
    let json = serde_json::to_vec(value).unwrap();
    let old: L = serde_json::from_slice(&json).expect("the unchanged strict reader must accept it");
    assert_eq!(json, serde_json::to_vec(&old).unwrap());
    let cbor = serde_cbor::to_vec(value).unwrap();
    assert_eq!(cbor, serde_cbor::to_vec(&old).unwrap());
    let _: L = serde_cbor::from_slice(&cbor).unwrap();
    let packed = serde_cbor::ser::to_vec_packed(value).unwrap();
    assert_eq!(packed, serde_cbor::ser::to_vec_packed(&old).unwrap());
    let _: L = serde_cbor::from_slice(&packed).unwrap();
    assert_eq!(
        signing_bytes(PARTICIPANT_OWNER_VIEW_PATH, value).unwrap(),
        signing_bytes(PARTICIPANT_OWNER_VIEW_PATH, &old).unwrap()
    );
    assert_eq!(
        request_digest("projection", value).unwrap(),
        request_digest("projection", &old).unwrap()
    );
    let digest = request_digest(PARTICIPANT_OWNER_VIEW_PATH, request).unwrap();
    let secret = "09".repeat(32);
    let public = crate::world_service::sign_read_request("fixture", (), &secret)
        .unwrap()
        .subject_public_key;
    let signed =
        sign_service_response(PARTICIPANT_OWNER_VIEW_PATH, digest.clone(), value, &secret).unwrap();
    let old_signed: SignedServiceResponse<L> =
        serde_json::from_value(serde_json::to_value(&signed).unwrap()).unwrap();
    verify_service_response(PARTICIPANT_OWNER_VIEW_PATH, &digest, &old_signed, &public).unwrap();
    assert_eq!(
        signed.signature_hex,
        sign_service_response(PARTICIPANT_OWNER_VIEW_PATH, digest, old, &secret)
            .unwrap()
            .signature_hex
    );
}

#[test]
fn owner_v1_profiles_preserve_legacy_strict_json_cbor_digest_and_signature() {
    let mut original = request();
    original.response_profile = Some(ParticipantOwnerViewProfileV1::OwnerControlV1);
    let response = control();
    response.validate(&original).unwrap();
    assert_old_wire::<_, LegacyControlResponse>(&response, &original);
    let old_view: LegacyControlView =
        serde_json::from_value(serde_json::to_value(&response.view).unwrap()).unwrap();
    assert_eq!(
        response.version.projection_revision,
        request_digest("projection", &old_view).unwrap()
    );
    original.response_profile = Some(ParticipantOwnerViewProfileV1::OwnerSetupV1);
    let setup = OwnerSetupObservationV1 {
        api_version: 1,
        control: response,
        signer_delegation: None,
    };
    setup.validate(&original).unwrap();
    assert_old_wire::<_, LegacySetupResponse>(&setup, &original);
}

#[test]
fn owner_industry_profile_requires_every_extension_and_exact_request_binding() {
    let mut original = request();
    original.response_profile = Some(ParticipantOwnerViewProfileV1::OwnerIndustryV1);
    let response = industry();
    response.validate(&original).unwrap();
    let value = serde_json::to_value(&response).unwrap();
    assert_eq!(value["view"]["native_delegation_authorizations"], json!([]));
    assert_participant_owner_compat_err(
        serde_json::from_value::<LegacyControlResponse>(value.clone()),
        "serde_json::from_value::<LegacyControlResponse>(value.clone())",
    );
    for field in [
        "native_delegation_source_id",
        "native_delegation_authorizations",
        "ordinary_starter",
    ] {
        for null in [false, true] {
            let mut missing = value.clone();
            if null {
                missing["view"][field] = serde_json::Value::Null;
            } else {
                missing["view"].as_object_mut().unwrap().remove(field);
            }
            let mut missing: ParticipantOwnerControlResponseV1 =
                serde_json::from_value(missing).unwrap();
            refresh(&mut missing);
            assert_participant_owner_compat_err(
                missing.validate(&original),
                &format!("{field} must be authenticated and complete"),
            );
        }
    }
    let mut empty_source = response.clone();
    empty_source.view.native_delegation_source_id = Some(" ".into());
    refresh(&mut empty_source);
    assert_participant_owner_compat_err(
        empty_source.validate(&original),
        "empty_source.validate(&original)",
    );
    let mut legacy_request = original.clone();
    legacy_request.response_profile = Some(ParticipantOwnerViewProfileV1::OwnerControlV1);
    assert_participant_owner_compat_err(
        response.validate(&legacy_request),
        "response.validate(&legacy_request)",
    );
    assert_participant_owner_compat_err(
        control().validate(&original),
        "control().validate(&original)",
    );
    legacy_request.response_profile = Some(ParticipantOwnerViewProfileV1::OwnerSetupV1);
    assert_participant_owner_compat_err(
        OwnerSetupObservationV1 {
            api_version: 1,
            control: response.clone(),
            signer_delegation: None,
        }
        .validate(&legacy_request),
        "OwnerSetupObservationV1 { api_version: 1, control: response.clone(), sig",
    );
    let secret = "09".repeat(32);
    let public = crate::world_service::sign_read_request("fixture", (), &secret)
        .unwrap()
        .subject_public_key;
    let digest = request_digest(PARTICIPANT_OWNER_VIEW_PATH, &original).unwrap();
    let mut signed = sign_service_response(
        PARTICIPANT_OWNER_VIEW_PATH,
        digest.clone(),
        response,
        &secret,
    )
    .unwrap();
    verify_service_response(PARTICIPANT_OWNER_VIEW_PATH, &digest, &signed, &public).unwrap();
    assert_participant_owner_compat_err(
        verify_service_response(
            PARTICIPANT_OWNER_VIEW_PATH,
            &request_digest(PARTICIPANT_OWNER_VIEW_PATH, &legacy_request).unwrap(),
            &signed,
            &public,
        ),
        "verify_service_response( PARTICIPANT_OWNER_VIEW_PATH, &request_digest(PA",
    );
    signed.payload.view.native_delegation_authorizations = None;
    assert_participant_owner_compat_err(
        verify_service_response(PARTICIPANT_OWNER_VIEW_PATH, &digest, &signed, &public),
        "verify_service_response(PARTICIPANT_OWNER_VIEW_PATH, &digest, &signed, &",
    );
}

#[allow(dead_code)]
fn assert_participant_owner_compat_err<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected participant owner profile compatibility rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}

#[test]
fn formal_owner_control_requires_a_separately_pinned_exact_current_anchor() {
    let mut request = request();
    request.response_profile = Some(ParticipantOwnerViewProfileV1::OwnerControlV1);
    let mut response = control();
    let expected = crate::world_service::FormalReadAnchorRefV1 {
        position: 1,
        record_id: "01".repeat(32),
        active_authority_id: "02".repeat(32),
    };
    response
        .version
        .commit
        .execution_block_hash
        .clone_from(&expected.record_id);
    response.validate(&request).unwrap();
    assert_owner_profile_compat_err(
        &response.validate_formal(&request, &expected),
        "response.validate_formal(&request, &expected)",
    );
    request.read.request.formal_anchor = Some(expected.clone());
    assert_owner_profile_compat_err(&response.validate(&request), "response.validate(&request)");
    response.validate_formal(&request, &expected).unwrap();
    let mut extended = industry();
    extended.version.commit = response.version.commit.clone();
    let mut industry_read = request.clone();
    industry_read.response_profile = Some(ParticipantOwnerViewProfileV1::OwnerIndustryV1);
    extended.validate_formal(&industry_read, &expected).unwrap();
    assert_owner_profile_compat_err(
        &extended.validate_formal(&request, &expected),
        "extended.validate_formal(&request, &expected)",
    );
    assert_owner_profile_compat_err(
        &response.validate_formal(&industry_read, &expected),
        "response.validate_formal(&industry_read, &expected)",
    );
    extended.view.native_delegation_authorizations = None;
    refresh(&mut extended);
    assert_owner_profile_compat_err(
        &extended.validate_formal(&industry_read, &expected),
        "extended.validate_formal(&industry_read, &expected)",
    );
    for field in 0..12 {
        let mut q = request.clone();
        let mut r = response.clone();
        match field {
            0 => {
                q.read
                    .request
                    .formal_anchor
                    .as_mut()
                    .unwrap()
                    .active_authority_id = "03".repeat(32)
            }
            1 => q.read.request.min_commit = Some(r.version.commit.clone()),
            2 => q.read.request.fixed_commit = Some(r.version.commit.clone()),
            3 => q.read.request.observation_nonce = None,
            4 => q.admission.request.account_id = "other".into(),
            5 => q.admission.request.branch_id = "other".into(),
            6 => r.version.commit.position += 1,
            7 => r.version.commit.execution_block_hash = "04".repeat(32),
            8 => r.logical_tick = q.admission.request.valid_until_tick.0 + 1,
            9 => r.view.canonical_agent_owner.public_key = "05".repeat(32),
            10 => q.response_profile = Some(ParticipantOwnerViewProfileV1::OwnerSetupV1),
            _ => r.view.canonical_agent_owner.agent_id = "other".into(),
        }
        refresh(&mut r);
        assert_owner_profile_compat_err(
            &r.validate_formal(&q, &expected),
            format!("field {field}"),
        );
    }
}

fn assert_owner_profile_compat_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
