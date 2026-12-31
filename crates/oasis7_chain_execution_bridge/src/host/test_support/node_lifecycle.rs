//! Self-contained full-sync V3 network-gate test fixture for BFT execution tests.
// keep(dead_code): shared test fixture surface across cfg-gated formal/BFT test matrix
#![allow(dead_code)]
use crate::formal_live_service::full_sync_read_gate::{
    FullSyncIssuerReadEvidenceRequestV3, FullSyncIssuerReadEvidenceSource,
    FullSyncIssuerReadEvidenceV3, FullSyncV3ReadGate,
};
use crate::formal_live_service::{FormalReadError, FormalReadResult};
use ed25519_dalek::SigningKey;
use oasis7_client_api::world_service::WorldIdentity;
use oasis7_client_api::world_service_full_sync::{
    FormalNodeReadGrantBodyV1, FormalNodeReadGrantV1, FormalNodeReadRoleV1,
};
use oasis7_distfs::controlled_authority::formal::InitialActivationTrustV1;
use oasis7_distfs::controlled_authority::formal::full_sync_issuer::*;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn key(seed: u8) -> SigningKey {
    SigningKey::from_bytes(&[seed; 32])
}

fn public(seed: u8) -> String {
    hex::encode(key(seed).verifying_key().to_bytes())
}

fn issuer_hash(seed: u8) -> String {
    hex::encode([seed; 32])
}

const PROVIDER_KEY: u8 = 91;
const READER_KEY: u8 = 92;
const MANAGER_KEY: u8 = 15;
const V2_ISSUER_KEY: u8 = 12;
const LEASE_SIGNER_KEY: u8 = 14;
const WITNESS_KEY: u8 = 13;
const PROVIDER_INCARNATION: u8 = 23;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

#[derive(Clone)]
struct IssuerFixture {
    trust: InitialActivationTrustV1,
    signed_v2: SignedFullSyncIssuerPolicyV2,
    verified_v2: VerifiedFullSyncIssuerPolicyV2,
    signed_v3: SignedFullSyncIssuerPolicyV3,
    verified_v3: VerifiedFullSyncIssuerPolicyV3,
    minimum_v3: FullSyncIssuerAnchorV3,
    history: FullSyncIssuerHistoryV3,
    target: FullSyncIssuerTargetV2,
    lease_not_before: u64,
    lease_expires: u64,
}

