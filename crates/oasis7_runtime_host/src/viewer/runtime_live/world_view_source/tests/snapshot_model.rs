use super::*;

#[test]
fn snapshot_model_borrows_published_state_before_recovery_and_drops_local_bindings() {
    let mut server = fixture();
    let mut mirror = server.world.state().clone();
    mirror
        .node_identity_bindings
        .insert("local".into(), "key".into());
    mirror
        .node_main_token_account_bindings
        .insert("local".into(), "account".into());
    server
        .world
        .replace_test_world(crate::world::new_with_state(mirror));

    let mut embedded = server.world.snapshot();
    let published = server.published_verified_service_view().unwrap();
    assert!(std::ptr::eq(
        server
            .published_snapshot_view(&mut embedded, false)
            .map(|view| &view.projection().state)
            .unwrap(),
        &published.projection().state
    ));
    // Ordinary pushes and scope snapshots do not run recovery afterwards.
    let mut outbound = server.compat_snapshot_for_session(&mut RuntimeLiveSession::new());
    let actual = outbound.runtime_snapshot.as_ref().unwrap();
    assert!(!actual.state.node_identity_bindings.contains_key("local"));
    assert!(
        !actual
            .state
            .node_main_token_account_bindings
            .contains_key("local")
    );
    assert!(
        server
            .world
            .state()
            .node_identity_bindings
            .contains_key("local")
    );
    assert_eq!(outbound.journal_len, embedded.journal_len);
    assert_eq!(outbound.next_action_id, embedded.next_action_id.max(1));
    assert_eq!(
        outbound.next_event_id,
        embedded.last_event_id.saturating_add(1).max(1)
    );
    assert_eq!(
        outbound.chain_resource_manifest,
        embedded.chain_resource_manifest
    );
    assert!(
        server
            .initial_snapshot_recovery(Some(&outbound))
            .unwrap()
            .is_some()
    );

    // Recovery must verify the exact transmitted data, never repair a
    // mutated wire state after model construction.
    outbound
        .runtime_snapshot
        .as_mut()
        .unwrap()
        .state
        .node_identity_bindings
        .insert("local".into(), "forged".into());
    assert!(
        server
            .initial_snapshot_recovery(Some(&outbound))
            .unwrap()
            .is_none()
    );
}

#[test]
fn displaced_snapshot_state_is_only_available_for_public_rendering() {
    let mut server = fixture_owned(41, 1, false, true);
    replace_session_view_from_provider_read(&mut server, "newer-owner-revoked");
    let mut embedded = server.world.snapshot();
    let mut session = RuntimeLiveSession::new();
    let audience = server.snapshot_audience(&mut session);
    assert!(server.prepare_session_snapshot(audience).is_none());
    assert!(
        server
            .published_snapshot_view(&mut embedded, false)
            .is_none()
    );
    assert!(std::ptr::eq(
        server
            .published_snapshot_view(&mut embedded, true)
            .map(|view| &view.projection().state)
            .unwrap(),
        &server
            .displaced_snapshot_recovery_view()
            .unwrap()
            .projection()
            .state
    ));
}

#[test]
fn rejected_snapshot_source_keeps_both_original_mirror_bindings() {
    let server = fixture();
    let mut embedded = server.world.snapshot();
    embedded.state.reputation_scores.insert("a".into(), 20);
    embedded
        .state
        .node_identity_bindings
        .insert("local".into(), "key".into());
    embedded
        .state
        .node_main_token_account_bindings
        .insert("local".into(), "account".into());
    let before = embedded.state.clone();
    assert!(
        server
            .published_snapshot_view(&mut embedded, true)
            .is_none()
    );
    assert!(embedded.state == before);
}

