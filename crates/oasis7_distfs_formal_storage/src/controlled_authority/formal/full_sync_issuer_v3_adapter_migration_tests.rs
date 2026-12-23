use super::*;

#[test]
fn adapter_migration_lost_reply_and_lease_restart_recover_exact_history() {
    let temp = TempDir::new("migration-lease-reopen");
    let old = old_policy();
    let new = new_policy(&old);
    let old_entry = seeded_v2_entry(&old);
    let v2_prefix = vec![old_entry.clone()];
    let v2_state =
        VerifiedFullSyncIssuerStateV2::from_committed_records(old.clone(), v2_prefix.clone())
            .unwrap();
    let expected_head = v2_state.anchor().clone();
    let minimum_v2 = v2_genesis(&old);
    let migration = migration(&old, &new, expected_head.clone(), 50);
    let mut witness = SimulatedWitness::new(old.clone(), new.clone(), v2_prefix.clone());
    witness.lose_next_migration_reply = true;

    let first = DurableFullSyncIssuerV3::migrate_from_v2(
        migration_config(
            temp.path(),
            old.clone(),
            new.clone(),
            key(3),
            key(7),
            minimum_v2,
        ),
        migration.clone(),
        &mut witness,
    );
    assert_issuer_v3_formal_err(first, "the fixture must lose the post-CAS reply");
    assert!(temp.path().join(PENDING_FILE).is_file());
    assert_eq!(witness.migration_commits, 1);
    assert_eq!(witness.v2_query_minimums.last(), Some(&expected_head));

    let expected_migration = witness.new_entries[0].clone();
    let recovered = DurableFullSyncIssuerV3::resume_migration_v3(
        temp.path(),
        old.clone(),
        new.clone(),
        key(7),
        migration.clone(),
        &mut witness,
    )
    .unwrap();
    assert_eq!(
        recovered,
        FullSyncIssuerMigrationResumeV3::Committed(Box::new(expected_migration.clone()))
    );
    assert!(!temp.path().join(PENDING_FILE).exists());
    let local = read_local_ledger(temp.path()).unwrap().unwrap();
    let ReadLedgerFile::V3(local) = local else {
        panic!("migration atomically upgrades the original ledger path");
    };
    assert_eq!(local.v2_entries, v2_prefix);
    assert_eq!(local.v3_entries, witness.new_entries);
    let valid_v3_bytes = fs::read(temp.path().join(LEDGER_FILE)).unwrap();
    let mut missing_migration = local.clone();
    missing_migration.v3_entries.clear();
    let malformed_bytes = serde_json::to_vec(&missing_migration).unwrap();
    atomic_bounded(
        temp.path(),
        &temp.path().join(LEDGER_FILE),
        &malformed_bytes,
        MAX_LEDGER_BYTES,
    )
    .unwrap();
    assert_issuer_v3_formal_err(
        DurableFullSyncIssuerV3::open_v3(
            temp.path(),
            old.clone(),
            new.clone(),
            key(7),
            expected_migration.record.next_anchor.clone(),
            &mut witness,
        ),
        "DurableFullSyncIssuerV3::open_v3( temp.path(), old.clone(), new.clone(),",
    );
    assert_eq!(
        fs::read(temp.path().join(LEDGER_FILE)).unwrap(),
        malformed_bytes
    );
    atomic_bounded(
        temp.path(),
        &temp.path().join(LEDGER_FILE),
        &valid_v3_bytes,
        MAX_LEDGER_BYTES,
    )
    .unwrap();

    let legacy_query =
        SignedFullSyncIssuerQueryV2::sign(&old, expected_head, [51; 32], &key(3)).unwrap();
    assert_issuer_v3_formal_err(witness.observe(&legacy_query), "V2 mode is fenced");

    let pinned_v3_minimum = expected_migration.record.next_anchor.clone();
    let mut non_prefix_minimum = pinned_v3_minimum.clone();
    non_prefix_minimum.state_digest = hash(82);
    assert_eq!(
        non_prefix_minimum.scope_digest,
        pinned_v3_minimum.scope_digest
    );
    assert_eq!(
        non_prefix_minimum.policy_digest,
        pinned_v3_minimum.policy_digest
    );
    let ledger_before_bad_minimum = fs::read(temp.path().join(LEDGER_FILE)).unwrap();
    assert_issuer_v3_formal_err(
        DurableFullSyncIssuerV3::open_v3(
            temp.path(),
            old.clone(),
            new.clone(),
            key(7),
            non_prefix_minimum,
            &mut witness,
        ),
        "DurableFullSyncIssuerV3::open_v3( temp.path(), old.clone(), new.clone(),",
    );
    assert_eq!(
        fs::read(temp.path().join(LEDGER_FILE)).unwrap(),
        ledger_before_bad_minimum,
        "a same-scope, structurally valid but non-prefix minimum must not repair local history"
    );

    let mut issuer = DurableFullSyncIssuerV3::open_v3(
        temp.path(),
        old.clone(),
        new.clone(),
        key(7),
        pinned_v3_minimum.clone(),
        &mut witness,
    )
    .unwrap();
    let migrated = issuer.synchronize_v3(&mut witness).unwrap();
    let grant_target = target(10);
    let grant = SignedFullSyncIssuerCommandV3::sign(
        FullSyncIssuerCommandBodyV3 {
            schema_version: 3,
            world: new.body().world.clone(),
            authority_epoch: new.body().authority_epoch,
            scope_digest: new.scope_digest().into(),
            policy_digest: new.policy_digest().into(),
            signer_generation: new.body().signer_generation,
            target: grant_target.clone(),
            operation: FullSyncIssuerOperationV3::Issue {
                not_before_unix_ms: 1_000,
                expires_unix_ms: 90_000,
            },
            expected_head: migrated.anchor().clone(),
            expected_target_generation: 0,
            request_id: hash(60),
            command_nonce: hash(61),
        },
        &key(6),
    )
    .unwrap();
    issuer.manage(grant, &mut witness).unwrap();
    let state = issuer.synchronize_v3(&mut witness).unwrap();
    let second_target = target(11);
    let second_grant = SignedFullSyncIssuerCommandV3::sign(
        FullSyncIssuerCommandBodyV3 {
            schema_version: 3,
            world: new.body().world.clone(),
            authority_epoch: new.body().authority_epoch,
            scope_digest: new.scope_digest().into(),
            policy_digest: new.policy_digest().into(),
            signer_generation: new.body().signer_generation,
            target: second_target.clone(),
            operation: FullSyncIssuerOperationV3::Issue {
                not_before_unix_ms: 1_000,
                expires_unix_ms: 90_000,
            },
            expected_head: state.anchor().clone(),
            expected_target_generation: 0,
            request_id: hash(62),
            command_nonce: hash(63),
        },
        &key(6),
    )
    .unwrap();
    issuer.manage(second_grant, &mut witness).unwrap();
    let state = issuer.synchronize_v3(&mut witness).unwrap();
    let request = SignedFullSyncProviderLeaseRequestV3::sign(
        FullSyncProviderLeaseRequestBodyV3 {
            schema_version: 3,
            world: new.body().world.clone(),
            authority_epoch: new.body().authority_epoch,
            scope_digest: new.scope_digest().into(),
            policy_digest: new.policy_digest().into(),
            signer_generation: new.body().signer_generation,
            provider_public_key: public(8),
            provider_incarnation: hash(70),
            lease_id: hash(71),
            request_id: hash(72),
            request_nonce: hash(73),
            expected_head: state.anchor().clone(),
            target: grant_target,
            target_generation: 1,
        },
        &key(8),
    )
    .unwrap();
    let commits_before_capacity_rejection = witness.event_commits;
    let attempts_before_capacity_rejection = witness.event_attempts.len();
    issuer.ledger_byte_limit = 1;
    assert_issuer_v3_formal_err(
        issuer.issue_lease(request.clone(), &mut witness),
        "issuer.issue_lease(request.clone(), &mut witness)",
    );
    assert_eq!(witness.event_commits, commits_before_capacity_rejection);
    assert!(
        !temp.path().join(PENDING_FILE).exists(),
        "capacity failure must precede the durable intent and witness CAS"
    );
    issuer.ledger_byte_limit = MAX_LEDGER_BYTES;
    witness.fail_next_event_before_commit = true;
    assert_issuer_v3_formal_err(
        issuer.issue_lease(request.clone(), &mut witness),
        "issuer.issue_lease(request.clone(), &mut witness)",
    );
    assert!(temp.path().join(PENDING_FILE).exists());
    assert_eq!(witness.event_commits, commits_before_capacity_rejection);
    assert_eq!(
        witness.event_attempts.len(),
        attempts_before_capacity_rejection + 1
    );
    let original_attempt = witness.event_attempts[attempts_before_capacity_rejection].clone();
    let original_observed_time = original_attempt.0.body.protected_time.latest_unix_ms;
    drop(issuer);

    let mut reopened = DurableFullSyncIssuerV3::open_v3(
        temp.path(),
        old.clone(),
        new.clone(),
        key(7),
        pinned_v3_minimum.clone(),
        &mut witness,
    )
    .unwrap();
    assert!(
        temp.path().join(PENDING_FILE).exists(),
        "same-head non-commit must retain the exact pending intent for retry"
    );
    let lease_entry = reopened.issue_lease(request.clone(), &mut witness).unwrap();
    assert_eq!(lease_entry.record, original_attempt.1);
    assert_eq!(
        lease_entry.receipt.body.observation,
        FullSyncIssuerReceiptObservationV3::V3(original_attempt.0.clone())
    );
    assert_eq!(
        witness.event_attempts.len(),
        attempts_before_capacity_rejection + 2
    );
    assert_eq!(
        witness.event_attempts[attempts_before_capacity_rejection + 1],
        original_attempt
    );
    assert!(
        witness
            .v3_observations
            .last()
            .unwrap()
            .body
            .protected_time
            .latest_unix_ms
            > original_observed_time,
        "fresh observations after reopen must advance time, so exact retry proves pending reuse"
    );
    assert_eq!(witness.event_commits, commits_before_capacity_rejection + 1);

    let second_state = reopened.synchronize_v3(&mut witness).unwrap();
    let second_request = SignedFullSyncProviderLeaseRequestV3::sign(
        FullSyncProviderLeaseRequestBodyV3 {
            schema_version: 3,
            world: new.body().world.clone(),
            authority_epoch: new.body().authority_epoch,
            scope_digest: new.scope_digest().into(),
            policy_digest: new.policy_digest().into(),
            signer_generation: new.body().signer_generation,
            provider_public_key: public(8),
            provider_incarnation: hash(74),
            lease_id: hash(75),
            request_id: hash(76),
            request_nonce: hash(77),
            expected_head: second_state.anchor().clone(),
            target: second_target,
            target_generation: 1,
        },
        &key(8),
    )
    .unwrap();
    let provider_key = public(8);
    let permitted_target = target(11);
    let authorized_access = FullSyncIssuerHistoryAccessV3 {
        provider_public_key: &provider_key,
        policy_digest: new.policy_digest(),
        target: &permitted_target,
        target_generation: 1,
    };
    let provider_request = FullSyncReadEvidenceQueryV3 {
        schema_version: 3,
        observation_nonce: hash(94),
        minimum_anchor: pinned_v3_minimum.clone(),
        provider_public_key: provider_key.clone(),
        provider_incarnation: second_request.body.provider_incarnation.clone(),
        target: second_request.body.target.clone(),
        target_generation: second_request.body.target_generation,
        provider_lease_request: Some(second_request.clone()),
    };
    let witness_queries = witness.v3_observations.len();
    let event_commits = witness.event_commits;
    let different_provider = public(9);
    let foreign_target = target(10);
    for access in [
        FullSyncIssuerHistoryAccessV3 {
            provider_public_key: &different_provider,
            ..authorized_access
        },
        FullSyncIssuerHistoryAccessV3 {
            target: &foreign_target,
            ..authorized_access
        },
    ] {
        let mut observation_only = provider_request.clone();
        observation_only.provider_lease_request = None;
        assert_issuer_v3_formal_err(
            reopened.read_evidence_for_provider(&access, observation_only, &mut witness),
            "reopened .read_evidence_for_provider(&access, observation_only, &mut wit",
        );
    }
    let mut wrong_incarnation = provider_request.clone();
    wrong_incarnation.provider_incarnation = hash(95);
    assert_issuer_v3_formal_err(
        reopened.read_evidence_for_provider(&authorized_access, wrong_incarnation, &mut witness),
        "reopened .read_evidence_for_provider(&authorized_access, wrong_incarnati",
    );
    let mut zero_nonce = provider_request.clone();
    zero_nonce.observation_nonce = hash(0);
    assert_issuer_v3_formal_err(
        reopened.read_evidence_for_provider(&authorized_access, zero_nonce, &mut witness),
        "reopened .read_evidence_for_provider(&authorized_access, zero_nonce, &mu",
    );
    assert_eq!(witness.v3_observations.len(), witness_queries);
    assert_eq!(witness.event_commits, event_commits);

    let mut forked_minimum = provider_request.clone();
    forked_minimum.minimum_anchor.state_digest = hash(96);
    assert!(matches!(
        reopened.read_evidence_for_provider(&authorized_access, forked_minimum, &mut witness),
        Err(FormalError::Rollback(_))
    ));
    assert_eq!(witness.event_commits, event_commits);
    assert!(!temp.path().join(PENDING_FILE).exists());

    witness.lose_next_event_reply = true;
    assert_issuer_v3_formal_err(
        reopened.read_evidence_for_provider(
            &authorized_access,
            provider_request.clone(),
            &mut witness,
        ),
        "reopened .read_evidence_for_provider(&authorized_access, provider_reques",
    );
    assert!(temp.path().join(PENDING_FILE).exists());
    let lost_reply_entry = witness.new_entries.last().unwrap().clone();
    let commit_count = witness.event_commits;
    drop(reopened);

    let mut recovered = DurableFullSyncIssuerV3::open_v3(
        temp.path(),
        old.clone(),
        new.clone(),
        key(7),
        pinned_v3_minimum.clone(),
        &mut witness,
    )
    .unwrap();
    assert!(!temp.path().join(PENDING_FILE).exists());
    let exact_retry = recovered.issue_lease(second_request, &mut witness).unwrap();
    assert_eq!(exact_retry, lost_reply_entry);
    let evidence = recovered
        .read_evidence_for_provider(&authorized_access, provider_request.clone(), &mut witness)
        .unwrap();
    assert_eq!(evidence.query.body.observation_nonce, hash(94));
    assert_eq!(evidence.history.v3_entries.last(), Some(&lost_reply_entry));
    let mut observation_only = provider_request;
    observation_only.observation_nonce = hash(97);
    observation_only.provider_lease_request = None;
    let evidence = recovered
        .read_evidence_for_provider(&authorized_access, observation_only, &mut witness)
        .unwrap();
    assert_eq!(evidence.query.body.observation_nonce, hash(97));
    assert_eq!(evidence.history.v3_entries.last(), Some(&lost_reply_entry));
    assert_eq!(witness.event_commits, commit_count);

    let latest = lost_reply_entry.record.next_anchor.clone();
    let on_disk = fs::read(temp.path().join(LEDGER_FILE)).unwrap();
    let evidence = recovered
        .read_evidence(latest.clone(), [92; 32], &mut witness)
        .unwrap();
    assert_eq!(evidence.query.body.observation_nonce, hash(92));
    assert_eq!(evidence.query.body.minimum_anchor, latest);
    assert_eq!(evidence.observation.body.query, evidence.query);
    assert_eq!(evidence.history.v2_entries, v2_prefix);
    assert_eq!(evidence.history.v3_entries.last(), Some(&lost_reply_entry));
    let independently_verified = VerifiedFullSyncIssuerStateV3::from_witness_observation(
        old,
        new,
        evidence.history,
        &evidence.observation,
    )
    .unwrap();
    assert_eq!(independently_verified.anchor(), &latest);
    assert_eq!(independently_verified.leases().len(), 2);

    let observation_count = witness.v3_observations.len();
    assert_issuer_v3_formal_err(
        recovered.read_evidence(latest, [0; 32], &mut witness),
        "recovered .read_evidence(latest, [0; 32], &mut witness)",
    );
    assert_eq!(witness.v3_observations.len(), observation_count);

    let mut forked_prefix = pinned_v3_minimum;
    forked_prefix.state_digest = hash(99);
    assert!(matches!(
        recovered.read_evidence(forked_prefix, [93; 32], &mut witness),
        Err(FormalError::Rollback(_))
    ));
    assert_eq!(witness.event_commits, commit_count);
    assert_eq!(fs::read(temp.path().join(LEDGER_FILE)).unwrap(), on_disk);
}
