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
    server.world = oasis7_runtime_host::world::new_with_state(mirror);

    let mut embedded = server.world.snapshot();
    let published = server.published_verified_service_view().unwrap();
    assert!(std::ptr::eq(
        server
            .published_snapshot_state(&mut embedded, false)
            .unwrap()
            .0,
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
    assert!(
        server
            .published_snapshot_state(&mut embedded, false)
            .is_none()
    );
    assert!(std::ptr::eq(
        server
            .published_snapshot_state(&mut embedded, true)
            .unwrap()
            .0,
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
            .published_snapshot_state(&mut embedded, true)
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
            .published_snapshot_state(&mut runtime, false)
            .is_none()
    );
    assert!(runtime == before);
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
        committed_height: server.last_chain_committed_height,
        world: oasis7_runtime_host::world::new_with_state(crate::runtime::WorldState::default())
            .into(),
        verified_view: server.verified_world_view.as_ref().unwrap().clone(),
        service_events: Vec::new(),
        intent_results: Vec::new(),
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
