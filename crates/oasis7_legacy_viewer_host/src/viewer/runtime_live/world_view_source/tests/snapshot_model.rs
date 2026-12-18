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
    assert!(
        server
            .published_snapshot_state(&mut embedded, false)
            .is_none()
    );
    assert!(std::ptr::eq(
        server
            .published_snapshot_state(&mut embedded, true)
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
            .published_snapshot_state(&mut embedded, true)
            .is_none()
    );
    assert!(embedded.state == before);
}