fn issue_lease_fixture(trust: InitialActivationTrustV1, base: u64) -> IssuerFixture {
    issue_lease_fixture_role(trust, base, FullSyncReadRoleV2::StateSync)
}
fn issue_lease_fixture_role(
    trust: InitialActivationTrustV1,
    base: u64,
    role: FullSyncReadRoleV2,
) -> IssuerFixture {
    issue_lease_fixture_keys(
        trust,
        base,
        role,
        READER_KEY,
        PROVIDER_KEY,
        PROVIDER_INCARNATION,
        &[PROVIDER_KEY],
    )
}
fn issue_lease_fixture_keys(
    trust: InitialActivationTrustV1,
    base: u64,
    role: FullSyncReadRoleV2,
    reader: u8,
    provider: u8,
    incarnation: u8,
    providers: &[u8],
) -> IssuerFixture {
    let signed_v2 = SignedFullSyncIssuerPolicyV2::sign(
        FullSyncIssuerPolicyBodyV2 {
            schema_version: 2,
            root_public_key: trust.issuer_public_key.clone(),
            activation_trust_digest: full_sync_activation_trust_digest_v2(&trust).unwrap(),
            world: trust.world.clone(),
            authority_epoch: 1,
            allowed_roles: vec![FullSyncReadRoleV2::StateSync],
            management_public_key: public(MANAGER_KEY),
            issuer_public_key: public(V2_ISSUER_KEY),
            witness_public_key: public(WITNESS_KEY),
            signer_generation: 1,
        },
        &key(9),
    )
    .unwrap();
    let verified_v2 = VerifiedFullSyncIssuerPolicyV2::verify(&signed_v2, &trust).unwrap();
    let signed_v3 = SignedFullSyncIssuerPolicyV3::sign(
        FullSyncIssuerPolicyBodyV3 {
            schema_version: 3,
            root_public_key: trust.issuer_public_key.clone(),
            activation_trust_digest: full_sync_activation_trust_digest_v3(&trust).unwrap(),
            world: trust.world.clone(),
            authority_epoch: 1,
            scope_digest: verified_v2.scope_digest().into(),
            allowed_roles: if providers.len() > 1 {
                vec![
                    FullSyncReadRoleV2::StateSync,
                    FullSyncReadRoleV2::FullReadOnly,
                    FullSyncReadRoleV2::BftPendingCandidateV1,
                ]
            } else if role == FullSyncReadRoleV2::StateSync {
                vec![role]
            } else {
                vec![FullSyncReadRoleV2::StateSync, role]
            },
            provider_public_keys: providers
                .iter()
                .map(|seed| public(*seed))
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect(),
            management_public_key: public(MANAGER_KEY),
            lease_signer_public_key: public(LEASE_SIGNER_KEY),
            witness_public_key: public(WITNESS_KEY),
            signer_generation: 2,
            max_authorization_staleness_ms: 30_000,
            max_clock_uncertainty_ms: 100,
            clock_profile_digest: issuer_hash(35),
        },
        &key(9),
    )
    .unwrap();
    let verified_v3 =
        VerifiedFullSyncIssuerPolicyV3::verify(&signed_v3, &trust, &verified_v2).unwrap();
    let mut target = FullSyncIssuerTargetV2 {
        node_public_key: public(reader),
        role: FullSyncReadRoleV2::StateSync,
    };
    let target_not_before = base.saturating_sub(1_000);
    let target_expires = base + 60_000;

    let empty =
        VerifiedFullSyncIssuerStateV2::from_committed_records(verified_v2.clone(), vec![]).unwrap();
    let command = SignedFullSyncIssuerCommandV2::sign(
        FullSyncIssuerCommandBodyV2 {
            schema_version: 2,
            world: verified_v2.body().world.clone(),
            authority_epoch: verified_v2.body().authority_epoch,
            scope_digest: verified_v2.scope_digest().into(),
            policy_digest: verified_v2.policy_digest().into(),
            signer_generation: verified_v2.body().signer_generation,
            transition: None,
            target: target.clone(),
            operation: FullSyncIssuerOperationV2::Issue {
                not_before_unix_ms: target_not_before,
                expires_unix_ms: target_expires,
            },
            expected_head: empty.anchor().clone(),
            expected_target_generation: 0,
            request_id: issuer_hash(40),
            command_nonce: issuer_hash(41),
        },
        &key(MANAGER_KEY),
    )
    .unwrap();
    let prepared_v2 = empty.prepare(command).unwrap();
    let v2_record = prepared_v2.record().unwrap().clone();
    let v2_query = SignedFullSyncIssuerQueryV2::sign(
        &verified_v2,
        v2_record.previous_anchor.clone(),
        [42; 32],
        &key(V2_ISSUER_KEY),
    )
    .unwrap();
    let v2_observation = SignedFullSyncIssuerObservationV2::sign(
        FullSyncIssuerObservationBodyV2 {
            schema_version: 2,
            query: v2_query,
            current_anchor: v2_record.previous_anchor.clone(),
        },
        &key(WITNESS_KEY),
    )
    .unwrap();
    let v2_receipt =
        SignedFullSyncIssuerReceiptV2::sign(v2_observation.clone(), &v2_record, &key(WITNESS_KEY))
            .unwrap();
    let v2_state = prepared_v2.commit(v2_receipt).unwrap().state().clone();

    let migration = SignedFullSyncIssuerMigrationV3::sign(
        FullSyncIssuerMigrationBodyV3 {
            schema_version: 3,
            previous_v2_policy_digest: verified_v2.policy_digest().into(),
            previous_v2_signer_generation: verified_v2.body().signer_generation,
            expected_v2_head: v2_state.anchor().clone(),
            new_policy: signed_v3.clone(),
            request_id: issuer_hash(43),
            manager_nonce: issuer_hash(44),
        },
        &key(MANAGER_KEY),
    )
    .unwrap();
    let migration_observation = v2_observation_for_test(&verified_v2, v2_state.anchor(), 45);
    let prepared_migration = v2_state
        .prepare_migration_v3(verified_v3.clone(), migration, &migration_observation)
        .unwrap();
    let migration_record = prepared_migration.record().unwrap().clone();
    let migration_receipt = SignedFullSyncIssuerReceiptV3::sign(
        FullSyncIssuerReceiptObservationV3::Migration(migration_observation),
        &migration_record,
        &key(WITNESS_KEY),
    )
    .unwrap();
    let migration_decision = prepared_migration.commit(migration_receipt).unwrap();
    let minimum_v3 = migration_decision.record().next_anchor.clone();
    let mut migrated = migration_decision.state().clone();
    let mut v3_entries = vec![migration_decision.entry().clone()];
    if role != FullSyncReadRoleV2::StateSync {
        target.role = role;
        let observed = v3_observation_for_test(&verified_v3, migrated.anchor(), 61, base);
        let command = SignedFullSyncIssuerCommandV3::sign(
            FullSyncIssuerCommandBodyV3 {
                schema_version: 3,
                world: verified_v3.body().world.clone(),
                authority_epoch: verified_v3.body().authority_epoch,
                scope_digest: verified_v3.scope_digest().into(),
                policy_digest: verified_v3.policy_digest().into(),
                signer_generation: verified_v3.body().signer_generation,
                target: target.clone(),
                operation: FullSyncIssuerOperationV3::Issue {
                    not_before_unix_ms: target_not_before,
                    expires_unix_ms: target_expires,
                },
                expected_head: migrated.anchor().clone(),
                expected_target_generation: 0,
                request_id: issuer_hash(62),
                command_nonce: issuer_hash(63),
            },
            &key(MANAGER_KEY),
        )
        .unwrap();
        let prepared = migrated.prepare_management(command, &observed).unwrap();
        let record = prepared.record().unwrap().clone();
        let receipt = SignedFullSyncIssuerReceiptV3::sign(
            FullSyncIssuerReceiptObservationV3::V3(observed),
            &record,
            &key(WITNESS_KEY),
        )
        .unwrap();
        let decision = prepared.commit(receipt).unwrap();
        migrated = decision.state().clone();
        v3_entries.push(decision.entry().clone());
    }

    let lease_creation_time = base + 1_000;
    let lease_observation =
        v3_observation_for_test(&verified_v3, migrated.anchor(), 46, lease_creation_time);
    let request = SignedFullSyncProviderLeaseRequestV3::sign(
        FullSyncProviderLeaseRequestBodyV3 {
            schema_version: 3,
            world: verified_v3.body().world.clone(),
            authority_epoch: verified_v3.body().authority_epoch,
            scope_digest: verified_v3.scope_digest().into(),
            policy_digest: verified_v3.policy_digest().into(),
            signer_generation: verified_v3.body().signer_generation,
            provider_public_key: public(provider),
            provider_incarnation: issuer_hash(incarnation),
            lease_id: issuer_hash(47),
            request_id: issuer_hash(48),
            request_nonce: issuer_hash(49),
            expected_head: migrated.anchor().clone(),
            target: target.clone(),
            target_generation: 1,
        },
        &key(provider),
    )
    .unwrap();
    let prepared_lease = migrated
        .prepare_lease(request, &lease_observation, &key(LEASE_SIGNER_KEY))
        .unwrap();
    let lease_record = prepared_lease.record().unwrap().clone();
    let lease_not_before = transition_payload_not_before(&lease_record);
    let lease_receipt = SignedFullSyncIssuerReceiptV3::sign(
        FullSyncIssuerReceiptObservationV3::V3(lease_observation),
        &lease_record,
        &key(WITNESS_KEY),
    )
    .unwrap();
    let lease_decision = prepared_lease.commit(lease_receipt).unwrap();
    let lease_expires = match &lease_decision.record().event {
        FullSyncIssuerEventV3::Lease { lease, .. } => lease.body.expires_unix_ms,
        _ => unreachable!(),
    };
    let history = FullSyncIssuerHistoryV3 {
        v2_entries: v2_state.records().to_vec(),
        v3_entries: {
            v3_entries.push(lease_decision.entry().clone());
            v3_entries
        },
    };
    IssuerFixture {
        trust,
        signed_v2,
        verified_v2,
        signed_v3,
        verified_v3,
        minimum_v3,
        history,
        target,
        lease_not_before,
        lease_expires,
    }
}

