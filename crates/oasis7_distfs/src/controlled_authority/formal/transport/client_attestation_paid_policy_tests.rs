use super::*;
use oasis7_formal_protocol::controlled_authority::formal::bounded_context::FormalBoundedWorkV1;
use oasis7_proto::memory_budget::MemoryBudget;

#[test]
fn caller_paid_custody_verifier_preserves_original_signed_predicate() {
    let provider = SigningKey::from_bytes(&[7; 32]);
    let endpoint = SigningKey::from_bytes(&[8; 32]);
    let digest = "ab".repeat(32);
    let instance = fencing::EndpointInstanceBindingV1 {
        schema_version: 1,
        world_id: "world".into(),
        chain_id: "chain".into(),
        genesis_digest: digest.clone(),
        authority_epoch: 1,
        endpoint_role: EndpointRole::Primary,
        endpoint_id: "primary".into(),
        endpoint_public_key: hex::encode(endpoint.verifying_key().to_bytes()),
        instance_id: digest.clone(),
        storage_id: digest.clone(),
        storage_fingerprint: digest.clone(),
    };
    let checkpoint = fencing::EndpointCheckpointBindingV1 {
        revision: 2,
        commitment: digest.clone(),
        head: crate::controlled_authority::replicated_protocol::HeadAnchor {
            position: 1,
            decision_hash: digest.clone(),
            qualified: true,
        },
    };
    let mut request = fencing::ProtectedEndpointSigningRequestV1 {
        schema_version: 1,
        instance_digest: instance.digest().unwrap(),
        checkpoint,
        challenge: "cd".repeat(32),
        purpose: fencing::ProtectedEndpointSignaturePurposeV1::RpcResponse,
        preimage: bytes(RESPONSE_DOMAIN, &digest).unwrap(),
    };
    request.preimage.extend_from_slice(&[42; 9000]);
    let body = fencing::ProtectedEndpointSignatureBodyV1 {
        schema_version: 1,
        custody: fencing::ProtectedSignerCustodyV1::NonexportableLeaseBoundV1,
        instance_digest: request.instance_digest.clone(),
        resource_binding: "resource-b".into(),
        checkpoint: request.checkpoint.clone(),
        request_digest: request.digest().unwrap(),
        challenge: request.challenge.clone(),
        endpoint_signature: hex::encode(endpoint.sign(&request.preimage).to_bytes()),
    };
    let signed = |body: fencing::ProtectedEndpointSignatureBodyV1| {
        let provider_signature = fencing::sign_fencing_body(
            fencing::PROTECTED_SIGNATURE_ATTEST_DOMAIN,
            &body,
            &provider,
        )
        .unwrap();
        fencing::ProtectedEndpointSignatureV1 {
            body,
            provider_signature,
        }
    };
    let attestation = signed(body.clone());
    let mut bad_endpoint = body.clone();
    bad_endpoint.endpoint_signature = "00".repeat(64);
    let bad_endpoint = signed(bad_endpoint);
    let mut bad_request = body;
    bad_request.request_digest = "ef".repeat(32);
    let bad_request = signed(bad_request);
    let mut bad_provider = attestation.clone();
    bad_provider.provider_signature = "a".repeat(9001);
    let policy = fencing::TrustedFencingPolicyV1 {
        provider_public_key: hex::encode(provider.verifying_key().to_bytes()),
        authorized_resource_bindings: vec!["resource-a".into(), "resource-b".into()],
    };
    let mut denied = policy.clone();
    denied.authorized_resource_bindings.clear();
    let pool = MemoryBudget::new(1 << 20, 0).unwrap();
    let work = FormalBoundedWorkV1::new(10_000, 1 << 20).unwrap();
    let mut stop = || false;
    let mut ctx = FormalBoundedContextV1::new(&pool, &work, &mut stop);
    let before = (work.remaining_steps(), work.remaining_read_bytes());
    assert_eq!(
        verify_paid_custody(&attestation, &request, &instance, &policy, &mut ctx).unwrap(),
        attestation.body.endpoint_signature
    );
    for (candidate, trust) in [
        (&attestation, &policy),
        (&bad_endpoint, &policy),
        (&bad_request, &policy),
        (&bad_provider, &policy),
        (&attestation, &denied),
    ] {
        let original =
            fencing::verify_protected_endpoint_signature(candidate, &request, &instance, trust)
                .map_err(|error| FormalError::from(PaidCheckpointError::from(error)));
        let paid = verify_paid_custody(candidate, &request, &instance, trust, &mut ctx);
        assert_eq!(paid.map(str::to_owned), original);
        assert_eq!(pool.used(), 0);
    }
    assert!(work.remaining_steps() < before.0);
    assert!(work.remaining_read_bytes() < before.1);
    let empty = MemoryBudget::new(0, 0).unwrap();
    let mut ctx = FormalBoundedContextV1::new(&empty, &work, &mut stop);
    assert!(verify_paid_custody(&attestation, &request, &instance, &policy, &mut ctx).is_err());
    assert_eq!(empty.used(), 0);
    let mut cancel = || true;
    let mut ctx = FormalBoundedContextV1::new(&pool, &work, &mut cancel);
    assert!(matches!(
        verify_paid_custody(&attestation, &request, &instance, &policy, &mut ctx),
        Err(FormalError::Invalid(reason)) if reason == "bounded archive read cancelled"
    ));
    assert_eq!(pool.used(), 0);
}

