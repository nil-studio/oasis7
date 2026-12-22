//! Real signed qualified-H protocol fixtures and native authenticated TCP.
//! The backend/clock below are explicit memory doubles, not World execution or
//! physical custody evidence. World must still authorize the complete action.
use super::*;
use crate::protected_bft_v3::*;
use ed25519_dalek::{Signer, SigningKey};
use oasis7_agent_api::world_action::GovernanceAuthorizationV1;
use oasis7_bft_protocol::v2::{BftScopeV2, BftValidatorV2};
use oasis7_formal_bft::{BftProfileTargetV2, BftSchedulePolicyV2, verify_formal_bft_handoff_v2};
use oasis7_formal_fixture_support::fixtures;
use oasis7_formal_protocol::controlled_authority::formal::{
    FormalCompletionBranchV1, InitialActivationTrustV1, ProfileHandoffV1,
    VerifiedFormalReadAnchorV1, verify_formal_qualified,
};
use std::{
    collections::BTreeMap,
    net::{SocketAddr, TcpListener},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};
pub(in crate::protected_bft_v3) fn key(n: u8) -> SigningKey {
    SigningKey::from_bytes(&[n; 32])
}
pub(in crate::protected_bft_v3) fn public(n: u8) -> String {
    hex::encode(key(n).verifying_key().to_bytes())
}
pub(in crate::protected_bft_v3) fn hash(n: u8) -> String {
    hex::encode([n; 32])
}
pub(in crate::protected_bft_v3) fn binding() -> BftSignerBindingV3 {
    let (certificate, authority, initial_proof, initial_commit) = fixtures::initial_with_profile(2);
    let trust = InitialActivationTrustV1 {
        issuer_public_key: fixtures::public(9),
        world: certificate.body.authority.world.clone(),
        initial_state_root: certificate.body.initial_state_root.clone(),
        governing_manifest_digest: certificate.body.governing_manifest_digest.clone(),
        recovery_policy_digest: certificate.body.recovery_policy.digest().unwrap(),
    };
    let anchor =
        VerifiedFormalReadAnchorV1::from_initial(&certificate, &trust, &initial_proof).unwrap();
    let scope = BftScopeV2 {
        world_id: trust.world.world_id.clone(),
        chain_id: trust.world.chain_id.clone(),
        genesis_hash: trust.world.genesis_digest.clone(),
    };
    let target = BftProfileTargetV2::new(
        scope,
        2,
        vec![BftValidatorV2 {
            validator_id: "validator-a".into(),
            public_key_hex: public(31),
            voting_power: 1,
        }],
        BftSchedulePolicyV2::new(5, "bft").unwrap(),
    )
    .unwrap();
    let handoff = ProfileHandoffV1 {
        next_profile: "bft".into(),
        next_profile_version: 1,
        next_authority_digest: target.target_digest().unwrap(),
        valid_from_position: 3,
    };
    let frozen = fixtures::frozen(&authority, &initial_commit, Some(handoff));
    let record = fixtures::execution(&authority, &frozen);
    let proof = fixtures::proof(
        record.clone(),
        &authority,
        FormalCompletionBranchV1::Normal,
        None,
        Some(frozen),
        4,
        5,
        6,
    );
    let committed =
        verify_formal_qualified(&proof, &authority, Some(&initial_commit), None).unwrap();
    let anchor = anchor.after_verified_commit(authority, committed).unwrap();
    let handoff = verify_formal_bft_handoff_v2(&anchor, target).unwrap();
    let schedule = handoff
        .initial_schedule_after_handoff_replay(
            &record.after_state_root,
            &record.governing_manifest_digest,
        )
        .unwrap();
    let mut provisioned = vec![
        BftSignerKeyIdentityV3 {
            validator_id: "validator-a".into(),
            public_key_hex: public(31),
        },
        BftSignerKeyIdentityV3 {
            validator_id: "validator-a".into(),
            public_key_hex: public(32),
        },
    ];
    provisioned.sort_by(|a, b| a.public_key_hex.cmp(&b.public_key_hex));
    BftSignerBindingV3::new(
        handoff,
        schedule,
        hash(70),
        "validator-a".into(),
        provisioned,
        oasis7_consensus::tendermint_v1::BftTimeoutsV1 {
            propose_ms: 100,
            prevote_ms: 100,
            precommit_ms: 100,
            round_delta_ms: 10,
        },
        "rotation-native-runtime".into(),
        public(34),
    )
    .unwrap()
}
pub(in crate::protected_bft_v3) fn body(binding: &BftSignerBindingV3) -> FinalityKeyRotationBodyV1 {
    let schedule = binding.initial_schedule();
    FinalityKeyRotationBodyV1 {
        schema_version: 1,
        authorization: GovernanceAuthorizationV1 {
            schema_version: 1,
            world_id: binding.scope.world_id.clone(),
            chain_id: binding.scope.chain_id.clone(),
            genesis_digest: binding.scope.genesis_hash.clone(),
            parent_position: schedule.parent_tick(),
            parent_record_id: schedule.parent_commit_ref().into(),
            parent_state_root: schedule.parent_state_root().into(),
            policy_digest: hash(71),
            controller_account_id: "world-must-check-controller".into(),
            nonce: 1,
            valid_from_position: schedule.height(),
            valid_through_position: schedule.height(),
            signatures: BTreeMap::new(),
        },
        rotation_id: "original-rotation".into(),
        candidate_id: "world-must-check-admission".into(),
        node_id: binding.local_validator_id.clone(),
        expected_generation: 1,
        old_public_key_hex: public(31),
        new_public_key_hex: public(32),
        decision_height: schedule.height(),
        activation_height: schedule.height() + 2,
        target_epoch: 1,
    }
}
struct Handle {
    key: SigningKey,
    disabled: Option<Arc<AtomicUsize>>,
}
impl BftSigningKeyHandleV3 for Handle {
    fn public_key_hex(&self) -> String {
        hex::encode(self.key.verifying_key().to_bytes())
    }
    fn sign_preimage(&self, bytes: &[u8]) -> Result<[u8; 64], BftSignerErrorV3> {
        if let Some(calls) = &self.disabled {
            calls.fetch_add(1, Ordering::SeqCst);
            return Err(BftSignerErrorV3("test original key unavailable".into()));
        }
        Ok(self.key.sign(bytes).to_bytes())
    }
}
struct Backend {
    binding: String,
    snapshot: Arc<Mutex<BftSignerBackendSnapshotV3>>,
    fresh: Option<Arc<Mutex<FreshSlot>>>,
}

