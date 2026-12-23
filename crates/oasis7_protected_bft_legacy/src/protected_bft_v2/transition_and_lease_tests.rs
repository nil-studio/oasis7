use super::*;

#[test]
fn pending_transition_install_survives_disconnect_reacquire_and_exact_retry() {
    let fixture = installable_harness();
    let server = tcp_fixture::spawn(fixture.service.clone());
    let address = server.address();
    let provider = RemoteBftSignerProviderV2::new(
        address,
        Duration::from_secs(3),
        fixture.binding.clone(),
        fixture.requester.clone(),
        fixture.trust.clone(),
    )
    .unwrap();

    let mut first_lease = provider.acquire(&fixture.binding).unwrap();
    let before = first_lease.checkpoint().unwrap();
    let request_id = "install-request-recovery".to_string();
    let first_preparation = first_lease
        .prepare_transition_install(
            before.state.revision,
            &before.state.state_digest,
            request_id.clone(),
            6,
            fixture.binding.operator_instance_id.clone(),
        )
        .unwrap();
    let BftTransitionInstallPreparationV2::Pending {
        intent: original_intent,
        checkpoint: pending_checkpoint,
    } = first_preparation
    else {
        panic!("first install preparation must create a pending intent");
    };
    assert_eq!(pending_checkpoint.state.revision, before.state.revision + 1);
    drop(first_lease);
    // Closing the client socket does not synchronously release the server lease.
    security::wait_for_released_generation(&fixture, pending_checkpoint.lease_generation + 1);

    let mut recovered_lease = provider.acquire(&fixture.binding).unwrap();
    let recovered_checkpoint = recovered_lease.checkpoint().unwrap();
    assert_eq!(
        recovered_checkpoint.state.pending_install,
        Some(original_intent.clone())
    );
    assert!(recovered_checkpoint.lease_generation > original_intent.body.lease_generation);
    let retried_preparation = recovered_lease
        .prepare_transition_install(
            before.state.revision,
            &before.state.state_digest,
            request_id,
            6,
            fixture.binding.operator_instance_id.clone(),
        )
        .unwrap();
    let BftTransitionInstallPreparationV2::Pending {
        intent: retried_intent,
        checkpoint: retry_checkpoint,
    } = retried_preparation
    else {
        panic!("recovered pending request must return its original intent");
    };
    assert_eq!(retried_intent, original_intent);
    assert_eq!(
        retry_checkpoint.state.revision,
        recovered_checkpoint.state.revision
    );

    let evidence = install_evidence(&original_intent);
    let completed = recovered_lease
        .complete_transition_install(original_intent.clone(), evidence.clone())
        .unwrap();
    let acknowledgement = BftSignedTransitionInstallAckV2::sign(
        &original_intent,
        evidence.clone(),
        &fixture.binding,
        &fixture.trust.provider_public_key,
        &fixture.requester,
    )
    .unwrap();
    let intent_digest = original_intent.digest().unwrap();
    let acknowledgement_digest = acknowledgement.digest().unwrap();
    super::super::client::validate_install_completion_receipt(
        &completed.receipt,
        &original_intent,
        &acknowledgement,
        &evidence,
        &completed.checkpoint,
        &fixture.binding,
        &fixture.trust.provider_public_key,
        &intent_digest,
        &acknowledgement_digest,
        true,
    )
    .unwrap();
    let mut substituted_body = completed.receipt.body.clone();
    substituted_body.request_id = "another-valid-install-request".into();
    substituted_body.acknowledgement_digest = hash(99);
    let substituted_receipt =
        BftTransitionInstallReceiptV2::sign(substituted_body, &TestKey(fixture.provider.clone()))
            .unwrap();
    let mut substituted_checkpoint = completed.checkpoint.clone();
    substituted_checkpoint
        .state
        .install_receipts
        .push(substituted_receipt.clone());
    assert!(
        super::super::client::validate_install_completion_receipt(
            &substituted_receipt,
            &original_intent,
            &acknowledgement,
            &evidence,
            &substituted_checkpoint,
            &fixture.binding,
            &fixture.trust.provider_public_key,
            &intent_digest,
            &acknowledgement_digest,
            true,
        )
        .is_err()
    );
    assert_eq!(
        completed.checkpoint.state.revision,
        retry_checkpoint.state.revision + 1
    );
    assert!(completed.checkpoint.state.pending_install.is_none());
    assert_eq!(
        completed.checkpoint.state.install_receipts,
        vec![completed.receipt.clone()]
    );
    drop(recovered_lease);
    security::wait_for_released_generation(&fixture, completed.checkpoint.lease_generation + 1);

    let mut final_lease = provider.acquire(&fixture.binding).unwrap();
    let final_checkpoint = final_lease.checkpoint().unwrap();
    let completed_prepare = final_lease
        .prepare_transition_install(
            before.state.revision,
            &before.state.state_digest,
            "install-request-recovery".into(),
            6,
            fixture.binding.operator_instance_id.clone(),
        )
        .unwrap();
    let BftTransitionInstallPreparationV2::Completed {
        receipt: recovered_receipt,
        checkpoint: receipt_checkpoint,
    } = completed_prepare
    else {
        panic!("completed request retry must return its original receipt");
    };
    assert_eq!(recovered_receipt, completed.receipt);
    assert_eq!(receipt_checkpoint.state, final_checkpoint.state);
    assert_eq!(
        receipt_checkpoint.lease_generation,
        final_checkpoint.lease_generation
    );
    let exact_completion_retry = final_lease
        .complete_transition_install(original_intent, evidence)
        .unwrap();
    assert_eq!(exact_completion_retry.receipt, completed.receipt);
    assert_eq!(
        exact_completion_retry.checkpoint.state,
        final_checkpoint.state
    );
    assert_eq!(
        exact_completion_retry.checkpoint.lease_generation,
        final_checkpoint.lease_generation
    );
    drop(final_lease);
    server.finish();

    let stored = fixture.backend.snapshot();
    assert_eq!(stored.state.install_receipts, vec![completed.receipt]);
    assert!(stored.state.pending_install.is_none());
    assert!(stored.lease_token_digest.is_empty());
}

