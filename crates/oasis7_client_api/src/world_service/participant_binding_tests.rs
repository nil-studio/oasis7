use super::*;
use crate::world_service::{sign_read_request, sign_service_response};
use serde_json::json;

fn request() -> SignedReadRequest<ParticipantBindingRequestV1> {
    let pin = sign_read_request("fixture", (), &hex::encode([1; 32]))
        .unwrap()
        .subject_public_key;
    sign_read_request(
        PARTICIPANT_BINDING_PATH,
        ParticipantBindingRequestV1 {
            contract_version: 1,
            expected_world: WorldIdentity {
                world_id: "world".into(),
                genesis_digest: "genesis".into(),
            },
            trust_config_ref: pin,
            observation_nonce: "aa".repeat(32),
            identity_namespace: GameIdentityNamespaceV1 {
                service_id: "issuer".into(),
                environment_id: "private".into(),
                instance_epoch: DecimalU64(3),
            },
            account_id: "account".into(),
            branch_id: "main".into(),
            reorg_epoch: DecimalU64(2),
            policy_generation: DecimalU64(5),
            valid_from_tick: DecimalU64(42),
            valid_until_tick: DecimalU64(58),
        },
        &hex::encode([2; 32]),
    )
    .unwrap()
}

fn payload(req: &SignedReadRequest<ParticipantBindingRequestV1>) -> Value {
    json!({
        "schema_revision":1, "world":req.request.expected_world,
        "branch_id":"main","reorg_epoch":"2","policy_generation":"5","logical_tick":"42",
        "request_digest":request_digest(PARTICIPANT_BINDING_PATH,req).unwrap(),
        "observation_nonce":req.request.observation_nonce,
        "state":{"status":"unknown"}
    })
}

fn sign(
    req: &SignedReadRequest<ParticipantBindingRequestV1>,
    payload: Value,
) -> SignedServiceResponse<Value> {
    sign_service_response(
        PARTICIPANT_BINDING_PATH,
        request_digest(PARTICIPANT_BINDING_PATH, req).unwrap(),
        payload,
        &hex::encode([1; 32]),
    )
    .unwrap()
}

#[test]
fn only_signed_context_matched_minimal_binding_observations_are_accepted() {
    let req = request();
    let pin = &req.request.trust_config_ref;
    let mut value = payload(&req);
    let verify =
        |r: &SignedServiceResponse<Value>| ParticipantBindingResponseV1::verify(&req, r, pin);
    let unknown = sign(&req, value.clone());
    assert_eq!(
        verify(&unknown).unwrap().state,
        ParticipantBindingStateV1::Unknown
    );
    let mut changed = unknown.clone();
    changed.payload["logical_tick"] = json!("43");
    assert_participant_binding_err(verify(&changed), "verify(&changed)");
    assert_participant_binding_err(
        ParticipantBindingResponseV1::verify(&req, &unknown, &req.subject_public_key),
        "ParticipantBindingResponseV1::verify(&req, &unknown, &req.subject_public",
    );
    let mut other = req.request.clone();
    other.account_id = "other".into();
    let other = sign_read_request(PARTICIPANT_BINDING_PATH, other, &hex::encode([2; 32])).unwrap();
    assert_participant_binding_err(
        ParticipantBindingResponseV1::verify(&other, &unknown, pin),
        "ParticipantBindingResponseV1::verify(&other, &unknown, pin)",
    );
    assert_participant_binding_err(
        ParticipantBindingResponseV1::verify(&other, &sign(&other, value.clone()), pin),
        "ParticipantBindingResponseV1::verify(&other, &sign(&other, value.clone()",
    );
    value["state"]["agent_id"] = json!("extra");
    assert_participant_binding_err(
        verify(&sign(&req, value.clone())),
        "verify(&sign(&req, value.clone()))",
    );
    value["state"] = json!({"status":"bound","agent_id":"participant-1",
        "owner_key_digest":participant_owner_key_digest(&req.subject_public_key).unwrap(),
        "owner_generation":"1","control_generation":"0"});
    assert!(matches!(
        verify(&sign(&req, value.clone())).unwrap().state,
        ParticipantBindingStateV1::Bound { .. }
    ));
    for (key, bad) in [
        ("logical_tick", "41"),
        ("logical_tick", "59"),
        ("reorg_epoch", "3"),
        ("branch_id", "different"),
        ("policy_generation", "6"),
        ("observation_nonce", "x"),
    ] {
        let mut mismatch = value.clone();
        mismatch[key] = json!(bad);
        assert_participant_binding_err(
            verify(&sign(&req, mismatch)),
            &format!("{key} must match the original"),
        );
    }
    for (key, bad) in [
        ("agent_id", " "),
        ("owner_key_digest", "unverified"),
        ("owner_generation", "0"),
        ("control_generation", "1"),
        ("task", "private"),
        ("status", "absent"),
    ] {
        let mut mismatch = value.clone();
        mismatch["state"][key] = json!(bad);
        assert_participant_binding_err(
            verify(&sign(&req, mismatch)),
            &format!("{key} is outside the bounded profile"),
        );
    }
}

