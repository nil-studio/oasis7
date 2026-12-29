use super::*;
use serde_json::{Value, json};

fn projection_server(service: bool) -> ViewerRuntimeLiveServer {
    let mut server = fixture_owned(1, 1, false, true);
    server.config.world_service.as_mut().unwrap().scope_id = "agent:a".into();
    let view = public_history::edited_view(&server, |reply| {
        reply.version.visibility_scope = "agent:a".into();
        reply.continuation.scope_id = "agent:a".into();
        reply.view.state.agents.get_mut("a").unwrap().intent = Some(
            serde_json::from_value(json!({
                "schema_version": 2, "agent_id": "a", "intent_id": "work",
                "kind": "goal", "summary": "private-owner-goal", "status": "accepted",
                "source": "player", "logical_time": 0, "event_seq": 4, "updated_at": 0,
                "world_id": "view-world", "reorg_epoch": server.reorg_epoch,
                "actor_id": "owner", "request_digest": "owner-request-digest"
            }))
            .unwrap(),
        );
    });
    server
        .world
        .replace_test_world(crate::world::new_with_state(
            view.projection().state.clone(),
        ));
    if service {
        server.install_test_recovery_view(view);
    } else {
        server.config.world_service = None;
        server.world.sync_mode(false);
        server.verified_world_view = None;
        server.published_recovery_projection = None;
        server
            .llm_sidecar
            .bind_agent_player("a", "owner", Some(&owner_test_key()), false)
            .unwrap();
    }
    server
}

fn register(server: &mut ViewerRuntimeLiveServer) -> RuntimeLiveSession {
    let mut session = RuntimeLiveSession::new();
    let [command, ..] = lifecycle_commands(&owner_test_key(), &hex::encode([6; 32]));
    server
        .handle_request(
            ViewerRequest::AuthoritativeRecovery { command },
            &mut session,
            &mut Vec::new(),
        )
        .unwrap();
    assert!(session.snapshot_owner.is_some());
    session
}

fn wire(response: &ViewerResponse) -> Value {
    let mut buffer = Vec::new();
    send_response(&mut buffer, response).unwrap();
    assert_eq!(buffer.pop(), Some(b'\n'));
    assert_eq!(
        buffer,
        crate::native_viewer_codec::response_to_json(response)
            .unwrap()
            .as_bytes()
    );
    serde_json::from_slice(&buffer).unwrap()
}

#[test]
fn delayed_owner_projection_survives_interleaved_frames_and_both_codecs() {
    let mut server = projection_server(false);
    let mut owner = register(&mut server);
    let snapshot = server.compat_snapshot_for_session(&mut owner);
    let response = ViewerResponse::ScopeSnapshot {
        request_generation: "before".into(),
        snapshot: snapshot.clone(),
    };
    let expected = wire(&response);
    assert_eq!(expected["request_generation"], "before");
    let pg = &expected["snapshot"]["player_gameplay"];
    assert_eq!(
        pg["primary_intent"]["request_digest"],
        "owner-request-digest"
    );
    assert!(pg.get("flywheel").is_none() && pg.get("primary_intent_request_digest").is_none());
    for key in [
        "standing_policies",
        "standing_policy_events",
        "delegation_authorizations",
    ] {
        assert!(pg[key].is_array(), "{key}");
    }
    assert!(pg["dilemma_inbox"].is_object() && pg["starter_cognitive_folding"].is_object());
    assert_eq!(
        pg["preflight_intent_echo"]["readiness"]["phase"],
        "draft_preview_only"
    );
    assert_eq!(
        pg["preflight_intent_echo"]["readiness"]["mutates_world_state"],
        false
    );
    for posture in ["halt_on_risk", "balanced", "sprint_to_cap"] {
        assert!(
            pg["preflight_intent_echo_presets"][posture].is_object(),
            "missing preset {posture}"
        );
    }

    let mut other = RuntimeLiveSession::new();
    other.current_player_id = Some("owner".into());
    for _ in 0..65 {
        let later = server.compat_snapshot_for_session(&mut other);
        assert!(
            later
                .player_gameplay
                .unwrap()
                .primary_intent
                .unwrap()
                .request_digest
                .is_none()
        );
    }
    let public = ViewerResponse::Snapshot {
        snapshot: server.compat_snapshot_for_session(&mut other),
    };
    std::thread::scope(|scope| {
        let deferred = scope.spawn(|| wire(&response));
        let public_wire = wire(&public);
        assert!(
            public_wire
                .pointer("/snapshot/player_gameplay/primary_intent/request_digest")
                .is_none()
        );
        assert!(
            public_wire
                .pointer("/snapshot/player_gameplay/preflight_intent_echo")
                .is_none()
        );
        assert!(
            public_wire
                .pointer("/snapshot/player_gameplay/latest_outcome_dispatch")
                .is_none()
        );
        assert!(
            public_wire
                .pointer("/snapshot/player_gameplay/harvest_unpack_header")
                .is_none()
        );
        assert_eq!(deferred.join().unwrap(), expected);
    });
    assert!(pg.get("harvest_unpack_header").is_none());
    let decoded: ViewerResponse = serde_json::from_value(expected.clone()).unwrap();
    assert_eq!(wire(&decoded)["snapshot"]["player_gameplay"], *pg);
    let gameplay = snapshot.player_gameplay.unwrap();
    let cbor = serde_cbor::to_vec(&gameplay).unwrap();
    let restored: crate::simulator::PlayerGameplaySnapshot = serde_cbor::from_slice(&cbor).unwrap();
    assert_eq!(restored.flywheel, gameplay.flywheel);
    assert_eq!(restored.primary_intent, gameplay.primary_intent);
}