#[test]
fn recovery_rejects_drift_even_if_both_wire_layers_agree() {
    let mut server = fixture_bound(41, 1, false);
    let original = server.compat_snapshot_for_session(&mut RuntimeLiveSession::new());
    assert!(
        server
            .initial_snapshot_recovery(Some(&original))
            .unwrap()
            .is_some()
    );
    for fault in [
        "outer-journal",
        "outer-event",
        "outer-action",
        "outer-manifest",
        "outer-delta",
        "journal",
        "commitment",
        "event",
        "event-era",
        "action",
        "action-era",
        "manifest",
        "delta",
    ] {
        let mut wire = original.clone();
        let runtime = wire.runtime_snapshot.as_mut().unwrap();
        match fault {
            "outer-journal" => wire.journal_len += 1,
            "outer-event" => wire.next_event_id += 1,
            "outer-action" => wire.next_action_id += 1,
            "outer-manifest" => wire.chain_resource_manifest.manifest_height += 1,
            "outer-delta" => wire.latest_chain_resource_delta.delta_id.push('x'),
            "journal" => {
                runtime.journal_len += 1;
                wire.journal_len = runtime.journal_len;
            }
            "commitment" => runtime.journal_commitment.push('x'),
            "event" => {
                runtime.last_event_id += 1;
                wire.next_event_id = runtime.last_event_id + 1;
            }
            "event-era" => runtime.event_id_era += 1,
            "action" => {
                runtime.next_action_id += 2;
                wire.next_action_id = runtime.next_action_id;
            }
            "action-era" => runtime.action_id_era += 1,
            "manifest" => {
                runtime.chain_resource_manifest.manifest_height += 1;
                wire.chain_resource_manifest = runtime.chain_resource_manifest.clone();
            }
            "delta" => {
                wire.latest_chain_resource_delta.delta_id.push('x');
                runtime.latest_chain_resource_delta =
                    Some(wire.latest_chain_resource_delta.clone());
            }
            _ => unreachable!(),
        }
        assert!(
            server
                .initial_snapshot_recovery(Some(&wire))
                .unwrap()
                .is_none(),
            "{fault}"
        );
    }
}

#[test]
fn metadata_drift_refuses_published_render_before_mutating_bindings() {
    let server = fixture();
    let mut runtime = server.world.snapshot();
    runtime.next_action_id += 1;
    runtime
        .state
        .node_identity_bindings
        .insert("local".into(), "key".into());
    let before = runtime.clone();
    assert!(
        server
            .published_snapshot_view(&mut runtime, false)
            .is_none()
    );
    assert!(runtime == before);
}

#[test]
fn working_rereads_cannot_reuse_displaced_recovery_evidence() {
    use super::public_history::edited_view;

    let mut server = fixture_owned(41, 1, false, true);
    let original = server.published_verified_service_view().unwrap().clone();
    let wire = server.compat_snapshot_for_session(&mut RuntimeLiveSession::new());
    let key = owner_test_key();
    assert!(!original.projection().state.starter_oc_claims.is_empty());
    for replacement in [
        edited_view(&server, |reply| reply.view.state.starter_oc_claims.clear()),
        edited_view(&server, |reply| {
            reply.version.projection_revision.push_str("-next")
        }),
        edited_view(&server, |reply| reply.continuation.era += 1),
        edited_view(&server, |reply| {
            reply.continuation.stream_id.push_str("-other")
        }),
    ] {
        // A second identical read must still compare against the publication.
        for _ in 0..2 {
            server.replace_working_service_view(replacement.clone());
            assert!(server.configured_verified_service_view().is_some());
            assert!(server.published_verified_service_view().is_none());
            assert!(server.session_recovery_point("owner", Some(&key)).is_err());
            assert!(server.initial_snapshot_recovery(None).unwrap().is_none());
            assert!(
                server
                    .initial_snapshot_recovery(Some(&wire))
                    .unwrap()
                    .is_none()
            );
        }
        server.replace_working_service_view(original.clone());
        let (cursor, tick) = server.session_recovery_point("owner", Some(&key)).unwrap();
        assert_eq!(
            (cursor.snapshot_height, cursor.log_cursor, tick),
            (41, 1, 0)
        );
        assert!(
            server
                .initial_snapshot_recovery(Some(&wire))
                .unwrap()
                .is_some()
        );
    }
}