fn v2_observation_for_test(
    policy: &VerifiedFullSyncIssuerPolicyV2,
    anchor: &FullSyncIssuerAnchorV2,
    nonce: u8,
) -> SignedFullSyncIssuerObservationV2 {
    let query =
        SignedFullSyncIssuerQueryV2::sign(policy, anchor.clone(), [nonce; 32], &key(V2_ISSUER_KEY))
            .unwrap();
    SignedFullSyncIssuerObservationV2::sign(
        FullSyncIssuerObservationBodyV2 {
            schema_version: 2,
            query,
            current_anchor: anchor.clone(),
        },
        &key(WITNESS_KEY),
    )
    .unwrap()
}

fn v3_observation_for_test(
    policy: &VerifiedFullSyncIssuerPolicyV3,
    anchor: &FullSyncIssuerAnchorV3,
    nonce: u8,
    time: u64,
) -> SignedFullSyncIssuerObservationV3 {
    v3_observation_with_nonce_for_test(policy, anchor, [nonce; 32], time)
}
fn v3_observation_with_nonce_for_test(
    policy: &VerifiedFullSyncIssuerPolicyV3,
    anchor: &FullSyncIssuerAnchorV3,
    nonce: [u8; 32],
    time: u64,
) -> SignedFullSyncIssuerObservationV3 {
    let query =
        SignedFullSyncIssuerQueryV3::sign(policy, anchor.clone(), nonce, &key(LEASE_SIGNER_KEY))
            .unwrap();
    SignedFullSyncIssuerObservationV3::sign(
        FullSyncIssuerObservationBodyV3 {
            schema_version: 3,
            query,
            current_anchor: anchor.clone(),
            protected_time: FullSyncIssuerProtectedTimeIntervalV3 {
                earliest_unix_ms: time,
                latest_unix_ms: time,
                clock_profile_digest: policy.body().clock_profile_digest.clone(),
            },
        },
        &key(WITNESS_KEY),
    )
    .unwrap()
}

