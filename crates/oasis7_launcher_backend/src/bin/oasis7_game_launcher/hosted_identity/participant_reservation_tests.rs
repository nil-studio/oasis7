use super::*;
use ed25519_dalek::{Signer, SigningKey};

const RESERVE: &str = "/participant/reservation";
const AUTHORIZE: &str = "/participant/authorize";

fn operation(generation: &str) -> String {
    if generation == "1" { "ab" } else { "cd" }.repeat(32)
}

fn proof(action: &str, key: u8, generation: &str, owner_public_key: &str) -> Value {
    let applicant = SigningKey::from_bytes(&[key; 32]);
    let public = hex::encode(applicant.verifying_key().as_bytes());
    let operation = operation(generation);
    let bytes = serde_json::to_vec(&json!([
        "oasis7.first-owner.v1",
        action,
        "model-contract",
        "test",
        "4",
        "a",
        "world",
        "genesis",
        operation,
        generation,
        public,
        owner_public_key
    ]))
    .unwrap();
    json!({"action":action,"operation_id":operation,"generation":generation,
        "applicant_public_key":public,"signature_hex":hex::encode(applicant.sign(&bytes).to_bytes())})
}

fn completion(key: u8, owner_key: u8, generation: &str) -> Value {
    let signed = owner(owner_key, &operation(generation));
    json!({"owner":signed,"reservation":proof("complete",key,generation,&signed.subject_public_key)})
}

fn start(service: &mut IdentityService) {
    let mut e = entry("http://127.0.0.1:9".into());
    e.first_owner_generation = Some(9);
    service
        .store
        .transaction(|tx| registration_journal::start(tx, &e, &service.config, "a"))
        .unwrap();
    service.participant_entry = Some(e);
}

fn post(
    service: &mut IdentityService,
    token: &str,
    path: &str,
    body: Value,
) -> Result<Value, StoreError> {
    service
        .participant_route("POST", path, Some(token), &body, now_ms())
        .unwrap()
}

fn observed(
    service: &mut IdentityService,
    token: &str,
    path: &str,
    body: Value,
    state: Value,
) -> Result<Value, StoreError> {
    let enabled = state["status"] != "bound";
    let target = if path == PATH {
        PARTICIPANT_BINDING_PATH
    } else {
        PARTICIPANT_SLOT_PATH
    };
    let server = upstream_path(service, state, |_| {}, false, target, enabled);
    service
        .participant_entry
        .as_mut()
        .unwrap()
        .first_owner_generation = Some(9);
    let reply = post(service, token, path, body);
    server.join().unwrap();
    reply
}

fn vacant(
    service: &mut IdentityService,
    token: &str,
    path: &str,
    body: Value,
) -> Result<Value, StoreError> {
    observed(service, token, path, body, json!({"status":"vacant"}))
}

#[test]
fn the_first_grant_needs_both_signers_and_replays_only_the_same_request() {
    let mut f = IdentityService::model_executor_test_fixture();
    let (s, t) = (&mut f.service, f.token.as_str());
    start(s);
    let binding = observed(s, t, PATH, json!({}), json!({"status":"unknown"})).unwrap();
    assert_eq!(binding["reservation_generation"], "1");
    assert_eq!(binding["can_create_owner"], false);
    assert_participant_reservation_err(
        vacant(s, t, AUTHORIZE, completion(3, 8, "1")),
        "vacant(s, t, AUTHORIZE, completion(3, 8, \"1\"))",
    );
    for action in ["reserve", "reserve", "resume"] {
        let result = vacant(s, t, RESERVE, proof(action, 3, "1", "")).unwrap();
        assert_eq!(result["status"], "reserved");
        assert_eq!(result["operation_id"], "ab".repeat(32));
        assert_eq!(result["can_create_owner"], true);
    }
    let binding = observed(s, t, PATH, json!({}), json!({"status":"unknown"})).unwrap();
    assert!(binding.get("reservation_generation").is_none());
    assert_eq!(binding["state"]["client_operation_id"], "ab".repeat(32));
    for action in ["reserve", "resume", "cancel"] {
        assert_participant_reservation_err(
            vacant(s, t, RESERVE, proof(action, 4, "1", "")),
            "vacant(s, t, RESERVE, proof(action, 4, \"1\", \"\"))",
        );
    }
    assert_participant_reservation_err(
        vacant(s, t, AUTHORIZE, completion(4, 8, "1")),
        "vacant(s, t, AUTHORIZE, completion(4, 8, \"1\"))",
    );
    assert_participant_reservation_err(
        vacant(s, t, AUTHORIZE, json!(owner(8, &"ab".repeat(32)))),
        "vacant(s, t, AUTHORIZE, json!(owner(8, &\"ab\".repeat(32))))",
    );
    for _ in 0..2 {
        let result = vacant(s, t, AUTHORIZE, completion(3, 8, "1")).unwrap();
        assert_eq!(result["phase"], "participant_authorized");
        assert_eq!(
            result["admission"]["request"]["owner_public_key"],
            owner(8, "op").subject_public_key
        );
    }
    assert_participant_reservation_err(
        vacant(s, t, AUTHORIZE, completion(3, 7, "1")),
        "vacant(s, t, AUTHORIZE, completion(3, 7, \"1\"))",
    );
    assert_participant_reservation_err(
        vacant(s, t, RESERVE, proof("cancel", 3, "1", "")),
        "vacant(s, t, RESERVE, proof(\"cancel\", 3, \"1\", \"\"))",
    );
}

