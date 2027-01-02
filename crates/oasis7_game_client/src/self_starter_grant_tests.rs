use super::*;
use crate::identity_client::MAX_SELF_GRANT_VALID_TICKS;
use oasis7_agent_api::world_quote::builtin_factory_spec;

fn sample_starter_status() -> OrdinaryStarterStatusV1 {
    let spec = builtin_factory_spec("factory.smelter.mk1", "factory.starter.1").unwrap();
    serde_json::from_value(json!({
        "world_binding": "bound-world",
        "eligible": true,
        "blocker": null,
        "owner_binding": "owner-1",
        "owner_generation": 7,
        "claim": null,
        "offers": {
            "offer.1": {
                "offer": {
                    "offer_id": "offer.1",
                    "revision": 2,
                    "world_binding": "bound-world",
                    "supplier_agent_id": "supplier-1",
                    "profile_id": "ordinary-industrial-starter-v1",
                    "profile_revision": 1,
                    "factory_kind": "factory.smelter.mk1",
                    "recipe_id": "recipe.smelter.iron_ingot",
                    "input_batches": 2,
                    "materials": { "iron_ore": 8 },
                    "recipe_electricity": 16,
                    "dependency_digest": "recipe-digest",
                    "published_at": 3,
                    "slots": {
                        "slot.1": {
                            "slot_id": "slot.1",
                            "site_id": "site.homestead.1",
                            "factory_id": "factory.starter.1",
                            "location_id": "yard.1",
                            "location_anchor_revision": 1,
                            "site_authority_revision": 1,
                            "factory_profile": {
                                "factory_id": "factory.starter.1",
                                "tier": spec.tier,
                                "recipe_slots": spec.recipe_slots,
                                "tags": spec.tags
                            },
                            "construction_power_revision": 1,
                            "construction_electricity": 10
                        }
                    }
                },
                "offer_digest": "observed-digest-1",
                "available_slots": ["slot.1"],
                "supplier_materials": { "iron_ore": 64 },
                "supplier_electricity": 208,
                "blocker": null
            }
        }
    }))
    .unwrap()
}

#[test]
fn starter_claim_builder_validates_eligibility_and_offer_slot_binding() {
    let status = sample_starter_status();
    let action =
        build_ordinary_starter_claim_action(&status, "agent-1", "offer.1", "slot.1", "req-claim-1")
            .expect("eligible starter offer/slot must build claim action");
    match action {
        Action::WorldRule {
            actor_id,
            request_id,
            command: WorldRuleCommandV1::OrdinaryStarter { command },
        } => {
            assert_eq!(actor_id, "agent-1");
            assert_eq!(request_id, "req-claim-1");
            assert_eq!(
                *command,
                OrdinaryStarterCommandV1::Claim {
                    offer_id: "offer.1".into(),
                    offer_revision: 2,
                    slot_id: "slot.1".into(),
                    offer_digest: "observed-digest-1".into(),
                    owner_binding: "owner-1".into(),
                    owner_generation: 7,
                }
            );
        }
        other => panic!("unexpected action: {other:?}"),
    }

    // Ineligible status rejected.
    let mut ineligible = status.clone();
    ineligible.eligible = false;
    assert_eq!(
        build_ordinary_starter_claim_action(
            &ineligible,
            "agent-1",
            "offer.1",
            "slot.1",
            "req-claim-2",
        )
        .unwrap_err(),
        "ordinary_starter_not_eligible"
    );

    // Top-level blocker rejected.
    let mut blocked = status.clone();
    blocked.blocker = Some("already_claimed".into());
    assert_eq!(
        build_ordinary_starter_claim_action(
            &blocked,
            "agent-1",
            "offer.1",
            "slot.1",
            "req-claim-3",
        )
        .unwrap_err(),
        "ordinary_starter_not_eligible"
    );

    // Missing offer rejected.
    assert_eq!(
        build_ordinary_starter_claim_action(
            &status,
            "agent-1",
            "offer.missing",
            "slot.1",
            "req-claim-4",
        )
        .unwrap_err(),
        "ordinary_starter_offer_missing"
    );

    // Stale / unavailable slot rejected.
    let mut stale = status.clone();
    stale
        .offers
        .get_mut("offer.1")
        .unwrap()
        .available_slots
        .clear();
    assert_eq!(
        build_ordinary_starter_claim_action(&stale, "agent-1", "offer.1", "slot.1", "req-claim-5",)
            .unwrap_err(),
        "ordinary_starter_offer_unavailable"
    );

    // World binding mismatch rejected.
    let mut wrong_world = status;
    wrong_world.world_binding = Some("other-world".into());
    assert_eq!(
        build_ordinary_starter_claim_action(
            &wrong_world,
            "agent-1",
            "offer.1",
            "slot.1",
            "req-claim-6",
        )
        .unwrap_err(),
        "ordinary_starter_offer_unavailable"
    );
}

