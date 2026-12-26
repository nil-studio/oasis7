//! Exercise real signed loopback requests and the normal reservation journal.
//! Native World recomputation is tested at the formal dispatcher.
use super::*;
use crate::test_support::assert_non_empty_debug_err;
use formal_issuer::*;
use oasis7_client_api::world_service::FormalReadAnchorRefV1;

fn publication(position: u64) -> PublicationV1 {
    PublicationV1 {
        anchor: FormalReadAnchorRefV1 {
            position,
            record_id: "ab".repeat(32),
            active_authority_id: "cd".repeat(32),
        },
        checkpoint_digest: "bc".repeat(32),
        authority_context: "dd".repeat(32),
    }
}

fn verifier_config(endpoint: &str, key: u8) -> String {
    json!({"endpoint":endpoint, "service_public_key":owner(key,"key").subject_public_key,
        "checkpoint_digest":"01".repeat(32)})
    .to_string()
}

fn signed<Q: Serialize, T: Serialize>(path: &str, request: &Q, body: T, key: u8) -> Value {
    serde_json::to_value(
        sign_service_response(
            path,
            request_digest(path, request).unwrap(),
            body,
            &hex::encode([key; 32]),
        )
        .unwrap(),
    )
    .unwrap()
}

#[derive(Copy, Clone, PartialEq)]
enum Case {
    Lookup,
    LookupDrift,
    Create,
    CreateDrift,
    CreateWrongReceipt,
    CreateWrongOwner,
    Delegate,
    Bind,
    Grant,
    Prepare,
    Publish,
    WrongGoal,
    StaleGoal,
    Discovery,
    Transferred,
    Vacant,
    Bound,
    IndustryLarge,
    IndustryOversized,
    ControlOversized,
    WrongVerifier,
    Drift,
    Old,
    Revoke,
    Concurrent,
}

