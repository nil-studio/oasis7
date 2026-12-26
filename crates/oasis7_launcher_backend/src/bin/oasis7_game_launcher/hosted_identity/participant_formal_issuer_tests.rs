//! Exercise real signed loopback requests and the normal reservation journal.
//! Native World recomputation is tested at the formal dispatcher.
use super::*;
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
        assert_formal_issuer_err(
            &s.store
                .transaction(|tx| configured.current_owner_anchor(tx, &stale)),
            "s.store .transaction(|tx| configured.current_owner_anchor(tx, &stale))",
        );
    }
    s.store
        .transaction(|tx| configured.current_owner_anchor(tx, &anchor))
        .unwrap();
    let legacy = entry("http://127.0.0.1:9".into());
    assert_formal_issuer_err(
        &s.store
            .transaction(|tx| legacy.current_owner_anchor(tx, &anchor)),
        "s.store .transaction(|tx| legacy.current_owner_anchor(tx, &anchor))",
    );
    assert_formal_issuer_err(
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

fn check_owner_operations(cases: impl IntoIterator<Item = Case>) {
    use oasis7_client_api::world_service::{ReadWorldViewRequest, VIEW_JSON_PATH};
    const OWNER: &str = "/participant/owner-view";
    for case in cases {
        let create = matches!(
            case,
            Case::Create | Case::CreateDrift | Case::CreateWrongReceipt | Case::CreateWrongOwner
        );
        let goal = matches!(
            case,
            Case::Prepare | Case::Publish | Case::WrongGoal | Case::StaleGoal
        );
        let setup = matches!(case, Case::Delegate | Case::Bind | Case::Grant);
        let lookup = matches!(case, Case::Lookup | Case::LookupDrift);
        let industry = matches!(case, Case::IndustryLarge | Case::IndustryOversized);
        let mut f = IdentityService::model_executor_test_fixture();
        let (s, t) = (&mut f.service, f.token.as_str());
        let subject = owner(8, "op");
        let task = serve(s, Case::Bound, None);
        s.participant_entry.as_mut().unwrap().owner_control_enabled =
            lookup || create || goal || setup || industry;
        let issued = post(s, t, AUTHORIZE, json!(subject)).unwrap();
        if lookup {
            assert_eq!(issued["owner_lookup_publication"], json!(publication(2)));
        }
        task.join().unwrap();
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
        e.owner_control_enabled = lookup || create || goal || setup || industry;
        e.formal_goal_enabled = goal;
        e.executor_control_enabled = setup;
        s.participant_entry = Some(e);
        let read = sign_read_request(
            VIEW_JSON_PATH,
            ReadWorldViewRequest {
                observation_nonce: Some("12".repeat(32)),
                formal_anchor: Some(
                    serde_json::from_value(issued["participant_formal_anchor"].clone()).unwrap(),
                ),
                contract_version: 1,
                world: world.clone(),
                scope_id: "agent:agent-1".into(),
                min_commit: None,
                fixed_commit: None,
                deadline_unix_ms: None,
            },
            &hex::encode([8; 32]),
        )
        .unwrap();
        let request = ParticipantOwnerViewRequestV1 {
            owner: subject,
            admission: serde_json::from_value(issued["admission"].clone()).unwrap(),
            read,
            response_profile: Some(if industry {
                ParticipantOwnerViewProfileV1::OwnerIndustryV1
            } else {
                ParticipantOwnerViewProfileV1::OwnerControlV1
            }),
        };
        let cfg = &s.config;
        let (path, ns, rp) = (
            cfg.sqlite_path.clone(),
            cfg.namespace.clone(),
            cfg.rp.clone(),
        );
        let expected = request.clone();
        let task = thread::spawn(move || {
            for (socket, key) in [(&primary, 90), (&verifier, 92)] {
                if key == 92 && matches!(case, Case::IndustryOversized | Case::ControlOversized) {
                    break;
                }
                exchange(socket, PARTICIPANT_OWNER_VIEW_PATH, |wire| {
                    let q: ParticipantOwnerViewRequestV1 = serde_json::from_value(wire).unwrap();
                    assert_eq!(q, expected);
                    verify_read_request(VIEW_JSON_PATH, &q.read).unwrap();
                    let anchor = publication(2).anchor;
                    let task = (goal || setup).then(|| json!({
                        "schema_revision":1,"task_id":"task","world_id":"world","genesis_digest":"genesis",
                        "branch_id":"main","reorg_epoch":"3","agent_id":"agent-1","owner_binding":"a",
                        "owner_generation":"1","owner_public_key":q.owner.subject_public_key,
                        "task_revision":"1","task_status":"suspended","latest_goal_revision":"0",
                        "active_goal_revision":"0","executor_epoch":"0","executor_id":null,"created_operation_id":"task"
                    }));
                    let task = if setup {
                        Some(json!(executor_task(case)))
                    } else {
                        task
                    };
                    let current_intent_id = (case == Case::ControlOversized)
                        .then(|| format!("intent-{}", "x".repeat(70_000)));
                    let mut view: ParticipantOwnerControlViewV1 = serde_json::from_value(json!({
                        "canonical_agent_owner":{"agent_id":"agent-1","player_id":"a",
                            "public_key":q.owner.subject_public_key,"world_id":"world","reorg_epoch":3,
                            "canonical_authority":{"branch_id":"main","agent_identity_generation":1},
                            "current_intent_id":current_intent_id},"game_task_control":task
                    })).unwrap();
                    if industry {
                        let pad = if case == Case::IndustryOversized {
                            270_000
                        } else {
                            70_000
                        };
                        view.native_delegation_source_id = Some(format!("src-{}", "x".repeat(pad)));
                        view.native_delegation_authorizations = Some(Vec::new());
                        view.ordinary_starter =
                            Some(oasis7_agent_api::world_action::OrdinaryStarterStatusV1 {
                                owner_binding: Some("a".into()),
                                owner_generation: Some(1),
                                ..Default::default()
                            });
                    }
                    let mut response: ParticipantOwnerControlResponseV1 = serde_json::from_value(json!({
                        "schema_revision":1,"world":world,"logical_tick":20,"view":view,
                        "version":{"visibility_scope":q.read.request.scope_id,
                            "projection_revision":request_digest("projection",&view).unwrap(),
                            "commit":{"world":world,"position":anchor.position,"execution_block_hash":anchor.record_id,
                                "state_root_ref":"root","binding":{"provider_world_id":"world","branch_id":"main",
                                "finality_ref":"final","reorg_generation":3,"governing_manifest_ref":"manifest",
                                "authority_generation":1,"permission_generation":1}}}
                    })).unwrap();
                    if key == 92 && matches!(case, Case::Drift | Case::CreateDrift) {
                        response.logical_tick += 1;
                    }
                    response.validate_formal(&q, &anchor).unwrap();
                    if setup && key == 90 {
                        check_setup_signatures(case, &q, &response);
                    }
                    // Change durable state after both requests were accepted,
                    // while the identity service is waiting on its second reply.
                    if key == 92 && matches!(case, Case::Revoke | Case::Concurrent) {
                        let mut db = IdentityStore::open(&path, ns.clone(), rp.clone()).unwrap();
                        db.transaction(|tx| {
                            if case == Case::Concurrent {
                                let slot = format!(
                                    "participant-formal:{}",
                                    request_digest("oasis7.participant-formal-world.v1", &world)
                                        .unwrap()
                                );
                                let prior = tx.get::<PublicationV1>(&slot)?.unwrap();
                                tx.replace(
                                    &slot,
                                    prior.row_version,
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
                    let signer = if key == 92 && case == Case::WrongVerifier {
                        90
                    } else {
                        key
                    };
                    signed(PARTICIPANT_OWNER_VIEW_PATH, &q, response, signer)
                });
            }
            if matches!(case, Case::Prepare | Case::WrongGoal) {
                exchange(&primary, "/v1/world/formal-owner-goal-prepare", |wire| {
                    assert_eq!(wire["access"], json!(expected));
                    let proof = goal_proof("private order");
                    assert_eq!(wire["prepare"], json!(proof));
                    let receipt = goal_receipt(if case == Case::WrongGoal {
                        "different"
                    } else {
                        "private order"
                    });
                    signed("/v1/world/private-goal/prepare", &proof, receipt, 90)
                });
            }
            if matches!(
                case,
                Case::Create
                    | Case::CreateWrongReceipt
                    | Case::Publish
                    | Case::Delegate
                    | Case::Bind
                    | Case::Grant
            ) {
                use oasis7_client_api::world_service::{
                    AdmissionDurability, FormalReadProfileV1, IntentOutcome, IntentResponse,
                };
                exchange(&primary, "/v1/world/formal-owner-submit", |wire| {
                    assert_eq!(wire["access"], json!(expected));
                    let q: SubmitIntentRequest<WorldServicePayloadV1> =
                        serde_json::from_value(wire["submit"].clone()).unwrap();
                    if setup {
                        assert_eq!(q, executor_submit(case).1);
                    } else if case == Case::Publish {
                        assert_eq!(q, goal_submit(&expected, 1));
                        assert!(!wire.to_string().contains("private order"));
                        assert!(wire["prepare"].is_null());
                    } else {
                        assert_eq!(q, signed_task(&expected, "a"));
                    }
                    let received = IntentResponse::<Value> {
                        gameplay_submit_tick: None,
                        terminal_recovery_authority: None,
                        execution_evidence_scope: None,
                        formal_profile: Some(FormalReadProfileV1::controlled()),
                        contract_version: 1,
                        correlation: q.correlation.clone(),
                        outcome: IntentOutcome::Received {
                            durability: if setup || matches!(case, Case::Create | Case::Publish) {
                                AdmissionDurability::Volatile
                            } else {
                                AdmissionDurability::Durable
                            },
                        },
                    };
                    signed(SUBMIT_PATH, &q, received, 90)
                });
            }
            if lookup {
                serve_owner_lookup(&primary, &verifier, case == Case::LookupDrift);
            }
        });
        if setup {
            check_executor_setup(s, t, &request, case);
            task.join().unwrap();
            continue;
        }
        if goal {
            let op = match case {
                Case::Prepare | Case::WrongGoal => {
                    json!({"kind":"formal_goal_prepare","request":goal_proof("private order")})
                }
                _ => {
                    json!({"kind":"formal_goal_publish","request":goal_submit(&request,if case == Case::StaleGoal {2} else {1})})
                }
            };
            let body = json!({"access":request,"operation":op});
            s.participant_entry.as_mut().unwrap().formal_goal_enabled = false;
            assert!(
                matches!(s.entry_owner_route("POST","/entry-owner/control",Some(t),&body,now_ms()).unwrap(),
                Err(StoreError::Rejected(code)) if code=="owner_control_operation_not_allowed")
            );
            s.participant_entry.as_mut().unwrap().formal_goal_enabled = true;
            let result = s
                .entry_owner_route("POST", "/entry-owner/control", Some(t), &body, now_ms())
                .unwrap();
            task.join().unwrap();
            match case {
                Case::WrongGoal => assert!(matches!(result, Err(StoreError::OutcomeUnknown))),
                Case::StaleGoal => assert!(
                    matches!(result, Err(StoreError::Rejected(code)) if code=="owner_control_context_mismatch")
                ),
                _ => assert_eq!(result.unwrap()["ok"], true),
            }
            continue;
        }
        if create {
            check_task_create(s, t, &request, case);
            task.join().unwrap();
            continue;
        }
        if lookup {
            check_owner_lookup(s, t, &request, case == Case::LookupDrift);
            task.join().unwrap();
            continue;
        }
        let result = post(s, t, OWNER, json!(request));
        task.join().unwrap();
        match case {
            Case::Bound | Case::IndustryLarge => {
                let primary: SignedServiceResponse<ParticipantOwnerControlResponseV1> =
                    serde_json::from_value(result.unwrap()["world_response"].clone()).unwrap();
                verify_reply(
                    PARTICIPANT_OWNER_VIEW_PATH,
                    &request,
                    &primary,
                    &owner(90, "primary").subject_public_key,
                )
                .unwrap();
                primary
                    .payload
                    .validate_formal(&request, &publication(2).anchor)
                    .unwrap();
            }
            Case::Revoke => {
                assert!(matches!(result,Err(StoreError::Rejected(code)) if code=="session_expired"))
            }
            _ => assert!(
                matches!(result,Err(StoreError::Rejected(code)) if code=="participant_unavailable")
            ),
        }
    }
}

#[test]
fn formal_role_does_not_enable_ordinary_control_or_reopen_after_verifier_removal() {
    let mut f = IdentityService::model_executor_test_fixture();
    let s = &mut f.service;
    let ordinary = entry("http://127.0.0.1:9".into());
    let mut read = oasis7_client_api::world_service::ReadWorldViewRequest {
        observation_nonce: Some("12".repeat(32)),
        formal_anchor: Some(publication(2).anchor),
        contract_version: 1,
        world: ordinary.trust.world.clone(),
        scope_id: "agent:agent-1".into(),
        min_commit: None,
        fixed_commit: None,
        deadline_unix_ms: None,
    };
    assert_formal_issuer_err(
        &s.store
            .transaction(|tx| ordinary.require_ordinary_control(tx, &read)),
        "s.store .transaction(|tx| ordinary.require_ordinary_control(tx, &read))",
    );
    read.formal_anchor = None;
    s.store
        .transaction(|tx| ordinary.require_ordinary_control(tx, &read))
        .unwrap();
    let task = serve(s, Case::Discovery, None);
    let e = s.participant_entry.as_mut().unwrap();
    e.owner_control_enabled = true;
    e.executor_control_enabled = true;
    assert_formal_issuer_err(
        &s.store
            .transaction(|tx| e.require_ordinary_control(tx, &read)),
        "s.store .transaction(|tx| e.require_ordinary_control(tx, &read))",
    );
    let discovery = s.entry_discovery("test", now_ms()).unwrap();
    task.join().unwrap();
    let phases = &discovery["phase_capabilities"];
    assert_eq!(phases["formal_owner_view"], true);
    assert_eq!(phases["formal_owner_lookup"], true);
    assert_eq!(phases["formal_task_create"], true);
    assert_eq!(phases["formal_goal_publish"], false);
    assert_eq!(phases["formal_owner_industry"], true);
    assert_eq!(phases["formal_delegation"], false);
    assert_eq!(phases["formal_executor_bind"], false);
    assert_eq!(phases["formal_native_delegation"], false);
    assert_eq!(phases["formal_context_prepare"], false);
    assert_eq!(phases["formal_first_factory"], false);
    assert_eq!(phases["formal_context_lookup"], false);
    assert_eq!(phases["complete_cold_entry"], false);
    assert_eq!(phases["owner_control"], false);
    assert_eq!(phases["executor_control"], false);
    // If a different process has just committed the first publication, the
    // old process must fail its second check before dispatching an action.
    assert_formal_issuer_err(
        &s.store
            .transaction(|tx| ordinary.require_ordinary_control(tx, &read)),
        "s.store .transaction(|tx| ordinary.require_ordinary_control(tx, &read))",
    );
}

fn serve_owner_lookup(primary: &TcpListener, verifier: &TcpListener, drift: bool) {
    use oasis7_client_api::world_service::{
        FormalReadProfileV1, IntentOutcome, IntentResponse, WorldServiceErrorKind,
    };
    for (socket, key) in [(primary, 90), (verifier, 92)] {
        exchange(socket, OWNER_LOOKUP_PATH, |wire| {
            let q: OwnerLookupV1 = serde_json::from_value(wire).unwrap();
            let correlation = q.verify(&q.read.request.world).unwrap();
            let result = IntentResponse::<Value> {
                contract_version: 1,
                correlation,
                gameplay_submit_tick: None,
                terminal_recovery_authority: None,
                formal_profile: Some(FormalReadProfileV1::controlled()),
                execution_evidence_scope: None,
                outcome: IntentOutcome::Rejected {
                    reason: if key == 92 && drift {
                        WorldServiceErrorKind::Conflict
                    } else {
                        WorldServiceErrorKind::Unauthorized
                    },
                    rejection_code: None,
                },
            };
            signed(OWNER_LOOKUP_PATH, &q, result, key)
        });
    }
}

fn check_task_create(
    s: &mut IdentityService,
    t: &str,
    access: &ParticipantOwnerViewRequestV1,
    case: Case,
) {
    let mut send = |q: &SubmitIntentRequest<WorldServicePayloadV1>| {
        s.entry_owner_route(
            "POST",
            "/entry-owner/control",
            Some(t),
            &json!({"access":access,"operation":{"kind":"formal_task_create","request":q}}),
            now_ms(),
        )
        .unwrap()
    };
    let q = signed_task(
        access,
        if case == Case::CreateWrongOwner {
            "b"
        } else {
            "a"
        },
    );
    let mut invalid = q.clone();
    invalid.deadline_unix_ms = Some(1);
    assert!(
        matches!(send(&invalid), Err(StoreError::Rejected(code)) if code == "participant_context_mismatch")
    );
    invalid.deadline_unix_ms = None;
    invalid.correlation.key.request_id_or_nonce = "different".into();
    assert!(
        matches!(send(&invalid), Err(StoreError::Rejected(code)) if code == "participant_context_mismatch")
    );
    let result = send(&q);
    match case {
        Case::Create => assert_eq!(
            result.unwrap()["world_response"]["payload"]["outcome"]["status"],
            "received"
        ),
        Case::CreateDrift => assert!(
            matches!(result, Err(StoreError::Rejected(code)) if code == "participant_unavailable")
        ),
        Case::CreateWrongOwner => assert!(
            matches!(result, Err(StoreError::Rejected(code)) if code == "owner_control_context_mismatch")
        ),
        _ => assert!(matches!(result, Err(StoreError::OutcomeUnknown))),
    }
}

fn check_owner_lookup(
    s: &mut IdentityService,
    t: &str,
    access: &ParticipantOwnerViewRequestV1,
    drift: bool,
) {
    use oasis7_client_api::world_service::{LookupIntentRequest, VIEW_PATH};
    use oasis7_client_api::world_service_wire::AuthenticatedLookup;
    let key = hex::encode([8; 32]);
    let SubmitIntentRequest {
        correlation,
        signed_payload: original,
        ..
    } = signed_task(access, "a");
    let mut q = OwnerLookupV1 {
        schema_version: 1,
        publication: publication(2),
        read: sign_read_request(VIEW_PATH, access.read.request.clone(), &key).unwrap(),
        lookup: AuthenticatedLookup {
            request: LookupIntentRequest {
                contract_version: 1,
                key: correlation.key,
            },
            original,
        },
    };
    let mut submit = |q: &OwnerLookupV1| {
        s.entry_owner_route(
            "POST",
            "/entry-owner/control",
            Some(t),
            &json!({"access":access,"operation":{"kind":"formal_lookup","request":q}}),
            now_ms(),
        )
        .unwrap()
    };
    let signed = q.read.clone();
    q.read = access.read.clone();
    assert!(matches!(submit(&q),Err(StoreError::Rejected(code)) if code=="invalid_request"));
    q.read.request.observation_nonce = Some("fd".repeat(32));
    q.read = sign_read_request(VIEW_PATH, q.read.request, &key).unwrap();
    assert!(
        matches!(submit(&q),Err(StoreError::Rejected(code)) if code=="participant_context_mismatch")
    );
    q.read = signed;
    let result = submit(&q);
    if drift {
        assert!(
            matches!(result,Err(StoreError::Rejected(code)) if code=="participant_unavailable")
        );
    } else {
        assert_eq!(
            result.unwrap()["world_response"]["payload"]["outcome"]["status"],
            "rejected"
        );
    }
}

#[path = "participant_formal_owner_tests.rs"]
mod owner_operations;
use owner_operations::{
    check_executor_setup, check_setup_signatures, executor_submit, executor_task, goal_proof,
    goal_receipt, goal_submit, signed_task,
};

fn assert_formal_issuer_err<T, E: std::fmt::Debug>(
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
