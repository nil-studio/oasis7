use super::*;

#[derive(Clone)]
enum V3RaceWinner {
    Management(SignedFullSyncIssuerCommandV3),
    Lease(SignedFullSyncProviderLeaseRequestV3),
}

struct RacingWitness {
    inner: SimulatedWitness,
    resume_policy: VerifiedFullSyncIssuerPolicyV3,
    v2_winner_before_migration: Option<SignedFullSyncIssuerCommandV2>,
    fail_next_migration_before_commit: bool,
    v3_winner_before_event: Option<V3RaceWinner>,
    replay_resume_bundle: Option<FullSyncIssuerMigrationResumeBundleV3>,
    resume_queries: Vec<SignedFullSyncIssuerMigrationResumeQueryV3>,
    next_race_nonce: u8,
    delay_event_reply_until: Option<Instant>,
}

impl RacingWitness {
    fn new(
        old: VerifiedFullSyncIssuerPolicyV2,
        new: VerifiedFullSyncIssuerPolicyV3,
        old_entries: Vec<FullSyncIssuerCommittedEntryV2>,
    ) -> Self {
        Self {
            inner: SimulatedWitness::new(old, new.clone(), old_entries),
            resume_policy: new,
            v2_winner_before_migration: None,
            fail_next_migration_before_commit: false,
            v3_winner_before_event: None,
            replay_resume_bundle: None,
            resume_queries: Vec::new(),
            next_race_nonce: 212,
            delay_event_reply_until: None,
        }
    }

    fn commit_v2_command(
        &mut self,
        command: SignedFullSyncIssuerCommandV2,
        nonce: u8,
    ) -> Result<FullSyncIssuerCommittedEntryV2, FormalError> {
        let state = self.inner.v2_state()?;
        let issuer_seed = (2u8..=20)
            .find(|seed| public(*seed) == self.inner.active_v2_policy.body().issuer_public_key)
            .ok_or_else(|| FormalError::Invalid("V2 issuer seed unavailable".into()))?;
        let query = SignedFullSyncIssuerQueryV2::sign(
            &self.inner.active_v2_policy,
            state.anchor().clone(),
            [nonce; 32],
            &key(issuer_seed),
        )?;
        let observation = SignedFullSyncIssuerObservationV2::sign(
            FullSyncIssuerObservationBodyV2 {
                schema_version: 2,
                query,
                current_anchor: state.anchor().clone(),
            },
            &key(4),
        )?;
        let record = state
            .prepare(command)?
            .record()
            .cloned()
            .ok_or_else(|| FormalError::Invalid("V2 winner has no candidate".into()))?;
        <Self as FullSyncIssuerWitnessV2>::commit(self, &observation, &record)?;
        self.inner
            .old_entries
            .last()
            .cloned()
            .ok_or_else(|| FormalError::Invalid("V2 winner was not appended".into()))
    }