struct SignedEvidenceSource {
    policy: VerifiedFullSyncIssuerPolicyV3,
    history: Mutex<FullSyncIssuerHistoryV3>,
    fetches: AtomicU64,
    protected_time: AtomicU64,
    delay: Mutex<Duration>,
    bad_nonce: Mutex<bool>,
    unavailable: Mutex<bool>,
}

impl SignedEvidenceSource {
    fn new(fixture: &IssuerFixture, protected_time: u64) -> Self {
        Self {
            policy: fixture.verified_v3.clone(),
            history: Mutex::new(fixture.history.clone()),
            fetches: AtomicU64::new(0),
            protected_time: AtomicU64::new(protected_time),
            delay: Mutex::new(Duration::ZERO),
            bad_nonce: Mutex::new(false),
            unavailable: Mutex::new(false),
        }
    }

    fn set_time(&self, time: u64) {
        self.protected_time.store(time, Ordering::SeqCst);
    }

    fn fetch_count(&self) -> u64 {
        self.fetches.load(Ordering::SeqCst)
    }

    fn delay_by(&self, delay: Duration) {
        *self.delay.lock().unwrap() = delay;
    }

    fn return_bad_nonce(&self, yes: bool) {
        *self.bad_nonce.lock().unwrap() = yes;
    }

    fn set_unavailable(&self, yes: bool) {
        *self.unavailable.lock().unwrap() = yes;
    }

    fn remove_committed_lease(&self) {
        self.history
            .lock()
            .unwrap()
            .v3_entries
            .retain(|entry| !matches!(&entry.record.event, FullSyncIssuerEventV3::Lease { .. }));
    }