#[test]
fn enrich_ordinary_starter_slots_attaches_site_environment_biome_and_coords() {
    let status = sample_starter_status();
    // Exact nested shape returned by `Client::industry()`.
    let nested_industry_response = json!({
        "api_revision": 1,
        "industry": {
            "site_environments": {
                "items": {
                    "site.homestead.1": {
                        "site_id": "site.homestead.1",
                        "material": "iron_ore",
                        "chunk_coord": { "x": 1, "y": -2, "z": 0 },
                        "pos_cm": { "x_cm": 1500, "y_cm": -1500, "z_cm": 0 }
                    }
                },
                "count": 1,
                "truncated": false
            }
        }
    });
    let enriched = enrich_ordinary_starter_slots(&status, Some(&nested_industry_response));
    assert_eq!(enriched.len(), 1);
    assert_eq!(enriched[0]["offer_id"], "offer.1");
    assert_eq!(enriched[0]["slot_id"], "slot.1");
    assert_eq!(enriched[0]["site_id"], "site.homestead.1");
    assert_eq!(enriched[0]["material"], "iron_ore");
    assert_eq!(enriched[0]["chunk_coord"], json!({"x": 1, "y": -2, "z": 0}));
    assert_eq!(
        enriched[0]["pos_cm"],
        json!({"x_cm": 1500, "y_cm": -1500, "z_cm": 0})
    );
    assert_eq!(enriched[0]["electricity"]["total_electricity"], 26);

    // Missing site_environments still succeeds cleanly with null enrichment fields.
    let unenriched = enrich_ordinary_starter_slots(&status, None);
    assert_eq!(unenriched.len(), 1);
    assert!(unenriched[0]["material"].is_null());
    assert!(unenriched[0]["pos_cm"].is_null());
    assert_eq!(unenriched[0]["ring"], 1);
}

