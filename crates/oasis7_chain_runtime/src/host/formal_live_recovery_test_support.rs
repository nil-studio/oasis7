//! Test-only issuer/witness simulation. This never establishes real custody,
//! nonrollback storage, or physical fault independence. Seals are supplied by
//! the actual test endpoint processes rather than invented by this helper.
use crate::formal_read_fixtures as fixtures;
use ed25519_dalek::{Signer, SigningKey};
use oasis7_distfs::controlled_authority::{
    fencing::*,
    formal::*,
    replicated_protocol::{ArtifactRole, EndpointRole, HeadAnchor},
};
use serde::Serialize;

#[expect(
    clippy::too_many_arguments,
    reason = "the fixture mirrors the complete signed recovery authorization inputs"
)]
pub(super) fn permission_for_sealed_endpoints(
    external: &VerifiedFormalReadAnchorV1,
    trust: &InitialActivationTrustV1,
    successor: AuthorityDefinitionV1,
    tail: RecoveryTailWitnessV1,
    seals: [EpochSealReceiptV1; 2],
    prior: Option<&VerifiedRecoveryBootstrapV1>,
    issuer_key: &SigningKey,
    witness_key: &SigningKey,
    independent_floor: issuer::IssuerAnchorV1,
) -> Result<(RecoveryPermissionBootstrapV1, VerifiedRecoveryBootstrapV1), String> {
    permission_for_fencing(
        external,
        trust,
        successor,
        tail,
        FencingBootstrapV1::Dual {
            primary: Box::new(seals[0].clone()),
            replica: Box::new(seals[1].clone()),
        },
        prior,
        issuer_key,
        witness_key,
        independent_floor,
    )
}
#[expect(
    clippy::too_many_arguments,
    reason = "the fixture mirrors the complete signed recovery authorization inputs"
)]
pub(super) fn permission_for_fencing(
    external: &VerifiedFormalReadAnchorV1,
    trust: &InitialActivationTrustV1,
    successor: AuthorityDefinitionV1,
    tail: RecoveryTailWitnessV1,
    fencing: FencingBootstrapV1,
    prior: Option<&VerifiedRecoveryBootstrapV1>,
    issuer_key: &SigningKey,
    witness_key: &SigningKey,
    independent_floor: issuer::IssuerAnchorV1,
) -> Result<(RecoveryPermissionBootstrapV1, VerifiedRecoveryBootstrapV1), String> {
    let predecessor = external.authority();
    let policy = TrustedFencingPolicyV1 {
        provider_public_key: predecessor.policy().fencing_provider_public_key.clone(),
        authorized_resource_bindings: predecessor
            .policy()
            .authorized_fencing_resource_bindings
            .clone(),
    };
    let (p, r) = match &fencing {
        FencingBootstrapV1::Dual { primary, replica } => (
            verify_epoch_seal(primary, &policy).map_err(|e| e.to_string())?,
            Some(verify_epoch_seal(replica, &policy).map_err(|e| e.to_string())?),
        ),
        FencingBootstrapV1::NecessaryEndpoint { seal } => (
            verify_epoch_seal(seal, &policy).map_err(|e| e.to_string())?,
            None,
        ),
    };
    let coverage = if r.is_none() {
        Some(
            VerifiedAppendFencingCoverageV1::derive_from_necessary_endpoint_seal(
                predecessor,
                external.head(),
                &p,
            )
            .map_err(|e| e.to_string())?,
        )
    } else {
        None
    };
    let context = if let Some(previous) = prior {
        let original = if previous.recovery().body().tail == RecoveryTailV1::Empty
            && !matches!(&tail, RecoveryTailWitnessV1::Empty)
        {
            previous.recovery().successor()
        } else {
            previous.original_authority()
        };
        Some(
            VerifiedActiveRecoveryContextV2::from_previous(
                previous.recovery(),
                original,
                external.head(),
                &tail,
            )
            .map_err(|e| e.to_string())?,
        )
    } else {
        None
    };
    let body = RecoveryCertificateBodyV1 {
        schema_version: if context.is_some() { 2 } else { 1 },
        world: predecessor.definition().world.clone(),
        operation_id: p.seal_body().recovery_operation.clone(),
        predecessor_authority_id: predecessor.authority_id().map_err(|e| e.to_string())?,
        predecessor_epoch: predecessor.definition().epoch,
        sealed_cut: external.head().head(),
        tail: certificate_tail(&tail)?,
        fencing_evidence_digest: match &r {
            Some(r) => recovery_fencing_digest([&p, r]).map_err(|e| e.to_string())?,
            None => coverage
                .as_ref()
                .unwrap()
                .evidence_digest()
                .map_err(|e| e.to_string())?,
        },
        successor,
        first_normal_position: Some(
            external
                .head()
                .record()
                .position
                .checked_add(if matches!(&tail, RecoveryTailWitnessV1::Empty) {
                    1
                } else {
                    2
                })
                .ok_or("position overflow")?,
        ),
        retained_context: context.as_ref().map(|c| c.commitment().clone()),
    };
    // Run the same intent verifier as production before either fixture signs.
    let intent = if let Some(context) = &context {
        VerifiedRecoveryIntent::verify_retained(
            body.clone(),
            context,
            [&p, r.as_ref().ok_or("retained single fixture unsupported")?],
        )
    } else if let Some(coverage) = &coverage {
        VerifiedRecoveryIntent::verify_single_survivor(
            body.clone(),
            predecessor,
            external.head(),
            coverage,
            &tail,
        )
    } else {
        VerifiedRecoveryIntent::verify(
            body.clone(),
            predecessor,
            external.head(),
            [&p, r.as_ref().unwrap()],
            &tail,
        )
    }
    .map_err(|e| e.to_string())?;
    let certificate = SignedRecoveryCertificateV1 {
        signature_hex: hex::encode(
            issuer_key
                .sign(&recovery_signing_bytes(&body).map_err(|e| e.to_string())?)
                .to_bytes(),
        ),
        body: intent.body().clone(),
    };
    let policy_binding = issuer::IssuerAnchorV1::initial(predecessor.policy())
        .map_err(|e| e.to_string())?
        .digest;
    let revision = independent_floor
        .revision
        .checked_add(1)
        .ok_or("issuer revision overflow")?;
    let current = issuer::IssuerAnchorV1 {
        revision,
        digest: blake3::hash(
            &serde_cbor::to_vec(&(&independent_floor, &certificate)).map_err(|e| e.to_string())?,
        )
        .to_hex()
        .to_string(),
    };
    let witness = issuer::SignedIssuanceWitnessV1::sign(
        issuer::IssuanceWitnessBodyV1 {
            schema_version: 1,
            capability: issuer::IssuerWitnessCapabilityV1::NonrollbackUniqueSuccessorV1,
            request: issuer::IssuanceRequestBodyV1 {
                schema_version: 1,
                issuer_public_key: predecessor.policy().recovery_issuer_public_key.clone(),
                policy_binding,
                predecessor_authority_id: predecessor.authority_id().map_err(|e| e.to_string())?,
                certificate_digest: recovery_certificate_digest(&certificate)
                    .map_err(|e| e.to_string())?,
                observation_nonce: blake3::hash(&revision.to_be_bytes()).to_hex().to_string(),
                minimum_anchor: independent_floor.clone(),
            },
            grant_revision: revision,
            current_anchor: current,
        },
        witness_key,
    )
    .map_err(|e| e.to_string())?;
    let checkpoint = external.checkpoint();
    let raw = RecoveryPermissionBootstrapV1 {
        predecessor_checkpoint_digest: checkpoint.digest().map_err(|e| e.to_string())?,
        predecessor_checkpoint: checkpoint,
        predecessor_context_version: prior.map(|_| 2),
        certificate,
        fencing,
        tail,
        issuer_witness: witness,
        minimum_issuer_anchor: independent_floor,
        prior_permission: prior.map(|p| Box::new(p.permission_evidence().clone())),
    };
    let verified = raw.verify(trust, &raw.predecessor_checkpoint.initial_certificate)?;
    Ok((raw, verified))
}
fn certificate_tail(tail: &RecoveryTailWitnessV1) -> Result<RecoveryTailV1, String> {
    let (frozen, candidate, decision) = match tail {
        RecoveryTailWitnessV1::Empty => return Ok(RecoveryTailV1::Empty),
        RecoveryTailWitnessV1::Frozen(frozen) => (frozen, None, false),
        RecoveryTailWitnessV1::Prepared { frozen, candidate } => (frozen, Some(candidate), false),
        RecoveryTailWitnessV1::Decision { frozen, candidate } => (frozen, Some(candidate), true),
    };
    let position = frozen.reservation.body.next_position;
    let reservation_id = frozen
        .reservation
        .body
        .reservation_id()
        .map_err(|e| e.to_string())?;
    let handoff = frozen.reservation.body.handoff.clone();
    match candidate {
        None => Ok(RecoveryTailV1::Frozen {
            position,
            reservation_id,
            handoff,
        }),
        Some(candidate) => {
            let record_id = candidate.record.record_id().map_err(|e| e.to_string())?;
            if decision {
                Ok(RecoveryTailV1::Decision {
                    position,
                    reservation_id,
                    record_id,
                    handoff,
                })
            } else {
                Ok(RecoveryTailV1::Prepared {
                    position,
                    reservation_id,
                    record_id,
                    handoff,
                })
            }
        }
    }
}