#[test]
fn post_ack_settled_recipe_populates_outcome_dispatch_and_harvest_header() {
    let mut server = projection_server(false);
    let mut owner = register(&mut server);
    server.advance_owner_acknowledged_seq("owner", "a");
    let mut snap = server.world.snapshot();
    let mut journal = server.world.test_world().journal().clone();
    let next_id = snap.last_event_id.saturating_add(1);
    journal.events.push(crate::runtime::WorldEvent {
        id: next_id,
        time: server.world.state().time,
        caused_by: None,
        body: crate::runtime::WorldEventBody::Domain(
            oasis7_runtime::DomainEvent::RecipeCompleted {
                committed_recipe_origin: None,
                job_id: 77,
                requester_agent_id: "a".into(),
                factory_id: "factory.smelter.mk1".into(),
                recipe_id: "refine_iron_ingot".into(),
                accepted_batches: 1,
                produce: vec![oasis7_world_state::MaterialStack::new("iron_ingot", 3)],
                byproducts: vec![],
                output_ledger: oasis7_world_state::MaterialLedgerId::World,
                bottleneck_tags: vec![],
                logistics_route_ids: vec![],
                logistics_path_ids: vec![],
            },
        ),
    });
    snap.journal_len = journal.events.len();
    snap.last_event_id = next_id;
    snap.journal_commitment.clear();
    server
        .world
        .replace_test_world(crate::world::from_snapshot(snap, journal).unwrap());
    let pg = wire(&ViewerResponse::Snapshot {
        snapshot: server.compat_snapshot_for_session(&mut owner),
    })["snapshot"]["player_gameplay"]
        .clone();
    assert_eq!(pg["latest_outcome_dispatch"]["issues_ledger_reward"], false);
    assert_eq!(
        pg["latest_outcome_dispatch"]["net_outcome_stacks"][0]["kind"],
        "iron_ingot"
    );
    assert_eq!(
        pg["harvest_unpack_header"]["display_priority"],
        "top_harvest_first"
    );
    assert_eq!(
        pg["harvest_unpack_header"]["yielded_to_safety_reconciliation"],
        false
    );
    assert_eq!(
        pg["harvest_unpack_header"]["net_outcome_stacks"][0]["amount"],
        3
    );
    let mut other = RuntimeLiveSession::new();
    let pub_pg = wire(&ViewerResponse::Snapshot {
        snapshot: server.compat_snapshot_for_session(&mut other),
    });
    assert!(
        pub_pg
            .pointer("/snapshot/player_gameplay/latest_outcome_dispatch")
            .is_none()
    );
    assert!(
        pub_pg
            .pointer("/snapshot/player_gameplay/harvest_unpack_header")
            .is_none()
    );
}