#[test]
fn same_cursor_provider_read_cannot_transfer_publication_to_a_new_reader() {
    let mut server = fixture();
    let wire = server.compat_snapshot_for_session(&mut RuntimeLiveSession::new());
    replace_session_view_from_provider_read(&mut server, "same-published-cut");
    assert!(
        server
            .initial_snapshot_recovery(Some(&wire))
            .unwrap()
            .is_some()
    );
    server
        .config
        .world_service
        .as_mut()
        .unwrap()
        .read_private_key_hex = hex::encode([8; 32]);
    replace_session_view_from_provider_read(&mut server, "same-published-cut");
    assert!(server.published_verified_service_view().is_none());
    assert!(
        server
            .initial_snapshot_recovery(Some(&wire))
            .unwrap()
            .is_none()
    );
    assert!(server.initial_snapshot_recovery(None).unwrap().is_none());

    // The ordinary unchanged path tolerates unplayable worlds. A different
    // reader must still match every field of the original installation.
    let mismatched = super::super::super::chain_link::PreparedChainLinkedRuntimeUpdate {
        repeated_read: false,
        verified_view: super::public_history::edited_view(&server, |reply| {
            reply.view.state.agents.clear();
        }),
        service_events: Vec::new(),
        intent_results: Vec::new(),
        participant_admission_active: None,
    };
    let dispatch = server
        .apply_chain_linked_runtime_update(mismatched, &mut RuntimeLiveSession::new())
        .unwrap();
    assert!(!dispatch.advanced && dispatch.responses.is_empty());
    assert!(server.published_verified_service_view().is_none());
    assert!(
        server
            .initial_snapshot_recovery(Some(&wire))
            .unwrap()
            .is_none()
    );
}

#[test]
fn same_height_repair_restores_snapshot_bytes_cursor_and_candidate_root() {
    use super::super::super::authoritative::compute_runtime_snapshot_hash;
    use super::super::super::chain_link::PreparedChainLinkedRuntimeUpdate;

    let mut server = fixture_bound(41, 1, false);
    let mut session = RuntimeLiveSession::new();
    let before = server.compat_snapshot_for_session(&mut session);
    let view = server.published_verified_service_view().unwrap().clone();
    let prepared =
        PreparedChainLinkedRuntimeUpdate::service_read(None, None, view, Vec::new(), Vec::new());
    // Keep the former buffered commitment as an independent oracle for
    // compatibility frames and persisted rollback receipts.
    let snapshot =
        crate::world::new_with_state(prepared.verified_view.projection().state.clone()).snapshot();
    let expected_root = crate::runtime::blake3_hex(&serde_json::to_vec(&snapshot).unwrap());
    assert_eq!(
        compute_runtime_snapshot_hash(&snapshot).unwrap(),
        expected_root
    );

    // The local world has changed since the read. Compatibility output must
    // describe the current embedded snapshot without acknowledging it.
    server.world.test_world_mut().step().unwrap();
    let drift = server.compat_snapshot_for_session(&mut session);
    let embedded = drift.runtime_snapshot.as_ref().unwrap();
    assert_ne!(drift.time, before.time);
    assert_eq!(drift.journal_len, embedded.journal_len);
    assert_eq!(
        drift.next_event_id,
        embedded.last_event_id.saturating_add(1).max(1)
    );
    assert_eq!(drift.next_action_id, embedded.next_action_id.max(1));
    assert_eq!(
        drift.chain_resource_manifest,
        embedded.chain_resource_manifest
    );
    assert_eq!(
        drift.latest_chain_resource_delta,
        embedded
            .latest_chain_resource_delta
            .clone()
            .unwrap_or_default()
    );
    assert!(
        server
            .initial_snapshot_recovery(Some(&drift))
            .unwrap()
            .is_none()
    );
    assert_ne!(
        compute_runtime_snapshot_hash(&server.world.snapshot()).unwrap(),
        expected_root
    );

    session.subscribed.insert(ViewerStream::Snapshot);
    let dispatch = server
        .apply_chain_linked_runtime_update(prepared, &mut session)
        .unwrap();
    assert!(dispatch.advanced);
    let [ViewerResponse::Snapshot { snapshot }] = dispatch.responses.as_slice() else {
        panic!("repair should emit one subscribed snapshot");
    };
    assert_eq!(
        server.authoritative_batches.back().unwrap().state_root,
        expected_root
    );
    assert_eq!(
        compute_runtime_snapshot_hash(&server.world.snapshot()).unwrap(),
        expected_root
    );
    assert!(serde_json::to_vec(snapshot).unwrap() == serde_json::to_vec(&before).unwrap());
    let (cursor, tick) = server
        .initial_snapshot_recovery(Some(snapshot))
        .unwrap()
        .unwrap();
    assert_eq!(tick, before.time);
    assert_eq!(cursor.snapshot_hash, "root");
    assert_eq!(cursor.snapshot_height, 41);
    assert_eq!(cursor.log_cursor, 1);
}