#[test]
fn ordinary_starter_projection_surfaces_frontier_rings_lease_and_public_micro_depots() {
    let mut status = sample_starter_status();
    {
        let offered = status.offers.get_mut("offer.1").unwrap();
        offered.unlocked_ring = 2;
        offered.total_rings = 4;
        offered.pioneer_lease_ticks = 300;
        let tmpl = offered.offer.slots["slot.1"].clone();
        offered.offer.slots.clear();
        for idx in 1..=33 {
            let mut slot = tmpl.clone();
            slot.slot_id = format!("ordinary-starter-slot-{idx}");
            slot.site_id = format!("ordinary-starter-site-{idx}");
            slot.factory_id = format!("ordinary-starter-smelter-{idx}");
            offered.offer.slots.insert(slot.slot_id.clone(), slot);
        }
        offered.available_slots = vec![
            "ordinary-starter-slot-32".into(),
            "ordinary-starter-slot-33".into(),
        ];
    }
    status.claim = Some(
        serde_json::from_value(json!({
            "world_binding": "bound-world",
            "owner_binding": "owner-1",
            "owner_generation": 7,
            "agent_id": "agent-1",
            "offer_id": "offer.1",
            "offer_revision": 2,
            "offer_digest": "observed-digest-1",
            "slot_id": "ordinary-starter-slot-1",
            "site_id": "ordinary-starter-site-1",
            "factory_id": "ordinary-starter-smelter-1",
            "location_id": "yard.1",
            "profile_id": "ordinary-industrial-starter-v1",
            "profile_revision": 1,
            "recipe_id": "recipe.smelter.iron_ingot",
            "materials": { "iron_ore": 8 },
            "electricity": 26,
            "receipt": {
                "receipt_key": "rk-1",
                "request_id": "req-1",
                "actor_id": "agent-1",
                "command": {
                    "kind": "Claim",
                    "data": {
                        "offer_id": "offer.1",
                        "offer_revision": 2,
                        "slot_id": "ordinary-starter-slot-1",
                        "offer_digest": "observed-digest-1",
                        "owner_binding": "owner-1",
                        "owner_generation": 7
                    }
                },
                "committed_at": 15
            },
            "lease_until_tick": 315
        }))
        .unwrap(),
    );
    let site_envs = json!({
        "industry": {
            "site_environments": {
                "items": {
                    "civic-micro-depot-0": {
                        "site_id": "civic-micro-depot-0",
                        "location_id": "yard.1",
                        "material": "metal",
                        "chunk_coord": { "x": 0, "y": 0, "z": 0 },
                        "pos_cm": { "x_cm": 500, "y_cm": 500, "z_cm": 0 },
                        "is_micro_depot": true
                    },
                    "ordinary-starter-site-33": {
                        "site_id": "ordinary-starter-site-33",
                        "location_id": "yard.1",
                        "material": "carbon",
                        "chunk_coord": { "x": 1, "y": 11, "z": 0 },
                        "is_micro_depot": false
                    }
                }
            }
        }
    });
    let proj = build_ordinary_starter_projection(&status, Some(&site_envs));
    assert_eq!(proj["unlocked_ring"], 2);
    assert_eq!(proj["total_rings"], 4);
    assert_eq!(proj["pioneer_lease_ticks"], 300);
    assert_eq!(proj["lease_until_tick"], 315);
    assert_eq!(proj["available_slots"][0]["ring"], 1);
    assert_eq!(proj["available_slots"][1]["ring"], 2);
    assert_eq!(proj["available_slots"][1]["material"], "carbon");
    assert_eq!(proj["public_micro_depots"].as_array().unwrap().len(), 1);
    assert_eq!(
        proj["public_micro_depots"][0]["site_id"],
        "civic-micro-depot-0"
    );
    assert_eq!(proj["public_micro_depots"][0]["is_micro_depot"], true);
    assert_eq!(
        proj["parcel_facilities"]["smelter"]["factory_id"],
        "ordinary-starter-smelter-1"
    );
    assert_eq!(
        proj["parcel_facilities"]["rad_power"]["factory_id"],
        "ordinary-starter-rad-power-1"
    );
    assert_eq!(
        proj["parcel_facilities"]["miner"]["factory_kind"],
        "factory.miner.mk1"
    );
    assert_eq!(
        proj["parcel_facilities"]["thermal_power"]["factory_id"],
        "ordinary-starter-thermal-power-1"
    );
    assert_eq!(
        proj["parcel_facilities"]["assembler"]["factory_id"],
        "ordinary-starter-assembler-1"
    );
    assert_eq!(
        proj["available_slots"][1]["parcel_facilities"]["miner"]["factory_id"],
        "ordinary-starter-miner-33"
    );
    assert!(parcel_facilities_for_slot("custom-slot").is_none());
}