#[test]
fn asserted_reconnect_cannot_inherit_scoped_service_intent_or_recovery() {
    let mut server = projection_server(true);
    let mut owner = register(&mut server);
    assert!(server.can_acknowledge_scope(&mut owner));
    let audience = server.snapshot_audience(&mut owner);
    assert!(server.prepare_session_snapshot(audience).is_some());
    let before = server.compat_snapshot_for_session(&mut owner);
    assert!(
        server
            .initial_snapshot_recovery(Some(&before))
            .unwrap()
            .is_some()
    );
    let [_, command, ..] = lifecycle_commands(&owner_test_key(), &hex::encode([6; 32]));
    server
        .handle_request(
            ViewerRequest::AuthoritativeRecovery { command },
            &mut owner,
            &mut Vec::new(),
        )
        .unwrap();
    assert_eq!(owner.current_player_id.as_deref(), Some("owner"));
    assert!(owner.snapshot_owner.is_none());
    for mut session in [owner, RuntimeLiveSession::new()] {
        assert!(!server.can_acknowledge_scope(&mut session));
        let audience = server.snapshot_audience(&mut session);
        assert!(server.prepare_session_snapshot(audience).is_none());
        let after = server.compat_snapshot_for_session(&mut session);
        assert!(
            server
                .initial_snapshot_recovery(Some(&after))
                .unwrap()
                .is_none()
        );
        let frame = wire(&ViewerResponse::Snapshot { snapshot: after });
        assert!(
            frame
                .pointer("/snapshot/player_gameplay/primary_intent")
                .is_none()
        );
        assert!(!frame.to_string().contains("private-owner-goal"));
        assert!(!frame.to_string().contains("owner-request-digest"));
    }
    let delayed = wire(&ViewerResponse::Snapshot { snapshot: before });
    assert_eq!(
        delayed["snapshot"]["player_gameplay"]["primary_intent"]["message"],
        "private-owner-goal"
    );
    assert!(server.world.state().agents["a"].intent.is_some());
}

#[test]
fn subsurface_projection_masks_unrevealed_and_promotes_revealed_pivot() {
    use oasis7_world_state::subsurface_discovery::{
        SUBSURFACE_HIDDEN_ORACLE_FIELDS, SubsurfaceDiscoveryRegistryV1,
        SubsurfaceDiscoveryRuleVersionV1, SubsurfaceDiscoverySlotV1,
        SubsurfaceDiscoveryTriggerKindV1, SubsurfacePocketRevealedV1, SubsurfaceRewardTierV1,
    };
    let mut server = projection_server(false);
    let mut owner = register(&mut server);
    let mut snap = server.world.snapshot();
    let journal = server.world.test_world().journal().clone();
    let mut reg = SubsurfaceDiscoveryRegistryV1 {
        rule_version: SubsurfaceDiscoveryRuleVersionV1::DeterministicSubsurfaceV1 {
            rule_manifest_version: 1,
        },
        ..Default::default()
    };
    reg.slots.insert(
        "site.alpha".into(),
        SubsurfaceDiscoverySlotV1 {
            site_id: "site.alpha".into(),
            rule_manifest_version: 1,
            reward_tier: SubsurfaceRewardTierV1::AncientSalvageCache,
            bonus_stacks: vec![oasis7_world_state::MaterialStack::new("hardware_part", 2)],
            reveal_mining_cycles_threshold: 3,
            settled_mining_cycles: 0,
            revealed: false,
            revealed_at_tick: None,
            revealed_trigger: None,
        },
    );
    snap.state.store_subsurface_discovery_registry(&reg);
    server
        .world
        .replace_test_world(crate::world::from_snapshot(snap.clone(), journal.clone()).unwrap());
    let unrevealed_pg = wire(&ViewerResponse::Snapshot {
        snapshot: server.compat_snapshot_for_session(&mut owner),
    })["snapshot"]["player_gameplay"]
        .clone();
    let unrevealed_json = unrevealed_pg.to_string();
    for secret in SUBSURFACE_HIDDEN_ORACLE_FIELDS {
        assert!(!unrevealed_json.contains(secret), "leaked `{secret}`");
    }
    assert_eq!(
        unrevealed_pg["subsurface_site_masks"]["site.alpha"]["unrevealed_subsurface_layer"],
        true
    );
    assert!(unrevealed_pg.get("subsurface_pocket_reveals").is_none());

    server.advance_owner_acknowledged_seq("owner", "a");
    let slot = reg.slots.get_mut("site.alpha").unwrap();
    slot.revealed = true;
    slot.settled_mining_cycles = 3;
    slot.revealed_at_tick = Some(4);
    slot.revealed_trigger = Some(SubsurfaceDiscoveryTriggerKindV1::CumulativeMiningThreshold);
    reg.reveal_receipts.insert(
        "site.alpha".into(),
        SubsurfacePocketRevealedV1 {
            site_id: "site.alpha".into(),
            target_factory_id: "factory.miner.mk1".into(),
            output_ledger: oasis7_world_state::MaterialLedgerId::World,
            reward_tier: SubsurfaceRewardTierV1::AncientSalvageCache,
            trigger_kind: SubsurfaceDiscoveryTriggerKindV1::CumulativeMiningThreshold,
            delivered_to_container: vec![oasis7_world_state::MaterialStack::new(
                "hardware_part",
                2,
            )],
            held_in_output_buffer: vec![],
            settled_at_tick: 4,
            buffer_job_id: None,
        },
    );
    snap.state.store_subsurface_discovery_registry(&reg);
    server
        .world
        .replace_test_world(crate::world::from_snapshot(snap, journal).unwrap());
    let revealed_pg = wire(&ViewerResponse::Snapshot {
        snapshot: server.compat_snapshot_for_session(&mut owner),
    })["snapshot"]["player_gameplay"]
        .clone();
    assert_eq!(
        revealed_pg["subsurface_pocket_reveals"][0]["reward_tier"],
        "ancient_salvage_cache"
    );
    assert_eq!(
        revealed_pg["latest_outcome_dispatch"]["primary_causal_pivot"],
        "subsurface_pocket_revealed"
    );
    assert_eq!(
        revealed_pg["harvest_unpack_header"]["revealed_subsurface_count"],
        1
    );
}