#[test]
fn caller_paid_monotonic_checkpoint_preserves_signed_predicate_and_work() {
    let key = SigningKey::from_bytes(&[7; 32]);
    let digest = "ab".repeat(32);
    let instance = fencing::EndpointInstanceBindingV1 {
        schema_version: 1,
        world_id: "world".into(),
        chain_id: "chain".into(),
        genesis_digest: digest.clone(),
        authority_epoch: 1,
        endpoint_role: EndpointRole::Primary,
        endpoint_id: "primary".into(),
        endpoint_public_key: digest.clone(),
        instance_id: digest.clone(),
        storage_id: digest.clone(),
        storage_fingerprint: digest.clone(),
    };
    let checkpoint = fencing::EndpointCheckpointBindingV1 {
        revision: 2,
        commitment: digest.clone(),
        head: crate::controlled_authority::replicated_protocol::HeadAnchor {
            position: 1,
            decision_hash: digest,
            qualified: true,
        },
    };
    let statement = fencing::MonotonicProviderStatementV1 {
        schema_version: 1,
        capability: fencing::ProviderCapabilityV1::MonotonicExclusiveSignerStorageV1,
        resource_binding: "resource-b".into(),
        instance_digest: instance.digest().unwrap(),
        checkpoint: checkpoint.clone(),
        epoch_floor: 1,
        seal_digest: None,
    };
    let signature = fencing::sign_fencing_body(fencing::PROVIDER_DOMAIN, &statement, &key).unwrap();
    let evidence = fencing::MonotonicProviderEvidenceV1 {
        statement,
        signature,
    };
    let policy = fencing::TrustedFencingPolicyV1 {
        provider_public_key: hex::encode(key.verifying_key().to_bytes()),
        authorized_resource_bindings: vec!["resource-a".into(), "resource-b".into()],
    };
    let pool = MemoryBudget::new(1 << 20, 0).unwrap();
    let work = FormalBoundedWorkV1::new(10_000, 1 << 20).unwrap();
    let mut stop = || false;
    let mut ctx = FormalBoundedContextV1::new(&pool, &work, &mut stop);
    let before = (work.remaining_steps(), work.remaining_read_bytes());
    let mut bad_signature = evidence.clone();
    bad_signature.signature = "00".repeat(64);
    let mut bad_checkpoint = checkpoint.clone();
    bad_checkpoint.revision += 1;
    let mut denied_policy = policy.clone();
    denied_policy.authorized_resource_bindings.clear();
    for (candidate, floor, trust) in [
        (&evidence, &checkpoint, &policy),
        (&bad_signature, &checkpoint, &policy),
        (&evidence, &bad_checkpoint, &policy),
        (&evidence, &checkpoint, &denied_policy),
    ] {
        let original =
            fencing::verify_monotonic_checkpoint_evidence(candidate, &instance, floor, trust)
                .map_err(|error| FormalError::from(PaidCheckpointError::from(error)));
        let paid = verify_paid_monotonic_checkpoint(candidate, &instance, floor, trust, &mut ctx);
        assert_eq!(paid, original);
        assert_eq!(pool.used(), 0);
    }
    assert!(work.remaining_steps() < before.0);
    assert!(work.remaining_read_bytes() < before.1);

    let empty = MemoryBudget::new(0, 0).unwrap();
    let mut ctx = FormalBoundedContextV1::new(&empty, &work, &mut stop);
    assert!(
        verify_paid_monotonic_checkpoint(&evidence, &instance, &checkpoint, &policy, &mut ctx,)
            .is_err()
    );
    assert_eq!(empty.used(), 0);

    let mut cancel = || true;
    let mut ctx = FormalBoundedContextV1::new(&pool, &work, &mut cancel);
    assert!(matches!(
        verify_paid_monotonic_checkpoint(&evidence, &instance, &checkpoint, &policy, &mut ctx),
        Err(FormalError::Invalid(reason)) if reason == "bounded archive read cancelled"
    ));
    assert_eq!(pool.used(), 0);
}

