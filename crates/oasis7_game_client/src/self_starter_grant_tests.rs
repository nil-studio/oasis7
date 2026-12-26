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
        "BuildFactory",
        "ScheduleRecipe",
        "TransferMaterial",
    ] {
        let (grant_id, period_id) =
            validate_self_grant_params("op-grant-1", "factory.1", action, 250, 1000)
                .expect("allowlisted action must succeed");
        assert_eq!(grant_id, "self-grant-op-grant-1");
        assert_eq!(period_id, "self-period-op-grant-1");
    }
    assert!(validate_self_grant_params("op-grant-1", "factory.1", "MoveAgent", 250, 1000).is_err());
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