#[test]
fn request_rejects_invalid_context_and_overlong_read_windows() {
    let req = request().request;
    req.validate().unwrap();
    for mutation in 0..8 {
        let mut bad = req.clone();
        match mutation {
            0 => bad.contract_version = 2,
            1 => bad.observation_nonce = "AA".repeat(32),
            2 => bad.account_id = " ".into(),
            3 => bad.trust_config_ref.clear(),
            4 => bad.identity_namespace.instance_epoch = DecimalU64(0),
            5 => bad.policy_generation = DecimalU64(0),
            6 => bad.valid_from_tick = DecimalU64(59),
            _ => bad.valid_until_tick = DecimalU64(59),
        }
        assert_participant_binding_err(
            bad.validate(),
            &format!("invalid context {mutation} accepted"),
        );
    }
}

#[test]
fn vacancy_is_a_separate_issuer_and_service_signature_domain() {
    let lookup = request();
    let req = sign_read_request(
        PARTICIPANT_SLOT_PATH,
        lookup.request.clone(),
        &hex::encode([2; 32]),
    )
    .unwrap();
    let pin = &req.request.trust_config_ref;
    let digest = request_digest(PARTICIPANT_SLOT_PATH, &req).unwrap();
    let issue = |path: &str, value: Value| {
        sign_service_response(path, digest.clone(), value, &hex::encode([1; 32])).unwrap()
    };
    let verify = |r: &SignedServiceResponse<Value>| ParticipantSlotResponseV1::verify(&req, r, pin);
    let mut value = payload(&req);
    value["request_digest"] = json!(digest);
    assert_participant_binding_err(
        verify(&issue(PARTICIPANT_SLOT_PATH, value.clone())),
        "unknown",
    );
    value["state"] = json!({"status":"vacant"});
    let vacant = issue(PARTICIPANT_SLOT_PATH, value.clone());
    assert_eq!(
        verify(&vacant).unwrap().state,
        ParticipantSlotStateV1::Vacant
    );
    assert_participant_binding_err(
        ParticipantBindingResponseV1::verify(&lookup, &vacant, pin),
        "ParticipantBindingResponseV1::verify(&lookup, &vacant, pin)",
    );
    assert_participant_binding_err(
        verify(&issue(PARTICIPANT_BINDING_PATH, value.clone())),
        "verify(&issue(PARTICIPANT_BINDING_PATH, value.clone()))",
    );
    // Even a correctly signed slot reply cannot repurpose the issuer's
    // ordinary lookup signature as a first registration observation.
    let crossed_digest = request_digest(PARTICIPANT_SLOT_PATH, &lookup).unwrap();
    let mut crossed = value.clone();
    crossed["request_digest"] = json!(crossed_digest);
    let crossed = sign_service_response(
        PARTICIPANT_SLOT_PATH,
        crossed_digest,
        crossed,
        &hex::encode([1; 32]),
    )
    .unwrap();
    assert_participant_binding_err(
        ParticipantSlotResponseV1::verify(&lookup, &crossed, pin),
        "ParticipantSlotResponseV1::verify(&lookup, &crossed, pin)",
    );
    let mut ordinary = payload(&lookup);
    ordinary["state"] = value["state"].clone();
    assert_participant_binding_err(
        ParticipantBindingResponseV1::verify(&lookup, &sign(&lookup, ordinary), pin),
        "ParticipantBindingResponseV1::verify(&lookup, &sign(&lookup, ordinary), ",
    );
    assert_participant_binding_err(
        ParticipantSlotResponseV1::verify(&lookup, &sign(&lookup, payload(&lookup)), pin),
        "ParticipantSlotResponseV1::verify(&lookup, &sign(&lookup, payload(&looku",
    );
    assert_participant_binding_err(
        ParticipantSlotResponseV1::verify(&req, &vacant, &req.subject_public_key),
        "ParticipantSlotResponseV1::verify(&req, &vacant, &req.subject_public_key",
    );
    for (key, bad) in [
        ("logical_tick", "59"),
        ("observation_nonce", "ignored"),
        ("branch_id", "other"),
        ("policy_generation", "4"),
        ("reorg_epoch", "3"),
        ("account_id", "extra"),
    ] {
        let mut wrong = value.clone();
        wrong[key] = json!(bad);
        assert_participant_binding_err(
            verify(&issue(PARTICIPANT_SLOT_PATH, wrong)),
            &format!("case {key}"),
        );
    }
    value["state"]["agent_id"] = json!("extra");
    assert_participant_binding_err(
        verify(&issue(PARTICIPANT_SLOT_PATH, value.clone())),
        "verify(&issue(PARTICIPANT_SLOT_PATH, value.clone()))",
    );
    value["state"] = json!({"status":"bound","agent_id":"participant-1",
        "owner_key_digest":participant_owner_key_digest(&req.subject_public_key).unwrap(),
        "owner_generation":"1","control_generation":"0"});
    assert!(matches!(
        verify(&issue(PARTICIPANT_SLOT_PATH, value.clone()))
            .unwrap()
            .state,
        ParticipantSlotStateV1::Bound { .. }
    ));
    value["state"]["owner_generation"] = json!("0");
    assert_participant_binding_err(
        verify(&issue(PARTICIPANT_SLOT_PATH, value)),
        "verify(&issue(PARTICIPANT_SLOT_PATH, value))",
    );
}

