use super::*;

pub(super) fn check_owner_operations(cases: impl IntoIterator<Item = Case>) {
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
    assert_non_empty_debug_err(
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
    assert_non_empty_debug_err(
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
    assert_non_empty_debug_err(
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