    fn commit_v2_policy_rotation(
        &mut self,
        next_policy: VerifiedFullSyncIssuerPolicyV2,
        nonce: u8,
    ) -> Result<FullSyncIssuerCommittedEntryV2, FormalError> {
        let previous_policy = self.inner.active_v2_policy.clone();
        let state = VerifiedFullSyncIssuerStateV2::from_committed_records(
            next_policy.clone(),
            self.inner.old_entries.clone(),
        )?;
        let transition = FullSyncIssuerPolicyTransitionV2 {
            previous_policy_digest: previous_policy.policy_digest().into(),
            previous_signer_generation: previous_policy.body().signer_generation,
            new_policy_digest: next_policy.policy_digest().into(),
            new_signer_generation: next_policy.body().signer_generation,
        };
        let command = SignedFullSyncIssuerCommandV2::sign(
            FullSyncIssuerCommandBodyV2 {
                schema_version: 2,
                world: next_policy.body().world.clone(),
                authority_epoch: next_policy.body().authority_epoch,
                scope_digest: next_policy.scope_digest().into(),
                policy_digest: next_policy.policy_digest().into(),
                signer_generation: next_policy.body().signer_generation,
                transition: Some(transition),
                target: target(11),
                operation: FullSyncIssuerOperationV2::Issue {
                    not_before_unix_ms: 1_000,
                    expires_unix_ms: 90_000,
                },
                expected_head: state.anchor().clone(),
                expected_target_generation: 0,
                request_id: hash(nonce),
                command_nonce: hash(nonce.wrapping_add(1)),
            },
            &key((2u8..=20)
                .find(|seed| public(*seed) == next_policy.body().management_public_key)
                .ok_or_else(|| FormalError::Invalid("V2 manager seed unavailable".into()))?),
        )?;
        let prepared = state.prepare(command)?;
        let record = prepared
            .record()
            .cloned()
            .ok_or_else(|| FormalError::Invalid("V2 policy rotation has no candidate".into()))?;
        let issuer_seed = (2u8..=20)
            .find(|seed| public(*seed) == next_policy.body().issuer_public_key)
            .ok_or_else(|| FormalError::Invalid("V2 issuer seed unavailable".into()))?;
        let query = SignedFullSyncIssuerQueryV2::sign(
            &next_policy,
            state.anchor().clone(),
            [nonce; 32],
            &key(issuer_seed),
        )?;
        let observation = SignedFullSyncIssuerObservationV2::sign(
            FullSyncIssuerObservationBodyV2 {
                schema_version: 2,
                query,
                current_anchor: state.anchor().clone(),
            },
            &key(4),
        )?;
        let receipt = SignedFullSyncIssuerReceiptV2::sign(observation, &record, &key(4))?;
        let entry = prepared.commit(receipt)?.entry().clone();
        self.inner.old_entries.push(entry.clone());
        self.inner.active_v2_policy = next_policy;
        Ok(entry)
    }

    fn commit_v3_winner(
        &mut self,
        winner: V3RaceWinner,
        nonce: u8,
    ) -> Result<FullSyncIssuerCommittedEntryV3, FormalError> {
        let anchor = self.inner.v3_anchor()?;
        let query = SignedFullSyncIssuerQueryV3::sign(
            &self.inner.new_policy,
            anchor,
            [nonce; 32],
            &key(7),
        )?;
        let observation = self.inner.observe_v3(&query)?;
        let state = self.inner.state_v3_at(&observation)?;
        let prepared = match winner {
            V3RaceWinner::Management(command) => state.prepare_management(command, &observation)?,
            V3RaceWinner::Lease(request) => state.prepare_lease(request, &observation, &key(7))?,
        };
        let record = prepared
            .record()
            .cloned()
            .ok_or_else(|| FormalError::Invalid("V3 CAS winner has no candidate".into()))?;
        <SimulatedWitness as FullSyncIssuerWitnessV3>::commit_v3(
            &mut self.inner,
            &observation,
            &record,
        )?;
        self.inner
            .new_entries
            .last()
            .cloned()
            .ok_or_else(|| FormalError::Invalid("V3 winner was not appended".into()))
    }
}

impl FullSyncIssuerWitnessV2 for RacingWitness {
    fn observe(
        &mut self,
        query: &SignedFullSyncIssuerQueryV2,
    ) -> Result<SignedFullSyncIssuerObservationV2, FormalError> {
        self.inner.observe(query)
    }

    fn records_after(
        &mut self,
        after: &FullSyncIssuerAnchorV2,
        through: &FullSyncIssuerAnchorV2,
    ) -> Result<Vec<FullSyncIssuerCommittedEntryV2>, FormalError> {
        self.inner.records_after(after, through)
    }

    fn commit(
        &mut self,
        observation: &SignedFullSyncIssuerObservationV2,
        record: &FullSyncIssuerRecordV2,
    ) -> Result<SignedFullSyncIssuerReceiptV2, FormalError> {
        observation.verify(&self.inner.active_v2_policy)?;
        if !self.inner.new_entries.is_empty() {
            return Err(FormalError::Rollback(
                "V2 CAS is fenced after V3 migration".into(),
            ));
        }
        let state = self.inner.v2_state()?;
        if observation.body.current_anchor != *state.anchor() {
            return Err(FormalError::Conflict("stale V2 witness CAS".into()));
        }
        let prepared = state.prepare(record.command.clone())?;
        if prepared.record() != Some(record) {
            return Err(FormalError::Conflict("V2 CAS candidate mismatch".into()));
        }
        let receipt = SignedFullSyncIssuerReceiptV2::sign(observation.clone(), record, &key(4))?;
        let entry = prepared.commit(receipt.clone())?.entry().clone();
        self.inner.old_entries.push(entry);
        Ok(receipt)
    }
}