#[test]
fn empty_same_height_candidate_cannot_replace_playable_installation() {
    let mut server = fixture();
    let original = server.world.snapshot();
    assert!(original.state.agents.contains_key("a"));
    let batch = server.next_authoritative_batch_id;
    let update = super::super::super::chain_link::PreparedChainLinkedRuntimeUpdate {
        repeated_read: false,
        verified_view: super::public_history::edited_view(&server, |reply| {
            reply.view.state = crate::runtime::WorldState::default();
        }),
        service_events: Vec::new(),
        intent_results: Vec::new(),
        participant_admission_active: None,
    };
    let mut session = RuntimeLiveSession::new();
    session.subscribed.insert(ViewerStream::Snapshot);
    let result = server
        .apply_chain_linked_runtime_update(update, &mut session)
        .unwrap();
    assert!(!result.advanced && result.responses.is_empty());
    assert!(server.world.snapshot() == original);
    assert_eq!(server.next_authoritative_batch_id, batch);
}

fn completed_service_intent(
    scope: &str,
    agent: &str,
    world: &str,
    epoch: u64,
) -> ViewerRuntimeLiveServer {
    let mut server = fixture_owned(1, 1, false, true);
    server
        .session_policy
        .register_session("owner", &owner_test_key())
        .unwrap();
    server.config.world_service.as_mut().unwrap().scope_id = scope.into();
    let view = public_history::edited_view(&server, |reply| {
        reply.version.visibility_scope = scope.into();
        reply.version.commit.binding.reorg_generation = 7;
        reply.continuation.commit = reply.version.commit.clone();
        reply.continuation.scope_id = scope.into();
        reply.view.state.agents.get_mut("a").unwrap().intent = Some(
            serde_json::from_value(serde_json::json!({
                "schema_version": 2, "agent_id": agent, "intent_id": "complete",
                "kind": "goal", "summary": "Signed goal", "status": "completed",
                "source": "player", "logical_time": 0, "event_seq": 4, "updated_at": 0,
                "world_id": world, "reorg_epoch": epoch,
                "effect_intent_id": "effect-intent-v2:test", "receipt_ref": "world-event:3"
            }))
            .unwrap(),
        );
    });
    server
        .world
        .replace_test_world(crate::world::new_with_state(
            view.projection().state.clone(),
        ));
    server.install_test_recovery_view(view);
    server
}

#[test]
fn player_intent_requires_matching_publication_and_never_borrows_mirror_receipts() {
    let mut server = completed_service_intent("agent:a", "a", "view-world", 7);
    assert_ne!(server.reorg_epoch, 7);
    // Even a matching local hint does not authorize the host-only read model.
    server
        .llm_sidecar
        .agent_player_bindings
        .insert("a".into(), "owner".into());
    let current = server
        .compat_snapshot(Some("owner"))
        .player_gameplay
        .unwrap()
        .primary_intent
        .unwrap();
    assert_eq!(current.status, "completed");
    assert_eq!(current.message.as_deref(), Some("Signed goal"));
    assert!(current.receipt_ref.is_none());
    assert!(current.agency_read_model.is_none());

    let mut state = server.world.state().clone();
    state
        .agents
        .get_mut("a")
        .unwrap()
        .intent
        .as_mut()
        .unwrap()
        .summary = "Mirror only".into();
    server
        .world
        .replace_test_world(crate::world::new_with_state(state));
    assert!(
        server
            .compat_snapshot(Some("owner"))
            .player_gameplay
            .unwrap()
            .primary_intent
            .is_none()
    );
}

#[test]
fn service_primary_intent_refuses_cross_audience_agent_and_world() {
    for (scope, agent, world, epoch) in [
        ("public", "a", "view-world", 7),
        ("agent:b", "a", "view-world", 7),
        ("agent:a", "b", "view-world", 7),
        ("agent:a", "a", "another-world", 7),
        ("agent:a", "a", "view-world", 0),
    ] {
        let mut server = completed_service_intent(scope, agent, world, epoch);
        assert!(
            server
                .compat_snapshot(Some("owner"))
                .player_gameplay
                .unwrap()
                .primary_intent
                .is_none()
        );
    }
}