#[test]
fn caller_paid_custody_request_matches_original_and_retains_graph() {
    let digest = "ab".repeat(32);
    let instance = fencing::EndpointInstanceBindingV1 {
        schema_version: 1,
        world_id: "world".into(),
        chain_id: "chain".into(),
        genesis_digest: digest.clone(),
        authority_epoch: 1,
        endpoint_role: EndpointRole::Primary,
        endpoint_id: "primary".into(),
        endpoint_public_key: digest.clone(),
        instance_id: digest.clone(),
        storage_id: digest.clone(),
        storage_fingerprint: digest.clone(),
    };
    let checkpoint = fencing::EndpointCheckpointBindingV1 {
        revision: 2,
        commitment: digest.clone(),
        head: crate::controlled_authority::replicated_protocol::HeadAnchor {
            position: 1,
            decision_hash: digest.clone(),
            qualified: true,
        },
    };
    let challenge = "cd".repeat(32);
    let expected = fencing::ProtectedEndpointSigningRequestV1 {
        schema_version: 1,
        instance_digest: instance.digest().unwrap(),
        checkpoint: checkpoint.clone(),
        challenge: challenge.clone(),
        purpose: fencing::ProtectedEndpointSignaturePurposeV1::RpcResponse,
        preimage: bytes(RESPONSE_DOMAIN, &digest).unwrap(),
    };
    let pool = MemoryBudget::new(1 << 20, 0).unwrap();
    let work = FormalBoundedWorkV1::new(10_000, 1 << 20).unwrap();
    let mut stop = || false;
    let mut ctx = FormalBoundedContextV1::new(&pool, &work, &mut stop);
    let before = (work.remaining_steps(), work.remaining_read_bytes());
    let paid = paid_custody_request(&instance, &checkpoint, &challenge, &digest, &mut ctx).unwrap();
    assert_eq!(*paid, expected);
    assert_eq!(pool.used(), paid.reserved_bytes());
    assert!(pool.used() > expected.preimage.len());
    assert!(work.remaining_steps() < before.0);
    assert!(work.remaining_read_bytes() < before.1);
    drop(paid);
    assert_eq!(pool.used(), 0);

    let empty = MemoryBudget::new(0, 0).unwrap();
    let mut ctx = FormalBoundedContextV1::new(&empty, &work, &mut stop);
    assert!(paid_custody_request(&instance, &checkpoint, &challenge, &digest, &mut ctx).is_err());
    assert_eq!(empty.used(), 0);
    let mut cancel = || true;
    let mut ctx = FormalBoundedContextV1::new(&pool, &work, &mut cancel);
    assert!(matches!(
        paid_custody_request(&instance, &checkpoint, &challenge, &digest, &mut ctx),
        Err(FormalError::Invalid(reason)) if reason == "bounded archive read cancelled"
    ));
    assert_eq!(pool.used(), 0);
}

#[test]
fn caller_paid_policy_clones_hold_real_graphs_and_release() {
    let key = "ab".repeat(32);
    let bindings = vec!["resource-a".to_owned(), "resource-b".to_owned()];
    let bytes = std::mem::size_of::<fencing::TrustedFencingPolicyV1>()
        + key.len()
        + bindings.len() * std::mem::size_of::<String>()
        + bindings.iter().map(String::len).sum::<usize>();
    let work = FormalBoundedWorkV1::new(30, 1 << 20).unwrap();
    let pool = MemoryBudget::new(bytes, 0).unwrap();
    let mut stop = || false;
    let mut ctx = FormalBoundedContextV1::new(&pool, &work, &mut stop);
    let remaining = (work.remaining_steps(), work.remaining_read_bytes());
    for _ in 0..2 {
        with_policy_clone(&key, &bindings, Some(&mut ctx), |policy| {
            assert_eq!(pool.used(), bytes);
            assert_eq!(policy.provider_public_key, key);
            assert_eq!(policy.authorized_resource_bindings, bindings);
            Ok(())
        })
        .unwrap();
        assert_eq!(pool.used(), 0);
    }
    assert!(work.remaining_steps() < remaining.0);
    assert!(work.remaining_read_bytes() < remaining.1);
    let too_small = MemoryBudget::new(bytes - 1, 0).unwrap();
    let mut ctx = FormalBoundedContextV1::new(&too_small, &work, &mut stop);
    let error = with_policy_clone::<()>(&key, &bindings, Some(&mut ctx), |_| {
        panic!("unpaid verifier ran")
    })
    .unwrap_err();
    assert_eq!(error, invalid("formal RPC policy clone admission"));
    assert_eq!(too_small.used(), 0);
    let mut checks = 0;
    let mut cancel = || {
        checks += 1;
        checks > 1
    };
    let mut ctx = FormalBoundedContextV1::new(&pool, &work, &mut cancel);
    let result: Result<(), FormalError> =
        with_policy_clone(&key, &bindings, Some(&mut ctx), |_| {
            panic!("cancelled verifier ran")
        });
    assert_eq!(
        result.unwrap_err(),
        invalid("bounded archive read cancelled")
    );
    assert_eq!(pool.used(), 0);
}