fn install_evidence(intent: &BftTransitionInstallIntentV2) -> BftLocalInstallEvidenceV2 {
    BftLocalInstallEvidenceV2 {
        schema_version: 2,
        runtime_instance_id: intent.body.runtime_instance_id.clone(),
        installed_head_height: intent.body.install_head_height,
        installed_head_commit_ref: intent.body.install_parent_commit_ref.clone(),
        installed_state_root: intent.body.install_state_root.clone(),
        installed_manifest_hash: intent.body.install_manifest_hash.clone(),
        installed_active_set_hash: intent.body.install_active_set_hash.clone(),
        installed_authority_epoch: intent.body.target_authority_epoch,
        local_validator_id: intent.body.local_validator_id.clone(),
        local_signing_public_key: intent.body.local_signing_public_key.clone(),
        wal_install_digest: hash(23),
        driver_install_digest: hash(24),
    }
}

#[test]
fn a_lease_frame_cannot_move_to_another_real_tcp_connection() {
    let fixture = harness();
    let (address, server) = spawn_tcp_server(fixture.service.clone(), 2);
    let mut first = TcpStream::connect(address).unwrap();
    first
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    first
        .set_write_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let (_, prepare_reply) = direct_exchange(
        &mut first,
        &fixture.binding,
        &fixture.requester,
        None,
        BftSignerCommandV2::PrepareAcquire {
            binding: Box::new(fixture.binding.clone()),
        },
        11,
        &fixture.trust,
    );
    assert!(matches!(
        &prepare_reply.body.result,
        BftSignerReplyKindV2::Prepared { .. }
    ));
    let BftSignerReplyKindV2::Prepared {
        expected_generation,
        prepare_nonce,
    } = prepare_reply.body.result
    else {
        unreachable!();
    };
    let (_acquire, acquire_reply) = direct_exchange(
        &mut first,
        &fixture.binding,
        &fixture.requester,
        None,
        BftSignerCommandV2::Acquire {
            binding: Box::new(fixture.binding.clone()),
            expected_generation,
            prepare_nonce,
        },
        12,
        &fixture.trust,
    );
    assert!(matches!(
        acquire_reply.body.result,
        BftSignerReplyKindV2::Acquired
    ));
    let token = acquire_reply.body.lease_token.unwrap();
    let credential = BftSignerLeaseCredentialV2 {
        generation: acquire_reply.body.lease_generation,
        token,
    };

    let mut second = TcpStream::connect(address).unwrap();
    second
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    second
        .set_write_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let (_, moved_reply) = direct_exchange(
        &mut second,
        &fixture.binding,
        &fixture.requester,
        Some(credential.clone()),
        BftSignerCommandV2::Checkpoint,
        13,
        &fixture.trust,
    );
    assert!(matches!(
        moved_reply.body.result,
        BftSignerReplyKindV2::Rejected { .. }
    ));
    let (_, original_reply) = direct_exchange(
        &mut first,
        &fixture.binding,
        &fixture.requester,
        Some(credential),
        BftSignerCommandV2::ProtectedTime,
        14,
        &fixture.trust,
    );
    assert!(matches!(
        original_reply.body.result,
        BftSignerReplyKindV2::ProtectedTime { .. }
    ));
    drop(second);
    drop(first);
    server.join().unwrap();
    let stored = fixture.backend.snapshot();
    assert_eq!(stored.lease_generation, 3);
    assert!(stored.lease_token_digest.is_empty());
}