#[test]
fn same_cursor_with_different_playable_state_cannot_replace_the_published_cut() {
    use super::super::super::chain_link::PreparedChainLinkedRuntimeUpdate;
    let mut server = fixture_bound(41, 1, false);
    let published = server.published_verified_service_view().unwrap().clone();
    for conflicting in [
        super::public_history::edited_view(&server, |reply| {
            reply.view.state.reputation_scores.insert("drift".into(), 1);
        }),
        super::public_history::edited_view(&server, |reply| {
            reply.logical_tick += 1;
            reply.view.state.time = reply.logical_tick;
        }),
        super::public_history::edited_view(&server, |reply| {
            reply.version.projection_revision.push_str("-changed");
            reply.view.state.reputation_scores.insert("drift".into(), 1);
        }),
    ] {
        let prepared = PreparedChainLinkedRuntimeUpdate::service_read(
            server.configured_service_reader(),
            Some(&published),
            conflicting,
            vec![],
            vec![],
        );
        let batch = server.next_authoritative_batch_id;
        let result = server
            .apply_chain_linked_runtime_update(prepared, &mut RuntimeLiveSession::new())
            .unwrap();
        assert!(!result.advanced && result.responses.is_empty());
        assert_eq!(server.next_authoritative_batch_id, batch);
        assert!(std::ptr::eq(
            server
                .published_verified_service_view()
                .unwrap()
                .projection(),
            published.projection()
        ));
        assert!(!server.world.state().reputation_scores.contains_key("drift"));
        assert_eq!(server.world.state().time, published.logical_tick());
    }
}

#[test]
fn commit_only_update_retains_installed_agent_and_advances_player_recovery() {
    use super::super::super::chain_link::PreparedChainLinkedRuntimeUpdate;
    let mut server = fixture_bound(41, 1, false);
    let agent = std::ptr::from_ref(&server.world.state().agents["a"]);
    let next = super::public_history::edited_view(&server, |reply| {
        reply.version.commit.position += 1;
        reply.continuation.commit = reply.version.commit.clone();
    });
    let prepared = PreparedChainLinkedRuntimeUpdate::service_read(
        server.configured_service_reader(),
        server.verified_world_view.as_ref(),
        next,
        vec![],
        vec![],
    );
    let result = server
        .apply_chain_linked_runtime_update(prepared, &mut RuntimeLiveSession::new())
        .unwrap();
    assert!(result.advanced);
    assert_eq!(agent, std::ptr::from_ref(&server.world.state().agents["a"]));
    let mut full = server.compat_snapshot(None);
    let (cursor, tick) = server
        .initial_snapshot_recovery(Some(&full))
        .unwrap()
        .unwrap();
    assert_eq!(
        (cursor.snapshot_height, cursor.log_cursor, tick),
        (42, 1, 0)
    );
    full.runtime_snapshot.as_mut().unwrap().action_id_era += 1;
    assert!(
        server
            .initial_snapshot_recovery(Some(&full))
            .unwrap()
            .is_none()
    );
}

