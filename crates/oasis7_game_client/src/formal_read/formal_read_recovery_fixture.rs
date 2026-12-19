#![allow(dead_code)]
//! Shared recovery lineage and domain-signing helpers for formal read protocol tests.
use super::*;

pub(super) fn domain_bytes<T: Serialize>(domain: &str, value: &T) -> Vec<u8> {
    let mut bytes = (domain.len() as u64).to_be_bytes().to_vec();
    bytes.extend(domain.as_bytes());
    bytes.extend(serde_cbor::to_vec(value).unwrap());
    bytes
}

pub(super) fn domain_sign<T: Serialize>(domain: &str, value: &T, key_id: u8) -> String {
    hex::encode(key(key_id).sign(&domain_bytes(domain, value)).to_bytes())
}

pub(super) fn successor(
    predecessor: &VerifiedAuthorityV1,
    epoch: u64,
    writer: u8,
    primary: u8,
    replica: u8,
    first_position: u64,
) -> AuthorityDefinitionV1 {
    let mut next = predecessor.definition().clone();
    next.epoch = epoch;
    next.writer_public_key = public(writer);
    next.predecessor_authority_id = Some(predecessor.authority_id().unwrap());
    next.valid_from_position = first_position;
    for (binding, key_id, role) in [
        (&mut next.primary, primary, "primary"),
        (&mut next.replica, replica, "replica"),
    ] {
        binding.instance.authority_epoch = epoch;
        binding.instance.endpoint_id = format!("retained-{epoch}-{role}");
        binding.instance.endpoint_public_key = public(key_id);
        binding.instance.instance_id = h(key_id + 10);
        binding.instance.storage_id = h(key_id + 20);
        binding.instance.storage_fingerprint = h(key_id + 30);
        binding.fault_domain_id = format!("retained-domain-{epoch}-{role}");
    }
    next
}

pub(super) fn recovery_tail(witness: &RecoveryTailWitnessV1) -> RecoveryTailV1 {
    match witness {
        RecoveryTailWitnessV1::Empty => RecoveryTailV1::Empty,
        RecoveryTailWitnessV1::Frozen(frozen) => RecoveryTailV1::Frozen {
            position: frozen.reservation.body.next_position,
            reservation_id: frozen.reservation.body.reservation_id().unwrap(),
            handoff: frozen.reservation.body.handoff.clone(),
        },
        _ => panic!("focused retained recovery fixture uses the original frozen tail"),
    }
}

pub(super) fn seal_tail(
    witness: &RecoveryTailWitnessV1,
    predecessor: &VerifiedAuthorityV1,
) -> SealedTailV1 {
    match witness {
        RecoveryTailWitnessV1::Empty => SealedTailV1::empty(),
        RecoveryTailWitnessV1::Frozen(frozen) => SealedTailV1 {
            kind: SealedTailKindV1::Frozen,
            request: Some(
                oasis7_formal_protocol::controlled_authority::LocalRequestIdentity {
                    verified_subject: "test-agent".into(),
                    operation_domain: "formal-execution".into(),
                    nonce_scope: predecessor.authority_id().unwrap(),
                    request_id: frozen.reservation.body.request_digest.clone(),
                },
            ),
            position: Some(frozen.reservation.body.next_position),
            frozen_input_digest: Some(frozen.reservation.body.reservation_id().unwrap()),
            frozen_certificate_digest: None,
            proposal_digest: None,
            replica_prepare_digest: None,
            primary_receipt_digest: None,
            replica_receipt_digest: None,
        },
        _ => panic!("focused retained recovery fixture uses the original frozen tail"),
    }
}

pub(super) fn epoch_seal(
    predecessor: &VerifiedAuthorityV1,
    cut: &VerifiedFormalCommitV1,
    operation_id: &str,
    next_epoch: u64,
    witness: &RecoveryTailWitnessV1,
    key_id: u8,
    role_index: usize,
) -> EpochSealReceiptV1 {
    let instance = match role_index {
        0 => predecessor.definition().primary.instance.clone(),
        _ => predecessor.definition().replica.instance.clone(),
    };
    let complete = HeadAnchor {
        position: cut.head().position,
        decision_hash: cut.head().record_id,
        qualified: true,
    };
    let checkpoint_before = EndpointCheckpointBindingV1 {
        revision: 4,
        commitment: h(120 + key_id),
        head: complete.clone(),
    };
    let body = EpochSealBodyV1 {
        schema_version: 1,
        instance: instance.clone(),
        recovery_operation: operation_id.to_owned(),
        highest_complete: complete.clone(),
        checkpoint_before: checkpoint_before.clone(),
        tail: seal_tail(witness, predecessor),
        next_epoch_floor: next_epoch,
    };
    let checkpoint = EndpointCheckpointBindingV1 {
        revision: checkpoint_before.revision + 1,
        commitment: h(130 + key_id),
        head: complete,
    };
    let resource = predecessor.policy().authorized_fencing_resource_bindings[0].clone();
    let statement = MonotonicProviderStatementV1 {
        schema_version: 1,
        capability: ProviderCapabilityV1::MonotonicExclusiveSignerStorageV1,
        resource_binding: resource.clone(),
        instance_digest: instance.digest().unwrap(),
        checkpoint: checkpoint.clone(),
        epoch_floor: next_epoch,
        seal_digest: Some(body.digest().unwrap()),
    };
    let provider = MonotonicProviderEvidenceV1 {
        signature: domain_sign("oasis7.endpoint.monotonic-provider.v1", &statement, 3),
        statement,
    };
    let mut receipt = EpochSealReceiptV1::sign(body.clone(), provider, &key(key_id)).unwrap();
    let request = ProtectedEndpointSigningRequestV1 {
        schema_version: 1,
        instance_digest: instance.digest().unwrap(),
        checkpoint,
        challenge: h(140 + key_id),
        purpose: ProtectedEndpointSignaturePurposeV1::EpochSeal,
        preimage: domain_bytes("oasis7.endpoint.epoch-seal.v1", &body),
    };
    let protected_body = ProtectedEndpointSignatureBodyV1 {
        schema_version: 1,
        custody: ProtectedSignerCustodyV1::NonexportableLeaseBoundV1,
        instance_digest: instance.digest().unwrap(),
        resource_binding: resource,
        checkpoint: request.checkpoint.clone(),
        request_digest: request.digest().unwrap(),
        challenge: request.challenge.clone(),
        endpoint_signature: receipt.endpoint_signature.clone(),
    };
    receipt.protected_signature = Some(ProtectedEndpointSignatureV1 {
        provider_signature: domain_sign(
            "oasis7.formal.protected_endpoint_signature.v1",
            &protected_body,
            3,
        ),
        body: protected_body,
    });
    receipt
}

