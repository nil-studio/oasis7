use super::*;

#[test]
fn protected_tcp_signer_workers_apply_transition_and_continue_after_node_restart() {
    let root = PrivateRoot::new();
    let mut identities = identities();
    let mut mesh = socket_handoff::ReservedMesh::new(identities.len());
    let mut nodes = identities
        .iter()
        .take(5)
        .enumerate()
        .map(|(index, identity)| mesh.node(identity, index, root.path()))
        .collect::<Vec<_>>();

    for (index, node) in nodes.iter_mut().enumerate() {
        if let Err(error) = node.start() {
            let service_errors = identities
                .iter()
                .enumerate()
                .map(|(identity_index, identity)| {
                    (identity_index, identity.provider.server.errors())
                })
                .collect::<Vec<_>>();
            panic!(
                "start actual protected BFT V2 worker {index}: {error}; provider service errors: {service_errors:?}"
            );
        }
    }
    wait_all_height(
        &nodes,
        &identities,
        ACTIVATION_HEIGHT,
        "4-to-5 set activation",
    );

    let removed = identities
        .iter()
        .position(|identity| identity.seed == 14)
        .unwrap();
    assert!(nodes[removed].bft_v2_status().expect("V2 status").running);
    assert!(
        !nodes[removed]
            .bft_v2_status()
            .expect("V2 status")
            .local_validator_active
    );

    let late_index = identities
        .iter()
        .position(|identity| identity.seed == 16)
        .expect("late validator identity");
    let before_late_join = identities[late_index].provider.backend.snapshot().state;
    assert!(before_late_join.history.is_empty());
    assert!(before_late_join.journal.is_none());
    assert!(before_late_join.install_receipts.is_empty());

    // This validator was offline through the h+1 confirmation. It must catch
    // up from the real gossip history before the provider permits activation.
    // Fail only the install CAS to prove the Node remains stopped with a
    // durable pending intent and no signature-capable receipt.
    identities[late_index]
        .provider
        .server
        .fail_next_complete_transition_install();
    mesh.fresh(late_index);
    mesh.refresh_live_peers(&mut nodes);
    let mut failed_late = mesh.node(&identities[late_index], late_index, root.path());
    failed_late
        .start()
        .expect("late validator starts in read-only history catch-up mode");
    let failed_snapshot = wait_node_stopped(&failed_late, "late validator install failure");
    assert!(
        failed_snapshot
            .last_error
            .as_deref()
            .is_some_and(|error| error.contains("complete BFT V2 transition install")),
        "late catch-up must stop on the failed protected install, got {:?}",
        failed_snapshot.last_error
    );
    failed_late
        .stop()
        .expect("join stopped late validator worker");
    let failed_install_state = identities[late_index].provider.backend.snapshot().state;
    let pending_install = failed_install_state
        .pending_install
        .as_ref()
        .expect("failed install leaves its exact intent pending");
    assert_eq!(pending_install.body.activation_height, ACTIVATION_HEIGHT);
    let pending_request_id = pending_install.body.request_id.clone();
    let failed_activation_journal = failed_install_state
        .journal
        .as_ref()
        .expect("failed install retains the restored activation-height journal");
    assert_eq!(failed_activation_journal.height, ACTIVATION_HEIGHT);
    assert!(failed_activation_journal.height_started_at_ms.is_none());
    assert!(failed_activation_journal.events().is_empty());
    assert!(failed_activation_journal.pending_proposal_intent.is_none());
    assert!(failed_activation_journal.pending_vote_intent.is_none());
    assert!(failed_activation_journal.pending_commit.is_none());
    assert!(failed_install_state.install_receipts.is_empty());
    assert_eq!(
        failed_install_state.history.len(),
        ACTIVATION_HEIGHT as usize - 1,
        "late validator must stop at the h+1 confirmation before activation"
    );

    // The next completion commits remotely but loses the TCP reply. Startup
    // must fail closed for that attempt; a further restart recovers the exact
    // receipt rather than creating a new installation decision. The failed
    // CAS poisoned its service, so an explicit test operator must first stop
    // every old session and fence only the lease metadata. The same pending
    // request and signer state survive that external action.
    let before_operator_fence = identities[late_index].provider.backend.snapshot();
    let expected_generation = before_operator_fence.lease_generation;
    assert!(!before_operator_fence.lease_token_digest.is_empty());
    let late_seed = identities[late_index].seed;
    let requester_seed = late_seed + 40;
    let provider_seed = late_seed + 80;
    identities[late_index]
        .provider
        .operator_fence_and_restart_for_test(
            expected_generation,
            SigningKey::from_bytes(&[requester_seed; 32]),
            SigningKey::from_bytes(&[provider_seed; 32]),
            vec![SigningKey::from_bytes(&[late_seed; 32])],
        )
        .expect("explicitly fence the stopped poisoned service for the test");
    let after_operator_fence = identities[late_index].provider.backend.snapshot();
    assert_eq!(after_operator_fence.state, before_operator_fence.state);
    assert_eq!(
        after_operator_fence.protected_time_floor_ms,
        before_operator_fence.protected_time_floor_ms
    );
    assert_eq!(
        after_operator_fence.lease_generation,
        expected_generation + 1
    );
    assert!(after_operator_fence.lease_token_digest.is_empty());
    assert_eq!(
        after_operator_fence
            .state
            .pending_install
            .as_ref()
            .map(|intent| intent.body.request_id.as_str()),
        Some(pending_request_id.as_str()),
        "external test fencing must preserve the original pending install identity"
    );

    identities[late_index]
        .provider
        .server
        .drop_next_complete_transition_install_reply();
    mesh.fresh(late_index);
    mesh.refresh_live_peers(&mut nodes);
    let mut lost_reply = mesh.node(&identities[late_index], late_index, root.path());
    let lost_reply_error = match lost_reply.start() {
        Ok(()) => panic!("startup cannot claim an install whose completion reply was lost"),
        Err(error) => error,
    };
    drop(lost_reply); // A pre-bind startup failure still owns its offered socket.
    // TCP close only requests release. The provider's connection thread must
    // durably acknowledge the rotated lease before a new startup can acquire.
    let release_deadline = Instant::now() + Duration::from_secs(3);
    while !identities[late_index]
        .provider
        .backend
        .snapshot()
        .lease_token_digest
        .is_empty()
    {
        assert!(
            Instant::now() < release_deadline,
            "lost-reply signer lease did not release; provider errors={:?}",
            identities[late_index].provider.server.errors()
        );
        thread::sleep(Duration::from_millis(5));
    }
    let committed_install_state = identities[late_index].provider.backend.snapshot().state;
    assert!(
        committed_install_state.pending_install.is_none(),
        "a committed lost reply must leave the original receipt and clear pending; startup error={lost_reply_error:?}, provider service errors={:?}, provider state={committed_install_state:?}",
        identities[late_index].provider.server.errors()
    );
    let recovered_receipt = committed_install_state
        .install_receipt_for_request(&pending_request_id)
        .expect("lost reply leaves the original durable receipt")
        .clone();

    mesh.fresh(late_index);
    mesh.refresh_live_peers(&mut nodes);
    let mut late_node = mesh.node(&identities[late_index], late_index, root.path());
    late_node
        .start()
        .expect("startup recovers the exact protected install receipt");
    wait_node_height(
        &late_node,
        ACTIVATION_HEIGHT,
        "late validator activation catch-up",
    );
    let recovered_status = late_node.bft_v2_status().expect("late validator status");
    assert!(recovered_status.local_validator_active);
    assert!(recovered_status.committed_height >= ACTIVATION_HEIGHT);
    let retried_state = identities[late_index].provider.backend.snapshot().state;
    assert_eq!(
        retried_state.install_receipt_for_request(&pending_request_id),
        Some(&recovered_receipt),
        "restart must retain the original receipt byte-for-byte"
    );

    let beyond_confirmation_height = ACTIVATION_HEIGHT + 2;
    wait_all_height(
        &nodes,
        &identities,
        beyond_confirmation_height,
        "post-activation history before cold restart",
    );
    wait_node_height(
        &late_node,
        beyond_confirmation_height,
        "late validator history before cold restart",
    );
    let late_tip_height = u64::try_from(
        identities[late_index]
            .provider
            .backend
            .snapshot()
            .state
            .history
            .len(),
    )
    .expect("bounded late validator history");
    assert!(late_tip_height >= beyond_confirmation_height);
    assert_eq!(
        recovered_receipt.body.installed_head_height,
        ACTIVATION_HEIGHT - 1,
        "the receipt is anchored at the h+1 confirmation"
    );
    assert!(
        recovered_receipt.body.installed_head_height < late_tip_height,
        "cold startup must recover the old confirmation receipt from a later verified tip"
    );

    stop_all(&mut nodes);
    late_node
        .stop()
        .expect("stop late validator after catch-up");
    let stopped_states = identities
        .iter()
        .map(|identity| identity.provider.backend.snapshot().state)
        .collect::<Vec<_>>();
    let stopped_signing_height = stopped_states
        .iter()
        .filter_map(|state| state.journal.as_ref().map(|journal| journal.height))
        .max()
        .unwrap_or(0);
    let histories = stopped_states
        .into_iter()
        .map(|state| state.history)
        .collect::<Vec<_>>();
    let (tip_index, tip_history) = histories
        .iter()
        .enumerate()
        .max_by_key(|(_, history)| history.len())
        .expect("at least one protected signer history");
    let tip_height = u64::try_from(tip_history.len()).expect("bounded test history");
    assert!(tip_height >= ACTIVATION_HEIGHT);
    verify_certificates(&identities[tip_index].binding, tip_history, tip_height);

    for identity in &identities[4..6] {
        let checkpoint = identity.provider.backend.snapshot();
        assert!(
            checkpoint.state.install_receipts.iter().any(|receipt| {
                receipt.body.activation_height == ACTIVATION_HEIGHT
                    && receipt.body.active_validator_set_hash
                        == BftValidatorSetV2::new(scope(), validators(&[11, 12, 13, 15, 16]))
                            .unwrap()
                            .set_hash()
            }),
            "new validator {} must have a protected install receipt before activation signing",
            identity.id
        );
    }

    let removed_state: BftSignerStateV2 = identities[removed].provider.backend.snapshot().state;
    assert!(
        removed_state.journal.is_none(),
        "removed member must be read-only"
    );
    for certificate in removed_state
        .history
        .iter()
        .filter(|certificate| certificate.proposal.block.height >= ACTIVATION_HEIGHT)
    {
        assert!(
            certificate
                .precommits
                .iter()
                .all(|vote| vote.validator_id != identities[removed].id)
        );
    }

    // Restart exactly two old-set validators and both new-set validators.
    // A QC can omit any one member of a larger set, and a signer need not have
    // received its own QC yet, so select the freshest history holder as a
    // source and let ordinary history catch-up reconcile differing prefixes.
    let mut restart_indices = vec![4, 5];
    let mut old_active = vec![0, 1, 2];
    if tip_index < 3 {
        old_active.retain(|index| *index != tip_index);
        restart_indices.push(tip_index);
        restart_indices.push(old_active[0]);
    } else {
        restart_indices.extend(old_active.into_iter().take(2));
    }
    if tip_index == removed {
        restart_indices.push(removed);
    }
    restart_indices.sort_unstable();
    restart_indices.dedup();
    assert_eq!(
        restart_indices
            .iter()
            .filter(|index| **index != removed)
            .count(),
        4,
        "restart exactly two old and both new active validators"
    );
    assert!(restart_indices.contains(&tip_index));
    // A stopped member's signed, uncommitted vote may be replayed by a peer.
    // Require a height beyond every protected journal, so the four restarted
    // members must supply fresh votes, including both newly installed members.
    let next_height = tip_height
        .max(stopped_signing_height)
        .checked_add(1)
        .expect("test height bound");
    let next_height_index = usize::try_from(next_height).expect("test height fits usize");
    assert!(
        histories
            .iter()
            .all(|history| history.len() < next_height_index),
        "height {next_height} must not exist before the Node restart"
    );

    // Reopen the four active validators. If the freshest source is the
    // removed validator, include it only as a read-only history source.
    mesh = socket_handoff::ReservedMesh::new(identities.len());
    nodes = identities
        .iter()
        .enumerate()
        .filter(|(index, _)| restart_indices.contains(index))
        .map(|(index, identity)| mesh.node(identity, index, root.path()))
        .collect();
    for node in &mut nodes {
        node.start().expect("replay and restart at activated set");
    }
    wait_all_height(
        &nodes,
        &identities,
        next_height,
        "post-restart new-set commit",
    );

    if restart_indices.contains(&removed) {
        let followed_removed_state = identities[removed].provider.backend.snapshot().state;
        assert!(followed_removed_state.journal.is_none());
        assert!(followed_removed_state.history.len() >= next_height as usize);
        for certificate in followed_removed_state
            .history
            .iter()
            .filter(|certificate| certificate.proposal.block.height >= ACTIVATION_HEIGHT)
        {
            assert!(
                certificate
                    .precommits
                    .iter()
                    .all(|vote| vote.validator_id != identities[removed].id),
                "removed validator must follow certificates without signing"
            );
        }
    }

    let (restart_tip_index, restarted_history) = identities
        .iter()
        .enumerate()
        .map(|(index, identity)| (index, identity.provider.backend.snapshot().state.history))
        .max_by_key(|(_, history)| history.len())
        .expect("restarted providers retain history");
    verify_certificates(
        &identities[restart_tip_index].binding,
        &restarted_history,
        next_height,
    );
    let next = &restarted_history[(next_height - 1) as usize];
    assert_eq!(next.proposal.block.height, next_height);
    let next_signers = next
        .precommits
        .iter()
        .map(|vote| vote.validator_id.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    assert!(next_signers.contains(validator_id(15).as_str()));
    assert!(next_signers.contains(validator_id(16).as_str()));

    for node in &mut nodes {
        node.stop().expect("stop restarted BFT V2 worker");
    }
}