struct FreshSlot {
    marker: BftPrivateRetentionCreationMarkerV1,
    original: Option<BftPrivateRetentionActivationV1>,
    reservation: Option<BftFirstReservedOriginalV1>,
    reservation_hold: Option<Arc<AtomicUsize>>,
    reserved_response_bytes: u64,
    mismatched_readback: bool,
    lose_commit_acknowledgement: bool,
    activation_signs: Arc<AtomicUsize>,
    original_envelope: Option<OriginalEnvelope>,
}
#[derive(Default)]
struct OriginalEnvelope {
    operations: BTreeMap<String, BftRetainedOriginalOperationV1>,
    commits: usize,
    lose_ack: bool,
    mismatch_readback: bool,
}
impl FreshSlot {
    fn with_signer(&self, signer: &BftSignerBackendSnapshotV3) -> BftFreshCoverageSnapshotV1 {
        BftFreshCoverageSnapshotV1 {
            signer: signer.clone(),
            marker: self.marker.clone(),
            original: self.original.clone(),
            reserved_response_bytes: self.reserved_response_bytes,
        }
    }
    fn original_transaction(
        &self,
        signer: &BftSignerBackendSnapshotV3,
    ) -> Result<BftOriginalRetentionTxnSnapshotV1, BftSignerErrorV3> {
        let envelope = self
            .original_envelope
            .as_ref()
            .ok_or_else(|| invalid("test original envelope unsupported"))?;
        Ok(BftOriginalRetentionTxnSnapshotV1 {
            current_retention: None,
            current: BftFirstReserveSnapshotV1 {
                current: self.with_signer(signer),
                reservation: self.reservation.clone(),
            },
            original_operations: envelope.operations.clone(),
        })
    }
}
impl Backend {
    fn check(
        snapshot: &BftSignerBackendSnapshotV3,
        generation: u64,
        token: &str,
    ) -> Result<(), BftSignerErrorV3> {
        if snapshot.lease_generation != generation
            || token.is_empty()
            || snapshot.lease_token_digest != token
        {
            Err(BftSignerErrorV3("test lease fenced".into()))
        } else {
            Ok(())
        }
    }
}
impl BftSignerBackendV3 for Backend {
    fn load_provisioned(
        &mut self,
        binding: &str,
    ) -> Result<BftSignerBackendSnapshotV3, BftSignerErrorV3> {
        if binding != self.binding {
            return Err(BftSignerErrorV3("test binding differs".into()));
        }
        Ok(self.snapshot.lock().unwrap().clone())
    }
    fn acquire_lease(
        &mut self,
        binding: &str,
        generation: u64,
        token: &str,
    ) -> Result<BftSignerAcquireOutcomeV3, BftSignerErrorV3> {
        self.load_provisioned(binding)?;
        let mut s = self.snapshot.lock().unwrap();
        if s.lease_generation != generation || !s.lease_token_digest.is_empty() {
            return Ok(BftSignerAcquireOutcomeV3::Conflict(s.clone()));
        }
        s.lease_generation += 1;
        s.lease_token_digest = token.into();
        Ok(BftSignerAcquireOutcomeV3::Acquired(s.clone()))
    }
    fn release_lease(
        &mut self,
        generation: u64,
        token: &str,
    ) -> Result<BftSignerBackendSnapshotV3, BftSignerErrorV3> {
        let mut s = self.snapshot.lock().unwrap();
        Self::check(&s, generation, token)?;
        s.lease_generation += 1;
        s.lease_token_digest.clear();
        Ok(s.clone())
    }
    fn read_for_lease(
        &mut self,
        generation: u64,
        token: &str,
    ) -> Result<BftSignerBackendSnapshotV3, BftSignerErrorV3> {
        let s = self.snapshot.lock().unwrap();
        Self::check(&s, generation, token)?;
        Ok(s.clone())
    }
    fn protected_time_ms(&mut self, generation: u64, token: &str) -> Result<i64, BftSignerErrorV3> {
        let mut s = self.snapshot.lock().unwrap();
        Self::check(&s, generation, token)?;
        s.protected_time_floor_ms += 1;
        Ok(s.protected_time_floor_ms)
    }
    fn read_fresh_coverage_for_lease(
        &mut self,
        generation: u64,
        token: &str,
    ) -> Result<BftFreshCoverageSnapshotV1, BftSignerErrorV3> {
        let signer = self.snapshot.lock().unwrap();
        Self::check(&signer, generation, token)?;
        let original = self
            .fresh
            .as_ref()
            .ok_or_else(|| invalid("test Fresh namespace absent"))?;
        let original = original.lock().unwrap();
        let mut observed = original.with_signer(&signer);
        if original.mismatched_readback && observed.original.is_some() {
            observed.reserved_response_bytes += 1;
        }
        Ok(observed)
    }