pub(crate) fn normal_execution_proof(
    authority: &VerifiedAuthorityV1,
    parent: &VerifiedFormalCommitV1,
    salt: u8,
    signer_keys: [u8; 3],
) -> FormalQualifiedCommitProofV1 {
    let request_digest = fixtures::h(salt);
    let payload_digest = fixtures::h(salt.wrapping_add(1));
    let after_state_root = fixtures::h(salt.wrapping_add(2));
    let frozen_body = FormalFrozenBodyV1 {
        schema_version: 1,
        world: parent.record().world.clone(),
        authority_id: authority.authority_id().unwrap(),
        epoch: authority.definition().epoch,
        activation_ref: authority.activation_ref().to_owned(),
        parent: parent.head(),
        next_position: parent.record().position + 1,
        request_digest: request_digest.clone(),
        payload_digest: payload_digest.clone(),
        runtime_manifest_digest: parent.record().runtime_manifest_digest.clone(),
        governing_manifest_digest: parent.record().governing_manifest_digest.clone(),
        execution_policy_digest: parent.record().execution_policy_digest.clone(),
        pre_state_root: parent.record().after_state_root.clone(),
        frozen_material_digest: fixtures::h(salt.wrapping_add(3)),
        handoff: None,
    };
    let reservation_id = frozen_body.reservation_id().unwrap();
    let frozen_receipt = |role, binding: &EndpointSignerBindingV1, key_id| {
        let body = FormalFrozenReceiptBodyV1 {
            authority_id: authority.authority_id().unwrap(),
            role,
            instance_digest: binding.instance.digest().unwrap(),
            reservation_id: reservation_id.clone(),
        };
        FormalFrozenReceiptV1 {
            signature_hex: fixtures::sign(frozen_receipt_signing_bytes(&body).unwrap(), key_id),
            body,
        }
    };
    let frozen = FormalFrozenCertificateV1 {
        reservation: SignedFormalFrozenV1 {
            signature_hex: fixtures::sign(
                frozen_signing_bytes(&frozen_body).unwrap(),
                signer_keys[0],
            ),
            body: frozen_body,
        },
        primary: frozen_receipt(
            EndpointRole::Primary,
            &authority.definition().primary,
            signer_keys[1],
        ),
        replica: frozen_receipt(
            EndpointRole::Replica,
            &authority.definition().replica,
            signer_keys[2],
        ),
    };

    let mut record = parent.record().clone();
    record.kind = FormalRecordKindV1::Execution;
    record.position += 1;
    record.parent_record_id = parent.head().record_id;
    record.original_authority_id = authority.authority_id().unwrap();
    record.original_epoch = authority.definition().epoch;
    record.activation_ref = authority.activation_ref().to_owned();
    record.request_digest = request_digest;
    record.payload_digest = payload_digest.clone();
    record.frozen_reservation_id = Some(reservation_id);
    record.before_state_root = parent.record().after_state_root.clone();
    record.after_state_root = after_state_root.clone();
    record.action_root = fixtures::h(salt.wrapping_add(4));
    record.event_root = fixtures::h(salt.wrapping_add(5));
    record.result_root = fixtures::h(salt.wrapping_add(6));
    record
        .artifact_roots
        .insert(ArtifactRole::Input, payload_digest);
    record
        .artifact_roots
        .insert(ArtifactRole::Snapshot, after_state_root);
    fixtures::qualified_proof(
        record,
        Some(frozen),
        authority,
        Some(parent),
        None,
        signer_keys[0],
        signer_keys[1],
        signer_keys[2],
    )
}