    fn revoke_target(&self, fixture: &IssuerFixture) {
        let history = self.history.lock().unwrap().clone();
        let current_anchor = history
            .v3_entries
            .last()
            .unwrap()
            .record
            .next_anchor
            .clone();
        let protected_time = self.protected_time.load(Ordering::SeqCst);
        let observation =
            v3_observation_for_test(&fixture.verified_v3, &current_anchor, 51, protected_time);
        let current = VerifiedFullSyncIssuerStateV3::from_witness_observation(
            fixture.verified_v2.clone(),
            fixture.verified_v3.clone(),
            history.clone(),
            &observation,
        )
        .unwrap();
        let command = SignedFullSyncIssuerCommandV3::sign(
            FullSyncIssuerCommandBodyV3 {
                schema_version: 3,
                world: fixture.verified_v3.body().world.clone(),
                authority_epoch: fixture.verified_v3.body().authority_epoch,
                scope_digest: fixture.verified_v3.scope_digest().into(),
                policy_digest: fixture.verified_v3.policy_digest().into(),
                signer_generation: fixture.verified_v3.body().signer_generation,
                target: fixture.target.clone(),
                operation: FullSyncIssuerOperationV3::Revoke,
                expected_head: current.anchor().clone(),
                expected_target_generation: 1,
                request_id: issuer_hash(52),
                command_nonce: issuer_hash(53),
            },
            &key(MANAGER_KEY),
        )
        .unwrap();
        let prepared = current.prepare_management(command, &observation).unwrap();
        let record = prepared.record().unwrap().clone();
        let receipt = SignedFullSyncIssuerReceiptV3::sign(
            FullSyncIssuerReceiptObservationV3::V3(observation),
            &record,
            &key(WITNESS_KEY),
        )
        .unwrap();
        let decision = prepared.commit(receipt).unwrap();
        self.history
            .lock()
            .unwrap()
            .v3_entries
            .push(decision.entry().clone());
    }
}

impl FullSyncIssuerReadEvidenceSource for SignedEvidenceSource {
    fn fetch(
        &self,
        request: &FullSyncIssuerReadEvidenceRequestV3,
    ) -> FormalReadResult<FullSyncIssuerReadEvidenceV3> {
        self.fetches.fetch_add(1, Ordering::SeqCst);
        if *self.unavailable.lock().unwrap() {
            return Err(FormalReadError::NotReady("test witness unavailable".into()));
        }
        let delay = *self.delay.lock().unwrap();
        if !delay.is_zero() {
            std::thread::sleep(delay);
        }
        if Instant::now() > request.deadline {
            return Err(FormalReadError::NotReady(
                "test evidence deadline expired".into(),
            ));
        }
        let history = self.history.lock().unwrap().clone();
        let current_anchor = history
            .v3_entries
            .last()
            .expect("fixture has migration and lease records")
            .record
            .next_anchor
            .clone();
        let nonce = if *self.bad_nonce.lock().unwrap() {
            let mut wrong = request.observation_nonce;
            wrong[0] ^= 1;
            wrong
        } else {
            request.observation_nonce
        };
        let query = SignedFullSyncIssuerQueryV3::sign(
            &self.policy,
            request.minimum_anchor.clone(),
            nonce,
            &key(LEASE_SIGNER_KEY),
        )
        .map_err(|error| FormalReadError::Integrity(error.to_string()))?;
        let time = self.protected_time.load(Ordering::SeqCst);
        let observation = SignedFullSyncIssuerObservationV3::sign(
            FullSyncIssuerObservationBodyV3 {
                schema_version: 3,
                query: query.clone(),
                current_anchor,
                protected_time: FullSyncIssuerProtectedTimeIntervalV3 {
                    earliest_unix_ms: time,
                    latest_unix_ms: time,
                    clock_profile_digest: self.policy.body().clock_profile_digest.clone(),
                },
            },
            &key(WITNESS_KEY),
        )
        .map_err(|error| FormalReadError::Integrity(error.to_string()))?;
        Ok(FullSyncIssuerReadEvidenceV3 {
            query,
            observation,
            history,
        })
    }
}
fn transition_payload_not_before(record: &FullSyncIssuerRecordV3) -> u64 {
    match &record.event {
        FullSyncIssuerEventV3::Lease { lease, .. } => lease.body.not_before_unix_ms,
        _ => panic!("expected lease record"),
    }
}