    fn compare_and_commit_fresh_coverage(
        &mut self,
        expected: &BftFreshCoverageSnapshotV1,
        next: &BftFreshCoverageSnapshotV1,
    ) -> Result<(), BftSignerErrorV3> {
        // Both snapshots are protected by the signer lock across the whole
        // comparison and replacement. Every sidecar reader takes it first.
        let mut signer = self.snapshot.lock().unwrap();
        let mut slot = self
            .fresh
            .as_ref()
            .ok_or_else(|| invalid("test Fresh namespace absent"))?
            .lock()
            .unwrap();
        if slot.with_signer(&signer) != *expected
            || next.marker != expected.marker
            || next.signer.lease_generation != signer.lease_generation
            || next.signer.lease_token_digest != signer.lease_token_digest
            || next.signer.protected_time_floor_ms != signer.protected_time_floor_ms
            || next.reserved_response_bytes <= slot.reserved_response_bytes
            || next.original.is_none()
            || slot.original.as_ref().is_some_and(|original| {
                next.original.as_ref() != Some(original) || next.signer.state != signer.state
            })
        {
            return Err(invalid("test Fresh atomic transaction differs"));
        }
        *signer = next.signer.clone();
        slot.original = next.original.clone();
        slot.reserved_response_bytes = next.reserved_response_bytes;
        if std::mem::take(&mut slot.lose_commit_acknowledgement) {
            return Err(invalid(
                "test Fresh commit acknowledgement lost after durable write",
            ));
        }
        Ok(())
    }