fn direct_exchange(
    stream: &mut TcpStream,
    binding: &BftSignerBindingV2,
    requester: &SigningKey,
    lease: Option<BftSignerLeaseCredentialV2>,
    command: BftSignerCommandV2,
    challenge_byte: u8,
    trust: &BftSignerTrustV2,
) -> (SignedBftSignerRequestV2, SignedBftSignerReplyV2) {
    let request = SignedBftSignerRequestV2::sign(
        binding,
        requester,
        lease,
        command,
        hex::encode([challenge_byte; 32]),
    )
    .unwrap();
    stream.write_all(&encode_frame(&request).unwrap()).unwrap();
    let reply: SignedBftSignerReplyV2 = read_frame(stream).unwrap();
    validate_reply(binding, trust, &request, &reply).unwrap();
    (request, reply)
}

#[test]
fn install_evidence_rejects_another_provisioned_rotation_key() {
    let mut fixture = harness();
    let other_validator_key = key(7);
    let other_public_key = hex::encode(other_validator_key.verifying_key().to_bytes());
    fixture
        .binding
        .provisioned_signing_keys
        .push(BftSignerKeyIdentityV2 {
            validator_id: fixture.binding.local_validator_id.clone(),
            public_key_hex: other_public_key.clone(),
        });
    fixture
        .binding
        .provisioned_signing_keys
        .sort_by(|left, right| left.public_key_hex.cmp(&right.public_key_hex));
    let body = BftTransitionInstallIntentBodyV2 {
        schema_version: 2,
        binding_digest: fixture.binding.digest().unwrap(),
        expected_revision: 1,
        expected_state_digest: hash(8),
        lease_generation: 2,
        request_id: "rotation-install-1".into(),
        intent_nonce: hash(9),
        runtime_instance_id: fixture.binding.operator_instance_id.clone(),
        transition_source_height: 1,
        transition_source_parent_commit_ref: hash(10),
        transition_block_id: hash(11),
        transition_digest: hash(12),
        confirmation_height: 2,
        confirmation_block_id: hash(13),
        activation_height: 3,
        install_head_height: 2,
        old_validator_set_hash: hash(14),
        new_validator_set_hash: hash(15),
        install_active_set_hash: hash(15),
        target_authority_epoch: 2,
        install_parent_commit_ref: hash(13),
        install_state_root: hash(16),
        install_manifest_hash: hash(17),
        local_validator_id: fixture.binding.local_validator_id.clone(),
        local_signing_public_key: hex::encode(fixture.validator.verifying_key().to_bytes()),
    };
    let intent = BftTransitionInstallIntentV2 {
        body,
        provider_public_key: hex::encode(fixture.provider.verifying_key().to_bytes()),
        provider_signature_hex: String::new(),
    };
    let evidence = |key: String| BftLocalInstallEvidenceV2 {
        schema_version: 2,
        runtime_instance_id: fixture.binding.operator_instance_id.clone(),
        installed_head_height: intent.body.install_head_height,
        installed_head_commit_ref: hash(13),
        installed_state_root: hash(16),
        installed_manifest_hash: hash(17),
        installed_active_set_hash: intent.body.install_active_set_hash.clone(),
        installed_authority_epoch: 2,
        local_validator_id: fixture.binding.local_validator_id.clone(),
        local_signing_public_key: key,
        wal_install_digest: hash(18),
        driver_install_digest: hash(19),
    };
    let target_key = intent.body.local_signing_public_key.clone();
    assert!(
        evidence(target_key)
            .validate_for(&intent, &fixture.binding)
            .is_ok()
    );
    assert!(
        evidence(other_public_key)
            .validate_for(&intent, &fixture.binding)
            .is_err()
    );
}
