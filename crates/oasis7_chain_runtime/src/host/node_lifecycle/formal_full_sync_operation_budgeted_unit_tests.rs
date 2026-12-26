#![allow(unused_imports)]
use super::*;

#[test]
fn budgeted_completed_grant_renewal_keeps_original_paid_ledger_and_cold_reopens() {
    let mut fixture = BudgetFixture::new(false, |_| {}, None);
    let mut first = fixture.driver(1);
    first.poll();
    fixture.require_world(&first);
    let before = fixture.snapshot();
    assert!(before.installation.as_ref().unwrap().completed);
    let prior = fixture.observations();
    drop(first);

    let replacement = fixture._root.0.join("renewed-issuer-grant.json");
    local_io::write(&replacement, &signed_renewal(&fixture)).unwrap();
    let changed =
        super::super::super::install_grant(&fixture.node.identity.data_dir, &replacement).unwrap();
    assert_eq!(changed["changed"], true);
    fixture.node =
        model::NodeConfig::load(&fixture.node.identity.data_dir.join(model::CONFIG_FILE)).unwrap();
    fixture.instance.config_digest = local_io::digest(&fixture.node).unwrap();

    let mut cold = fixture.driver(2);
    cold.poll();
    fixture.require_world(&cold);
    assert_eq!(fixture.snapshot(), before);
    assert_eq!(fixture.observations().len(), prior.len());
    cold.poll();
    fixture.require_world(&cold);
    let after = fixture.snapshot();
    assert_eq!(
        after.terminal_index.as_ref().unwrap().completed_operations,
        2
    );
    assert_ne!(after.identity.operation_id, before.identity.operation_id);
    assert_eq!(
        after.terminal_index.as_ref().unwrap().summaries[0].identity,
        before.identity
    );
}

#[test]
fn budgeted_unfinished_grant_renewal_never_replaces_the_original_request() {
    let fixture = BudgetFixture::new(false, |_| {}, None);
    let before = fixture.interrupted_installation("intent_durable");
    let replacement = fixture._root.0.join("invalid-renewal.json");
    local_io::write(&replacement, &signed_renewal(&fixture)).unwrap();
    let result = super::super::super::install_grant(&fixture.node.identity.data_dir, &replacement);
    assert!(result.is_err());
    assert_eq!(fixture.snapshot(), before);
    assert_eq!(
        model::NodeConfig::load(&fixture.node.identity.data_dir.join(model::CONFIG_FILE)).unwrap(),
        fixture.node
    );
}

#[test]
fn budgeted_consumer_accounts_real_routes_and_failover_error_body() {
    let fixture = BudgetFixture::new(true, |_| {}, None);
    *fixture.primary.reject.lock().unwrap() = Some(FORMAL_FULL_SYNC_MANIFEST_PATH.into());
    let mut driver = fixture.driver(1);
    driver.poll();
    fixture.require_world(&driver);
    let snapshot = fixture.snapshot();
    fixture.require_wire_accounting(&snapshot);
    assert!(
        fixture
            .observations()
            .iter()
            .any(|e| e.status == 503 && e.rx > 0)
    );
    assert_eq!(snapshot.attempts_used, 1);
    assert_eq!(snapshot.unknown_final_charged, 0);
    assert!(snapshot.material_bytes > 0);
}

