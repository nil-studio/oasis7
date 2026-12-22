#![allow(unused_imports)]
use super::*;

#[test]
fn stale_cas_loser_clears_intent_only_after_reopen_proves_noncommit() {
    let loser_dir = TempDir::new("cas-loser");
    let winner_dir = TempDir::new("cas-winner");
    let policy = policy(1, 3, 2, 4);
    let mut witness = SimulatedWitness::new(policy.clone());
    let losing_command = witness.issue_for(131, 5);
    let winning_command = witness.issue_for(132, 6);
    let mut loser = witness.store(loser_dir.path());
    let mut winner = witness.store(winner_dir.path());

    // The fake witness commits a distinct request after the loser's signed
    // observation and before its CAS check. This models two independently
    // locked local stores racing against one monotonic witness.
    witness.advance_before_next_cas = Some(winning_command.clone());
    assert_err_contains(
        loser.manage(losing_command.clone(), &mut witness),
        "simulated stale CAS observation",
    );
    assert_eq!(witness.entries.len(), 1);
    assert_eq!(witness.entries[0].record.command, winning_command);
    assert!(loser_dir.path().join(PENDING_FILE).is_file());
    drop(loser);

    // Reopen validates the complete signed log, proves the old predecessor is
    // an exact prefix and that the request ID never committed, then durably
    // refreshes the cache before clearing the stale intent.
    let mut reopened_loser = witness.store(loser_dir.path());
    assert!(!loser_dir.path().join(PENDING_FILE).exists());
    let local: LedgerFile =
        read_optional_bounded(&loser_dir.path().join(LEDGER_FILE), MAX_LEDGER_BYTES)
            .unwrap()
            .unwrap();
    assert_eq!(local.entries, witness.entries);

    // The winner's second independent store sees the exact committed receipt.
    assert_eq!(
        winner.manage(winning_command, &mut witness).unwrap(),
        witness.entries[0]
    );
    // The old loser command still conflicts because its signed expected head
    // is immutable; the adapter never silently rebases or re-signs it.
    assert_err_contains(
        reopened_loser.manage(losing_command, &mut witness),
        "full-sync global head compare-and-set",
    );

    let fresh_command = witness.issue_for(133, 7);
    reopened_loser.manage(fresh_command, &mut witness).unwrap();
    assert_eq!(witness.entries.len(), 2);
    assert_eq!(witness.entries[1].record.command.body.request_id, hash(133));
    assert!(!loser_dir.path().join(PENDING_FILE).exists());
}

#[test]
fn advanced_witness_does_not_clear_pending_with_tampered_candidate() {
    let (temp, mut witness) = raced_pending("tampered-pending-record", 134, 135);
    let mut pending: PendingIntent =
        read_optional_bounded(&temp.path().join(PENDING_FILE), MAX_LEDGER_BYTES)
            .unwrap()
            .unwrap();
    pending.record.next_anchor.state_digest = hash(249);
    fs::write(
        temp.path().join(PENDING_FILE),
        serde_json::to_vec(&pending).unwrap(),
    )
    .unwrap();

    assert_err_contains(
        witness.try_store(temp.path()),
        "pending full-sync command does not reproduce its candidate at the proven prefix",
    );
    assert!(temp.path().join(PENDING_FILE).is_file());
}

#[test]
fn advanced_witness_does_not_clear_pending_with_tampered_management_signature() {
    let (temp, mut witness) = raced_pending("tampered-pending-signature", 136, 137);
    let mut pending: PendingIntent =
        read_optional_bounded(&temp.path().join(PENDING_FILE), MAX_LEDGER_BYTES)
            .unwrap()
            .unwrap();
    pending.command.signature_hex = "00".repeat(64);
    pending.record.command = pending.command.clone();
    fs::write(
        temp.path().join(PENDING_FILE),
        serde_json::to_vec(&pending).unwrap(),
    )
    .unwrap();

    assert_err_contains(witness.try_store(temp.path()), "issuer/witness signature");
    assert!(temp.path().join(PENDING_FILE).is_file());
}