fn domain_bytes<T: Serialize>(domain: &str, value: &T) -> Vec<u8> {
    let mut bytes = (domain.len() as u64).to_be_bytes().to_vec();
    bytes.extend(domain.as_bytes());
    bytes.extend(serde_cbor::to_vec(value).unwrap());
    bytes
}

pub(crate) fn epoch_seal_with_tail(
    predecessor: &VerifiedAuthorityV1,
    cut: &VerifiedFormalReadAnchorV1,
    next_epoch: u64,
    signer_key: u8,
    role: EndpointRole,
    tail: SealedTailV1,
) -> EpochSealReceiptV1 {
    let instance = match role {
        EndpointRole::Primary => predecessor.definition().primary.instance.clone(),
        EndpointRole::Replica => predecessor.definition().replica.instance.clone(),
    };
    let complete = HeadAnchor {
        position: cut.head().record().position,
        decision_hash: cut.head().head().record_id.clone(),
        qualified: true,
    };
    let checkpoint_before = EndpointCheckpointBindingV1 {
        revision: 4,
        commitment: fixtures::h(120 + signer_key),
        head: complete.clone(),
    };
    let body = EpochSealBodyV1 {
        schema_version: 1,
        instance: instance.clone(),
        recovery_operation: fixtures::h(150 + next_epoch as u8),
        highest_complete: complete.clone(),
        checkpoint_before: checkpoint_before.clone(),
        tail,
        next_epoch_floor: next_epoch,
    };
    let checkpoint = EndpointCheckpointBindingV1 {
        revision: checkpoint_before.revision + 1,
        commitment: fixtures::h(160 + signer_key),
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
        signature: fixtures::sign(
            domain_bytes("oasis7.endpoint.monotonic-provider.v1", &statement),
            3,
        ),
        statement,
    };
    let mut receipt =
        EpochSealReceiptV1::sign(body.clone(), provider, &fixtures::key(signer_key)).unwrap();
    let request = ProtectedEndpointSigningRequestV1 {
        schema_version: 1,
        instance_digest: instance.digest().unwrap(),
        checkpoint,
        challenge: fixtures::h(170 + signer_key),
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
        provider_signature: fixtures::sign(
            domain_bytes(
                "oasis7.formal.protected_endpoint_signature.v1",
                &protected_body,
            ),
            3,
        ),
        body: protected_body,
    });
    receipt
}