#[test]
fn cached_starter_claim_reconciliation_matches_original_and_rejects_mismatch() {
    use oasis7_agent_api::world_cognition::{
        RuntimeCognitionBaseBindingV1, RuntimeCognitionCommitRequestV1,
        RuntimeCognitionResponseArtifactV1,
    };
    use oasis7_client_api::{
        world_service::{self as ws, WorldIdentity},
        world_service_correlation::derive_correlation,
        world_service_wire::{CognitionIntentV1, WorldServicePayloadV1},
    };

    let status = sample_starter_status();
    let original_action =
        build_ordinary_starter_claim_action(&status, "agent-1", "offer.1", "slot.1", "req-claim-1")
            .unwrap();

    let make_cached = |action: Action| {
        let world = WorldIdentity {
            world_id: "w-1".into(),
            genesis_digest: format!("blake3:{}", "a".repeat(64)),
        };
        let cog_req = RuntimeCognitionCommitRequestV1 {
            agent_id: "agent-1".into(),
            agent_session_id: "sess-1".into(),
            agent_turn_id: "turn-1".into(),
            decision_request_id: "dec-1".into(),
            retry_seq: 1,
            transport_attempt: 1,
            request_digest: format!("blake3:{}", "1".repeat(64)),
            observation_digest: format!("blake3:{}", "2".repeat(64)),
            context_digest: format!("blake3:{}", "2".repeat(64)),
            capability_snapshot_hash: format!("blake3:{}", "4".repeat(64)),
            authority_context_hash: format!("blake3:{}", "5".repeat(64)),
            captured_base_binding: RuntimeCognitionBaseBindingV1 {
                world_id: "w-1".into(),
                branch_id: "main".into(),
                finality_epoch: 0,
                finality_block_hash: None,
                finality_status: "pending".into(),
                base_tick: 1,
                base_world_hash: format!("blake3:{}", "6".repeat(64)),
                reorg_epoch: 0,
                runtime_manifest_hash: format!("blake3:{}", "7".repeat(64)),
            },
        };
        let mut response_artifact = RuntimeCognitionResponseArtifactV1 {
            schema_version: 1,
            context_discriminator: RuntimeCognitionResponseArtifactV1::CONTEXT_DISCRIMINATOR.into(),
            context_version: 1,
            agent_session_id: cog_req.agent_session_id.clone(),
            agent_turn_id: cog_req.agent_turn_id.clone(),
            decision_request_id: cog_req.decision_request_id.clone(),
            retry_seq: 1,
            transport_attempt: 1,
            request_digest: cog_req.request_digest.clone(),
            response_digest: format!("blake3:{}", "8".repeat(64)),
            artifact_digest: String::new(),
        };
        response_artifact.refresh_artifact_digest();
        let signed_payload = WorldServicePayloadV1::Cognition(
            ws::sign_read_request(
                "cognition",
                CognitionIntentV1 {
                    request: cog_req,
                    action,
                    response_artifact,
                    delegation_generation: 1,
                    causal_proposal: None,
                    task_fence: None,
                },
                &hex::encode([7u8; 32]),
            )
            .unwrap(),
        );
        ws::SubmitIntentRequest {
            contract_version: 1,
            correlation: derive_correlation(world, &signed_payload).unwrap(),
            deadline_unix_ms: None,
            signed_payload,
        }
    };

    let cached = make_cached(original_action.clone());
    // Retry with matching (agent, offer, slot, request_id) reconciles cleanly
    // even when fresh owner status would now reject as already claimed.
    let reconciled =
        match_cached_starter_claim_action(&cached, "agent-1", "offer.1", "slot.1", "req-claim-1")
            .expect("matching cached starter-claim must reconcile");
    assert_eq!(reconciled, original_action);

    // Mismatched offer, slot, request_id, or agent must fail closed.
    assert!(
        match_cached_starter_claim_action(&cached, "agent-1", "offer.2", "slot.1", "req-claim-1",)
            .is_err()
    );
    assert!(
        match_cached_starter_claim_action(&cached, "agent-1", "offer.1", "slot.2", "req-claim-1",)
            .is_err()
    );
    assert!(
        match_cached_starter_claim_action(
            &cached,
            "agent-1",
            "offer.1",
            "slot.1",
            "req-claim-other",
        )
        .is_err()
    );
    assert!(
        match_cached_starter_claim_action(
            &cached,
            "agent-other",
            "offer.1",
            "slot.1",
            "req-claim-1",
        )
        .is_err()
    );

    // Non-starter cached action must fail closed.
    let cached_move = make_cached(Action::MoveAgent {
        agent_id: "agent-1".into(),
        to: oasis7_agent_api::world_action::GeoPos::new(1, 2, 3),
    });
    assert!(
        match_cached_starter_claim_action(
            &cached_move,
            "agent-1",
            "offer.1",
            "slot.1",
            "req-claim-1",
        )
        .is_err()
    );
}

#[test]
fn self_grant_param_validation_enforces_allowlist_and_bounds() {
    for action in [
        "WorldRule",
        "MoveAgent",
        "BuildFactory",
        "ScheduleRecipe",
        "TransferMaterial",
        "SiteBeacon",
    ] {
        let (grant_id, period_id) =
            validate_self_grant_params("op-grant-1", "factory.1", action, 250, 1000)
                .expect("allowlisted action must succeed");
        assert_eq!(grant_id, "self-grant-op-grant-1");
        assert_eq!(period_id, "self-period-op-grant-1");
    }
    assert!(
        validate_self_grant_params("op-grant-1", "factory.1", "ClaimAgent", 250, 1000).is_err()
    );
    assert!(
        validate_self_grant_params("op-grant-1", "factory.1", "BuildFactory", 0, 1000).is_err()
    );
    assert!(validate_self_grant_params("op-grant-1", "factory.1", "BuildFactory", 10, 0).is_err());
    assert!(
        validate_self_grant_params(
            "op-grant-1",
            "factory.1",
            "BuildFactory",
            10,
            MAX_SELF_GRANT_VALID_TICKS + 1,
        )
        .is_err()
    );
}