#[test]
fn advanced_witness_does_not_clear_pending_from_a_different_prefix_fork() {
    let temp = TempDir::new("forked-pending-prefix");
    let configured_policy = policy(1, 3, 2, 4);
    let mut witness = SimulatedWitness::new(configured_policy.clone());
    let mut witness_state = witness.state().unwrap();
    for request in [138, 139] {
        let command = issue(
            &witness_state,
            &configured_policy,
            request,
            target(request - 133, FullSyncReadRoleV2::StateSync),
            0,
        );
        let decision = commit_direct(&witness_state, &configured_policy, command, request);
        witness_state = decision.state().clone();
    }
    witness.entries = witness_state.records().to_vec();
    let issuer = witness.store(temp.path());
    drop(issuer);

    // Construct a valid signed candidate at revision one of a different
    // authenticated fork. The actual witness has advanced to revision two,
    // but the claimed predecessor is not in its complete history.
    let fork_genesis =
        VerifiedFullSyncIssuerStateV2::from_committed_records(configured_policy.clone(), vec![])
            .unwrap();
    let fork_first = issue(
        &fork_genesis,
        &configured_policy,
        140,
        target(7, FullSyncReadRoleV2::StateSync),
        0,
    );
    let fork_state = commit_direct(&fork_genesis, &configured_policy, fork_first, 140)
        .state()
        .clone();
    let command = issue(
        &fork_state,
        &configured_policy,
        141,
        target(8, FullSyncReadRoleV2::StateSync),
        0,
    );
    let record = fork_state
        .prepare(command.clone())
        .unwrap()
        .record()
        .unwrap()
        .clone();
    let pending = PendingIntent {
        schema_version: 2,
        command,
        record,
    };
    let pending_path = temp.path().join(PENDING_FILE);
    fs::write(&pending_path, serde_json::to_vec(&pending).unwrap()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&pending_path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    assert_err_contains(
        witness.try_store(temp.path()),
        "pending full-sync predecessor is not a proven witness prefix",
    );
    assert!(temp.path().join(PENDING_FILE).is_file());
}

#[test]
fn cas_commit_lost_reply_reopens_to_the_original_receipt() {
    let temp = TempDir::new("lost-reply");
    let policy = policy(1, 3, 2, 4);
    let mut witness = SimulatedWitness::new(policy.clone());
    let command = witness.issue_for(15, 5);
    let mut issuer = witness.store(temp.path());
    witness.fault = Some(CommitFault::LoseReply);
    assert_err_contains(
        issuer.manage(command.clone(), &mut witness),
        "simulated committed CAS reply loss",
    );
    assert!(temp.path().join(PENDING_FILE).is_file());
    let original_receipt = witness.entries[0].receipt.clone();
    drop(issuer);

    let mut reopened = witness.store(temp.path());
    let reconciled = reopened.manage(command, &mut witness).unwrap();
    assert_eq!(reconciled.receipt, original_receipt);
    assert_eq!(witness.entries.len(), 1);
    assert!(!temp.path().join(PENDING_FILE).exists());
}

#[test]
fn local_persist_failure_after_cas_is_poisoned_and_recovers_from_witness() {
    let temp = TempDir::new("local-persist-failure");
    let policy = policy(1, 3, 2, 4);
    let mut witness = SimulatedWitness::new(policy.clone());
    witness.local_directory = Some(temp.path().to_path_buf());
    let command = witness.issue_for(16, 5);
    let mut issuer = witness.store(temp.path());
    witness.fault = Some(CommitFault::BlockLocalLedger);
    assert!(matches!(
        issuer.manage(command.clone(), &mut witness),
        Err(FormalError::Io(_) | FormalError::Invalid(_))
    ));
    assert!(temp.path().join(LEDGER_FILE).is_dir());
    assert!(temp.path().join(PENDING_FILE).is_file());
    drop(issuer);
    fs::remove_dir_all(temp.path().join(LEDGER_FILE)).unwrap();

    let mut reopened = witness.store(temp.path());
    assert!(fs::read(temp.path().join(LEDGER_FILE)).unwrap().len() > 2);
    let replay = reopened.manage(command, &mut witness).unwrap();
    assert_eq!(replay, witness.entries[0]);
}

#[test]
fn local_fsync_error_after_cas_keeps_intent_and_reconciles_after_reopen() {
    let temp = TempDir::new("local-fsync-error");
    let policy = policy(1, 3, 2, 4);
    let mut witness = SimulatedWitness::new(policy.clone());
    let command = witness.issue_for(162, 5);
    let mut issuer = witness.store(temp.path());
    issuer.fail_next_local_sync.set(true);

    assert_err_contains(
        issuer.manage(command.clone(), &mut witness),
        "simulated local ledger fsync failure after witness decision",
    );
    assert_eq!(witness.entries.len(), 1);
    assert!(temp.path().join(PENDING_FILE).is_file());
    let local: LedgerFile = read_optional_bounded(&temp.path().join(LEDGER_FILE), MAX_LEDGER_BYTES)
        .unwrap()
        .unwrap();
    assert!(local.entries.is_empty());
    drop(issuer);

    let mut reopened = witness.store(temp.path());
    assert_eq!(
        reopened.manage(command, &mut witness).unwrap(),
        witness.entries[0]
    );
    let local: LedgerFile = read_optional_bounded(&temp.path().join(LEDGER_FILE), MAX_LEDGER_BYTES)
        .unwrap()
        .unwrap();
    assert_eq!(local.entries, witness.entries);
    assert!(!temp.path().join(PENDING_FILE).exists());
}

#[test]
fn projected_json_capacity_is_rejected_before_intent_or_witness_cas() {
    let temp = TempDir::new("capacity-preflight");
    let policy = policy(1, 3, 2, 4);
    let mut witness = SimulatedWitness::new(policy.clone());
    let command = witness.issue_for(161, 5);
    let mut issuer = witness.store(temp.path());
    issuer.ledger_byte_limit = 256;

    assert_err_contains(
        issuer.manage(command, &mut witness),
        "full-sync issuer serialization exceeds byte bound",
    );
    assert!(witness.entries.is_empty());
    assert!(!temp.path().join(PENDING_FILE).exists());
}

#[test]
fn valid_old_backup_is_repaired_from_current_witness_and_revocation_is_retained() {
    let temp = TempDir::new("backup-recovery");
    let policy = policy(1, 3, 2, 4);
    let mut witness = SimulatedWitness::new(policy.clone());
    let target = target(5, FullSyncReadRoleV2::StateSync);
    let issue = witness.issue_for(17, 5);
    let mut issuer = witness.store(temp.path());
    issuer.manage(issue.clone(), &mut witness).unwrap();
    let backup = fs::read(temp.path().join(LEDGER_FILE)).unwrap();

    let state = witness.state().unwrap();
    let revoke = command(
        &state,
        &policy,
        18,
        98,
        target.clone(),
        FullSyncIssuerOperationV2::Revoke,
        1,
    );
    issuer.manage(revoke.clone(), &mut witness).unwrap();
    drop(issuer);
    fs::write(temp.path().join(LEDGER_FILE), backup).unwrap();

    let mut reopened = witness.store(temp.path());
    let local: LedgerFile = read_optional_bounded(&temp.path().join(LEDGER_FILE), MAX_LEDGER_BYTES)
        .unwrap()
        .unwrap();
    let recovered =
        VerifiedFullSyncIssuerStateV2::from_committed_records(policy.clone(), local.entries)
            .unwrap();
    assert_eq!(recovered.anchor(), witness.state().unwrap().anchor());
    assert!(!recovered.target_state(&target).unwrap().active);
    assert_eq!(
        reopened.manage(revoke, &mut witness).unwrap(),
        witness.entries[1]
    );
}

#[test]
fn corrupt_truncated_and_forked_local_or_remote_history_fails_closed() {
    let corrupt_dir = TempDir::new("corrupt-local");
    let policy = policy(1, 3, 2, 4);
    let mut witness = SimulatedWitness::new(policy.clone());
    let command = witness.issue_for(19, 5);
    let mut issuer = witness.store(corrupt_dir.path());
    issuer.manage(command, &mut witness).unwrap();
    drop(issuer);
    fs::write(corrupt_dir.path().join(LEDGER_FILE), b"{truncated").unwrap();
    let before = fs::read(corrupt_dir.path().join(LEDGER_FILE)).unwrap();
    assert!(matches!(
        witness.try_store(corrupt_dir.path()),
        Err(FormalError::Invalid(_))
    ));
    assert_eq!(
        fs::read(corrupt_dir.path().join(LEDGER_FILE)).unwrap(),
        before
    );

    let remote_dir = TempDir::new("truncated-remote");
    let mut truncated = SimulatedWitness::new(policy.clone());
    let command = truncated.issue_for(20, 6);
    let mut issuer = truncated.store(remote_dir.path());
    issuer.manage(command, &mut truncated).unwrap();
    drop(issuer);
    truncated.truncate_response = true;
    let before = fs::read(remote_dir.path().join(LEDGER_FILE)).unwrap();
    assert_err_contains(
        truncated.try_store(remote_dir.path()),
        "full-sync witness records do not close exact observed head/prefix",
    );
    assert_eq!(
        fs::read(remote_dir.path().join(LEDGER_FILE)).unwrap(),
        before
    );

    let fork_dir = TempDir::new("forked-local");
    let mut left = SimulatedWitness::new(policy.clone());
    let left_command = left.issue_for(21, 7);
    let mut issuer = left.store(fork_dir.path());
    issuer.manage(left_command, &mut left).unwrap();
    drop(issuer);
    let local_before = fs::read(fork_dir.path().join(LEDGER_FILE)).unwrap();
    let mut right = SimulatedWitness::new(policy);
    let right_command = right.issue_for(22, 8);
    // Construct a valid alternative first record from the same genesis.
    let state = right.state().unwrap();
    let decision = commit_direct(&state, &right.policy, right_command, 23);
    right.entries.push(decision.entry().clone());
    assert_err_contains(
        right.try_store(fork_dir.path()),
        "local full-sync issuer ledger is ahead of or forks the witness",
    );
    assert_eq!(
        fs::read(fork_dir.path().join(LEDGER_FILE)).unwrap(),
        local_before
    );
}

#[test]
fn stale_issuer_and_wrong_key_fail_before_state_mutation() {
    let temp = TempDir::new("wrong-issuer-key");
    let initial_policy = policy(1, 3, 2, 4);
    let mut witness = SimulatedWitness::new(initial_policy.clone());
    let result = DurableFullSyncIssuerV2::open(
        temp.path().join("must-not-exist").as_path(),
        initial_policy.clone(),
        key(8),
        genesis(&initial_policy),
        &mut witness,
    );
    assert_err_contains(
        result,
        "full-sync issuer signer does not match root-verified policy",
    );
    assert!(!temp.path().join("must-not-exist").exists());

    let first = witness.issue_for(24, 5);
    let initial = witness.state().unwrap();
    let committed = commit_direct(&initial, &initial_policy, first, 25);
    let next_policy = policy(2, 8, 9, 4);
    let transition = FullSyncIssuerPolicyTransitionV2 {
        previous_policy_digest: initial_policy.policy_digest().into(),
        previous_signer_generation: 1,
        new_policy_digest: next_policy.policy_digest().into(),
        new_signer_generation: 2,
    };
    let next_command = SignedFullSyncIssuerCommandV2::sign(
        FullSyncIssuerCommandBodyV2 {
            schema_version: 2,
            world: next_policy.body().world.clone(),
            authority_epoch: next_policy.body().authority_epoch,
            scope_digest: next_policy.scope_digest().into(),
            policy_digest: next_policy.policy_digest().into(),
            signer_generation: 2,
            transition: Some(transition),
            target: target(6, FullSyncReadRoleV2::StateSync),
            operation: FullSyncIssuerOperationV2::Issue {
                not_before_unix_ms: 200,
                expires_unix_ms: 20_000,
            },
            expected_head: committed.state().anchor().clone(),
            expected_target_generation: 0,
            request_id: hash(26),
            command_nonce: hash(27),
        },
        &key(9),
    )
    .unwrap();
    let transition_state = VerifiedFullSyncIssuerStateV2::from_committed_records(
        next_policy.clone(),
        committed.state().records().to_vec(),
    )
    .unwrap();
    let second = commit_direct(&transition_state, &next_policy, next_command, 28);
    let mut current_witness = SimulatedWitness::new(next_policy.clone());
    current_witness.entries = second.state().records().to_vec();
    let stale_dir = TempDir::new("stale-issuer");
    let stale_witness_policy = initial_policy.clone();
    let stale_adapter = DurableFullSyncIssuerV2::open(
        stale_dir.path(),
        stale_witness_policy.clone(),
        key(3),
        genesis(&stale_witness_policy),
        &mut current_witness,
    );
    assert_err_contains(stale_adapter, "full-sync query policy/scope binding");
}

#[test]
fn root_policy_and_private_store_boundaries_are_enforced() {
    let temp = TempDir::new("root-policy");
    let mut wrong_root_body = signed_policy(1, 3, 2, 4).body;
    wrong_root_body.root_public_key = public(7);
    let wrong_root = SignedFullSyncIssuerPolicyV2::sign(wrong_root_body, &key(7)).unwrap();
    assert_err_contains(
        VerifiedFullSyncIssuerPolicyV2::verify(&wrong_root, &trust()),
        "full-sync policy does not match external root/world trust",
    );

    let policy = policy(1, 3, 2, 4);
    let mut witness = SimulatedWitness::new(policy.clone());
    let issuer = witness.store(temp.path());
    let second = DurableFullSyncIssuerV2::open(
        temp.path(),
        policy.clone(),
        key(3),
        genesis(&policy),
        &mut witness,
    );
    assert!(matches!(second, Err(FormalError::Conflict(_))));
    drop(issuer);

    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
        let metadata = fs::metadata(temp.path()).unwrap();
        assert_eq!(metadata.permissions().mode() & 0o777, 0o700);
        let lock = fs::metadata(temp.path().join(LOCK_FILE)).unwrap();
        assert_eq!(lock.permissions().mode() & 0o777, 0o600);
        // SAFETY: geteuid reads the current process identity.
        let uid = unsafe { libc::geteuid() };
        assert_eq!(lock.uid(), uid);

        let link = temp.path().with_extension("symlink");
        symlink(temp.path(), &link).unwrap();
        let mut other_witness = SimulatedWitness::new(policy.clone());
        assert_err_contains(
            DurableFullSyncIssuerV2::open(
                &link,
                policy.clone(),
                key(3),
                genesis(&policy),
                &mut other_witness,
            ),
            "issuer directory symlink",
        );
        let _ = fs::remove_file(link);
    }
}