    fn read_first_reserve_for_lease(
        &mut self,
        generation: u64,
        token: &str,
    ) -> Result<BftFirstReserveSnapshotV1, BftSignerErrorV3> {
        let signer = self.snapshot.lock().unwrap();
        Self::check(&signer, generation, token)?;
        let slot = self
            .fresh
            .as_ref()
            .ok_or_else(|| invalid("test original reserve namespace absent"))?
            .lock()
            .unwrap();
        assert!(
            slot.original_envelope.is_none(),
            "legacy read bypassed envelope"
        );
        Ok(BftFirstReserveSnapshotV1 {
            current: slot.with_signer(&signer),
            reservation: slot.reservation.clone(),
        })
    }

    fn compare_and_commit_first_reserve(
        &mut self,
        expected: &BftFirstReserveSnapshotV1,
        next: &BftFirstReserveSnapshotV1,
    ) -> Result<(), BftSignerErrorV3> {
        let mut signer = self.snapshot.lock().unwrap();
        let mut slot = self
            .fresh
            .as_ref()
            .ok_or_else(|| invalid("test original reserve namespace absent"))?
            .lock()
            .unwrap();
        assert!(
            slot.original_envelope.is_none(),
            "legacy CAS bypassed envelope"
        );
        if slot.with_signer(&signer) != expected.current
            || slot.reservation != expected.reservation
            || next.current.marker != slot.marker
            || next.current.original != slot.original
            || next.current.signer.lease_generation != signer.lease_generation
            || next.current.signer.lease_token_digest != signer.lease_token_digest
            || next.current.signer.protected_time_floor_ms != signer.protected_time_floor_ms
            || next.current.reserved_response_bytes <= slot.reserved_response_bytes
            || next.reservation.is_none()
            || slot.reservation.as_ref().is_some_and(|original| {
                next.reservation.as_ref() != Some(original)
                    || next.current.signer.state != signer.state
            })
        {
            return Err(invalid("test first Reserve atomic transaction differs"));
        }
        if slot.reservation.is_none() {
            assert_eq!(
                slot.reservation_hold
                    .as_ref()
                    .unwrap()
                    .load(Ordering::SeqCst),
                1
            );
        }
        *signer = next.current.signer.clone();
        slot.reservation = next.reservation.clone();
        slot.reserved_response_bytes = next.current.reserved_response_bytes;
        Ok(())
    }

    fn read_original_operation_envelope_for_lease(
        &mut self,
        generation: u64,
        token: &str,
    ) -> Result<BftOriginalRetentionTxnSnapshotV1, BftSignerErrorV3> {
        let signer = self.snapshot.lock().unwrap();
        Self::check(&signer, generation, token)?;
        let slot = self.fresh.as_ref().unwrap().lock().unwrap();
        let mut observed = slot.original_transaction(&signer)?;
        let envelope = slot.original_envelope.as_ref().unwrap();
        if envelope.mismatch_readback && envelope.commits > 0 {
            // A valid but different historical byte string must also poison
            // the writer, even when the entire FirstReserve tuple matches.
            let old = observed.original_operations.values_mut().next().unwrap();
            old.signed_receipt_bytes.reverse();
            old.original_receipt_digest =
                BftRetainedOriginalOperationV1::receipt_digest_from_original_bytes(
                    &old.signed_receipt_bytes,
                );
            observed.validate()?;
        }
        Ok(observed)
    }