#[test]
fn budgeted_consumer_retains_world_and_rotates_seventeen_complete_cycles() {
    let mut fixture = BudgetFixture::new(
        false,
        |wire| {
            if cfg!(feature = "test_tier_full") {
                wire["transfer_policy"]["attempt_timeout_ms"] = 60000.into();
                wire["transfer_policy"]["reopen_timeout_ms"] = 60000.into();
            }
        },
        None,
    );
    let mut driver = fixture.driver(1);
    let mut identities = std::collections::BTreeSet::new();
    let mut totals = (0u64, 0u64, 0u64);
    let cycles = if cfg!(feature = "test_tier_full") {
        17u64
    } else {
        3u64
    };
    for completed in 1..=cycles {
        driver.poll();
        fixture.require_world(&driver);
        let snapshot = fixture.snapshot();
        assert!(identities.insert(snapshot.identity.operation_id.clone()));
        totals.0 += snapshot.encoded_tx_actual;
        totals.1 += snapshot.encoded_rx_actual;
        totals.2 += snapshot.exchanges_started;
        let terminal = snapshot.terminal_index.as_ref().unwrap();
        assert_eq!(terminal.completed_operations, completed);
        assert_eq!(terminal.summaries.len(), completed.min(16) as usize);
        assert_eq!(
            (
                terminal.encoded_tx_actual,
                terminal.encoded_rx_actual,
                terminal.exchanges_started
            ),
            totals
        );
        assert!(serde_json::to_vec(terminal).unwrap().len() <= 1024 * 1024);
        assert!(fs::metadata(fixture.ledger_path()).unwrap().len() <= 16 * 1024 * 1024);
    }
    let observed = fixture.observations();
    assert_eq!(totals.0, observed.iter().map(|e| e.tx as u64).sum::<u64>());
    assert_eq!(totals.1, observed.iter().map(|e| e.rx as u64).sum::<u64>());
    let before = fixture.snapshot();
    drop(driver);
    fixture.service.0.stop().unwrap();
    let mut reopened = fixture.driver(2);
    reopened.poll();
    let status = fixture.require_world(&reopened);
    assert_eq!(
        fixture.snapshot(),
        before,
        "cold local readback cannot allocate another operation or refund bytes"
    );
    assert!(status["operation"]["elapsed_ms"].is_null());
    assert!(status["checkpoint_age"]["elapsed_ms"].is_null());
    assert_eq!(fixture.observations().len(), observed.len());

    // Inject a valid retained ring whose historic cumulative counter has no
    // headroom. The next real poll must reject before admitting any exchange,
    // preserving both the original completed ledger and independent pins.
    let mut full = before;
    let full_terminal = full.terminal_index.as_mut().unwrap();
    if !cfg!(feature = "test_tier_full") {
        // Evict the oldest retained summary so `completed_operations > summaries.len()`
        // and `validate()` permits historic cumulative headroom above retained sums.
        full_terminal.summaries.remove(0);
    }
    full_terminal.encoded_rx_actual = u64::MAX;
    full.validate().unwrap();
    local_io::write(&fixture.ledger_path(), &full).unwrap();
    let saved = fs::read(fixture.ledger_path()).unwrap();
    reopened.poll();
    assert_eq!(fs::read(fixture.ledger_path()).unwrap(), saved);
    assert_eq!(fixture.observations().len(), observed.len());
    assert_eq!(
        reopened.observation.lock().unwrap().base["blocker"],
        "operation_budget_exhausted"
    );
}

#[cfg(feature = "test_tier_full")]
#[test]
fn budgeted_original_installation_recovers_after_both_real_publication_boundaries() {
    for phase in ["intent_durable", "pins_durable"] {
        let mut fixture = BudgetFixture::new(false, |_| {}, None);
        let before = fixture.interrupted_installation(phase);
        let exchanges = fixture.observations().len();
        fixture.service.0.stop().unwrap();
        let mut driver = fixture.driver(2);
        driver.poll();
        fixture.require_world(&driver);
        let after = fixture.snapshot();
        assert_eq!(after.identity, before.identity);
        assert_eq!(after.verified_target_json, before.verified_target_json);
        assert_eq!(after.charged().unwrap(), before.charged().unwrap());
        assert_eq!(after.attempts_used, before.attempts_used);
        assert_eq!(fixture.observations().len(), exchanges);
        assert!(after.installation.as_ref().unwrap().completed);
    }
}