#[test]
fn cancelling_requires_the_original_applicant_and_does_not_reopen_old_proofs() {
    let mut f = IdentityService::model_executor_test_fixture();
    let (s, t) = (&mut f.service, f.token.as_str());
    start(s);
    vacant(s, t, RESERVE, proof("reserve", 3, "1", "")).unwrap();
    let result = vacant(s, t, RESERVE, proof("cancel", 3, "1", "")).unwrap();
    assert_eq!(result["generation"], "2");
    assert_eq!(result["can_create_owner"], false);
    assert_participant_reservation_err(
        vacant(s, t, RESERVE, proof("reserve", 3, "1", "")),
        "vacant(s, t, RESERVE, proof(\"reserve\", 3, \"1\", \"\"))",
    );
    vacant(s, t, RESERVE, proof("reserve", 4, "2", "")).unwrap();
    assert_participant_reservation_err(
        vacant(s, t, AUTHORIZE, completion(3, 8, "1")),
        "vacant(s, t, AUTHORIZE, completion(3, 8, \"1\"))",
    );
    vacant(s, t, AUTHORIZE, completion(4, 8, "2")).unwrap();
}

#[test]
fn a_closed_registry_still_allows_only_the_bound_owner_without_a_reservation() {
    let mut f = IdentityService::model_executor_test_fixture();
    let (s, t) = (&mut f.service, f.token.as_str());
    let state = json!({"status":"bound","agent_id":"agent-1",
        "owner_key_digest":participant_owner_key_digest(&owner(8,"op").subject_public_key).unwrap(),
        "owner_generation":"1","control_generation":"0"});
    assert_participant_reservation_err(
        observed(s, t, AUTHORIZE, json!(owner(7, "op")), state.clone()),
        "observed(s, t, AUTHORIZE, json!(owner(7, \"op\")), state.clone())",
    );
    observed(s, t, AUTHORIZE, json!(owner(8, "op")), state.clone()).unwrap();
    assert_participant_reservation_err(
        observed(s, t, RESERVE, proof("reserve", 3, "1", ""), state),
        "observed(s, t, RESERVE, proof(\"reserve\", 3, \"1\", \"\"), state)",
    );
    assert_participant_reservation_err(
        vacant(s, t, RESERVE, proof("reserve", 3, "1", "")),
        "vacant(s, t, RESERVE, proof(\"reserve\", 3, \"1\", \"\"))",
    );
}

#[test]
fn invalid_proofs_are_rejected_before_upstream_disclosure() {
    let mut f = IdentityService::model_executor_test_fixture();
    let (s, t) = (&mut f.service, f.token.as_str());
    start(s);
    for (field, value) in [
        ("action", json!("cancel")),
        ("generation", json!("2")),
        ("operation_id", json!("cd".repeat(32))),
        ("account_id", json!("a")),
        ("applicant_public_key", json!("00".repeat(32))),
        ("signature_hex", json!("00".repeat(64))),
    ] {
        let mut altered = proof("reserve", 3, "1", "");
        altered[field] = value;
        assert!(
            matches!(post(s,t,RESERVE,altered), Err(StoreError::Rejected(code)) if code != "participant_unavailable")
        );
    }
    let mut changed = completion(3, 8, "1");
    changed["owner"] = json!(owner(7, &"ab".repeat(32)));
    for body in [
        changed,
        completion(8, 8, "1"),
        completion(91, 8, "1"),
        completion(90, 8, "1"),
    ] {
        assert!(
            matches!(post(s,t,AUTHORIZE,body),Err(StoreError::Rejected(code)) if code != "participant_unavailable")
        );
    }
}