fn serve(
    service: &mut IdentityService,
    case: Case,
    previous: Option<u64>,
) -> thread::JoinHandle<()> {
    let primary = TcpListener::bind("127.0.0.1:0").unwrap();
    let verifier = TcpListener::bind("127.0.0.1:0").unwrap();
    primary.set_nonblocking(true).unwrap();
    verifier.set_nonblocking(true).unwrap();
    let mut e = entry(format!("http://{}", primary.local_addr().unwrap()));
    e.first_owner_generation = Some(9);
    e.configure_verifier(&verifier_config(
        &format!("http://{}", verifier.local_addr().unwrap()),
        92,
    ))
    .unwrap();
    let world = e.trust.world.clone();
    service.participant_entry = Some(e);
    let cfg = &service.config;
    let (path, ns, rp) = (
        cfg.sqlite_path.clone(),
        cfg.namespace.clone(),
        cfg.rp.clone(),
    );
    thread::spawn(move || {
        let current = publication(if case == Case::Old { 1 } else { 2 });
        exchange(&verifier, PIN_PATH, |value| {
            let request: SignedReadRequest<PinRequestV1> = serde_json::from_value(value).unwrap();
            PinRequestV1::verify(&request, &world, &"01".repeat(32)).unwrap();
            assert_eq!(request.request.previous, previous.map(publication));
            signed(PIN_PATH, &request, &current, 92)
        });
        if case == Case::Old {
            return;
        }
        for policy in [true, false] {
            exchange(&primary, SEAL_PATH, |value| {
                let q: OriginalV1 = serde_json::from_value(value).unwrap();
                q.verify(&world, &"01".repeat(32)).unwrap();
                let observation = match &q.request.query {
                    FormalParticipantQueryV1::Policy(_) if policy => {
                        let enabled = case != Case::Bound;
                        FormalParticipantObservationV1::Policy(json!({
                            "authority_source":"governed","available":enabled,"world_id":"world","genesis_digest":"genesis",
                            "branch_id":"main","reorg_epoch":"3","logical_tick":"20",
                            "policy":{"api_rev":1,"enabled":enabled,"registry_complete":true,
                            "identity_namespace":owner(8,"op").request.identity_namespace,
                            "issuer_public_key":q.request.read.subject_public_key,"world_id":"world",
                            "genesis_digest":"genesis","generation":9,"max_grant_ticks":30,"max_participants":100}
                        }))
                    }
                    FormalParticipantQueryV1::Slot(req) if !policy => {
                        let state = if case == Case::Bound {
                            ParticipantSlotStateV1::Bound {
                                agent_id: "agent-1".into(),
                                owner_key_digest: participant_owner_key_digest(
                                    &owner(8, "op").subject_public_key,
                                )
                                .unwrap(),
                                owner_generation: DecimalU64(1),
                                control_generation: DecimalU64(0),
                            }
                        } else {
                            ParticipantSlotStateV1::Vacant
                        };
                        FormalParticipantObservationV1::Slot(
                            ParticipantSlotResponseV1::from_pin(req, DecimalU64(20), state)
                                .unwrap(),
                        )
                    }
                    FormalParticipantQueryV1::Binding(req)
                        if !policy && case == Case::Transferred =>
                    {
                        let r = &req.request;
                        let account_key = request_digest(
                            "participant-account-world",
                            &(
                                &r.identity_namespace.service_id,
                                &r.identity_namespace.environment_id,
                                &r.account_id,
                                &r.expected_world.world_id,
                                &r.expected_world.genesis_digest,
                            ),
                        )
                        .unwrap();
                        let state = ParticipantBindingStateV1::Bound {
                            agent_id: "same-agent".into(),
                            owner_key_digest: participant_owner_key_digest(
                                &owner(8, "op").subject_public_key,
                            )
                            .unwrap(),
                            owner_generation: DecimalU64(1),
                            control_generation: DecimalU64(2),
                        };
                        let grant = ParticipantControlReadV1 {
                            account_key,
                            binding_digest: format!("blake3:{}", "12".repeat(32)),
                            policy_digest: format!("blake3:{}", "13".repeat(32)),
                            generation: DecimalU64(2),
                            offer: None,
                            current: Some(ProductionDeviceV1 {
                                device_fingerprint: "ab".repeat(32),
                                grant_id: "grant".into(),
                                task_id: "smelt".into(),
                                remaining_batches: DecimalU64(1),
                                valid_until_tick: DecimalU64(24),
                            }),
                        };
                        FormalParticipantObservationV1::Binding(
                            ParticipantBindingResponseV1::from_pin_with_control(
                                req,
                                DecimalU64(20),
                                state,
                                Some(grant),
                            )
                            .unwrap(),
                        )
                    }
                    FormalParticipantQueryV1::Binding(req) if !policy => {
                        FormalParticipantObservationV1::Binding(
                            ParticipantBindingResponseV1::from_pin(
                                req,
                                DecimalU64(20),
                                ParticipantBindingStateV1::Unknown,
                            )
                            .unwrap(),
                        )
                    }
                    _ => panic!("unexpected formal query"),
                };
                signed(
                    SEAL_PATH,
                    &q,
                    SealV1 {
                        observation,
                        response_signature: "ac".repeat(64),
                    },
                    90,
                )
            });
            exchange(&verifier, QUALIFY_PATH, |value| {
                let q: QualificationV1 = serde_json::from_value(value).unwrap();
                verify_reply(
                    SEAL_PATH,
                    &q.original,
                    &q.seal,
                    &q.original.challenge.request.primary,
                )
                .unwrap();
                let mut reply = current.clone();
                if !policy {
                    if case == Case::Drift {
                        reply.authority_context = "ee".repeat(32);
                    }
                    if matches!(case, Case::Revoke | Case::Concurrent) {
                        let mut db = IdentityStore::open(&path, ns.clone(), rp.clone()).unwrap();
                        db.transaction(|tx| {
                            if case == Case::Concurrent {
                                let key = format!(
                                    "participant-formal:{}",
                                    request_digest("oasis7.participant-formal-world.v1", &world)
                                        .unwrap()
                                );
                                tx.create(
                                    &key,
                                    "participant_formal_publication",
                                    None,
                                    None,
                                    &publication(3),
                                )
                            } else {
                                let mut a = tx.get::<AccountRecord>("account:a")?.unwrap();
                                a.value.security_epoch += 1;
                                tx.replace(
                                    "account:a",
                                    a.row_version,
                                    "account",
                                    Some("a"),
                                    None,
                                    &a.value,
                                )
                            }
                        })
                        .unwrap();
                    }
                }
                let key = if case == Case::WrongVerifier && !policy {
                    90
                } else {
                    92
                };
                signed(QUALIFY_PATH, &q, reply, key)
            });
            if case == Case::Discovery {
                return;
            }
        }
    })
}