#[cfg(feature = "test_tier_full")]
#[test]
fn budgeted_bad_original_intent_cannot_replace_pins_before_rejection() {
    let fixture = BudgetFixture::new(false, |_| {}, None);
    let before = fixture.interrupted_installation("pins_durable");
    let pin = fixture
        .node
        .identity
        .data_dir
        .join("state/full-sync/pin_scopes/formal-full-sync/loaded-world.json");
    let pin_bytes = fs::read(&pin).unwrap();
    let mut bad = before.clone();
    let roots = &mut bad.installation.as_mut().unwrap().retained_cas_hashes;
    assert!(roots.len() > 1);
    roots.pop_first(); // All remaining names and blobs are legal; the intent differs.
    local_io::write(&fixture.ledger_path(), &bad).unwrap();
    let bad_bytes = fs::read(fixture.ledger_path()).unwrap();
    let mut driver = fixture.driver(2);
    driver.poll();
    assert!(driver.retained_world().is_none());
    assert_eq!(fs::read(&pin).unwrap(), pin_bytes);
    assert_eq!(fs::read(fixture.ledger_path()).unwrap(), bad_bytes);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn budgeted_missing_original_material_uses_new_attempt_without_new_target_or_view() {
    let fixture = BudgetFixture::new(false, |_| {}, None);
    let before = fixture.interrupted_installation("pins_durable");
    let hash = before.installation.as_ref().unwrap().manifest["objects"][0]["content_hash"]
        .as_str()
        .unwrap();
    let cas = LocalCasStore::new(fixture.node.identity.data_dir.join("state/full-sync"));
    fs::remove_file(cas.blobs_dir().join(format!("{hash}.blob"))).unwrap();
    let observed = fixture.observations().len();
    let mut driver = fixture.driver(2);
    driver.poll();
    fixture.require_world(&driver);
    let after = fixture.snapshot();
    assert_eq!(after.identity, before.identity);
    assert_eq!(after.verified_target_json, before.verified_target_json);
    assert_eq!(after.attempts_used, before.attempts_used + 1);
    assert_eq!(after.materials, before.materials);
    assert!(after.encoded_rx_actual > before.encoded_rx_actual);
    assert!(fixture.observations()[observed..].iter().all(
        |e| e.path == oasis7_client_api::world_service_full_sync::FORMAL_FULL_SYNC_OBJECT_PATH
    ));
    fixture.require_wire_accounting(&after);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn budgeted_missing_original_with_no_attempt_cannot_download_or_change_pins() {
    let fixture = BudgetFixture::new(
        false,
        |wire| {
            wire["transfer_policy"]["max_attempts"] = 1.into();
        },
        None,
    );
    let original = fixture.interrupted_installation("pins_durable");
    let root = fixture.node.identity.data_dir.join("state/full-sync");
    let hash = original.installation.as_ref().unwrap().manifest["objects"][0]["content_hash"]
        .as_str()
        .unwrap();
    let cas = LocalCasStore::new(&root);
    fs::remove_file(cas.blobs_dir().join(format!("{hash}.blob"))).unwrap();
    let pin = root.join("pin_scopes/formal-full-sync/loaded-world.json");
    let original_pins = fs::read(&pin).unwrap();
    let original_ledger = fs::read(fixture.ledger_path()).unwrap();
    let exchanges = fixture.observations().len();
    let mut driver = fixture.driver(2);
    for _ in 0..3 {
        driver.poll();
    }
    assert!(driver.retained_world().is_none());
    assert_eq!(fs::read(&pin).unwrap(), original_pins);
    assert_eq!(fs::read(fixture.ledger_path()).unwrap(), original_ledger);
    assert_eq!(fixture.observations().len(), exchanges);
    let live = driver.observation.lock().unwrap();
    assert_eq!(live.base["blocker"], "operation_budget_exhausted");
}

#[cfg(feature = "test_tier_full")]
#[test]
fn budgeted_bad_material_and_missing_history_cannot_authorize_original_repair() {
    for failure in ["material_hash", "history_page"] {
        // C0 intentionally has no proof pages. The missing-history vector must
        // first receive and persist a real C0 -> C1 signed page.
        let fixture = BudgetFixture::new_at(false, failure == "history_page", |_| {}, None);
        let original = fixture.interrupted_installation("pins_durable");
        let root = fixture.node.identity.data_dir.join("state/full-sync");
        let cas = LocalCasStore::new(&root);
        if failure == "material_hash" {
            let hash =
                original.installation.as_ref().unwrap().manifest["objects"][0]["content_hash"]
                    .as_str()
                    .unwrap();
            let blob = cas.blobs_dir().join(format!("{hash}.blob"));
            let mut bytes = fs::read(&blob).unwrap();
            bytes[0] ^= 1;
            fs::write(blob, bytes).unwrap();
        } else {
            let head: Value =
                local_io::read(&root.join("formal-full-sync-history-head.json")).unwrap();
            let manifest = head["manifest_digest"]
                .as_str()
                .expect("real fixture history page");
            assert!(head["page_count"].as_u64().unwrap() > 0);
            let bytes = cas.get_verified(manifest).unwrap();
            let entry: Value = serde_cbor::from_slice(&bytes).unwrap();
            let page = entry["page_digest"].as_str().unwrap();
            fs::remove_file(cas.blobs_dir().join(format!("{page}.blob"))).unwrap();
        }
        let pin = root.join("pin_scopes/formal-full-sync/loaded-world.json");
        let original_pins = fs::read(&pin).unwrap();
        let original_ledger = fs::read(fixture.ledger_path()).unwrap();
        let exchanges = fixture.observations().len();
        let mut driver = fixture.driver(2);
        driver.poll();
        assert!(driver.retained_world().is_none(), "{failure}");
        assert_eq!(fs::read(&pin).unwrap(), original_pins, "{failure}");
        assert_eq!(
            fs::read(fixture.ledger_path()).unwrap(),
            original_ledger,
            "{failure}"
        );
        assert_eq!(fixture.observations().len(), exchanges, "{failure}");
    }
}

#[test]
fn budgeted_same_native_owner_retries_original_after_real_view_error() {
    let fixture = BudgetFixture::new(false, |_| {}, None);
    *fixture.primary.reject.lock().unwrap() =
        Some(oasis7_client_api::world_service::VIEW_PATH.into());
    let mut driver = fixture.driver(1);
    driver.poll();
    let failed = fixture.snapshot();
    assert!(driver.retained_world().is_none());
    assert_eq!(failed.attempts_used, 1);
    assert_eq!(failed.exchanges_started, 1);
    assert!(failed.encoded_rx_actual > 0);
    assert!(process::lock(&fixture.node.identity.data_dir).is_err());
    driver.poll();
    fixture.require_world(&driver);
    let completed = fixture.snapshot();
    assert_eq!(completed.identity, failed.identity);
    assert_eq!(
        completed.original_request_json,
        failed.original_request_json
    );
    assert_eq!(completed.attempt_owner, failed.attempt_owner);
    assert_eq!(completed.attempts_used, 2);
    assert!(completed.encoded_rx_actual > failed.encoded_rx_actual);
    fixture.require_wire_accounting(&completed);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn budgeted_signed_remote_diagnostics_cannot_choose_local_blocker() {
    for route in [
        oasis7_client_api::world_service::VIEW_PATH,
        FORMAL_FULL_SYNC_MANIFEST_PATH,
        oasis7_client_api::world_service_full_sync::FORMAL_FULL_SYNC_OBJECT_PATH,
    ] {
        let fixture = BudgetFixture::new(false, |_| {}, None);
        *fixture.primary.signed_reject.lock().unwrap() = Some(route.into());
        let mut driver = fixture.driver(1);
        driver.poll();
        assert!(driver.retained_world().is_none(), "{route}");
        let original = fixture.snapshot();
        assert_eq!(original.attempts_used, 1);
        assert!(original.charged().unwrap() < original.policy.max_encoded_io_bytes);
        let observed = fixture.observations();
        assert!(observed.iter().any(|e| e.path == route && e.status == 400));
        assert_eq!(
            original.encoded_tx_actual,
            observed.iter().map(|e| e.tx as u64).sum::<u64>()
        );
        assert_eq!(
            original.encoded_rx_actual,
            observed.iter().map(|e| e.rx as u64).sum::<u64>()
        );
        {
            let live = driver.observation.lock().unwrap();
            assert!(
                live.base["error"]
                    .as_str()
                    .unwrap()
                    .contains(REMOTE_DIAGNOSTIC),
                "{route}: {}",
                live.base
            );
            assert_eq!(
                live.base["blocker"], "operation_recovery_required",
                "{route}: {}",
                live.base
            );
        }
        // The remote text neither grants another attempt nor makes a normal
        // bounded retry permanently unavailable. The next poll keeps originals.
        driver.poll();
        fixture.require_world(&driver);
        let completed = fixture.snapshot();
        assert_eq!(completed.identity, original.identity);
        assert_eq!(
            completed.original_request_json,
            original.original_request_json
        );
        assert_eq!(completed.attempt_owner, original.attempt_owner);
        assert_eq!(completed.attempts_used, 2);
        fixture.require_wire_accounting(&completed);
    }
}

#[test]
fn budgeted_repeated_poll_cannot_reset_exhausted_operation_or_attempts() {
    let fixture = BudgetFixture::new(
        false,
        |wire| {
            wire["transfer_policy"]["max_exchanges"] = 1.into();
        },
        None,
    );
    let mut driver = fixture.driver(1);
    driver.poll();
    let original = fixture.snapshot();
    assert_eq!(original.exchanges_started, 1);
    for _ in 0..6 {
        driver.poll();
    }
    let after = fixture.snapshot();
    assert_eq!(after.identity, original.identity);
    assert_eq!(after.encoded_tx_actual, original.encoded_tx_actual);
    assert_eq!(after.encoded_rx_actual, original.encoded_rx_actual);
    assert_eq!(after.exchanges_started, 1);
    assert_eq!(after.attempts_used, after.policy.max_attempts);
    assert_eq!(
        driver.observation.lock().unwrap().base["blocker"],
        "operation_budget_exhausted"
    );
    assert!(driver.retained_world().is_none());
    assert_eq!(
        after.terminal_index.as_ref().unwrap().completed_operations,
        0
    );
}

#[cfg(feature = "test_tier_full")]
#[test]
fn budgeted_real_deadline_stops_failover_without_refreshing_attempt() {
    let fixture = BudgetFixture::new(
        true,
        |wire| {
            wire["transfer_policy"]["attempt_timeout_ms"] = 1000.into();
        },
        None,
    );
    fixture.primary.delay_ms.store(1500, Ordering::SeqCst);
    let mut driver = fixture.driver(1);
    let started = Instant::now();
    driver.poll();
    assert!(started.elapsed() < Duration::from_secs(3));
    let after = fixture.snapshot();
    assert_eq!(after.attempts_used, 1);
    assert_eq!(after.exchanges_started, 1);
    assert!(fixture.alternate.as_ref().unwrap().observed().is_empty());
    assert!(driver.retained_world().is_none());
    assert_eq!(
        driver.observation.lock().unwrap().base["blocker"],
        "attempt_expired"
    );
}