pub(crate) fn successor(
    predecessor: &VerifiedAuthorityV1,
    cut: &VerifiedFormalReadAnchorV1,
    epoch: u64,
    signer_keys: [u8; 3],
) -> AuthorityDefinitionV1 {
    let mut next = predecessor.definition().clone();
    next.epoch = epoch;
    next.writer_public_key = fixtures::public(signer_keys[0]);
    next.predecessor_authority_id = Some(predecessor.authority_id().unwrap());
    next.valid_from_position = cut.head().record().position + 1;
    for (binding, signer, role) in [
        (&mut next.primary, signer_keys[1], EndpointRole::Primary),
        (&mut next.replica, signer_keys[2], EndpointRole::Replica),
    ] {
        binding.instance.authority_epoch = epoch;
        binding.instance.endpoint_role = role;
        binding.instance.endpoint_id = format!("history-{epoch}-{role:?}");
        binding.instance.endpoint_public_key = fixtures::public(signer);
        binding.instance.instance_id = fixtures::h(signer + 10);
        binding.instance.storage_id = fixtures::h(signer + 20);
        binding.instance.storage_fingerprint = fixtures::h(signer + 30);
        binding.fault_domain_id = format!("history-domain-{epoch}-{role:?}");
    }
    next
}

pub(crate) fn permission_evidence_at_cut(
    cut: &VerifiedFormalReadAnchorV1,
    trust: &InitialActivationTrustV1,
    epoch: u64,
    next_signers: [u8; 3],
    predecessor_sealers: [u8; 2],
    prior: Option<&VerifiedRecoveryBootstrapV1>,
    floor: &issuer::IssuerAnchorV1,
) -> (RecoveryPermissionBootstrapV1, VerifiedRecoveryBootstrapV1) {
    permission_evidence_with_tail(
        cut,
        trust,
        epoch,
        next_signers,
        predecessor_sealers,
        RecoveryTailWitnessV1::Empty,
        SealedTailV1::empty(),
        prior,
        floor,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "the fixture threads explicit tail and seal parameters across recovery epochs"
)]
pub(crate) fn permission_evidence_with_tail(
    cut: &VerifiedFormalReadAnchorV1,
    trust: &InitialActivationTrustV1,
    epoch: u64,
    next_signers: [u8; 3],
    predecessor_sealers: [u8; 2],
    witness: RecoveryTailWitnessV1,
    sealed_tail: SealedTailV1,
    prior: Option<&VerifiedRecoveryBootstrapV1>,
    floor: &issuer::IssuerAnchorV1,
) -> (RecoveryPermissionBootstrapV1, VerifiedRecoveryBootstrapV1) {
    let successor = successor(cut.authority(), cut, epoch, next_signers);
    let seals = [
        epoch_seal_with_tail(
            cut.authority(),
            cut,
            epoch,
            predecessor_sealers[0],
            EndpointRole::Primary,
            sealed_tail.clone(),
        ),
        epoch_seal_with_tail(
            cut.authority(),
            cut,
            epoch,
            predecessor_sealers[1],
            EndpointRole::Replica,
            sealed_tail,
        ),
    ];
    permission_for_sealed_endpoints(
        cut,
        trust,
        successor,
        witness,
        seals,
        prior,
        &fixtures::key(1),
        &fixtures::key(2),
        floor.clone(),
    )
    .unwrap()
}