#[test]
fn service_record_derives_badges_and_isolates_owner_private_callsign() {
    let mut server = projection_server(false);
    let mut owner = register(&mut server);
    let mut snap = server.world.snapshot();
    snap.state.agent_claims.insert(
        "a".into(),
        oasis7_world_state::gameplay_state::AgentClaimState {
            control_source: Some(
                oasis7_world_state::gameplay_state::AgentClaimControlSourceV1 {
                    acquisition_sequence: 1,
                    root_agent_id: "owner".into(),
                    player_id: "owner".into(),
                    root_claimed_at: 1,
                    acquired_event_digest: "digest-1".into(),
                },
            ),
            target_agent_id: "a".into(),
            claim_owner_id: "owner".into(),
            owner_account_id: None,
            reputation_tier: 0,
            slot_index: 1,
            activation_fee_amount: 0,
            activation_fee_burn_amount: 0,
            activation_fee_treasury_amount: 0,
            claim_bond_amount: 0,
            locked_bond_amount: 0,
            upfront_restricted_spent_amount: 0,
            upfront_liquid_spent_amount: 0,
            claim_bond_locked_restricted_amount: 0,
            claim_bond_locked_liquid_amount: 0,
            claim_bond_restricted_source_treasury_bucket_id: None,
            upkeep_per_epoch: 0,
            release_cooldown_epochs: 0,
            grace_epochs: 0,
            idle_warning_epochs: 0,
            forced_idle_reclaim_epochs: 0,
            forced_reclaim_penalty_bps: 0,
            claimed_at_epoch: 1,
            upkeep_paid_through_epoch: 1,
            delinquent_since_epoch: None,
            grace_deadline_epoch: None,
            release_requested_at_epoch: None,
            release_ready_at_epoch: None,
            idle_warning_emitted_at_epoch: None,
        },
    );
    snap.state
        .set_agent_custom_callsign("a", "owner", "Iron Vanguard")
        .unwrap();
    let mut journal = server.world.test_world().journal().clone();
    let next_id = snap.last_event_id.saturating_add(1);
    journal.events.push(crate::runtime::WorldEvent {
        id: next_id,
        time: snap.state.time,
        caused_by: None,
        body: crate::runtime::WorldEventBody::Domain(
            oasis7_runtime::DomainEvent::RecipeCompleted {
                committed_recipe_origin: None,
                job_id: 91,
                requester_agent_id: "a".into(),
                factory_id: "factory.smelter.mk1".into(),
                recipe_id: "iron_ingot".into(),
                accepted_batches: 1,
                produce: vec![oasis7_world_state::MaterialStack::new("iron_ingot", 2)],
                byproducts: vec![],
                output_ledger: oasis7_world_state::MaterialLedgerId::World,
                bottleneck_tags: vec![],
                logistics_route_ids: vec![],
                logistics_path_ids: vec![],
            },
        ),
    });
    snap.journal_len = journal.events.len();
    snap.last_event_id = next_id;
    snap.journal_commitment.clear();
    server
        .world
        .replace_test_world(crate::world::from_snapshot(snap, journal).unwrap());

    let owner_pg = wire(&ViewerResponse::Snapshot {
        snapshot: server.compat_snapshot_for_session(&mut owner),
    })["snapshot"]["player_gameplay"]
        .clone();
    assert_eq!(
        owner_pg["agent_service_record"]["visible_custom_callsign"],
        "Iron Vanguard"
    );
    assert_eq!(
        owner_pg["agent_service_record"]["badges"][0]["kind"],
        "first_ingot_founder"
    );

    let mut non_owner = RuntimeLiveSession::new();
    let public_pg = wire(&ViewerResponse::Snapshot {
        snapshot: server.compat_snapshot_for_session(&mut non_owner),
    })["snapshot"]["player_gameplay"]
        .clone();
    assert!(
        public_pg
            .pointer("/agent_service_record/visible_custom_callsign")
            .is_none()
    );

    let mut transferred = server.world.snapshot();
    let claim = transferred.state.agent_claims.get_mut("a").unwrap();
    claim.claim_owner_id = "new_owner".into();
    claim.control_source.as_mut().unwrap().acquisition_sequence = 2;
    let journal = server.world.test_world().journal().clone();
    server
        .world
        .replace_test_world(crate::world::from_snapshot(transferred, journal).unwrap());
    let post_transfer = wire(&ViewerResponse::Snapshot {
        snapshot: server.compat_snapshot_for_session(&mut owner),
    })["snapshot"]["player_gameplay"]
        .clone();
    assert!(
        post_transfer
            .pointer("/agent_service_record/visible_custom_callsign")
            .is_none()
    );
}