    fn compare_and_commit_original_operation_envelope(
        &mut self,
        expected: &BftOriginalRetentionTxnSnapshotV1,
        next: &BftOriginalRetentionTxnSnapshotV1,
    ) -> Result<(), BftSignerErrorV3> {
        // The signer lock protects the COMPLETE comparison and replacement;
        // never implement this with a legacy CAS followed by a sidecar write.
        let mut signer = self.snapshot.lock().unwrap();
        let mut slot = self.fresh.as_ref().unwrap().lock().unwrap();
        let actual = slot.original_transaction(&signer)?;
        next.validate()?;
        if next.original_operations != expected.original_operations {
            let added: Vec<_> = next
                .original_operations
                .iter()
                .filter(|(id, _)| !expected.original_operations.contains_key(*id))
                .collect();
            assert_eq!(added.len(), 1);
            assert_eq!(
                expected
                    .prepare_single_atomic_operation(next.current.clone(), added[0].1.clone())?,
                *next
            );
        }
        if actual != *expected
            || next.current.current.marker != slot.marker
            || next.current.current.original != slot.original
            || next.current.current.signer.lease_generation != signer.lease_generation
            || next.current.current.signer.lease_token_digest != signer.lease_token_digest
            || next.current.current.signer.protected_time_floor_ms != signer.protected_time_floor_ms
            || next.current.current.reserved_response_bytes <= slot.reserved_response_bytes
            || next.current.reservation.is_none()
            || slot.reservation.as_ref().is_some_and(|original| {
                next.current.reservation.as_ref() != Some(original)
                    || next.current.current.signer.state != signer.state
            })
        {
            return Err(invalid("test complete original transaction differs"));
        }
        if slot.reservation.is_none() {
            assert_eq!(
                slot.reservation_hold
                    .as_ref()
                    .unwrap()
                    .load(Ordering::SeqCst),
                1
            );
        }
        *signer = next.current.current.signer.clone();
        slot.reservation = next.current.reservation.clone();
        slot.reserved_response_bytes = next.current.current.reserved_response_bytes;
        let envelope = slot.original_envelope.as_mut().unwrap();
        envelope.operations = next.original_operations.clone();
        envelope.commits += 1;
        if envelope.lose_ack {
            return Err(invalid("test original transaction acknowledgement lost"));
        }
        Ok(())
    }

    fn compare_and_swap(
        &mut self,
        generation: u64,
        token: &str,
        revision: u64,
        digest: &str,
        event: Option<i64>,
        next: BftSignerStateV3,
    ) -> Result<BftSignerBackendSnapshotV3, BftSignerErrorV3> {
        let mut s = self.snapshot.lock().unwrap();
        Self::check(&s, generation, token)?;
        assert!(
            s.state.private_retention.is_none(),
            "generic CAS touched a covered source"
        );
        if s.state.revision != revision
            || s.state.state_digest != digest
            || next.revision != revision + 1
        {
            return Err(BftSignerErrorV3("test exact CAS differs".into()));
        }
        if let Some(t) = event {
            s.protected_time_floor_ms = s.protected_time_floor_ms.max(t);
        }
        s.state = next;
        Ok(s.clone())
    }
}
pub(in crate::protected_bft_v3) fn native(
    binding: &BftSignerBindingV3,
    snapshot: &Arc<Mutex<BftSignerBackendSnapshotV3>>,
    disabled: Option<Arc<AtomicUsize>>,
) -> (RemoteBftSignerProviderV3, thread::JoinHandle<()>) {
    let service = BftSignerServiceV3::open(
        binding.clone(),
        Box::new(Handle {
            key: key(33),
            disabled: None,
        }),
        vec![
            Box::new(Handle {
                key: key(31),
                disabled: disabled.clone(),
            }),
            Box::new(Handle {
                key: key(32),
                disabled,
            }),
        ],
        Box::new(Backend {
            binding: binding.digest().unwrap(),
            snapshot: snapshot.clone(),
            fresh: None,
        }),
    )
    .unwrap();
    native_service(binding, service)
}

fn native_service(
    binding: &BftSignerBindingV3,
    service: BftSignerServiceV3,
) -> (RemoteBftSignerProviderV3, thread::JoinHandle<()>) {
    native_service_expected(binding, service, false)
}

fn native_service_expected(
    binding: &BftSignerBindingV3,
    service: BftSignerServiceV3,
    expect_error: bool,
) -> (RemoteBftSignerProviderV3, thread::JoinHandle<()>) {
    native_service_recorded(binding, service, expect_error, Arc::default())
}