impl FullSyncIssuerWitnessV3 for RacingWitness {
    fn commit_migration_v3(
        &mut self,
        observation: &SignedFullSyncIssuerObservationV2,
        record: &FullSyncIssuerRecordV3,
    ) -> Result<SignedFullSyncIssuerReceiptV3, FormalError> {
        if let Some(winner) = self.v2_winner_before_migration.take() {
            self.commit_v2_command(winner, 211)?;
        }
        if self.fail_next_migration_before_commit {
            self.fail_next_migration_before_commit = false;
            return Err(FormalError::Io(
                "simulated migration failed before witness CAS".into(),
            ));
        }
        self.inner.commit_migration_v3(observation, record)
    }

    fn observe_v3(
        &mut self,
        query: &SignedFullSyncIssuerQueryV3,
    ) -> Result<SignedFullSyncIssuerObservationV3, FormalError> {
        self.inner.observe_v3(query)
    }

    fn history_v3(
        &mut self,
        observation: &SignedFullSyncIssuerObservationV3,
    ) -> Result<FullSyncIssuerHistoryV3, FormalError> {
        self.inner.history_v3(observation)
    }

    fn commit_v3(
        &mut self,
        observation: &SignedFullSyncIssuerObservationV3,
        record: &FullSyncIssuerRecordV3,
    ) -> Result<SignedFullSyncIssuerReceiptV3, FormalError> {
        if let Some(winner) = self.v3_winner_before_event.take() {
            let nonce = self.next_race_nonce;
            self.next_race_nonce = self.next_race_nonce.wrapping_add(1);
            self.commit_v3_winner(winner, nonce)?;
        }
        let receipt = self.inner.commit_v3(observation, record)?;
        if let Some(until) = self.delay_event_reply_until.take() {
            std::thread::sleep(until.saturating_duration_since(Instant::now()));
        }
        Ok(receipt)
    }

    fn resume_migration_v3(
        &mut self,
        query: &SignedFullSyncIssuerMigrationResumeQueryV3,
    ) -> Result<FullSyncIssuerMigrationResumeBundleV3, FormalError> {
        self.resume_queries.push(query.clone());
        if let Some(bundle) = &self.replay_resume_bundle {
            return Ok(bundle.clone());
        }
        query.verify(&self.inner.old_policy, &self.resume_policy)?;
        let (current_mode_head, original_migration_receipt) = if self.inner.new_entries.is_empty() {
            (
                FullSyncIssuerWitnessModeHeadV3::V2(self.inner.v2_state()?.anchor().clone()),
                None,
            )
        } else {
            let original_migration_receipt = self.inner.new_entries.iter().find_map(|entry| {
                matches!(
                    &entry.record.event,
                    FullSyncIssuerEventV3::Migration(committed)
                        if committed.as_ref() == &query.body.exact_migration
                )
                .then(|| entry.receipt.clone())
            });
            (
                FullSyncIssuerWitnessModeHeadV3::V3(self.inner.v3_anchor()?),
                original_migration_receipt,
            )
        };
        Ok(FullSyncIssuerMigrationResumeBundleV3 {
            observation: SignedFullSyncIssuerMigrationResumeObservationV3::sign(
                FullSyncIssuerMigrationResumeObservationBodyV3 {
                    schema_version: 3,
                    query: query.clone(),
                    current_mode_head,
                },
                &key(4),
            )?,
            history: self.inner.history(),
            original_migration_receipt,
        })
    }
}

fn management_command(
    policy: &VerifiedFullSyncIssuerPolicyV3,
    head: &FullSyncIssuerAnchorV3,
    target: FullSyncIssuerTargetV2,
    generation: u64,
    operation: FullSyncIssuerOperationV3,
    identity: u8,
) -> SignedFullSyncIssuerCommandV3 {
    SignedFullSyncIssuerCommandV3::sign(
        FullSyncIssuerCommandBodyV3 {
            schema_version: 3,
            world: policy.body().world.clone(),
            authority_epoch: policy.body().authority_epoch,
            scope_digest: policy.scope_digest().into(),
            policy_digest: policy.policy_digest().into(),
            signer_generation: policy.body().signer_generation,
            target,
            operation,
            expected_head: head.clone(),
            expected_target_generation: generation,
            request_id: hash(identity),
            command_nonce: hash(identity.wrapping_add(1)),
        },
        &key(6),
    )
    .unwrap()
}