#[test]
fn cliffhanger_window_bounds_and_owner_scoping() {
    let mut server = projection_server(false);
    let mut owner = register(&mut server);
    let mut other = RuntimeLiveSession::new();
    for (tick, expected_bps) in [
        (69, None),
        (70, Some(7_000)),
        (95, Some(9_500)),
        (100, None),
    ] {
        let mut snap = server.world.snapshot();
        snap.state.time = tick;
        snap.state.pending_recipe_jobs.insert(
            99,
            oasis7_world_state::RecipeJobState {
                industrial_root_ref: None,
                emergency_power_world_binding: None,
                committed_recipe_origin: None,
                job_id: 99,
                requester_agent_id: "a".into(),
                factory_id: "factory.smelter.mk1".into(),
                recipe_id: "refine_iron_ingot".into(),
                accepted_batches: 1,
                consume: vec![],
                produce: vec![],
                byproducts: vec![],
                power_required: 1,
                power_owner_agent_id: Some("a".into()),
                duration_ticks: 100,
                consume_ledger: oasis7_world_state::MaterialLedgerId::agent("a"),
                output_ledger: oasis7_world_state::MaterialLedgerId::agent("a"),
                bottleneck_tags: vec![],
                logistics_route_ids: vec![],
                logistics_path_ids: vec![],
                ready_at: 100,
            },
        );
        let journal = server.world.test_world().journal().clone();
        server
            .world
            .replace_test_world(crate::world::from_snapshot(snap, journal).unwrap());
        let pg = wire(&ViewerResponse::Snapshot {
            snapshot: server.compat_snapshot_for_session(&mut owner),
        })["snapshot"]["player_gameplay"]
            .clone();
        assert_eq!(
            pg.pointer("/next_dispatch_cliffhanger/progress_bps")
                .and_then(Value::as_u64),
            expected_bps,
            "tick={tick}"
        );
        let pub_pg = wire(&ViewerResponse::Snapshot {
            snapshot: server.compat_snapshot_for_session(&mut other),
        });
        assert!(
            pub_pg
                .pointer("/snapshot/player_gameplay/next_dispatch_cliffhanger")
                .is_none()
        );
    }
}