#[test]
fn commands_run_rejects_self_starter_and_grant_outside_self_dir() {
    for mode in ["--config", "--executor-config"] {
        for cmd in ["starter-status", "self-grant", "starter-claim"] {
            let err = crate::commands::run(vec![
                mode.to_owned(),
                "/tmp/nonexistent.json".to_owned(),
                cmd.to_owned(),
            ])
            .unwrap_err();
            assert!(
                err.contains("require --self-dir"),
                "expected --self-dir enforcement for {mode} {cmd}, got: {err}"
            );
        }
    }
}

#[test]
fn starter_claim_builder_distinguishes_locked_outer_ring_and_extracts_client_industry_status() {
    let mut status = sample_starter_status();
    {
        let offered = status.offers.get_mut("offer.1").unwrap();
        offered.unlocked_ring = 1;
        offered.total_rings = 4;
        let tmpl = offered.offer.slots["slot.1"].clone();
        offered.offer.slots.clear();
        for idx in 1..=64 {
            let mut slot = tmpl.clone();
            slot.slot_id = format!("ordinary-starter-slot-{idx}");
            slot.site_id = format!("ordinary-starter-site-{idx}");
            slot.factory_id = format!("ordinary-starter-smelter-{idx}");
            offered.offer.slots.insert(slot.slot_id.clone(), slot);
        }
        offered.available_slots = vec!["ordinary-starter-slot-1".into()];
    }

    // Ring 2 slot (> unlocked_ring = 1) must report `ordinary_starter_ring_locked`.
    assert_eq!(
        build_ordinary_starter_claim_action(
            &status,
            "agent-1",
            "offer.1",
            "ordinary-starter-slot-40",
            "req-ring-locked",
        )
        .unwrap_err(),
        "ordinary_starter_ring_locked"
    );
    // Already-claimed Ring 1 slot (<= unlocked_ring = 1) must still report `ordinary_starter_offer_unavailable`.
    assert_eq!(
        build_ordinary_starter_claim_action(
            &status,
            "agent-1",
            "offer.1",
            "ordinary-starter-slot-2",
            "req-ring1-taken",
        )
        .unwrap_err(),
        "ordinary_starter_offer_unavailable"
    );

    // Exact shape returned by `Client::industry()`.
    let client_industry_payload = json!({
        "api_revision": 1,
        "world_rule_status": {
            "ordinary_starter": status,
        },
        "industry": {}
    });
    let extracted = extract_ordinary_starter_status(&client_industry_payload)
        .expect("top-level world_rule_status.ordinary_starter must extract cleanly");
    assert_eq!(extracted, status);
}

#[test]
fn incomplete_self_entry_dir_returns_actionable_completion_error() {
    let root = super::super::tests::temp_state_dir("incomplete-self-entry");
    let _seal = machine_seal::load_or_create(&root.0).unwrap();
    let err = super::super::load_self_owned_state(&root.0).unwrap_err();
    assert!(
        err.contains("action_required: self-entry has not completed"),
        "expected actionable incomplete self-entry error, got: {err}"
    );
}

