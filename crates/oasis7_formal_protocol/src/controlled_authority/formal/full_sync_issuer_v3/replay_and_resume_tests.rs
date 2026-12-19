use super::*;

#[test]
fn v3_management_and_lease_replay_preserve_revoked_historical_lease() {
    let old = old_policy();
    let v2 = current_v2_state(&old);
    let v3 = new_policy(&old);
    let v2_prefix = v2.records().to_vec();
    let (migrated, migration_entry) = migrated_state(&old, &v3, &v2, 50);
    let lease_observation = v3_observation(&migrated, 52, 2_000, 2_100);
    let target = FullSyncIssuerTargetV2 {
        node_public_key: public(5),
        role: FullSyncReadRoleV2::StateSync,
    };
    let request = SignedFullSyncProviderLeaseRequestV3::sign(
        FullSyncProviderLeaseRequestBodyV3 {
            schema_version: 3,
            world: world(),
            authority_epoch: 7,
            scope_digest: v3.scope_digest().into(),
            policy_digest: v3.policy_digest().into(),
            signer_generation: v3.body().signer_generation,
            provider_public_key: public(6),
            provider_incarnation: hash(53),
            lease_id: hash(54),
            request_id: hash(55),
            request_nonce: hash(56),
            expected_head: migrated.anchor().clone(),
            target: target.clone(),
            target_generation: 1,
        },
        &key(6),
    )
    .unwrap();
    let lease_prepared = migrated
        .prepare_lease(request.clone(), &lease_observation, &key(8))
        .unwrap();
    let lease_record = lease_prepared.record().unwrap().clone();
    let lease = match &lease_record.event {
        FullSyncIssuerEventV3::Lease { lease, .. } => lease,
        _ => panic!("provider request must produce a lease event"),
    };
    assert_eq!(lease.body.not_before_unix_ms, 2_100);
    assert_eq!(lease.body.expires_unix_ms, 10_000);
    let lease_receipt = SignedFullSyncIssuerReceiptV3::sign(
        FullSyncIssuerReceiptObservationV3::V3(lease_observation.clone()),
        &lease_record,
        &key(4),
    )
    .unwrap();
    let leased = lease_prepared
        .commit(lease_receipt)
        .unwrap()
        .state()
        .clone();

    let management_observation = v3_observation(&leased, 57, 11_000, 11_050);
    let revoke = SignedFullSyncIssuerCommandV3::sign(
        FullSyncIssuerCommandBodyV3 {
            schema_version: 3,
            world: world(),
            authority_epoch: 7,
            scope_digest: v3.scope_digest().into(),
            policy_digest: v3.policy_digest().into(),
            signer_generation: v3.body().signer_generation,
            target: target.clone(),
            operation: FullSyncIssuerOperationV3::Revoke,
            expected_head: leased.anchor().clone(),
            expected_target_generation: 1,
            request_id: hash(58),
            command_nonce: hash(59),
        },
        &key(7),
    )
    .unwrap();
    let revoke_prepared = leased
        .prepare_management(revoke, &management_observation)
        .unwrap();
    let revoke_record = revoke_prepared.record().unwrap().clone();
    let revoke_receipt = SignedFullSyncIssuerReceiptV3::sign(
        FullSyncIssuerReceiptObservationV3::V3(management_observation),
        &revoke_record,
        &key(4),
    )
    .unwrap();
    let revoked = revoke_prepared
        .commit(revoke_receipt)
        .unwrap()
        .state()
        .clone();
    assert!(!revoked.target_state(&target).unwrap().active);
    assert_eq!(
        revoked.leases().len(),
        1,
        "revoke must retain lease evidence"
    );
    let post_revoke_request = provider_lease_request(&revoked, &target, 113, 114, 115);
    let post_revoke_observation = v3_observation(&revoked, 116, 11_000, 11_050);
    assert!(matches!(
        revoked.prepare_lease(post_revoke_request, &post_revoke_observation, &key(8)),
        Err(FormalError::Conflict(_))
    ));

    let historical_retry = revoked
        .prepare_lease(request.clone(), &lease_observation, &key(8))
        .expect("exact old request recovers the original decision before current checks");
    assert_eq!(historical_retry.record(), None);
    assert_eq!(historical_retry.existing().unwrap().record, lease_record);
    let mut conflicting = request.body.clone();
    conflicting.provider_incarnation = hash(60);
    let conflicting = SignedFullSyncProviderLeaseRequestV3::sign(conflicting, &key(6)).unwrap();
    assert!(matches!(
        revoked.prepare_lease(conflicting, &lease_observation, &key(8)),
        Err(FormalError::Conflict(_))
    ));

    let query_observation = v3_observation(&revoked, 61, 11_000, 11_050);
    let history = FullSyncIssuerHistoryV3 {
        v2_entries: v2_prefix,
        v3_entries: revoked.entries().to_vec(),
    };
    let replayed = VerifiedFullSyncIssuerStateV3::from_witness_observation(
        old,
        v3,
        history,
        &query_observation,
    )
    .unwrap();
    assert_eq!(replayed.anchor(), revoked.anchor());
    assert!(!replayed.target_state(&target).unwrap().active);
    assert_eq!(replayed.leases().len(), 1);
    assert_eq!(replayed.entries()[0], migration_entry);
}