fn provider_request(
    policy: &VerifiedFullSyncIssuerPolicyV3,
    head: &FullSyncIssuerAnchorV3,
    target: FullSyncIssuerTargetV2,
    incarnation: u8,
    lease_id: u8,
    request_id: u8,
) -> SignedFullSyncProviderLeaseRequestV3 {
    SignedFullSyncProviderLeaseRequestV3::sign(
        FullSyncProviderLeaseRequestBodyV3 {
            schema_version: 3,
            world: policy.body().world.clone(),
            authority_epoch: policy.body().authority_epoch,
            scope_digest: policy.scope_digest().into(),
            policy_digest: policy.policy_digest().into(),
            signer_generation: policy.body().signer_generation,
            provider_public_key: public(8),
            provider_incarnation: hash(incarnation),
            lease_id: hash(lease_id),
            request_id: hash(request_id),
            request_nonce: hash(request_id.wrapping_add(1)),
            expected_head: head.clone(),
            target,
            target_generation: 1,
        },
        &key(8),
    )
    .unwrap()
}

fn competing_policy(old: &VerifiedFullSyncIssuerPolicyV2) -> VerifiedFullSyncIssuerPolicyV3 {
    let mut body = new_policy(old).signed().body.clone();
    body.management_public_key = public(9);
    let signed = SignedFullSyncIssuerPolicyV3::sign(body, &key(1)).unwrap();
    VerifiedFullSyncIssuerPolicyV3::verify(&signed, &trust(), old).unwrap()
}

fn migrate_fixture(
    label: &str,
) -> (
    TempDir,
    VerifiedFullSyncIssuerPolicyV2,
    VerifiedFullSyncIssuerPolicyV3,
    RacingWitness,
    FullSyncIssuerCommittedEntryV3,
) {
    let directory = TempDir::new(label);
    let old = old_policy();
    let new = new_policy(&old);
    let old_prefix = vec![seeded_v2_entry(&old)];
    let old_state =
        VerifiedFullSyncIssuerStateV2::from_committed_records(old.clone(), old_prefix.clone())
            .unwrap();
    let migration = super::migration(&old, &new, old_state.anchor().clone(), 214);
    let mut witness = RacingWitness::new(old.clone(), new.clone(), old_prefix);
    let entry = DurableFullSyncIssuerV3::migrate_from_v2(
        migration_config(
            directory.path(),
            old.clone(),
            new.clone(),
            key(3),
            key(7),
            v2_genesis(&old),
        ),
        migration,
        &mut witness,
    )
    .unwrap();
    (directory, old, new, witness, entry)
}

fn competing_migrations_fixture(
    label: &str,
) -> (
    TempDir,
    VerifiedFullSyncIssuerPolicyV2,
    VerifiedFullSyncIssuerPolicyV3,
    VerifiedFullSyncIssuerPolicyV3,
    RacingWitness,
    SignedFullSyncIssuerMigrationV3,
    SignedFullSyncIssuerMigrationV3,
    FullSyncIssuerCommittedEntryV3,
) {
    let old = old_policy();
    let new = new_policy(&old);
    let winner_policy = competing_policy(&old);
    let prefix = vec![seeded_v2_entry(&old)];
    let original_state =
        VerifiedFullSyncIssuerStateV2::from_committed_records(old.clone(), prefix.clone()).unwrap();
    let a_directory = TempDir::new(&format!("{label}-a"));
    let migration_a = super::migration(&old, &new, original_state.anchor().clone(), 232);
    let mut witness = RacingWitness::new(old.clone(), new.clone(), prefix);
    witness.v2_winner_before_migration = Some(v2_issue_command(&old, &original_state, 17, 234));

    assert_formal_issuer_err(
        DurableFullSyncIssuerV3::migrate_from_v2(
            migration_config(
                a_directory.path(),
                old.clone(),
                new.clone(),
                key(3),
                key(7),
                v2_genesis(&old),
            ),
            migration_a.clone(),
            &mut witness,
        ),
        "DurableFullSyncIssuerV3::migrate_from_v2( migration_config( a_directory.",
    );
    assert!(a_directory.path().join(PENDING_FILE).is_file());
    assert_eq!(witness.inner.old_entries.len(), 2);
    assert!(witness.inner.new_entries.is_empty());

    // B migrates the advanced V2 head under a distinct, independently
    // root-verified policy in the same original witness scope.
    let b_directory = TempDir::new(&format!("{label}-b"));
    witness.inner.new_policy = winner_policy.clone();
    let b_state = VerifiedFullSyncIssuerStateV2::from_committed_records(
        old.clone(),
        witness.inner.old_entries.clone(),
    )
    .unwrap();
    let migration_b = super::migration(&old, &winner_policy, b_state.anchor().clone(), 236);
    assert_ne!(migration_a.body.request_id, migration_b.body.request_id);
    let entry_b = DurableFullSyncIssuerV3::migrate_from_v2(
        migration_config(
            b_directory.path(),
            old.clone(),
            winner_policy.clone(),
            key(3),
            key(7),
            v2_genesis(&old),
        ),
        migration_b,
        &mut witness,
    )
    .unwrap();
    let migration_b = match &entry_b.record.event {
        FullSyncIssuerEventV3::Migration(migration) => migration.as_ref().clone(),
        _ => panic!("the only V3 event should be B's migration"),
    };
    (
        a_directory,
        old,
        new,
        winner_policy,
        witness,
        migration_a,
        migration_b,
        entry_b,
    )
}