#[test]
fn qualified_handover_preserves_the_owner_and_returns_only_the_current_device() {
    let mut f = IdentityService::model_executor_test_fixture();
    let (s, t) = (&mut f.service, f.token.as_str());
    start(s);
    let task = serve(s, Case::Transferred, None);
    let value = read_binding(s, t).unwrap();
    task.join().unwrap();
    assert_eq!(value["state"]["agent_id"], "same-agent");
    assert_eq!(value["state"]["owner_generation"], "1");
    assert_eq!(value["state"]["control_generation"], "2");
    assert_eq!(value["next_action"], "verify_control_device");
    assert_eq!(value["can_create_owner"], false);
    assert!(value.get("reservation_generation").is_none());
    let c = &value["participant_control"];
    assert_eq!(c["generation"], "2");
    assert_eq!(c["logical_tick"], "20");
    assert_eq!(c["proof_until_tick"], "36");
    assert_eq!(c["current"]["remaining_batches"], "1");
    assert_eq!(c["current"]["device_fingerprint"], "ab".repeat(32));
    assert!(c["offer"].is_null());
    assert!(!value.to_string().contains("signature_hex"));
}

#[test]
fn verified_reservation_and_grant_persist_the_same_world_floor() {
    let mut f = IdentityService::model_executor_test_fixture();
    let (s, t) = (&mut f.service, f.token.as_str());
    start(s);
    let task = serve(s, Case::Vacant, None);
    assert_eq!(read_binding(s, t).unwrap()["reservation_generation"], "1");
    task.join().unwrap();
    let task = serve(s, Case::Vacant, Some(2));
    assert_eq!(
        post(s, t, RESERVE, proof("reserve", 3, "1", "")).unwrap()["status"],
        "reserved"
    );
    task.join().unwrap();
    let cfg = &s.config;
    s.store = IdentityStore::open(&cfg.sqlite_path, cfg.namespace.clone(), cfg.rp.clone()).unwrap();
    let task = serve(s, Case::Old, Some(2));
    assert!(
        matches!(post(s,t,AUTHORIZE,completion(3,8,"1")),Err(StoreError::Rejected(code)) if code=="participant_unavailable")
    );
    task.join().unwrap();
    let task = serve(s, Case::Vacant, Some(2));
    assert_eq!(
        post(s, t, AUTHORIZE, completion(3, 8, "1")).unwrap()["phase"],
        "participant_authorized"
    );
    task.join().unwrap();
    s.participant_entry = Some(entry("http://127.0.0.1:9".into()));
    assert!(
        matches!(read_binding(s,t),Err(StoreError::Rejected(code)) if code=="participant_unavailable")
    );
}