#[test]
fn v3_migration_resume_distinguishes_v2_noncommit_from_committed_receipt() {
    let old = old_policy();
    let v2 = current_v2_state(&old);
    let v3 = new_policy(&old);
    let original_observation = v2_observation(&old, v2.anchor(), 70);
    let migration = SignedFullSyncIssuerMigrationV3::sign(
        FullSyncIssuerMigrationBodyV3 {
            schema_version: 3,
            previous_v2_policy_digest: old.policy_digest().into(),
            previous_v2_signer_generation: old.body().signer_generation,
            expected_v2_head: v2.anchor().clone(),
            new_policy: v3.signed().clone(),
            request_id: hash(71),
            manager_nonce: hash(72),
        },
        &key(2),
    )
    .unwrap();
    let resume_query = SignedFullSyncIssuerMigrationResumeQueryV3::sign(
        &v3,
        original_observation.body.query.clone(),
        migration.clone(),
        [73; 32],
        &key(8),
    )
    .unwrap();
    let not_committed = FullSyncIssuerMigrationResumeBundleV3 {
        observation: SignedFullSyncIssuerMigrationResumeObservationV3::sign(
            FullSyncIssuerMigrationResumeObservationBodyV3 {
                schema_version: 3,
                query: resume_query.clone(),
                current_mode_head: FullSyncIssuerWitnessModeHeadV3::V2(v2.anchor().clone()),
            },
            &key(4),
        )
        .unwrap(),
        history: FullSyncIssuerHistoryV3 {
            v2_entries: v2.records().to_vec(),
            v3_entries: vec![],
        },
        original_migration_receipt: None,
    };
    match recover_migration_resume_v3(old.clone(), v3.clone(), &resume_query, not_committed)
        .unwrap()
    {
        FullSyncIssuerMigrationResumeResultV3::NotCommittedV2 {
            current_anchor,
            migration_head_conflict,
            ..
        } => {
            assert_eq!(current_anchor, *v2.anchor());
            assert!(!migration_head_conflict);
        }
        FullSyncIssuerMigrationResumeResultV3::Committed(_) => {
            panic!("V2 witness mode must not report a committed migration")
        }
        FullSyncIssuerMigrationResumeResultV3::NotCommittedV3MigrationConflict(_) => {
            panic!("V2 witness mode cannot report a competing V3 migration")
        }
    }

    let v2_prefix = v2.records().to_vec();
    let (v3_state, migration_entry) = migrated_state(&old, &v3, &v2, 74);
    let committed_observation = match &migration_entry.receipt.body.observation {
        FullSyncIssuerReceiptObservationV3::Migration(observation) => observation,
        FullSyncIssuerReceiptObservationV3::V3(_) => panic!("migration receipt must use V2"),
    };
    let committed_resume_query = SignedFullSyncIssuerMigrationResumeQueryV3::sign(
        &v3,
        committed_observation.body.query.clone(),
        match &migration_entry.record.event {
            FullSyncIssuerEventV3::Migration(migration) => migration.as_ref().clone(),
            _ => panic!("first V3 entry must be the migration"),
        },
        [77; 32],
        &key(8),
    )
    .unwrap();
    let committed = FullSyncIssuerMigrationResumeBundleV3 {
        observation: SignedFullSyncIssuerMigrationResumeObservationV3::sign(
            FullSyncIssuerMigrationResumeObservationBodyV3 {
                schema_version: 3,
                query: committed_resume_query.clone(),
                current_mode_head: FullSyncIssuerWitnessModeHeadV3::V3(v3_state.anchor().clone()),
            },
            &key(4),
        )
        .unwrap(),
        history: FullSyncIssuerHistoryV3 {
            v2_entries: v2_prefix,
            v3_entries: v3_state.entries().to_vec(),
        },
        original_migration_receipt: Some(migration_entry.receipt.clone()),
    };
    match recover_migration_resume_v3(old, v3, &committed_resume_query, committed).unwrap() {
        FullSyncIssuerMigrationResumeResultV3::Committed(resume) => {
            let recovered = &resume.migration_entry;
            let original_receipt = &resume.original_receipt;
            let anchor = &resume.anchor;
            assert_eq!(recovered, &migration_entry);
            assert_eq!(original_receipt, &migration_entry.receipt);
            assert_eq!(anchor, &migration_entry.record.next_anchor);
        }
        FullSyncIssuerMigrationResumeResultV3::NotCommittedV2 { .. } => {
            panic!("V3 witness mode must return the committed migration receipt")
        }
        FullSyncIssuerMigrationResumeResultV3::NotCommittedV3MigrationConflict(_) => {
            panic!("the requested migration is committed, not a losing conflict")
        }
    }
}