#[test]
fn self_grant_reconciles_compacted_history_unavailable_when_grant_is_active_on_chain() {
    use super::super::tests::{
        commit_ref, read_http, seed_self_owned_dir, write_http, write_world_response,
    };
    use oasis7_agent_api::world_quote::{AgentDelegationAuthorizationV1, AgentDelegationGrantV1};
    use oasis7_client_api::world_service::{
        self as ws, AdmissionDurability, IntentOutcome, IntentResponse, LOOKUP_PATH,
        ProjectionVersion, SUBMIT_PATH, WorldIdentity,
        entry_control::{EntryOwnerControlRequestV1, EntryOwnerOperationV1},
        participant_discovery::{
            PARTICIPANT_OWNER_VIEW_PATH, ParticipantOwnerControlResponseV1,
            ParticipantOwnerControlViewV1, ParticipantOwnerViewProfileV1,
            ParticipantOwnerViewRequestV1,
        },
    };
    use oasis7_client_api::world_service_correlation::derive_correlation;
    use oasis7_proto::viewer::{CanonicalAgentChatAuthorityV1, CanonicalAgentOwnerFenceV1};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let seeded = seed_self_owned_dir("grant-compacted", &endpoint, true);
    let (grant_id, period_id) = validate_self_grant_params(
        "op-grant-compacted",
        "ordinary-starter-smelter-1",
        "BuildFactory",
        200,
        10_000,
    )
    .unwrap();

    let service_priv = seeded.service_private_hex.clone();
    let owner_pk = seeded.owner_pk.clone();
    let receipt = seeded.receipt.clone();
    let task_control = seeded.control_v1.clone();
    let agent_id = task_control.agent_id.clone();
    let owner_binding = task_control.owner_binding.clone();
    let mut starter = sample_starter_status();
    starter.owner_binding = Some(owner_binding.clone());
    starter.owner_generation = Some(task_control.owner_generation.0);
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_srv = stop.clone();
    let phase = std::sync::Arc::new(std::sync::atomic::AtomicU8::new(0));
    let phase_srv = phase.clone();
    listener.set_nonblocking(true).unwrap();

    let server = std::thread::spawn(move || {
        while !stop_srv.load(std::sync::atomic::Ordering::SeqCst) {
            let (mut stream, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    continue;
                }
                Err(_) => break,
            };
            stream.set_nonblocking(false).unwrap();
            let (path, body) = read_http(&mut stream);
            let cur_phase = phase_srv.load(std::sync::atomic::Ordering::SeqCst);
            let compacted = cur_phase >= 1;
            let revoked = cur_phase == 2;
            if path.ends_with("/session") {
                write_http(
                    &mut stream,
                    200,
                    &json!({"api_version":2,"ok":true,"account":{"account_id":"acc-self-1"}}),
                    None,
                );
            } else if path.ends_with("/capabilities") {
                write_http(
                    &mut stream,
                    200,
                    &json!({"api_version":2,"ok":true,"csrf_token":"c".repeat(64)}),
                    None,
                );
            } else if path.ends_with("/participant/authorize") {
                let admission = oasis7_agent_api::game::GameParticipantAdmissionV1 {
                    api_rev: 1,
                    business_digest: receipt.business_digest.clone(),
                    identity_namespace: receipt.identity_namespace.clone(),
                    account_id: receipt.account_id.clone(),
                    world_id: receipt.world_id.clone(),
                    genesis_digest: receipt.genesis_digest.clone(),
                    owner_public_key: owner_pk.clone(),
                    branch_id: "main".into(),
                    reorg_epoch: oasis7_agent_api::game::DecimalU64(0),
                    policy_generation: oasis7_agent_api::game::DecimalU64(1),
                    valid_from_tick: oasis7_agent_api::game::DecimalU64(0),
                    valid_until_tick: oasis7_agent_api::game::DecimalU64(1000),
                };
                let signed_adm = ws::sign_read_request(
                    "game_participant_admission/v1",
                    admission,
                    &service_priv,
                )
                .unwrap();
                write_http(
                    &mut stream,
                    200,
                    &json!({"api_version":2,"ok":true,"admission":signed_adm}),
                    None,
                );
            } else if path.ends_with("/entry-owner/control") {
                let outer: EntryOwnerControlRequestV1 = serde_json::from_str(&body).unwrap();
                match outer.operation {
                    EntryOwnerOperationV1::Lookup(lookup) => {
                        let outcome = if compacted {
                            IntentOutcome::HistoryUnavailable
                        } else {
                            IntentOutcome::Unknown
                        };
                        let resp: IntentResponse<Value> = IntentResponse {
                            gameplay_submit_tick: None,
                            terminal_recovery_authority: None,
                            formal_profile: None,
                            execution_evidence_scope: None,
                            contract_version: 1,
                            correlation: derive_correlation(
                                WorldIdentity {
                                    world_id: "world".into(),
                                    genesis_digest: "genesis".into(),
                                },
                                &lookup.original,
                            )
                            .unwrap(),
                            outcome,
                        };
                        let signed = ws::sign_service_response(
                            LOOKUP_PATH,
                            ws::request_digest(LOOKUP_PATH, &lookup).unwrap(),
                            resp,
                            &service_priv,
                        )
                        .unwrap();
                        write_world_response(&mut stream, &signed);
                    }
                    EntryOwnerOperationV1::Submit(submit) => {
                        let resp: IntentResponse<Value> = IntentResponse {
                            gameplay_submit_tick: None,
                            terminal_recovery_authority: None,
                            formal_profile: None,
                            execution_evidence_scope: None,
                            contract_version: 1,
                            correlation: submit.correlation.clone(),
                            outcome: IntentOutcome::Received {
                                durability: AdmissionDurability::Volatile,
                            },
                        };
                        let signed = ws::sign_service_response(
                            SUBMIT_PATH,
                            ws::request_digest(SUBMIT_PATH, &submit).unwrap(),
                            resp,
                            &service_priv,
                        )
                        .unwrap();
                        write_world_response(&mut stream, &signed);
                    }
                    _ => panic!("unexpected owner operation"),
                }
            } else if path.ends_with("/participant/owner-view") {
                let req: ParticipantOwnerViewRequestV1 = serde_json::from_str(&body).unwrap();
                let is_industry =
                    req.response_profile == Some(ParticipantOwnerViewProfileV1::OwnerIndustryV1);
                let auth = AgentDelegationAuthorizationV1 {
                    grant: AgentDelegationGrantV1 {
                        grant_id: grant_id.clone(),
                        source_id: "source-1".into(),
                        issuer_id: owner_binding.clone(),
                        owner_id: owner_binding.clone(),
                        organization_id: None,
                        agent_id: agent_id.clone(),
                        object_id: "ordinary-starter-smelter-1".into(),
                        action_kinds: vec!["BuildFactory".into()],
                        revision: 1,
                        period_id: period_id.clone(),
                        valid_from_tick: 50,
                        valid_until_tick: 10_050,
                        limit_units: 200,
                        resource_kind: "electricity".into(),
                        revoked,
                    },
                    cost_units: 0,
                    spent_units: 50,
                    remaining_units: 150,
                };
                let view = ParticipantOwnerControlViewV1 {
                    canonical_agent_owner: CanonicalAgentOwnerFenceV1 {
                        agent_id: agent_id.clone(),
                        player_id: owner_binding.clone(),
                        public_key: owner_pk.clone(),
                        world_id: "world".into(),
                        reorg_epoch: 0,
                        canonical_authority: CanonicalAgentChatAuthorityV1 {
                            agent_identity_generation: 1,
                            branch_id: "main".into(),
                        },
                        current_intent_id: None,
                    },
                    game_task_control: Some(task_control.clone()),
                    native_delegation_source_id: is_industry.then(|| "source-1".into()),
                    native_delegation_authorizations: is_industry.then(|| vec![auth]),
                    ordinary_starter: is_industry.then(|| starter.clone()),
                };
                let tick = if compacted { 95 } else { 50 };
                let projection_revision = ws::request_digest("projection", &view).unwrap();
                let payload = ParticipantOwnerControlResponseV1 {
                    schema_revision: 1,
                    world: WorldIdentity {
                        world_id: "world".into(),
                        genesis_digest: "genesis".into(),
                    },
                    version: ProjectionVersion {
                        commit: commit_ref(tick),
                        projection_revision,
                        visibility_scope: format!("agent:{agent_id}"),
                    },
                    logical_tick: tick,
                    view,
                };
                let signed = ws::sign_service_response(
                    PARTICIPANT_OWNER_VIEW_PATH,
                    ws::request_digest(PARTICIPANT_OWNER_VIEW_PATH, &req).unwrap(),
                    payload,
                    &service_priv,
                )
                .unwrap();
                write_world_response(&mut stream, &signed);
            } else {
                panic!("unexpected path: {path}");
            }
        }
    });

    let grant_req = SelfGrantRequest {
        state_dir: seeded.root.0.clone(),
        operation: "op-grant-compacted".into(),
        object: "ordinary-starter-smelter-1".into(),
        action: "BuildFactory".into(),
        limit: 200,
        valid_ticks: 10_000,
    };

    // Phase 0: creates & persists the signed original at tick 50 (`pending` when budget expires).
    let pending_res = super::self_grant_inner(grant_req.clone(), true).unwrap();
    assert_eq!(pending_res["state"], "pending");

    // Phase 1: >32 blocks later, Lookup returns HistoryUnavailable, reconciled against active grant!
    phase.store(1, std::sync::atomic::Ordering::SeqCst);
    let confirmed_res = super::self_grant_inner(grant_req.clone(), true).unwrap();
    assert_eq!(confirmed_res["state"], "confirmed");
    assert_eq!(confirmed_res["canonical_commit"]["position"], 95);

    // Phase 2 (negative oracle): if the grant on-chain is revoked, must remain fail-closed `blocked`!
    phase.store(2, std::sync::atomic::Ordering::SeqCst);
    let revoked_res = super::self_grant_inner(grant_req, true).unwrap();
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    server.join().unwrap();
    assert_eq!(revoked_res["state"], "blocked");
    assert_eq!(revoked_res["next_action"], "restore_original_history");
}