struct RecordedStream(std::net::TcpStream, Arc<Mutex<Vec<u8>>>);
impl std::io::Read for RecordedStream {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        let count = std::io::Read::read(&mut self.0, bytes)?;
        self.1.lock().unwrap().extend_from_slice(&bytes[..count]);
        Ok(count)
    }
}
impl std::io::Write for RecordedStream {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        std::io::Write::write(&mut self.0, bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        std::io::Write::flush(&mut self.0)
    }
}

fn native_service_recorded(
    binding: &BftSignerBindingV3,
    service: BftSignerServiceV3,
    expect_error: bool,
    captured: Arc<Mutex<Vec<u8>>>,
) -> (RemoteBftSignerProviderV3, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address: SocketAddr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        let mut stream = RecordedStream(stream, captured);
        if expect_error {
            assert_bft_v3_rotation_err(
                service.serve_connection(&mut stream),
                "service.serve_connection(&mut stream)",
            );
        } else {
            service
                .serve_connection(&mut stream)
                .expect("serve valid BFT v3 connection");
        }
    });
    let client = RemoteBftSignerProviderV3::new(
        address,
        Duration::from_secs(20),
        binding.clone(),
        key(34),
        BftSignerTrustV3 {
            schema_version: 3,
            provider_public_key: public(33),
            binding_digest: binding.digest().unwrap(),
        },
    )
    .unwrap();
    (client, server)
}
#[path = "fresh_coverage_tests.rs"]
mod fresh_coverage_tests;

