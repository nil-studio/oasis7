#![cfg_attr(not(feature = "test_tier_full"), allow(dead_code, unused_imports))]
use super::*;

#[cfg(feature = "test_tier_full")]
#[test]
fn original_verified_target_is_durable_and_cannot_be_replaced() {
    let temp = TestDir::new();
    let path = temp.path().join("operation.json");
    let policy = policy();
    let identity = identity(&policy);
    let mut ledger = Ledger::create(&path, identity.clone(), policy.clone()).unwrap();
    let attempt = ledger.begin_attempt().unwrap();
    // Ledger retains caller-verified bytes; it does not confer proof validity.
    let target = br#"[{"position":7},{"record":"original"}]"#;
    ledger.bind_verified_target(&attempt, target).unwrap();
    let original = ledger.snapshot().clone();
    ledger.bind_verified_target(&attempt, target).unwrap();
    assert_eq!(ledger.snapshot(), &original);
    assert_err_contains(
        ledger.bind_verified_target(&attempt, br#"[{"position":8},{}]"#),
        "operation target differs from original verified record",
    );
    assert_eq!(ledger.snapshot(), &original);
    drop(ledger);
    let reopened = Ledger::open(&path, &identity, &policy, 0).unwrap();
    assert_eq!(reopened.snapshot(), &original);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn original_request_is_retained_exactly_and_tampering_blocks_reopen() {
    let temp = TestDir::new();
    let path = temp.path().join("operation.json");
    let policy = policy();
    let request = serde_json::json!({"origin":"https://example.invalid","minimum":{"position":7}});
    let mut identity = identity(&policy);
    identity.request_digest = local_io::digest(&request).unwrap();
    let mut ledger = Ledger::create(&path, identity.clone(), policy.clone()).unwrap();
    ledger.bind_original_request(&request).unwrap();
    let original = ledger.snapshot().clone();
    assert_eq!(
        original.original_request_json,
        Some(serde_json::to_vec(&request).unwrap())
    );
    ledger.bind_original_request(&request).unwrap();
    assert_eq!(ledger.snapshot(), &original);
    assert_err_contains(
        ledger.bind_original_request(&serde_json::json!({"minimum":6})),
        "original operation request binding mismatch",
    );
    assert_eq!(ledger.snapshot(), &original);
    drop(ledger);
    let reopened = Ledger::open(&path, &identity, &policy, 0).unwrap();
    assert_eq!(reopened.snapshot(), &original);
    drop(reopened);
    let mut corrupted = original;
    corrupted.original_request_json = Some(b"{}".to_vec());
    local_io::write(&path, &corrupted).unwrap();
    assert_err_contains(
        Ledger::open(&path, &identity, &policy, 0),
        "original operation request binding mismatch",
    );
}

#[cfg(feature = "test_tier_full")]
#[test]
fn original_request_cannot_be_backfilled_after_attempt_start() {
    let temp = TestDir::new();
    let path = temp.path().join("operation.json");
    let policy = policy();
    let request = serde_json::json!({"original":"request"});
    let mut identity = identity(&policy);
    identity.request_digest = local_io::digest(&request).unwrap();
    let mut ledger = Ledger::create(&path, identity, policy).unwrap();
    let _attempt = ledger.begin_attempt().unwrap();
    let before = ledger.snapshot().clone();
    assert_err_contains(
        ledger.bind_original_request(&request),
        "original request must precede attempt admission",
    );
    assert_eq!(ledger.snapshot(), &before);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn late_publication_intent_persistence_never_authorizes_external_pin_cas() {
    let temp = TestDir::new();
    let path = temp.path().join("operation.json");
    let policy = policy();
    let identity = identity(&policy);
    let mut ledger = Ledger::create(&path, identity.clone(), policy.clone()).unwrap();
    let attempt = ledger.begin_attempt().unwrap();
    let cut = serde_json::json!({"record_id": "original"});
    let target =
        serde_json::to_vec(&(cut.clone(), serde_json::json!({"original_record": true}))).unwrap();
    let roots = "ab".repeat(32);
    ledger.bind_verified_target(&attempt, &target).unwrap();

    // A slow durable intent write reaches the exclusive attempt deadline.
    // The caller must NOT receive success and start external root publication.
    let error = ledger
        .begin_publication_with_finished_at(&attempt, &cut, &roots, || attempt.deadline())
        .unwrap_err();
    assert_eq!(error, "attempt_expired");
    let pending = ledger.snapshot().clone();
    assert_eq!(
        pending
            .publication
            .as_ref()
            .map(|journal| journal.completed),
        Some(false)
    );
    assert_err_contains(
        ledger.check_attempt(&attempt),
        "operation_recovery_required: stale attempt permit",
    );
    assert_err_contains(
        ledger.complete_publication(&attempt, &cut, &roots),
        "operation_recovery_required: stale attempt permit",
    );
    assert_err_contains(
        ledger.begin_publication(&attempt, &cut, &roots),
        "operation_recovery_required: stale attempt permit",
    );
    drop(ledger);

    // The exact pending intent survives cold observation; no fabricated
    // acknowledgement or replay permission may appear on the reopened handle.
    let mut reopened = Ledger::open(&path, &identity, &policy, 0).unwrap();
    assert_eq!(reopened.snapshot(), &pending);
    assert_err_contains(
        reopened.complete_publication(&attempt, &cut, &roots),
        "operation_recovery_required: stale attempt permit",
    );
    assert_eq!(reopened.snapshot(), &pending);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn publication_intent_is_exact_and_unknown_reopen_cannot_replay() {
    let temp = TestDir::new();
    let path = temp.path().join("operation.json");
    let policy = policy();
    let identity = identity(&policy);
    let mut ledger = Ledger::create(&path, identity.clone(), policy.clone()).unwrap();
    let attempt = ledger.begin_attempt().unwrap();
    let cut = serde_json::json!({"record_id": "original"});
    let target =
        serde_json::to_vec(&(cut.clone(), serde_json::json!({"original_record": true}))).unwrap();
    let roots = "ab".repeat(32);
    assert_err_contains(
        ledger.begin_publication(&attempt, &cut, &roots),
        "publication has no selected target",
    );
    ledger.bind_verified_target(&attempt, &target).unwrap();
    let selected = ledger.snapshot().clone();
    assert_err_contains(
        ledger.begin_publication(
            &attempt,
            &serde_json::json!({"record_id":"replacement"}),
            &roots,
        ),
        "publication differs from the original selected cut",
    );
    assert_eq!(ledger.snapshot(), &selected);
    ledger.begin_publication(&attempt, &cut, &roots).unwrap();
    let pending = ledger.snapshot().clone();
    assert!(!pending.publication.as_ref().unwrap().completed);
    assert_err_contains(
        ledger.finish_attempt(&attempt),
        "operation_recovery_required: attempt cannot terminate",
    );
    assert_err_contains(
        ledger.begin_publication(&attempt, &cut, &roots),
        "operation_recovery_required: publication unavailable",
    );
    assert_err_contains(
        ledger.complete_publication(&attempt, &cut, &"cd".repeat(32)),
        "publication completion differs from original intent",
    );
    assert_eq!(ledger.snapshot(), &pending);
    drop(ledger);
    let mut ledger = Ledger::open(&path, &identity, &policy, 0).unwrap();
    assert_eq!(ledger.snapshot(), &pending);
    assert_err_contains(
        ledger.complete_publication(&attempt, &cut, &roots),
        "operation_recovery_required: stale attempt permit",
    );
    assert_err_contains(
        ledger.begin_attempt(),
        "operation_recovery_required: old attempt requires explicit recovery",
    );
    assert_eq!(ledger.snapshot(), &pending);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn publication_intent_and_ack_block_new_real_http_exchange() {
    let temp = TestDir::new();
    let path = temp.path().join("operation.json");
    let policy = policy();
    let identity = identity(&policy);
    let mut ledger = Ledger::create(&path, identity.clone(), policy.clone()).unwrap();
    let attempt = ledger.begin_attempt().unwrap();
    let cut = serde_json::json!({"record_id": "original"});
    let target =
        serde_json::to_vec(&(cut.clone(), serde_json::json!({"original_record":true}))).unwrap();
    let roots = "ab".repeat(32);
    ledger.bind_verified_target(&attempt, &target).unwrap();
    ledger.begin_publication(&attempt, &cut, &roots).unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    // Exercise the real controlled HTTP consumer, not only Ledger's public
    // method. Neither an unknown intent nor an acknowledged publication
    // authorizes another network request on the original operation.
    for acknowledged in [false, true] {
        let before = ledger.snapshot().clone();
        let error = direct_http::post(
            direct_http::Request {
                address: listener.local_addr().unwrap(),
                path: "/read",
                body: b"{}",
                response_bound: 16,
                request_timeout: Duration::from_secs(1),
            },
            &mut ledger,
            &attempt,
            Instant::now() + Duration::from_secs(2),
        )
        .unwrap_err();
        assert!(
            error.contains("publication has already started"),
            "acknowledged={acknowledged}: {error}"
        );
        assert_eq!(ledger.snapshot(), &before);
        assert_eq!(ledger.snapshot().exchanges_started, 0);
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        if !acknowledged {
            ledger.complete_publication(&attempt, &cut, &roots).unwrap();
        }
    }
    ledger.finish_attempt(&attempt).unwrap();
    let finished = ledger.snapshot().clone();
    drop(ledger);

    // A forged durable exchange after publication must also be refused on
    // cold read, even when all other counters and original pins are valid.
    let mut forged = finished.clone();
    forged.exchanges_started = 1;
    forged.active_attempt_nonce = Some("ab".repeat(16));
    forged.active_request = Some((1, 1));
    forged.active_request_nonce = Some("cd".repeat(16));
    forged.tx_credit = 1;
    assert_err_contains(forged.validate(), "invalid operation publication identity");
    local_io::write(&path, &forged).unwrap();
    assert_err_contains(
        Ledger::open(&path, &identity, &policy, 0),
        "invalid operation publication identity",
    );

    local_io::write(&path, &finished).unwrap();
    let reopened = Ledger::open(&path, &identity, &policy, 0).unwrap();
    assert_eq!(reopened.snapshot(), &finished);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn publication_intent_freezes_proof_and_material_progress_through_cold_reopen() {
    let temp = TestDir::new();
    let path = temp.path().join("operation.json");
    let policy = policy();
    let identity = identity(&policy);
    let mut ledger =
        Ledger::create_with_material_limit(&path, identity.clone(), policy.clone(), 16).unwrap();
    let attempt = ledger.begin_attempt().unwrap();
    let first_material = "ab".repeat(32);
    let other_material = "cd".repeat(32);

    // Both accounting operations are allowed during the real sync phase.
    ledger.charge_proof(&attempt, 7).unwrap();
    ledger
        .charge_material(&attempt, &first_material, 4)
        .unwrap();
    let cut = serde_json::json!({"record_id": "original"});
    let target =
        serde_json::to_vec(&(cut.clone(), serde_json::json!({"original_record": true}))).unwrap();
    let roots = "ef".repeat(32);
    ledger.bind_verified_target(&attempt, &target).unwrap();
    ledger.begin_publication(&attempt, &cut, &roots).unwrap();

    // A pending publication may already have had an external effect. Neither
    // new proof/material work nor a repeated prior material may advance its
    // original budget after this point, including after acknowledgement.
    for completed in [false, true] {
        let before = ledger.snapshot().clone();
        for result in [
            ledger.charge_proof(&attempt, 1),
            ledger.charge_material(&attempt, &other_material, 1),
            ledger.charge_material(&attempt, &first_material, 4),
        ] {
            let error = result.unwrap_err();
            assert!(
                error.contains("publication has already started"),
                "completed={completed}: {error}"
            );
        }
        assert_eq!(ledger.snapshot(), &before);
        if !completed {
            ledger.complete_publication(&attempt, &cut, &roots).unwrap();
        }
    }
    ledger.finish_attempt(&attempt).unwrap();
    let completed = ledger.snapshot().clone();
    assert_eq!(completed.proof_pages, 1);
    assert_eq!(completed.proof_bytes, 7);
    assert_eq!(completed.material_bytes, 4);
    drop(ledger);
    let reopened = Ledger::open(&path, &identity, &policy, 16).unwrap();
    assert_eq!(reopened.snapshot(), &completed);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn publication_acknowledgement_is_durable_but_not_install_authority() {
    let temp = TestDir::new();
    let path = temp.path().join("operation.json");
    let policy = policy();
    let identity = identity(&policy);
    let mut ledger = Ledger::create(&path, identity.clone(), policy.clone()).unwrap();
    let attempt = ledger.begin_attempt().unwrap();
    let cut = serde_json::json!({"record_id":"original"});
    let target =
        serde_json::to_vec(&(cut.clone(), serde_json::json!({"original_record":true}))).unwrap();
    let roots = "ab".repeat(32);
    ledger.bind_verified_target(&attempt, &target).unwrap();
    ledger.begin_publication(&attempt, &cut, &roots).unwrap();
    ledger.complete_publication(&attempt, &cut, &roots).unwrap();
    assert!(ledger.snapshot().publication.as_ref().unwrap().completed);
    assert_err_contains(
        ledger.complete_publication(&attempt, &cut, &roots),
        "publication completion differs from original intent",
    );
    ledger.finish_attempt(&attempt).unwrap();
    let completed = ledger.snapshot().clone();
    assert_err_contains(
        ledger.begin_attempt(),
        "operation_recovery_required: old attempt requires explicit recovery",
    );
    drop(ledger);
    let mut ledger = Ledger::open(&path, &identity, &policy, 0).unwrap();
    assert_eq!(ledger.snapshot(), &completed);
    assert_err_contains(
        ledger.begin_attempt(),
        "operation_recovery_required: old attempt requires explicit recovery",
    );
}

#[cfg(feature = "test_tier_full")]
#[test]
fn fenced_pre_target_reopen_preserves_the_original_pending_reservation() {
    use super::super::super::process;

    let temp = TestDir::new();
    let data = temp.path();
    local_io::private_file(&data.join("process.lock")).unwrap();
    local_io::private_dir(&data.join("state")).unwrap();
    let sync = data.join("state/full-sync");
    local_io::private_dir(&sync).unwrap();
    let path = sync.join("operation.json");
    let owner = process::lock(data).unwrap();
    let binding = owner.binding_digest().unwrap();
    let request = serde_json::json!({
        "native_owner_binding": binding,
        "original": "pinned request"
    });
    let policy = policy();
    let mut identity = identity(&policy);
    identity.request_digest = local_io::digest(&request).unwrap();
    identity.binding_digest = binding;
    let mut ledger = Ledger::create(&path, identity.clone(), policy.clone()).unwrap();
    ledger.bind_original_request(&request).unwrap();
    let old_attempt = ledger.begin_attempt().unwrap();
    let old_exchange = ledger.begin_exchange(&old_attempt, 32, 48).unwrap();
    let old_reservation = ledger
        .reserve(&old_attempt, &old_exchange, Direction::Rx, 24)
        .unwrap();
    let before = ledger.snapshot().clone();
    assert_eq!(before.unresolved_reserved().unwrap(), 80);
    assert_err_contains(
        process::lock(data),
        "another process retains this exact local node ownership lock",
    );
    drop(ledger);
    drop(owner);

    let owner = process::lock(data).unwrap();
    let mut reopened = Ledger::open(&path, &identity, &policy, 0).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut wrong = request.clone();
    wrong["original"] = serde_json::json!("different");
    assert_err_contains(
        reopened.resume_before_target(&owner, data, &wrong, deadline),
        "operation_recovery_required: original owner and request continuity unavailable",
    );
    assert_eq!(reopened.snapshot(), &before);
    let next = reopened
        .resume_before_target(&owner, data, &request, deadline)
        .unwrap();
    let retained = reopened.snapshot();
    assert_eq!(retained.attempts_used, 2);
    assert_eq!(retained.identity, identity);
    assert_eq!(retained.unresolved_reserved().unwrap(), 80);
    assert_eq!(
        retained.interrupted_attempts[0].reservation,
        Some(old_reservation.clone())
    );
    assert_eq!(retained.exchanges_started, 1);
    assert!(retained.reservation.is_none());
    assert_err_contains(
        reopened.settle(&old_reservation, 0),
        "operation_recovery_required: mismatched settlement",
    );
    assert_err_contains(
        reopened.begin_exchange(&old_attempt, 1, 1),
        "operation_recovery_required: stale attempt permit",
    );
    reopened.finish_attempt(&next).unwrap();
    let closed = reopened.snapshot().clone();
    drop(reopened);

    let mut reopened = Ledger::open(&path, &identity, &policy, 0).unwrap();
    assert_err_contains(
        reopened.resume_before_target(&owner, data, &request, deadline),
        "operation_budget_exhausted: attempts",
    );
    assert_eq!(reopened.snapshot(), &closed);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn native_initial_ledger_durably_publishes_the_complete_original_request() {
    use super::super::super::process;

    let temp = TestDir::new();
    let data = temp.path();
    local_io::private_file(&data.join("process.lock")).unwrap();
    local_io::private_dir(&data.join("state")).unwrap();
    let sync = data.join("state/full-sync");
    local_io::private_dir(&sync).unwrap();
    let path = sync.join("operation.json");
    let owner = process::lock(data).unwrap();
    let binding = owner.binding_digest().unwrap();
    let request = serde_json::json!({
        "native_owner_binding": binding,
        "original": {"minimum": 37}
    });
    let policy = policy();
    let mut identity = identity(&policy);
    identity.request_digest = local_io::digest(&request).unwrap();
    let wrong_owner = Ledger::create_bound(
        &path,
        identity.clone(),
        policy.clone(),
        1,
        &request,
        &owner,
        data,
    );
    assert_err_contains(
        wrong_owner,
        "initial operation differs from the exact native owner",
    );
    assert!(!path.exists());

    identity.binding_digest = binding;
    let ledger = Ledger::create_bound(
        &path,
        identity.clone(),
        policy.clone(),
        1,
        &request,
        &owner,
        data,
    )
    .unwrap();
    let original = ledger.snapshot().clone();
    assert_eq!(original.revision, 0);
    assert_eq!(original.attempts_used, 0);
    assert_eq!(
        original.original_request_json.as_deref(),
        Some(serde_json::to_vec(&request).unwrap().as_slice())
    );
    drop(ledger);

    let repeated = Ledger::create_bound(
        &path,
        identity.clone(),
        policy.clone(),
        1,
        &request,
        &owner,
        data,
    );
    assert_err_contains(
        repeated,
        "operation ledger already exists; reopen its original identity",
    );
    let observed = Ledger::open(&path, &identity, &policy, 1).unwrap();
    assert_eq!(observed.snapshot(), &original);
}