#[expect(
    clippy::too_many_arguments,
    reason = "Recovery proof fixture keeps independently pinned predecessor, cut, authority, witness, and issuer inputs explicit."
)]
pub(super) fn recovery_step(
    predecessor: &VerifiedAuthorityV1,
    cut: &VerifiedFormalCommitV1,
    next: AuthorityDefinitionV1,
    witness: RecoveryTailWitnessV1,
    context: Option<&VerifiedActiveRecoveryContextV2>,
    grant_revision: u64,
    minimum_anchor: issuer::IssuerAnchorV1,
    endpoint_signers: [u8; 2],
) -> (FormalRecoveryReadStepV1, issuer::IssuerAnchorV1) {
    let operation_id = h(160 + next.epoch as u8);
    let seals = [
        epoch_seal(
            predecessor,
            cut,
            &operation_id,
            next.epoch,
            &witness,
            endpoint_signers[0],
            0,
        ),
        epoch_seal(
            predecessor,
            cut,
            &operation_id,
            next.epoch,
            &witness,
            endpoint_signers[1],
            1,
        ),
    ];
    let fencing_policy = TrustedFencingPolicyV1 {
        provider_public_key: predecessor.policy().fencing_provider_public_key.clone(),
        authorized_resource_bindings: predecessor
            .policy()
            .authorized_fencing_resource_bindings
            .clone(),
    };
    let primary = verify_epoch_seal(&seals[0], &fencing_policy).unwrap();
    let replica = verify_epoch_seal(&seals[1], &fencing_policy).unwrap();
    let body = RecoveryCertificateBodyV1 {
        schema_version: if context.is_some() { 2 } else { 1 },
        world: predecessor.definition().world.clone(),
        operation_id,
        predecessor_authority_id: predecessor.authority_id().unwrap(),
        predecessor_epoch: predecessor.definition().epoch,
        sealed_cut: cut.head(),
        tail: recovery_tail(&witness),
        fencing_evidence_digest: recovery_fencing_digest([&primary, &replica]).unwrap(),
        successor: next,
        first_normal_position: Some(
            cut.head().position
                + if matches!(witness, RecoveryTailWitnessV1::Empty) {
                    1
                } else {
                    2
                },
        ),
        retained_context: context.map(|context| context.commitment().clone()),
    };
    let certificate = SignedRecoveryCertificateV1 {
        signature_hex: sign(recovery_signing_bytes(&body).unwrap(), 1),
        body,
    };
    let policy_binding = hex::encode(
        blake3::hash(&domain_bytes(
            "oasis7.formal.issuer.policy.v1",
            predecessor.policy(),
        ))
        .as_bytes(),
    );
    let current_anchor = issuer::IssuerAnchorV1 {
        revision: grant_revision,
        digest: h(170 + grant_revision as u8),
    };
    let issuance = issuer::SignedIssuanceWitnessV1::sign(
        issuer::IssuanceWitnessBodyV1 {
            schema_version: 1,
            capability: issuer::IssuerWitnessCapabilityV1::NonrollbackUniqueSuccessorV1,
            request: issuer::IssuanceRequestBodyV1 {
                schema_version: 1,
                issuer_public_key: predecessor.policy().recovery_issuer_public_key.clone(),
                policy_binding,
                predecessor_authority_id: predecessor.authority_id().unwrap(),
                certificate_digest: recovery_certificate_digest(&certificate).unwrap(),
                observation_nonce: h(180 + grant_revision as u8),
                minimum_anchor,
            },
            grant_revision,
            current_anchor: current_anchor.clone(),
        },
        &key(2),
    )
    .unwrap();
    (
        FormalRecoveryReadStepV1 {
            certificate,
            issuance,
            fencing: FormalReadFencingEvidenceV1::HealthyPair(Box::new(seals)),
            original_tail: witness,
        },
        current_anchor,
    )
}