#[test]
fn owner_ack_requires_a_visible_event_in_the_active_publication() {
    let mut server = completed_service_intent("agent:a", "a", "view-world", 7);
    server.advance_owner_acknowledged_seq("owner", "a");
    assert_eq!(server.published_owner_ack("owner", "a"), None);
    let view = public_history::edited_view(&server, |reply| {
        reply.continuation.sequence = 8;
        reply.view.events = vec![crate::runtime::WorldEvent {
            id: 3,
            time: 0,
            caused_by: None,
            body: crate::runtime::WorldEventBody::Domain(
                crate::runtime::DomainEvent::AgentRegistered {
                    registration_contract_version: 0,
                    agent_id: "a".into(),
                    pos: crate::GeoPos::new(1, 2, 3),
                },
            ),
        }];
    });
    server.install_test_recovery_view(view);
    server.advance_owner_acknowledged_seq("other", "a");
    server.advance_owner_acknowledged_seq("owner", "other");
    assert_eq!(server.published_owner_ack("owner", "a"), None);
    server.advance_owner_acknowledged_seq("owner", "a");
    assert_eq!(server.published_owner_ack("owner", "a"), Some(3));
    assert_eq!(server.published_owner_ack("other", "a"), None);
    assert_eq!(server.published_owner_ack("owner", "other"), None);
    assert!(server.owner_acknowledged_event_seq.is_empty());
    server
        .config
        .world_service
        .as_mut()
        .unwrap()
        .read_private_key_hex = hex::encode([8; 32]);
    let rotated = public_history::edited_view(&server, |_| {});
    let update = super::super::super::chain_link::PreparedChainLinkedRuntimeUpdate::service_read(
        None,
        None,
        rotated,
        vec![],
        vec![],
    );
    server
        .apply_chain_linked_runtime_update(update, &mut RuntimeLiveSession::new())
        .unwrap();
    assert!(server.published_verified_service_view().is_some());
    assert_eq!(server.published_owner_ack("owner", "a"), None);
    server.advance_owner_acknowledged_seq("owner", "a");
    assert_eq!(server.published_owner_ack("owner", "a"), Some(3));
    let next = public_history::edited_view(&server, |reply| {
        reply.continuation.era += 1;
    });
    server.install_test_recovery_view(next);
    assert_eq!(server.published_owner_ack("owner", "a"), None);
    server.last_chain_committed_height += 1;
    server.advance_owner_acknowledged_seq("owner", "a");
    server.last_chain_committed_height -= 1;
    assert_eq!(server.published_owner_ack("owner", "a"), None);
}

#[test]
fn only_recipe_completion_installs_the_published_batch_binding() {
    for recipe in [false, true] {
        use super::super::super::chain_link::PreparedChainLinkedRuntimeUpdate;
        let mut server = fixture();
        let mut source = server.world.test_world().clone();
        source
            .bind_cognition_runtime("view-world", "branch", 0, None, "pending", 0)
            .unwrap();
        let binding = source.current_cognition_runtime_binding().unwrap();
        let view = public_history::edited_view(&server, |reply| {
            let execution = &mut reply.version.commit.binding;
            execution.governing_manifest_ref = binding.runtime_manifest_hash.to_string();
            execution.finality_ref = oasis7_client_api::world_service::request_digest(
                "finality",
                &(
                    binding.finality_epoch,
                    &binding.finality_status,
                    &binding.finality_block_hash,
                ),
            )
            .unwrap();
            reply.continuation.commit = reply.version.commit.clone();
            reply.view.runtime_binding = Some(binding.clone());
            reply.view.events = vec![crate::runtime::WorldEvent {
                id: 1,
                time: reply.logical_tick,
                caused_by: None,
                body: crate::runtime::WorldEventBody::Domain(if recipe {
                    crate::runtime::DomainEvent::RecipeCompleted {
                        committed_recipe_origin: None,
                        job_id: 7,
                        requester_agent_id: "a".into(),
                        factory_id: "factory-smelter".into(),
                        recipe_id: "recipe.iron-ingot".into(),
                        accepted_batches: 1,
                        produce: vec![],
                        byproducts: vec![],
                        output_ledger: crate::runtime::MaterialLedgerId::world(),
                        bottleneck_tags: vec![],
                        logistics_route_ids: vec![],
                        logistics_path_ids: vec![],
                    }
                } else {
                    crate::runtime::DomainEvent::AgentRegistered {
                        registration_contract_version: 0,
                        agent_id: "a".into(),
                        pos: crate::GeoPos::new(1, 2, 3),
                    }
                }),
            }];
        });
        // Install the signed reply as the first publication. Its execution
        // binding is outside WorldState and cannot be rehydrated from the mirror.
        server.published_recovery_projection = None;
        server.verified_world_view = None;
        server.last_chain_committed_height = 0;
        let prepared = PreparedChainLinkedRuntimeUpdate::service_read(
            None,
            None,
            view.clone(),
            view.projection().events.clone(),
            Vec::new(),
        );
        let dispatch = server
            .apply_chain_linked_runtime_update(prepared, &mut RuntimeLiveSession::new())
            .unwrap();
        assert!(dispatch.advanced);
        assert_eq!(
            server.llm_sidecar.provider_test_binding(),
            recipe.then_some(binding)
        );
        assert_eq!(
            server.authoritative_batches.back().unwrap().commit_tick,
            view.logical_tick()
        );
    }
}