fn assert_participant_binding_err<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected participant binding rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}

#[test]
fn only_formal_bindings_carry_a_matched_current_device() {
    let req = request();
    let state = ParticipantBindingStateV1::Bound {
        agent_id: "agent".into(),
        owner_key_digest: participant_owner_key_digest(&req.subject_public_key).unwrap(),
        owner_generation: DecimalU64(8),
        control_generation: DecimalU64(3),
    };
    let current = ProductionDeviceV1 {
        device_fingerprint: "bc".repeat(32),
        grant_id: "allow".into(),
        task_id: "mine".into(),
        remaining_batches: DecimalU64(1),
        valid_until_tick: DecimalU64(42),
    };
    let control = ParticipantControlReadV1 {
        generation: DecimalU64(3),
        account_key: request_digest(
            "participant-account-world",
            &("issuer", "private", "account", "world", "genesis"),
        )
        .unwrap(),
        binding_digest: format!("blake3:{}", "11".repeat(32)),
        policy_digest: format!("blake3:{}", "22".repeat(32)),
        offer: None,
        current: Some(current),
    };
    let build = |c| {
        ParticipantBindingResponseV1::from_pin_with_control(&req, DecimalU64(42), state.clone(), c)
    };
    let view = build(Some(control.clone())).unwrap();
    let value = serde_json::to_value(&view).unwrap();
    let decoded: ParticipantBindingResponseV1 = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(decoded, view);
    assert_participant_binding_err(
        ParticipantBindingResponseV1::verify(
            &req,
            &sign(&req, value.clone()),
            &req.request.trust_config_ref,
        ),
        "ordinary signatures must never establish the current device",
    );
    let mut absent = control.clone();
    absent.current = None;
    assert!(
        build(Some(absent))
            .unwrap()
            .control
            .unwrap()
            .current
            .is_none()
    );
    assert_participant_binding_err(build(None), "missing device observation");
    assert_participant_binding_err(
        ParticipantBindingResponseV1::from_pin_with_control(
            &req,
            DecimalU64(42),
            ParticipantBindingStateV1::Unknown,
            Some(control.clone()),
        ),
        "no participant",
    );
    assert_participant_binding_err(
        ParticipantSlotResponseV1::from_pin_with_control(
            &req,
            DecimalU64(42),
            ParticipantSlotStateV1::Vacant,
            Some(control),
        ),
        "slot disclosure",
    );
    for (path, bad) in [
        ("/control/generation", "4"),
        ("/control/current/device_fingerprint", &"00".repeat(32)),
        ("/control/current/valid_until_tick", "41"),
        ("/control/current/remaining_batches", "0"),
        ("/control/current/grant_id", ""),
        ("/control/current/task_id", " invalid"),
    ] {
        let mut changed = value.clone();
        *changed.pointer_mut(path).unwrap() = json!(bad);
        let decoded: ParticipantBindingResponseV1 = serde_json::from_value(changed).unwrap();
        assert_participant_binding_err(decoded.validate(&req), path);
    }
}