pub(crate) struct NetworkGates {
    pub gates: Vec<Arc<FullSyncV3ReadGate>>,
    pub policy_digest: String,
    pub committed_grants: Vec<FormalNodeReadGrantV1>,
    pub revoke_committed: Box<dyn Fn(u8) + Send + Sync>,
}
pub(crate) fn network_gates(trust: InitialActivationTrustV1) -> NetworkGates {
    network_gates_for_count(trust, 3)
}
pub(crate) fn network_gates_for_count(trust: InitialActivationTrustV1, count: u8) -> NetworkGates {
    network_gates_with_candidate_readers(trust, count, &[])
}

/// Provision independent issuer permissions for future finality-key readers.
/// These extra subjects receive only PendingCandidate, never FullReadOnly or
/// consensus membership, and do not add a provider or runtime node.
pub(crate) fn network_gates_with_candidate_readers(
    trust: InitialActivationTrustV1,
    count: u8,
    extra_candidate_readers: &[u8],
) -> NetworkGates {
    assert!((1..=5).contains(&count));
    assert!(
        extra_candidate_readers
            .iter()
            .all(|reader| !(120..120 + count).contains(reader))
    );
    let base = now_ms();
    let providers: Vec<u8> = (200..200 + count).collect();
    let mut f = issue_lease_fixture_keys(
        trust,
        base,
        FullSyncReadRoleV2::BftPendingCandidateV1,
        120,
        200,
        220,
        &providers,
    );
    let observation = v3_observation_for_test(
        &f.verified_v3,
        &f.history.v3_entries.last().unwrap().record.next_anchor,
        80,
        base + 2000,
    );
    let mut state = VerifiedFullSyncIssuerStateV3::from_witness_observation(
        f.verified_v2.clone(),
        f.verified_v3.clone(),
        f.history.clone(),
        &observation,
    )
    .unwrap();
    let mut nonce = 81u16;
    let subjects = (120..120 + count)
        .flat_map(|reader| {
            [
                FullSyncReadRoleV2::BftPendingCandidateV1,
                FullSyncReadRoleV2::FullReadOnly,
            ]
            .into_iter()
            .map(move |role| (reader, role))
        })
        .chain(
            extra_candidate_readers
                .iter()
                .copied()
                .map(|reader| (reader, FullSyncReadRoleV2::BftPendingCandidateV1)),
        );
    for (reader, role) in subjects {
        let target = FullSyncIssuerTargetV2 {
            node_public_key: public(if role == FullSyncReadRoleV2::FullReadOnly {
                reader + 10
            } else {
                reader
            }),
            role,
        };
        if !(reader == 120 && role == FullSyncReadRoleV2::BftPendingCandidateV1) {
            let observed = v3_observation_with_nonce_for_test(
                &f.verified_v3,
                state.anchor(),
                *blake3::hash(&nonce.to_be_bytes()).as_bytes(),
                base + 2000,
            );
            nonce += 1;
            let command = SignedFullSyncIssuerCommandV3::sign(
                FullSyncIssuerCommandBodyV3 {
                    schema_version: 3,
                    world: f.verified_v3.body().world.clone(),
                    authority_epoch: 1,
                    scope_digest: f.verified_v3.scope_digest().into(),
                    policy_digest: f.verified_v3.policy_digest().into(),
                    signer_generation: 2,
                    target: target.clone(),
                    operation: FullSyncIssuerOperationV3::Issue {
                        not_before_unix_ms: base.saturating_sub(1000),
                        expires_unix_ms: base + 60000,
                    },
                    expected_head: state.anchor().clone(),
                    expected_target_generation: 0,
                    request_id: operation_nonce(nonce),
                    command_nonce: operation_nonce(nonce + 1),
                },
                &key(MANAGER_KEY),
            )
            .unwrap();
            nonce += 2;
            let prepared = state.prepare_management(command, &observed).unwrap();
            let record = prepared.record().unwrap().clone();
            let receipt = SignedFullSyncIssuerReceiptV3::sign(
                FullSyncIssuerReceiptObservationV3::V3(observed),
                &record,
                &key(WITNESS_KEY),
            )
            .unwrap();
            let decision = prepared.commit(receipt).unwrap();
            state = decision.state().clone();
            f.history.v3_entries.push(decision.entry().clone());
        }
        for (index, provider) in providers.iter().enumerate() {
            let observed = v3_observation_with_nonce_for_test(
                &f.verified_v3,
                state.anchor(),
                *blake3::hash(&nonce.to_be_bytes()).as_bytes(),
                base + 2000,
            );
            nonce += 1;
            let request = SignedFullSyncProviderLeaseRequestV3::sign(
                FullSyncProviderLeaseRequestBodyV3 {
                    schema_version: 3,
                    world: f.verified_v3.body().world.clone(),
                    authority_epoch: 1,
                    scope_digest: f.verified_v3.scope_digest().into(),
                    policy_digest: f.verified_v3.policy_digest().into(),
                    signer_generation: 2,
                    provider_public_key: public(*provider),
                    provider_incarnation: issuer_hash(220 + index as u8),
                    lease_id: operation_nonce(nonce),
                    request_id: operation_nonce(nonce + 1),
                    request_nonce: operation_nonce(nonce + 2),
                    expected_head: state.anchor().clone(),
                    target: target.clone(),
                    target_generation: 1,
                },
                &key(*provider),
            )
            .unwrap();
            nonce += 3;
            let prepared = state
                .prepare_lease(request, &observed, &key(LEASE_SIGNER_KEY))
                .unwrap();
            let record = prepared.record().unwrap().clone();
            let receipt = SignedFullSyncIssuerReceiptV3::sign(
                FullSyncIssuerReceiptObservationV3::V3(observed),
                &record,
                &key(WITNESS_KEY),
            )
            .unwrap();
            let decision = prepared.commit(receipt).unwrap();
            state = decision.state().clone();
            f.history.v3_entries.push(decision.entry().clone());
        }
    }
    let source = Arc::new(SignedEvidenceSource::new(&f, base + 2000));
    let gates = providers
        .iter()
        .enumerate()
        .map(|(index, provider)| {
            Arc::new(
                FullSyncV3ReadGate::new(
                    f.trust.clone(),
                    f.signed_v2.clone(),
                    f.signed_v3.clone(),
                    f.minimum_v3.clone(),
                    public(*provider),
                    issuer_hash(220 + index as u8),
                    source.clone(),
                )
                .unwrap(),
            )
        })
        .collect();
    let committed_grants = (120..120 + count)
        .map(|reader| {
            FormalNodeReadGrantV1::sign(
                FormalNodeReadGrantBodyV1 {
                    schema_version: 1,
                    world: WorldIdentity {
                        world_id: f.trust.world.world_id.clone(),
                        genesis_digest: f.trust.world.genesis_digest.clone(),
                    },
                    chain_id: f.trust.world.chain_id.clone(),
                    node_public_key: public(reader + 10),
                    role: FormalNodeReadRoleV1::FullReadOnly,
                    grant_epoch: 1,
                    authority_epoch: 1,
                    not_before_unix_ms: base.saturating_sub(1000),
                    expires_unix_ms: base + 60000,
                },
                &hex::encode([9; 32]),
            )
            .unwrap()
        })
        .collect();
    let revoke_source = source.clone();
    let revoke_fixture = f.clone();
    NetworkGates {
        gates,
        policy_digest: f.verified_v3.policy_digest().into(),
        committed_grants,
        revoke_committed: Box::new(move |index| {
            let mut fixture = revoke_fixture.clone();
            fixture.target.node_public_key = public(130 + index);
            fixture.target.role = FullSyncReadRoleV2::FullReadOnly;
            revoke_source.revoke_target(&fixture);
        }),
    }
}

fn operation_nonce(value: u16) -> String {
    blake3::hash(&value.to_be_bytes()).to_hex().to_string()
}