#[test]
fn native_typed_rotation_proofs_are_archived_before_release_and_cold_retry_never_resigns() {
    let binding = binding();
    let body = body(&binding);
    let snapshot = Arc::new(Mutex::new(BftSignerBackendSnapshotV3 {
        state: BftSignerStateV3::from_handoff(&binding).unwrap(),
        lease_generation: 1,
        lease_token_digest: String::new(),
        protected_time_floor_ms: 100,
    }));
    let (provider, server) = native(&binding, &snapshot, None);
    let mut lease = provider.acquire(&binding).unwrap();
    let original = lease.checkpoint().unwrap();
    assert_bft_v3_rotation_err(
        lease.sign_finality_rotation_proof(
            original.state.revision,
            &original.state.state_digest,
            &body,
            FinalityKeyRotationRoleV1::OldKeyAuthorization,
        ),
        "lease .sign_finality_rotation_proof( original.state.revision, &original.",
    );
    assert_eq!(lease.checkpoint().unwrap().state, original.state);
    let enabled = lease
        .enable_membership(original.state.revision, &original.state.state_digest)
        .unwrap();
    let (old, after_old) = lease
        .sign_finality_rotation_proof(
            enabled.state.revision,
            &enabled.state.state_digest,
            &body,
            FinalityKeyRotationRoleV1::OldKeyAuthorization,
        )
        .unwrap();
    let (new, completed) = lease
        .sign_finality_rotation_proof(
            after_old.state.revision,
            &after_old.state.state_digest,
            &body,
            FinalityKeyRotationRoleV1::NewKeyPossession,
        )
        .unwrap();
    assert_eq!(
        completed
            .state
            .finality_rotation_proofs
            .as_ref()
            .unwrap()
            .records
            .len(),
        2
    );
    assert_eq!(completed.state.journal, enabled.state.journal);
    assert_eq!(completed.state.history, enabled.state.history);
    assert_eq!(
        completed.state.membership_install,
        enabled.state.membership_install
    );
    verify_proof(&body, &old, FinalityKeyRotationRoleV1::OldKeyAuthorization).unwrap();
    verify_proof(&body, &new, FinalityKeyRotationRoleV1::NewKeyPossession).unwrap();
    assert_bft_v3_rotation_err(
        verify_proof(&body, &old, FinalityKeyRotationRoleV1::NewKeyPossession),
        "verify_proof(&body, &old, FinalityKeyRotationRoleV1::NewKeyPossession)",
    );
    let signature: [u8; 64] = hex::decode(&old.signature_hex).unwrap().try_into().unwrap();
    assert_bft_v3_rotation_err(
        key(31).verifying_key().verify_strict(
            &body
                .signing_bytes(FinalityKeyRotationRoleV1::NewKeyPossession)
                .unwrap(),
            &ed25519_dalek::Signature::from_bytes(&signature),
        ),
        "old consent signature cannot cross the new-possession domain even under the same verification key",
    );
    assert_eq!(
        completed
            .state
            .journal
            .as_ref()
            .unwrap()
            .local_signing_public_key(),
        public(31)
    );

    let mut corrupt = completed.state.clone();
    corrupt.finality_rotation_proofs.as_mut().unwrap().records[0]
        .proof
        .signature_hex = hash(90).repeat(2);
    assert_bft_v3_rotation_err(
        validate_archive(&binding, &corrupt),
        "validate_archive(&binding, &corrupt)",
    );
    let mut changed = body.clone();
    changed.authorization.nonce += 1;
    assert_bft_v3_rotation_err(
        lease.sign_finality_rotation_proof(
            completed.state.revision,
            &completed.state.state_digest,
            &changed,
            FinalityKeyRotationRoleV1::OldKeyAuthorization,
        ),
        "lease .sign_finality_rotation_proof( completed.state.revision, &complete",
    );
    let mut bad = body.clone();
    bad.rotation_id = "wrong-parent".into();
    bad.authorization.parent_record_id = hash(91);
    assert_bft_v3_rotation_err(
        lease.sign_finality_rotation_proof(
            completed.state.revision,
            &completed.state.state_digest,
            &bad,
            FinalityKeyRotationRoleV1::OldKeyAuthorization,
        ),
        "lease .sign_finality_rotation_proof( completed.state.revision, &complete",
    );
    let mut bad = body.clone();
    bad.rotation_id = "unprovisioned".into();
    bad.new_public_key_hex = public(40);
    assert_bft_v3_rotation_err(
        lease.sign_finality_rotation_proof(
            completed.state.revision,
            &completed.state.state_digest,
            &bad,
            FinalityKeyRotationRoleV1::NewKeyPossession,
        ),
        "lease .sign_finality_rotation_proof( completed.state.revision, &complete",
    );
    let mut erased = completed.state.candidate();
    erased.finality_rotation_proofs = None;
    assert_bft_v3_rotation_err(
        lease.advance(
            completed.state.revision,
            &completed.state.state_digest,
            erased,
        ),
        "lease .advance( completed.state.revision, &completed.state.state_digest,",
    );
    assert_eq!(lease.checkpoint().unwrap().state, completed.state);
    drop(lease);
    server.join().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let (provider, server) = native(&binding, &snapshot, Some(calls.clone()));
    let mut lease = provider.acquire(&binding).unwrap();
    for (role, expected) in [
        (FinalityKeyRotationRoleV1::OldKeyAuthorization, old),
        (FinalityKeyRotationRoleV1::NewKeyPossession, new),
    ] {
        let (proof, checkpoint) = lease
            .sign_finality_rotation_proof(
                enabled.state.revision,
                &enabled.state.state_digest,
                &body,
                role,
            )
            .unwrap();
        assert_eq!(proof, expected);
        assert_eq!(checkpoint.state, completed.state);
    }
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "original result must not call either unavailable key"
    );
    let mut fresh = body;
    fresh.rotation_id = "another-consent-candidate".into();
    assert_bft_v3_rotation_err(
        lease.sign_finality_rotation_proof(
            completed.state.revision,
            &completed.state.state_digest,
            &fresh,
            FinalityKeyRotationRoleV1::OldKeyAuthorization,
        ),
        "lease .sign_finality_rotation_proof( completed.state.revision, &complete",
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(lease.checkpoint().unwrap().state, completed.state);
    drop(lease);
    server.join().unwrap();
}
#[test]
fn rotation_archive_rejects_declared_65_entries_before_allocating_records() {
    let mut bytes = vec![0xa1];
    bytes.extend(serde_cbor::to_vec(&"records").unwrap());
    bytes.extend([0x98, 0x41]);
    let error = serde_cbor::from_slice::<BftFinalityRotationProofArchiveV3>(&bytes)
        .unwrap_err()
        .to_string();
    assert!(error.contains("record count exceeds bound"), "{error}");
}

fn assert_bft_v3_rotation_err<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected protected BFT v3 rotation rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}