#[test]
fn v3_migration_resume_rejects_a_replayed_v2_mode_response() {
    let old = old_policy();
    let v2 = current_v2_state(&old);
    let v3 = new_policy(&old);
    let original_observation = v2_observation(&old, v2.anchor(), 80);
    let migration = SignedFullSyncIssuerMigrationV3::sign(
        FullSyncIssuerMigrationBodyV3 {
            schema_version: 3,
            previous_v2_policy_digest: old.policy_digest().into(),
            previous_v2_signer_generation: old.body().signer_generation,
            expected_v2_head: v2.anchor().clone(),
            new_policy: v3.signed().clone(),
            request_id: hash(81),
            manager_nonce: hash(82),
        },
        &key(2),
    )
    .unwrap();
    let original_query = SignedFullSyncIssuerMigrationResumeQueryV3::sign(
        &v3,
        original_observation.body.query.clone(),
        migration.clone(),
        [83; 32],
        &key(8),
    )
    .unwrap();
    let expected_query = SignedFullSyncIssuerMigrationResumeQueryV3::sign(
        &v3,
        original_observation.body.query.clone(),
        migration,
        [84; 32],
        &key(8),
    )
    .unwrap();
    let replayed_response = FullSyncIssuerMigrationResumeBundleV3 {
        observation: SignedFullSyncIssuerMigrationResumeObservationV3::sign(
            FullSyncIssuerMigrationResumeObservationBodyV3 {
                schema_version: 3,
                query: original_query,
                current_mode_head: FullSyncIssuerWitnessModeHeadV3::V2(v2.anchor().clone()),
            },
            &key(4),
        )
        .unwrap(),
        history: FullSyncIssuerHistoryV3 {
            v2_entries: v2.records().to_vec(),
            v3_entries: vec![],
        },
        original_migration_receipt: None,
    };

    assert_err_any(
        recover_migration_resume_v3(old, v3, &expected_query, replayed_response),
        &["full-sync", "migration", "resume", "Conflict", "Rollback"],
    );
}

#[test]
fn v3_migration_resume_rejects_a_replayed_v3_mode_response() {
    let old = old_policy();
    let v2 = current_v2_state(&old);
    let v3 = new_policy(&old);
    let (v3_state, migration_entry) = migrated_state(&old, &v3, &v2, 85);
    let original_observation = match &migration_entry.receipt.body.observation {
        FullSyncIssuerReceiptObservationV3::Migration(observation) => observation,
        FullSyncIssuerReceiptObservationV3::V3(_) => panic!("migration receipt must use V2"),
    };
    let migration = match &migration_entry.record.event {
        FullSyncIssuerEventV3::Migration(migration) => migration.as_ref().clone(),
        _ => panic!("first V3 entry must be the migration"),
    };
    let original_query = SignedFullSyncIssuerMigrationResumeQueryV3::sign(
        &v3,
        original_observation.body.query.clone(),
        migration.clone(),
        [86; 32],
        &key(8),
    )
    .unwrap();
    let expected_query = SignedFullSyncIssuerMigrationResumeQueryV3::sign(
        &v3,
        original_observation.body.query.clone(),
        migration,
        [87; 32],
        &key(8),
    )
    .unwrap();
    let replayed_response = FullSyncIssuerMigrationResumeBundleV3 {
        observation: SignedFullSyncIssuerMigrationResumeObservationV3::sign(
            FullSyncIssuerMigrationResumeObservationBodyV3 {
                schema_version: 3,
                query: original_query,
                current_mode_head: FullSyncIssuerWitnessModeHeadV3::V3(v3_state.anchor().clone()),
            },
            &key(4),
        )
        .unwrap(),
        history: FullSyncIssuerHistoryV3 {
            v2_entries: v2.records().to_vec(),
            v3_entries: v3_state.entries().to_vec(),
        },
        original_migration_receipt: Some(migration_entry.receipt.clone()),
    };

    assert_err_any(
        recover_migration_resume_v3(old, v3, &expected_query, replayed_response),
        &["full-sync", "migration", "resume", "Conflict", "Rollback"],
    );
}