#[test]
fn multi_ring_elastic_frontier_projection_aggregates_past_128_and_orders_ring10_after_ring9() {
    use oasis7_agent_api::world_action::{
        ordinary_starter_ring_offer_id, ordinary_starter_ring_slot_range,
    };

    let mut status = sample_starter_status();
    let template = status.offers["offer.1"].clone();
    let slot_tmpl = template.offer.slots["slot.1"].clone();
    status.offers.clear();

    for ring in 1..=10_u32 {
        let offer_id = ordinary_starter_ring_offer_id(ring).unwrap();
        let range = ordinary_starter_ring_slot_range(ring).unwrap();
        let mut offered = template.clone();
        offered.offer.offer_id = offer_id.clone();
        offered.unlocked_ring = 1;
        offered.total_rings = 1;
        offered.offer.slots.clear();
        for idx in range.clone() {
            let mut s = slot_tmpl.clone();
            s.slot_id = format!("ordinary-starter-slot-{idx}");
            s.site_id = format!("ordinary-starter-site-{idx}");
            s.factory_id = format!("ordinary-starter-smelter-{idx}");
            offered.offer.slots.insert(s.slot_id.clone(), s);
        }
        offered.available_slots = match ring {
            // Reclaimed PioneerLease parcel in Ring 1 must sort first, ahead of Ring 5/9/10!
            1 => vec!["ordinary-starter-slot-3".into()],
            5 => vec![
                "ordinary-starter-slot-130".into(),
                "ordinary-starter-slot-129".into(),
            ],
            9 => vec!["ordinary-starter-slot-288".into()],
            10 => (289..=320)
                .map(|idx| format!("ordinary-starter-slot-{idx}"))
                .collect(),
            _ => Vec::new(),
        };
        if offered.available_slots.is_empty() {
            offered.blocker = Some("ordinary_starter_supply_unavailable".into());
        }
        status.offers.insert(offer_id, offered);
    }

    let proj = build_ordinary_starter_projection(&status, None);
    assert_eq!(proj["unlocked_ring"], 9);
    assert_eq!(proj["total_rings"], 10);
    let slots = proj["available_slots"].as_array().unwrap();
    assert_eq!(slots[0]["slot_id"], "ordinary-starter-slot-3");
    assert_eq!(slots[0]["ring"], 1);
    assert_eq!(slots[1]["slot_id"], "ordinary-starter-slot-129");
    assert_eq!(slots[1]["ring"], 5);
    assert_eq!(
        slots[1]["parcel_facilities"]["smelter"]["factory_id"],
        "ordinary-starter-smelter-129"
    );
    assert_eq!(slots[2]["slot_id"], "ordinary-starter-slot-130");
    assert_eq!(slots[2]["ring"], 5);
    assert_eq!(slots[3]["slot_id"], "ordinary-starter-slot-288");
    assert_eq!(slots[3]["ring"], 9);
    assert_eq!(slots[4]["slot_id"], "ordinary-starter-slot-289");
    assert_eq!(slots[4]["ring"], 10);
    assert_eq!(slots[4]["unlocked_ring"], 9);
    assert_eq!(slots[4]["total_rings"], 10);
}