fn open_issuer(
    directory: &TempDir,
    old: &VerifiedFullSyncIssuerPolicyV2,
    new: &VerifiedFullSyncIssuerPolicyV3,
    migration_entry: &FullSyncIssuerCommittedEntryV3,
    witness: &mut RacingWitness,
) -> DurableFullSyncIssuerV3 {
    DurableFullSyncIssuerV3::open_v3(
        directory.path(),
        old.clone(),
        new.clone(),
        key(7),
        migration_entry.record.next_anchor.clone(),
        witness,
    )
    .unwrap()
}

fn pending_migration_v2_query(directory: &TempDir) -> SignedFullSyncIssuerQueryV2 {
    let bytes = fs::read(directory.path().join(PENDING_FILE)).unwrap();
    let pending: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    serde_json::from_value(pending["original_v2_query"].clone()).unwrap()
}

fn snapshot_store_files(directory: &Path) -> Vec<(String, Vec<u8>)> {
    let mut files: Vec<_> = fs::read_dir(directory)
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            (
                path.file_name().unwrap().to_string_lossy().into_owned(),
                fs::read(path).unwrap(),
            )
        })
        .collect();
    files.sort_by(|left, right| left.0.cmp(&right.0));
    files
}

fn stale_resume_bundle(
    witness: &mut RacingWitness,
    policy: &VerifiedFullSyncIssuerPolicyV3,
    original_v2_query: SignedFullSyncIssuerQueryV2,
    migration: SignedFullSyncIssuerMigrationV3,
    nonce: u8,
) -> FullSyncIssuerMigrationResumeBundleV3 {
    let stale_query = SignedFullSyncIssuerMigrationResumeQueryV3::sign(
        policy,
        original_v2_query,
        migration,
        [nonce; 32],
        &key(7),
    )
    .unwrap();
    witness.inner.resume_migration_v3(&stale_query).unwrap()
}

#[path = "full_sync_issuer_v3_cas_race_and_recovery_tests.rs"]
mod cas_race_and_recovery_tests;

#[cfg(test)]
#[path = "full_sync_issuer_v3_rotation_tests.rs"]
mod rotation_tests;

#[cfg(test)]
#[path = "full_sync_issuer_v3_serving_tests.rs"]
mod serving_tests;

fn assert_formal_issuer_err<T>(result: Result<T, FormalError>, context: &str) {
    let Err(err) = result else {
        panic!("expected FormalError ({context}), got Ok");
    };
    match err {
        FormalError::Invalid(msg)
        | FormalError::Conflict(msg)
        | FormalError::Rollback(msg)
        | FormalError::HistoryUnavailable(msg)
        | FormalError::Io(msg) => assert!(!msg.is_empty(), "{context}: empty FormalError message"),
        FormalError::FencingUnproven | FormalError::IssuerUnproven => {}
    }
}
