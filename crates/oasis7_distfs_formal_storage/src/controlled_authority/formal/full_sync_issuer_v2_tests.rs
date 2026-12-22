use super::*;
use crate::controlled_authority::formal::*;
use ed25519_dalek::SigningKey;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

fn key(n: u8) -> SigningKey {
    SigningKey::from_bytes(&[n; 32])
}

fn public(n: u8) -> String {
    hex::encode(key(n).verifying_key().as_bytes())
}

fn hash(n: u8) -> String {
    hex::encode([n; 32])
}

fn assert_err_contains<T, E: std::fmt::Display>(result: Result<T, E>, expected: &str) {
    let Err(err) = result else {
        panic!("expected Err containing {expected:?}, got Ok");
    };
    let msg = err.to_string();
    assert!(msg.contains(expected), "expected {expected:?} in {msg:?}");
}

fn trust() -> InitialActivationTrustV1 {
    InitialActivationTrustV1 {
        issuer_public_key: public(1),
        world: FormalWorldIdentityV1 {
            world_id: "durable-full-sync-issuer-test".into(),
            chain_id: "issuer-test-chain".into(),
            genesis_digest: hash(31),
        },
        initial_state_root: hash(32),
        governing_manifest_digest: hash(33),
        recovery_policy_digest: hash(34),
    }
}

fn signed_policy(
    generation: u64,
    issuer: u8,
    manager: u8,
    witness: u8,
) -> SignedFullSyncIssuerPolicyV2 {
    let trust = trust();
    SignedFullSyncIssuerPolicyV2::sign(
        FullSyncIssuerPolicyBodyV2 {
            schema_version: 2,
            root_public_key: public(1),
            activation_trust_digest: full_sync_activation_trust_digest_v2(&trust).unwrap(),
            world: trust.world.clone(),
            authority_epoch: 3,
            allowed_roles: vec![
                FullSyncReadRoleV2::StateSync,
                FullSyncReadRoleV2::FullReadOnly,
            ],
            management_public_key: public(manager),
            issuer_public_key: public(issuer),
            witness_public_key: public(witness),
            signer_generation: generation,
        },
        &key(1),
    )
    .unwrap()
}

fn policy(generation: u64, issuer: u8, manager: u8, witness: u8) -> VerifiedFullSyncIssuerPolicyV2 {
    VerifiedFullSyncIssuerPolicyV2::verify(
        &signed_policy(generation, issuer, manager, witness),
        &trust(),
    )
    .unwrap()
}

fn genesis(policy: &VerifiedFullSyncIssuerPolicyV2) -> FullSyncIssuerAnchorV2 {
    VerifiedFullSyncIssuerStateV2::from_committed_records(policy.clone(), vec![])
        .unwrap()
        .anchor()
        .clone()
}

fn target(node: u8, role: FullSyncReadRoleV2) -> FullSyncIssuerTargetV2 {
    FullSyncIssuerTargetV2 {
        node_public_key: public(node),
        role,
    }
}

fn command(
    state: &VerifiedFullSyncIssuerStateV2,
    policy: &VerifiedFullSyncIssuerPolicyV2,
    request: u8,
    nonce: u8,
    target: FullSyncIssuerTargetV2,
    operation: FullSyncIssuerOperationV2,
    target_generation: u64,
) -> SignedFullSyncIssuerCommandV2 {
    SignedFullSyncIssuerCommandV2::sign(
        FullSyncIssuerCommandBodyV2 {
            schema_version: 2,
            world: policy.body().world.clone(),
            authority_epoch: policy.body().authority_epoch,
            scope_digest: policy.scope_digest().into(),
            policy_digest: policy.policy_digest().into(),
            signer_generation: policy.body().signer_generation,
            transition: None,
            target,
            operation,
            expected_head: state.anchor().clone(),
            expected_target_generation: target_generation,
            request_id: hash(request),
            command_nonce: hash(nonce),
        },
        &key(if policy.body().signer_generation == 1 {
            2
        } else {
            9
        }),
    )
    .unwrap()
}