#[test]
fn no_exclusive_source_or_policy_pin_means_no_offer_or_first_grant() {
    let mut f = IdentityService::model_executor_test_fixture();
    let (s, t) = (&mut f.service, f.token.as_str());
    let binding = observed(s, t, PATH, json!({}), json!({"status":"unknown"})).unwrap();
    assert!(binding.get("reservation_generation").is_none());
    assert_participant_reservation_err(
        vacant(s, t, RESERVE, proof("reserve", 3, "1", "")),
        "vacant(s, t, RESERVE, proof(\"reserve\", 3, \"1\", \"\"))",
    );
    start(s);
    let server = configure(s, |_| {});
    s.participant_entry.as_mut().unwrap().first_owner_generation = Some(9);
    assert!(
        matches!(post(s,t,RESERVE,proof("reserve",3,"1","")),Err(StoreError::Rejected(code)) if code == "participant_unavailable")
    );
    server.join().unwrap();
    let server = configure(s, |_| {});
    assert_participant_reservation_err(
        authorize(s, t, &owner(8, "op")),
        "authorize(s, t, &owner(8, \"op\"))",
    );
    server.join().unwrap();
    assert_participant_reservation_err(
        post(s, t, RESERVE, proof("reserve", 3, "1", "")),
        "post(s, t, RESERVE, proof(\"reserve\", 3, \"1\", \"\"))",
    );
}

#[test]
fn exclusive_mode_requires_one_dedicated_key_and_two_matching_pins() {
    let trust = || entry("http://127.0.0.1:9".into()).trust;
    let secret = |v| Zeroizing::new(hex::encode([v; 32]));
    let pin = |v| {
        sign_read_request("public", (), &secret(v))
            .unwrap()
            .subject_public_key
    };
    let exclusive = |key, public: Option<String>, generation: &str| {
        ParticipantEntry::with_issuer(
            trust(),
            None,
            Some(secret(key)),
            public,
            Some(generation.into()),
        )
    };
    let legacy =
        ParticipantEntry::with_issuer(trust(), Some(secret(91)), None, None, None).unwrap();
    assert_eq!(legacy.first_owner_generation, None);
    assert_eq!(
        exclusive(91, Some(pin(91)), "9")
            .unwrap()
            .first_owner_generation,
        Some(9)
    );
    for generation in ["", "0", "09", "+9", " 9", "18446744073709551616"] {
        assert_participant_reservation_err(
            exclusive(91, Some(pin(91)), generation),
            "exclusive(91, Some(pin(91)), generation)",
        );
    }
    assert_participant_reservation_err(exclusive(91, None, "9"), "exclusive(91, None, \"9\")");
    assert_participant_reservation_err(
        exclusive(91, Some(pin(92)), "9"),
        "exclusive(91, Some(pin(92)), \"9\")",
    );
    assert_participant_reservation_err(
        exclusive(90, Some(pin(90)), "9"),
        "exclusive(90, Some(pin(90)), \"9\")",
    );
    assert_participant_reservation_err(
        ParticipantEntry::with_issuer(trust(), None, Some(secret(91)), Some(pin(91)), None),
        "ParticipantEntry::with_issuer(trust(), None, Some(secret(91)), Some(pin(",
    );
    assert_participant_reservation_err(
        ParticipantEntry::with_issuer(
            trust(),
            Some(secret(92)),
            Some(secret(91)),
            Some(pin(91)),
            Some("9".into()),
        ),
        "ParticipantEntry::with_issuer( trust(), Some(secret(92)), Some(secret(91",
    );
}

#[test]
fn stale_or_untrusted_slot_replies_do_not_reserve_or_sign() {
    let mut f = IdentityService::model_executor_test_fixture();
    let (s, t) = (&mut f.service, f.token.as_str());
    start(s);
    for (path, body) in [
        (RESERVE, proof("reserve", 3, "1", "")),
        (AUTHORIZE, completion(3, 8, "2")),
    ] {
        for field in [
            "branch_id",
            "reorg_epoch",
            "policy_generation",
            "status",
            "service_key",
            "extra",
            "closed",
        ] {
            let server = upstream_path(
                s,
                json!({"status":"vacant"}),
                move |reply| match field {
                    "branch_id" => reply["branch_id"] = json!("fork"),
                    "reorg_epoch" => reply["reorg_epoch"] = json!("4"),
                    "policy_generation" => reply["policy_generation"] = json!("10"),
                    "status" => reply["state"]["status"] = json!("unknown"),
                    "extra" => reply["state"]["extra"] = json!(true),
                    _ => {}
                },
                field == "service_key",
                PARTICIPANT_SLOT_PATH,
                field != "closed",
            );
            s.participant_entry.as_mut().unwrap().first_owner_generation = Some(9);
            assert_participant_reservation_err(
                post(s, t, path, body.clone()),
                &format!("case {field}"),
            );
            server.join().unwrap();
        }
        if path == RESERVE {
            vacant(s, t, RESERVE, proof("reserve", 4, "1", "")).unwrap();
            vacant(s, t, RESERVE, proof("cancel", 4, "1", "")).unwrap();
            vacant(s, t, RESERVE, proof("reserve", 3, "2", "")).unwrap();
        }
    }
    vacant(s, t, RESERVE, proof("cancel", 3, "2", "")).unwrap();
}

fn assert_participant_reservation_err<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected participant reservation rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}

#[path = "participant_formal_issuer_tests.rs"]
mod formal_issuer_tests;