#[test]
fn async_relief_echoes_sanitized_and_feed_harvest_count() {
    use oasis7_agent_api::spatial_beacon::{
        EscrowBeaconSide, EscrowBeaconStatus, EscrowSettlementCurrency,
        SiteBeaconFulfilledReceiptV1, SpatialBeaconRegistryV1,
    };
    use oasis7_world_gameplay_projection::cliffhanger_and_relief_echo::ASYNC_RELIEF_ECHO_FORBIDDEN_KEYS;
    let mut server = projection_server(false);
    let mut owner = register(&mut server);
    server.advance_owner_acknowledged_seq("owner", "a");
    let mut snap = server.world.snapshot();
    let mut registry = SpatialBeaconRegistryV1::default();
    registry.fulfill_receipts_by_request.insert(
        "req-relief-1".into(),
        SiteBeaconFulfilledReceiptV1 {
            receipt_id: "rcpt-relief-1".into(),
            request_id: "req-relief-1".into(),
            beacon_id: "beacon-1".into(),
            site_id: "site-north".into(),
            location_id: "loc-north".into(),
            maker_owner_id: "owner".into(),
            taker_agent_id: "taker-secret-xyz".into(),
            taker_material_ledger: oasis7_world_state::MaterialLedgerId::agent("taker-secret-xyz"),
            side: EscrowBeaconSide::SellMaterial,
            material_kind: "iron_ingot".into(),
            filled_qty: 4,
            settlement_currency: EscrowSettlementCurrency::Electricity,
            unit_price_electricity_or_oc: 2,
            total_payment_settled: 8,
            previous_revision: 1,
            new_revision: 2,
            remaining_qty_after: 2,
            locked_escrow_balance_after: 4,
            slot_status_after: EscrowBeaconStatus::Active,
            conflict_exposure_enrolled: false,
            fulfilled_at_tick: 12,
        },
    );
    snap.state.store_spatial_beacon_registry(&registry);
    let journal = server.world.test_world().journal().clone();
    server
        .world
        .replace_test_world(crate::world::from_snapshot(snap, journal).unwrap());
    let pg = wire(&ViewerResponse::Snapshot {
        snapshot: server.compat_snapshot_for_session(&mut owner),
    })["snapshot"]["player_gameplay"]
        .clone();
    let echoes = pg["async_relief_echoes"].as_array().unwrap();
    assert_eq!(echoes.len(), 1);
    assert_eq!(echoes[0]["cumulative_unique_assisted_count"], 1);
    assert_eq!(echoes[0]["issues_ledger_reward"], false);
    assert_eq!(pg["harvest_unpack_header"]["relief_beacon_ack_count"], 1);
    let serialized = pg["async_relief_echoes"].to_string();
    assert!(!serialized.contains("taker-secret-xyz"));
    for key in ASYNC_RELIEF_ECHO_FORBIDDEN_KEYS {
        assert!(!serialized.contains(key), "forbidden key leaked: {key}");
    }
}

#[test]
fn signed_custom_callsign_roundtrips_journal_and_rejects_non_owner() {
    use crate::viewer::runtime_live::agency_control::{
        AGENCY_CONTROL_REQUEST_TYPE as KIND, ParsedAgencyControlFrame::ServiceRecordRequest,
        parse_agency_control_frame,
    };
    let mut s = projection_server(false);
    let mut owner = register(&mut s);
    let (o_sk, o_pk, i_sk) = (hex::encode([5; 32]), owner_test_key(), hex::encode([9; 32]));
    let i_pk = hex::encode(
        ed25519_dalek::SigningKey::from_bytes(&[9; 32])
            .verifying_key()
            .to_bytes(),
    );
    let send = |s: &mut ViewerRuntimeLiveServer, id, pid, pk, sk, cs, n| {
        let cmd = json!({"operation":"set_agent_custom_callsign","custom_callsign":cs});
        let auth = crate::viewer::auth::sign_agency_control_auth_proof_for_test(
            id,
            pid,
            pk,
            "a",
            &s.config.world_id,
            s.reorg_epoch,
            &cmd,
            n,
            pk,
            sk,
        )
        .unwrap();
        let raw = json!({"type":KIND,"request_id":id,"player_id":pid,"public_key":pk,"agent_id":"a","world_id":s.config.world_id,"reorg_epoch":s.reorg_epoch,"command":cmd,"auth":auth}).to_string();
        let ServiceRecordRequest(req) = parse_agency_control_frame(&raw) else {
            panic!()
        };
        s.handle_service_record_control_request(req)
    };
    assert_eq!(
        send(&mut s, "c1", "owner", &o_pk, &o_sk, "Vanguard", 8)
            .data
            .unwrap()["visible_custom_callsign"],
        "Vanguard"
    );
    let updated_world =
        crate::world::from_snapshot(s.world.snapshot(), s.world.test_world().journal().clone())
            .unwrap();
    s.world.replace_test_world(updated_world);
    let pg = wire(&ViewerResponse::Snapshot {
        snapshot: s.compat_snapshot_for_session(&mut owner),
    })["snapshot"]["player_gameplay"]
        .clone();
    assert_eq!(
        pg["agent_service_record"]["visible_custom_callsign"],
        "Vanguard"
    );
    assert_eq!(
        send(&mut s, "c2", "intruder", &i_pk, &i_sk, "X", 8).status,
        "error"
    );
    assert!(
        send(&mut s, "c3", "owner", &o_pk, &o_sk, "", 9)
            .data
            .unwrap()["visible_custom_callsign"]
            .is_null()
    );
}