fn issue(
    state: &VerifiedFullSyncIssuerStateV2,
    policy: &VerifiedFullSyncIssuerPolicyV2,
    request: u8,
    target: FullSyncIssuerTargetV2,
    generation: u64,
) -> SignedFullSyncIssuerCommandV2 {
    command(
        state,
        policy,
        request,
        request.wrapping_add(80),
        target,
        FullSyncIssuerOperationV2::Issue {
            not_before_unix_ms: 100,
            expires_unix_ms: 10_000,
        },
        generation,
    )
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = fs::canonicalize(std::env::temp_dir()).unwrap();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = root.join(format!(
            "o7-full-sync-issuer-{label}-{}-{now}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Copy)]
enum CommitFault {
    BeforeCommit,
    LoseReply,
    BlockLocalLedger,
}

/// Explicitly simulated witness behavior. This fake is not evidence of an
/// independent fault domain or production anti-rollback durability.
struct SimulatedWitness {
    policy: VerifiedFullSyncIssuerPolicyV2,
    key: SigningKey,
    entries: Vec<FullSyncIssuerCommittedEntryV2>,
    fault: Option<CommitFault>,
    /// Advances the independently simulated witness between a loser's fresh
    /// observation and CAS, forcing a genuine stale-head interleaving.
    advance_before_next_cas: Option<SignedFullSyncIssuerCommandV2>,
    local_directory: Option<PathBuf>,
    truncate_response: bool,
}

/// Replays authentic historical wire material without possessing either key.
struct ReplayedObservation<'a> {
    current: &'a mut SimulatedWitness,
    captured: SignedFullSyncIssuerObservationV2,
    captured_entries: Vec<FullSyncIssuerCommittedEntryV2>,
    replay_on: usize,
    observations: usize,
    replaying: bool,
    commits: usize,
}

impl FullSyncIssuerWitnessV2 for ReplayedObservation<'_> {
    fn observe(
        &mut self,
        query: &SignedFullSyncIssuerQueryV2,
    ) -> Result<SignedFullSyncIssuerObservationV2, FormalError> {
        self.observations += 1;
        self.replaying = self.observations == self.replay_on;
        if self.replaying {
            assert_ne!(query, &self.captured.body.query);
            Ok(self.captured.clone())
        } else {
            self.current.observe(query)
        }
    }

    fn records_after(
        &mut self,
        after: &FullSyncIssuerAnchorV2,
        through: &FullSyncIssuerAnchorV2,
    ) -> Result<Vec<FullSyncIssuerCommittedEntryV2>, FormalError> {
        if self.replaying {
            assert_eq!(through, &self.captured.body.current_anchor);
            Ok(self.captured_entries.clone())
        } else {
            self.current.records_after(after, through)
        }
    }

    fn commit(
        &mut self,
        observation: &SignedFullSyncIssuerObservationV2,
        record: &FullSyncIssuerRecordV2,
    ) -> Result<SignedFullSyncIssuerReceiptV2, FormalError> {
        self.commits += 1;
        self.current.commit(observation, record)
    }
}

#[test]
fn replayed_observation_cannot_reopen_old_backup_or_bypass_external_floor() {
    let temp = TempDir::new("replayed-observation-backup");
    let policy = policy(1, 3, 2, 4);
    let mut witness = SimulatedWitness::new(policy.clone());
    let issue = witness.issue_for(171, 5);
    let mut issuer = witness.store(temp.path());
    issuer.manage(issue, &mut witness).unwrap();
    let backup = fs::read(temp.path().join(LEDGER_FILE)).unwrap();
    let query =
        SignedFullSyncIssuerQueryV2::sign(&policy, genesis(&policy), [177; 32], &key(3)).unwrap();
    let captured = witness.observe(&query).unwrap();
    let captured_entries = witness.entries.clone();
    let revoke = command(
        &witness.state().unwrap(),
        &policy,
        172,
        173,
        target(5, FullSyncReadRoleV2::StateSync),
        FullSyncIssuerOperationV2::Revoke,
        1,
    );
    issuer.manage(revoke, &mut witness).unwrap();
    let current_floor = witness.state().unwrap().anchor().clone();
    drop(issuer);
    fs::write(temp.path().join(LEDGER_FILE), &backup).unwrap();

    // Neither a fresh nonce at the original floor nor a stronger external
    // floor can be satisfied by an old, otherwise valid signed response.
    for floor in [genesis(&policy), current_floor.clone()] {
        let mut replay = ReplayedObservation {
            current: &mut witness,
            captured: captured.clone(),
            captured_entries: captured_entries.clone(),
            replay_on: 1,
            observations: 0,
            replaying: false,
            commits: 0,
        };
        assert_err_contains(
            DurableFullSyncIssuerV2::open(temp.path(), policy.clone(), key(3), floor, &mut replay),
            "full-sync witness response does not bind the fresh query",
        );
        assert_eq!(replay.commits, 0);
        assert_eq!(fs::read(temp.path().join(LEDGER_FILE)).unwrap(), backup);
    }
    let reopened = DurableFullSyncIssuerV2::open(
        temp.path(),
        policy.clone(),
        key(3),
        current_floor,
        &mut witness,
    )
    .unwrap();
    drop(reopened);
    let local: LedgerFile = read_optional_bounded(&temp.path().join(LEDGER_FILE), MAX_LEDGER_BYTES)
        .unwrap()
        .unwrap();
    assert_eq!(local.entries, witness.entries);
    assert!(
        !witness
            .state()
            .unwrap()
            .target_state(&target(5, FullSyncReadRoleV2::StateSync),)
            .unwrap()
            .active
    );
}

#[test]
fn replayed_same_head_observation_cannot_authorize_intent_cas() {
    let temp = TempDir::new("replayed-observation-cas");
    let policy = policy(1, 3, 2, 4);
    let mut witness = SimulatedWitness::new(policy.clone());
    let mut issuer = witness.store(temp.path());
    let command = witness.issue_for(174, 5);
    let query =
        SignedFullSyncIssuerQueryV2::sign(&policy, genesis(&policy), [178; 32], &key(3)).unwrap();
    let captured = witness.observe(&query).unwrap();
    let mut replay = ReplayedObservation {
        current: &mut witness,
        captured,
        captured_entries: vec![],
        replay_on: 2,
        observations: 0,
        replaying: false,
        commits: 0,
    };
    assert_err_contains(
        issuer.manage(command.clone(), &mut replay),
        "full-sync witness response does not bind the fresh query",
    );
    assert_eq!(replay.observations, 2);
    assert_eq!(replay.commits, 0);
    assert!(replay.current.entries.is_empty());
    assert!(!temp.path().join(PENDING_FILE).exists());
    drop(replay);
    assert!(issuer.manage(command, &mut witness).is_ok());
    assert_eq!(witness.entries.len(), 1);
}

impl SimulatedWitness {
    fn new(policy: VerifiedFullSyncIssuerPolicyV2) -> Self {
        // Test keys use a repeated seed byte; identify the seed by its public key.
        let seed = (2u8..=20)
            .find(|candidate| public(*candidate) == policy.body().witness_public_key)
            .unwrap();
        Self {
            policy,
            key: key(seed),
            entries: Vec::new(),
            fault: None,
            advance_before_next_cas: None,
            local_directory: None,
            truncate_response: false,
        }
    }

    fn state(&self) -> Result<VerifiedFullSyncIssuerStateV2, FormalError> {
        VerifiedFullSyncIssuerStateV2::from_committed_records(
            self.policy.clone(),
            self.entries.clone(),
        )
    }

    fn store(&mut self, dir: &Path) -> DurableFullSyncIssuerV2 {
        self.try_store(dir).unwrap()
    }

    fn try_store(&mut self, dir: &Path) -> Result<DurableFullSyncIssuerV2, FormalError> {
        DurableFullSyncIssuerV2::open(
            dir,
            self.policy.clone(),
            key((2u8..=20)
                .find(|n| public(*n) == self.policy.body().issuer_public_key)
                .unwrap()),
            genesis(&self.policy),
            self,
        )
    }

    fn issue_for(&self, request: u8, node: u8) -> SignedFullSyncIssuerCommandV2 {
        issue(
            &self.state().unwrap(),
            &self.policy,
            request,
            target(node, FullSyncReadRoleV2::StateSync),
            0,
        )
    }

    fn commit_as_winner(
        &mut self,
        command: SignedFullSyncIssuerCommandV2,
    ) -> Result<(), FormalError> {
        let state = self.state()?;
        let prepared = state.prepare(command)?;
        let record = prepared
            .record()
            .cloned()
            .ok_or(FormalError::IssuerUnproven)?;
        let issuer_seed = (2u8..=20)
            .find(|n| public(*n) == self.policy.body().issuer_public_key)
            .ok_or(FormalError::IssuerUnproven)?;
        let query = SignedFullSyncIssuerQueryV2::sign(
            &self.policy,
            state.anchor().clone(),
            [211; 32],
            &key(issuer_seed),
        )?;
        let observation = SignedFullSyncIssuerObservationV2::sign(
            FullSyncIssuerObservationBodyV2 {
                schema_version: 2,
                query,
                current_anchor: state.anchor().clone(),
            },
            &self.key,
        )?;
        let receipt = SignedFullSyncIssuerReceiptV2::sign(observation, &record, &self.key)?;
        self.entries
            .push(FullSyncIssuerCommittedEntryV2 { record, receipt });
        Ok(())
    }
}

fn raced_pending(
    label: &str,
    losing_request: u8,
    winning_request: u8,
) -> (TempDir, SimulatedWitness) {
    let pending_dir = TempDir::new(&format!("{label}-pending"));
    let winner_dir = TempDir::new(&format!("{label}-winner"));
    let policy = policy(1, 3, 2, 4);
    let mut witness = SimulatedWitness::new(policy.clone());
    let losing_command = witness.issue_for(losing_request, 5);
    let winning_command = witness.issue_for(winning_request, 6);
    let mut loser = witness.store(pending_dir.path());
    let winner = witness.store(winner_dir.path());
    witness.advance_before_next_cas = Some(winning_command);
    assert_err_contains(
        loser.manage(losing_command, &mut witness),
        "simulated stale CAS observation",
    );
    assert_eq!(witness.entries.len(), 1);
    assert!(pending_dir.path().join(PENDING_FILE).is_file());
    drop(loser);
    drop(winner);
    (pending_dir, witness)
}

impl FullSyncIssuerWitnessV2 for SimulatedWitness {
    fn observe(
        &mut self,
        query: &SignedFullSyncIssuerQueryV2,
    ) -> Result<SignedFullSyncIssuerObservationV2, FormalError> {
        query.verify(&self.policy)?;
        SignedFullSyncIssuerObservationV2::sign(
            FullSyncIssuerObservationBodyV2 {
                schema_version: 2,
                query: query.clone(),
                current_anchor: self.state()?.anchor().clone(),
            },
            &self.key,
        )
    }

    fn records_after(
        &mut self,
        after: &FullSyncIssuerAnchorV2,
        through: &FullSyncIssuerAnchorV2,
    ) -> Result<Vec<FullSyncIssuerCommittedEntryV2>, FormalError> {
        let state = self.state()?;
        if after != &genesis(&self.policy) || through != state.anchor() {
            return Err(FormalError::Rollback(
                "simulated witness cursor mismatch".into(),
            ));
        }
        let mut entries = self.entries.clone();
        if self.truncate_response && !entries.is_empty() {
            entries.pop();
        }
        Ok(entries)
    }

    fn commit(
        &mut self,
        observation: &SignedFullSyncIssuerObservationV2,
        record: &FullSyncIssuerRecordV2,
    ) -> Result<SignedFullSyncIssuerReceiptV2, FormalError> {
        observation.verify(&self.policy)?;
        if matches!(self.fault, Some(CommitFault::BeforeCommit)) {
            self.fault = None;
            return Err(FormalError::Io(
                "simulated witness failure before CAS".into(),
            ));
        }
        if let Some(winner) = self.advance_before_next_cas.take() {
            self.commit_as_winner(winner)?;
        }
        let state = self.state()?;
        if observation.body.current_anchor != *state.anchor() {
            return Err(FormalError::Conflict(
                "simulated stale CAS observation".into(),
            ));
        }
        let prepared = state.prepare(record.command.clone())?;
        if prepared.record() != Some(record) {
            return Err(FormalError::Conflict("simulated candidate mismatch".into()));
        }
        let receipt = SignedFullSyncIssuerReceiptV2::sign(observation.clone(), record, &self.key)?;
        self.entries.push(FullSyncIssuerCommittedEntryV2 {
            record: record.clone(),
            receipt: receipt.clone(),
        });
        match self.fault.take() {
            Some(CommitFault::LoseReply) => {
                Err(FormalError::Io("simulated committed CAS reply loss".into()))
            }
            Some(CommitFault::BlockLocalLedger) => {
                let directory = self.local_directory.as_ref().ok_or_else(|| {
                    FormalError::Io("simulated local persistence path missing".into())
                })?;
                fs::remove_file(directory.join(LEDGER_FILE)).map_err(|error| {
                    FormalError::Io(format!("simulated local persistence setup failed: {error}"))
                })?;
                fs::create_dir(directory.join(LEDGER_FILE)).map_err(|error| {
                    FormalError::Io(format!("simulated local persistence failure: {error}"))
                })?;
                Ok(receipt)
            }
            _ => Ok(receipt),
        }
    }
}

fn commit_direct(
    state: &VerifiedFullSyncIssuerStateV2,
    policy: &VerifiedFullSyncIssuerPolicyV2,
    command: SignedFullSyncIssuerCommandV2,
    observation_nonce: u8,
) -> VerifiedFullSyncIssuerDecisionV2 {
    let prepared = state.prepare(command).unwrap();
    let record = prepared.record().unwrap().clone();
    let query = SignedFullSyncIssuerQueryV2::sign(
        policy,
        state.anchor().clone(),
        [observation_nonce; 32],
        &key((2u8..=20)
            .find(|n| public(*n) == policy.body().issuer_public_key)
            .unwrap()),
    )
    .unwrap();
    let observation = SignedFullSyncIssuerObservationV2::sign(
        FullSyncIssuerObservationBodyV2 {
            schema_version: 2,
            query,
            current_anchor: state.anchor().clone(),
        },
        &key((2u8..=20)
            .find(|n| public(*n) == policy.body().witness_public_key)
            .unwrap()),
    )
    .unwrap();
    let receipt = SignedFullSyncIssuerReceiptV2::sign(
        observation,
        &record,
        &key((2u8..=20)
            .find(|n| public(*n) == policy.body().witness_public_key)
            .unwrap()),
    )
    .unwrap();
    prepared.commit(receipt).unwrap()
}

#[test]
fn signed_command_is_durable_idempotent_and_conflicting_identity_is_rejected() {
    let temp = TempDir::new("idempotent");
    let policy = policy(1, 3, 2, 4);
    let mut witness = SimulatedWitness::new(policy.clone());
    let command = witness.issue_for(7, 5);
    let mut issuer = witness.store(temp.path());

    let original = issuer.manage(command.clone(), &mut witness).unwrap();
    let duplicate = issuer.manage(command.clone(), &mut witness).unwrap();
    assert_eq!(original, duplicate);
    assert_eq!(witness.entries.len(), 1);

    let mut body = command.body.clone();
    body.operation = FullSyncIssuerOperationV2::Revoke;
    let conflict = SignedFullSyncIssuerCommandV2::sign(body, &key(2)).unwrap();
    assert_err_contains(
        issuer.manage(conflict, &mut witness),
        "full-sync request identity content conflict",
    );
    assert_eq!(witness.entries.len(), 1);
}

#[test]
fn invalid_or_out_of_scope_command_is_rejected_before_pending_intent() {
    let temp = TempDir::new("invalid-command");
    let policy = policy(1, 3, 2, 4);
    let mut witness = SimulatedWitness::new(policy.clone());
    let initial = witness.state().unwrap();
    let mut stale_body = witness.issue_for(11, 5).body;
    stale_body.expected_target_generation = 1;
    let stale = SignedFullSyncIssuerCommandV2::sign(stale_body, &key(2)).unwrap();
    let mut issuer = witness.store(temp.path());
    assert_err_contains(
        issuer.manage(stale, &mut witness),
        "full-sync target generation compare-and-set",
    );
    assert!(!temp.path().join(PENDING_FILE).exists());

    let mut outside_body = witness.issue_for(12, 6).body;
    outside_body.world.world_id.push_str("-foreign");
    let outside = SignedFullSyncIssuerCommandV2::sign(outside_body, &key(2)).unwrap();
    assert_err_contains(
        issuer.manage(outside, &mut witness),
        "full-sync command policy/scope binding",
    );
    assert!(!temp.path().join(PENDING_FILE).exists());
    assert_eq!(initial.anchor(), witness.state().unwrap().anchor());
}

#[test]
fn failed_cas_keeps_same_intent_and_reopen_allows_only_original_request() {
    let temp = TempDir::new("pending-retry");
    let policy = policy(1, 3, 2, 4);
    let mut witness = SimulatedWitness::new(policy.clone());
    let command = witness.issue_for(13, 5);
    let mut issuer = witness.store(temp.path());
    witness.fault = Some(CommitFault::BeforeCommit);
    assert_err_contains(
        issuer.manage(command.clone(), &mut witness),
        "simulated witness failure before CAS",
    );
    assert!(temp.path().join(PENDING_FILE).is_file());
    assert_eq!(witness.entries.len(), 0);
    assert_err_contains(
        issuer.manage(command.clone(), &mut witness),
        "full-sync issuer requires reopen and original-request reconciliation",
    );
    drop(issuer);

    let other = witness.issue_for(14, 6);
    let mut reopened = witness.store(temp.path());
    assert_err_contains(
        reopened.manage(other, &mut witness),
        "unresolved full-sync intent only accepts the original signed command",
    );
    assert!(reopened.manage(command.clone(), &mut witness).is_ok());
    assert_eq!(witness.entries.len(), 1);
    assert!(!temp.path().join(PENDING_FILE).exists());
}

#[path = "full_sync_issuer_v2_reopen_and_boundary_tests.rs"]
mod reopen_and_boundary_tests;