#[test]
fn changed_verifier_head_concurrent_cursor_or_session_abort_the_reservation() {
    for case in [
        Case::WrongVerifier,
        Case::Drift,
        Case::Concurrent,
        Case::Revoke,
    ] {
        let mut f = IdentityService::model_executor_test_fixture();
        let (s, t) = (&mut f.service, f.token.as_str());
        start(s);
        let task = serve(s, case, None);
        let expected = if case == Case::Revoke {
            "session_expired"
        } else {
            "participant_unavailable"
        };
        assert!(
            matches!(post(s,t,RESERVE,proof("reserve",3,"1","")),Err(StoreError::Rejected(code)) if code==expected)
        );
        task.join().unwrap();
        let namespace = owner(8, "op").request.identity_namespace;
        let world = &s.participant_entry.as_ref().unwrap().trust.world;
        assert!(
            s.store
                .transaction(|tx| registration_journal::pending_operation(
                    tx, &namespace, "a", world
                ))
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn formal_closed_registry_recovers_only_the_current_owner() {
    let mut f = IdentityService::model_executor_test_fixture();
    let (s, t) = (&mut f.service, f.token.as_str());
    let task = serve(s, Case::Bound, None);
    assert!(
        matches!(post(s,t,AUTHORIZE,json!(owner(7,"op"))),Err(StoreError::Rejected(code)) if code=="participant_context_mismatch")
    );
    task.join().unwrap();
    let task = serve(s, Case::Bound, None);
    assert_eq!(
        post(s, t, AUTHORIZE, json!(owner(8, "op"))).unwrap()["phase"],
        "participant_authorized"
    );
    task.join().unwrap();
}

#[test]
fn formal_verifier_is_explicit_separate_and_never_serves_a_legacy_original() {
    let mut e = entry("http://127.0.0.1:9".into());
    let other = "http://127.0.0.1:10";
    let valid = verifier_config(other, 92);
    assert_participant_reservation_err(e.configure_verifier(&valid), "legacy key");
    e.first_owner_generation = Some(9);
    for config in [
        verifier_config(other, 90),
        verifier_config(other, 91),
        verifier_config(&e.trust.endpoint, 92),
        verifier_config("https://example.org", 92),
        "{}".into(),
        valid.replace(&"01".repeat(32), "bad"),
    ] {
        assert_participant_reservation_err(e.configure_verifier(&config), "invalid verifier pin");
    }
    e.configure_verifier(&valid).unwrap();
    assert!(
        matches!(e.policy_original("ab".repeat(32)),Err(StoreError::Rejected(code)) if code=="participant_unavailable")
    );
}

#[test]
fn removing_verifier_cannot_restore_legacy_policy_original_even_during_a_read() {
    let mut f = IdentityService::model_executor_test_fixture();
    let (s, t) = (&mut f.service, f.token.as_str());
    let path = "/participant/policy-original";
    let body = json!({"observation_nonce":"ba".repeat(32)});
    let legacy = TcpListener::bind("127.0.0.1:0").unwrap();
    legacy.set_nonblocking(true).unwrap();
    let e = entry(format!("http://{}", legacy.local_addr().unwrap()));
    let key = format!(
        "participant-formal:{}",
        request_digest("oasis7.participant-formal-world.v1", &e.trust.world).unwrap()
    );
    s.participant_entry = Some(e);
    let cfg = &s.config;
    let (db_path, ns, rp) = (
        cfg.sqlite_path.clone(),
        cfg.namespace.clone(),
        cfg.rp.clone(),
    );
    let task = thread::spawn(move || {
        for persist in [false, true] {
            exchange(&legacy, PARTICIPANT_POLICY_PATH, |value| {
                let request: SignedReadRequest<ParticipantPolicyRequestV1> =
                    serde_json::from_value(value).unwrap();
                if persist {
                    let mut db = IdentityStore::open(&db_path, ns.clone(), rp.clone()).unwrap();
                    db.transaction(|tx| {
                        tx.create(
                            &key,
                            "participant_formal_publication",
                            None,
                            None,
                            &publication(2),
                        )
                    })
                    .unwrap();
                }
                signed(
                    PARTICIPANT_POLICY_PATH,
                    &request,
                    json!({"available":true}),
                    90,
                )
            });
        }
        legacy
    });
    assert!(post(s, t, path, body.clone()).is_ok());
    assert!(
        matches!(post(s,t,path,body.clone()),Err(StoreError::Rejected(code)) if code=="participant_unavailable")
    );
    let listener = task.join().unwrap();
    assert!(
        matches!(post(s,t,path,body),Err(StoreError::Rejected(code)) if code=="participant_unavailable")
    );
    assert!(matches!(listener.accept(), Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));
}

#[test]
fn only_matching_qualified_registration_results_are_released() {
    use oasis7_client_api::world_service::{
        FormalReadProfileV1, IntentOutcome, IntentResponse, LookupIntentRequest,
        ReadWorldViewRequest, VIEW_PATH, WorldServiceErrorKind,
    };
    const LOOKUP: &str = "/participant/lookup";
    for mismatch in [false, true] {
        let mut f = IdentityService::model_executor_test_fixture();
        let (s, t) = (&mut f.service, f.token.as_str());
        let task = serve(s, Case::Bound, None);
        let subject = owner(8, "op");
        let issued = post(s, t, AUTHORIZE, json!(subject)).unwrap();
        task.join().unwrap();
        let pin = publication(2);
        assert_eq!(issued["participant_formal_anchor"], json!(pin.anchor));
        let primary = TcpListener::bind("127.0.0.1:0").unwrap();
        let verifier = TcpListener::bind("127.0.0.1:0").unwrap();
        primary.set_nonblocking(true).unwrap();
        verifier.set_nonblocking(true).unwrap();
        let mut e = entry(format!("http://{}", primary.local_addr().unwrap()));
        e.first_owner_generation = Some(9);
        e.configure_verifier(&verifier_config(
            &format!("http://{}", verifier.local_addr().unwrap()),
            92,
        ))
        .unwrap();
        let world = e.trust.world.clone();
        s.participant_entry = Some(e);
        let original = WorldServicePayloadV1::GameParticipantRegister {
            owner: subject,
            admission: serde_json::from_value(issued["admission"].clone()).unwrap(),
        };
        let correlation = oasis7_client_api::world_service_correlation::derive_correlation(
            world.clone(),
            &original,
        )
        .unwrap();
        let read = sign_read_request(
            VIEW_PATH,
            ReadWorldViewRequest {
                observation_nonce: Some("12".repeat(32)),
                formal_anchor: Some(pin.anchor.clone()),
                contract_version: 1,
                world,
                scope_id: "agent:agent-1".into(),
                min_commit: None,
                fixed_commit: None,
                deadline_unix_ms: None,
            },
            &hex::encode([8; 32]),
        )
        .unwrap();
        let q = RegistrationLookupV1 {
            schema_version: 1,
            publication: pin,
            read,
            lookup: AuthenticatedLookup {
                request: LookupIntentRequest {
                    contract_version: 1,
                    key: correlation.key.clone(),
                },
                original,
            },
        };
        let mut stale = q.clone();
        stale.publication.authority_context = "77".repeat(32);
        assert!(
            matches!(post(s,t,LOOKUP,json!(stale)), Err(StoreError::Rejected(code)) if code=="participant_unavailable")
        );
        let mut changed = q.clone();
        changed.read.request.scope_id = "agent:other".into();
        assert!(
            matches!(post(s,t,LOOKUP,json!(changed)), Err(StoreError::Rejected(code)) if code=="invalid_request")
        );
        assert!(
            matches!(post(s,t,LOOKUP,json!(q.lookup)), Err(StoreError::Rejected(code)) if code=="invalid_request")
        );
        let task = thread::spawn(move || {
            for (socket, key) in [(&primary, 90), (&verifier, 92)] {
                exchange(socket, REGISTRATION_LOOKUP_PATH, |wire| {
                    let request: RegistrationLookupV1 = serde_json::from_value(wire).unwrap();
                    let reason = if key == 92 && mismatch {
                        WorldServiceErrorKind::Conflict
                    } else {
                        WorldServiceErrorKind::Unauthorized
                    };
                    let result = IntentResponse::<Value> {
                        contract_version: 1,
                        correlation: correlation.clone(),
                        gameplay_submit_tick: None,
                        terminal_recovery_authority: None,
                        formal_profile: Some(FormalReadProfileV1::controlled()),
                        execution_evidence_scope: None,
                        outcome: IntentOutcome::Rejected {
                            reason,
                            rejection_code: None,
                        },
                    };
                    signed(REGISTRATION_LOOKUP_PATH, &request, result, key)
                });
            }
        });
        let result = post(s, t, LOOKUP, json!(q));
        task.join().unwrap();
        if mismatch {
            assert!(
                matches!(result, Err(StoreError::Rejected(code)) if code=="participant_unavailable")
            );
        } else {
            assert_eq!(
                result.unwrap()["world_response"]["payload"]["outcome"]["status"],
                "rejected"
            );
        }
    }
}

#[test]
fn owner_read_requires_the_exact_committed_publication_and_configured_verifier() {
    let mut f = IdentityService::model_executor_test_fixture();
    let (s, t) = (&mut f.service, f.token.as_str());
    let task = serve(s, Case::Bound, None);
    let result = post(s, t, AUTHORIZE, json!(owner(8, "op"))).unwrap();
    task.join().unwrap();
    let anchor = publication(2).anchor;
    assert_eq!(result["participant_formal_anchor"], json!(anchor));
    let configured = s.participant_entry.as_ref().unwrap();
    let mut wrong_record = anchor.clone();
    wrong_record.record_id = "fc".repeat(32);
    let mut wrong_authority = anchor.clone();
    wrong_authority.active_authority_id = "af".repeat(32);
    for stale in [
        publication(1).anchor,
        publication(3).anchor,
        wrong_record,
        wrong_authority,
    ] {
        assert_non_empty_debug_err(
            &s.store
                .transaction(|tx| configured.current_owner_anchor(tx, &stale)),
            "s.store .transaction(|tx| configured.current_owner_anchor(tx, &stale))",
        );
    }
    s.store
        .transaction(|tx| configured.current_owner_anchor(tx, &anchor))
        .unwrap();
    let legacy = entry("http://127.0.0.1:9".into());
    assert_non_empty_debug_err(
        &s.store
            .transaction(|tx| legacy.current_owner_anchor(tx, &anchor)),
        "s.store .transaction(|tx| legacy.current_owner_anchor(tx, &anchor))",
    );
    assert_non_empty_debug_err(
        &s.store.transaction(|tx| legacy.require_legacy_policy(tx)),
        "s.store .transaction(|tx| legacy.require_legacy_policy(tx))",
    );
}

#[test]
fn owner_view_checks_both_signers_and_rechecks_session_and_cursor_before_release() {
    check_owner_operations([
        Case::Bound,
        Case::IndustryLarge,
        Case::IndustryOversized,
        Case::ControlOversized,
        Case::Drift,
        Case::WrongVerifier,
        Case::Revoke,
        Case::Concurrent,
        Case::Lookup,
        Case::LookupDrift,
        Case::Create,
        Case::CreateDrift,
        Case::CreateWrongReceipt,
        Case::CreateWrongOwner,
        Case::Prepare,
        Case::Publish,
        Case::WrongGoal,
        Case::StaleGoal,
    ]);
}

#[path = "participant_formal_issuer_owner_lookup_tests.rs"]
mod owner_lookup_tests;
use owner_lookup_tests::check_owner_operations;

#[path = "participant_formal_owner_tests.rs"]
mod owner_operations;
use owner_operations::{
    check_executor_setup, check_setup_signatures, executor_submit, executor_task, goal_proof,
    goal_receipt, goal_submit, signed_task,
};