#[test]
fn live_metal_hazard_and_low_battery_light_up_all_four_service_badges() {
    use oasis7_agent_api::spatial_beacon::{
        FragmentMaterialKind, SiteFragmentEnvironmentBindingV1, SpatialBeaconRegistryV1,
    };
    use oasis7_agent_api::world_action::{MaterialTransitPriority, ResourceKind};
    use oasis7_agent_api::world_geometry::ChunkCoord;
    use oasis7_runtime::DomainEvent::{MaterialTransferred, RecipeCompleted};
    let mut s = projection_server(false);
    let mut owner = register(&mut s);
    let (mut snap, mut jr) = (s.world.snapshot(), s.world.test_world().journal().clone());
    snap.state
        .agents
        .get_mut("a")
        .unwrap()
        .state
        .resources
        .set(ResourceKind::Electricity, 5)
        .unwrap();
    let mut reg = SpatialBeaconRegistryV1::default();
    let env = SiteFragmentEnvironmentBindingV1 {
        site_id: "s".into(),
        location_id: "l".into(),
        fragment_id: None,
        material: FragmentMaterialKind::Metal,
        chunk_coord: ChunkCoord { x: 0, y: 0, z: 0 },
        is_micro_depot: false,
        manifest_version: 1,
    };
    reg.site_environments.insert("s".into(), env);
    snap.state.store_spatial_beacon_registry(&reg);
    let (id, time) = (snap.last_event_id + 1, s.world.state().time);
    let (wl, al) = (
        oasis7_world_state::MaterialLedgerId::World,
        oasis7_world_state::MaterialLedgerId::agent("a"),
    );
    let ev1 = RecipeCompleted {
        committed_recipe_origin: None,
        job_id: 91,
        requester_agent_id: "a".into(),
        factory_id: "f".into(),
        recipe_id: "r".into(),
        accepted_batches: 1,
        produce: vec![oasis7_world_state::MaterialStack::new("iron_ingot", 1)],
        byproducts: vec![],
        output_ledger: wl.clone(),
        bottleneck_tags: vec![],
        logistics_route_ids: vec![],
        logistics_path_ids: vec![],
    };
    let ev2 = MaterialTransferred {
        transfer_id: None,
        requester_agent_id: "a".into(),
        from_ledger: wl,
        to_ledger: al,
        kind: "iron_ingot".into(),
        amount: 1,
        distance_km: 0,
        priority: MaterialTransitPriority::Standard,
        route_id: None,
    };
    for (off, ev) in [ev1, ev2].into_iter().enumerate() {
        jr.events.push(crate::runtime::WorldEvent {
            id: id + off as u64,
            time,
            caused_by: None,
            body: crate::runtime::WorldEventBody::Domain(ev),
        });
    }
    (snap.journal_len, snap.last_event_id) = (jr.events.len(), id + 1);
    snap.journal_commitment.clear();
    s.world
        .replace_test_world(crate::world::from_snapshot(snap, jr).unwrap());
    let pg = wire(&ViewerResponse::Snapshot {
        snapshot: s.compat_snapshot_for_session(&mut owner),
    })["snapshot"]["player_gameplay"]
        .clone();
    let st = &pg["agent_service_record"]["badge_state"];
    assert!(
        st["first_ingot_founder_tick"].is_u64()
            && st["high_radiation_completions"].as_u64().unwrap() >= 1
    );
    assert!(
        st["low_battery_clutch_returns"].as_u64().unwrap() >= 1
            && st["zero_loss_courier_streak"].as_u64().unwrap() >= 1
    );
    assert_eq!(
        pg["agent_service_record"]["badges"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
}
