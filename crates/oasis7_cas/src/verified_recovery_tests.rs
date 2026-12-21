use super::*;
use crate::{
    BlobStore,
    verified_retention::tests::{DATA, Fixture, WORLD},
};
use std::os::unix::fs::MetadataExt;
fn fixture() -> Fixture {
    let mut f = Fixture::new();
    f.budget = MemoryBudget::new(16 << 20, 0).unwrap();
    f
}
fn cp(tick: u64) -> RetentionCheckpoint {
    RetentionCheckpoint {
        commit_tick: tick,
        root_digest: [tick as u8 + 1; 32],
    }
}
fn live(_f: &Fixture) -> BlobDescriptor {
    BlobDescriptor {
        cid: *blake3::hash(DATA).as_bytes(),
        byte_len: DATA.len() as u32,
        expiry: None,
    }
}
fn recover(
    f: &Fixture,
    references: impl IntoIterator<Item = BlobDescriptor>,
    tick: u64,
    checkpoint: RetentionCheckpoint,
) -> Result<VerifiedAssetScope> {
    VerifiedAssetScope::recover(
        f.store.clone(),
        &f.budget,
        WORLD,
        Some(Recovery {
            checkpoint,
            references,
        }),
        tick,
    )
}
fn published(f: &Fixture) {
    let scope = f.create().unwrap();
    f.publish(&scope, 0);
}
#[test]
fn actual_publisher_format_recovers_without_normalizing_cached_payload() {
    let f = fixture();
    published(&f);
    let hash = hex::encode(live(&f).cid);
    let path = f.store.blob_path(&hash).unwrap();
    let inode = std::fs::metadata(&path).unwrap().ino();
    let scope = recover(&f, [live(&f)], 1000, cp(0)).unwrap(); // Zero header was not Root0.
    assert_eq!(std::fs::metadata(&path).unwrap().ino(), inode);
    f.alive();
    assert_eq!(scope.expire(2000).unwrap(), 0);
    let lease = scope.lease_assets(&f.refs(), 2000).unwrap();
    assert!(matches!(
        scope.reconcile(cp(1), [], 2000),
        Err(Error::Backpressure)
    ));
    drop(lease);
    scope.reconcile(cp(1), [live(&f)], 2000).unwrap();
    assert!(matches!(
        scope.reconcile(cp(0), [], 2000),
        Err(Error::Invalid)
    ));
    let fork = RetentionCheckpoint {
        root_digest: [8; 32],
        ..cp(1)
    };
    assert!(matches!(
        scope.reconcile(fork, [], 2000),
        Err(Error::Invalid)
    ));
    drop(scope);
    assert_retention_recovery_err(recover(&f, [], 2000, cp(0)), "recover(&f, [], 2000, cp(0))");
    let scope = recover(&f, [live(&f)], 2000, cp(1)).unwrap();
    scope.reconcile(cp(2), [], 2000).unwrap();
    f.store.prune_orphan_blobs().unwrap();
    assert!(!f.store.has(&hash).unwrap());
    drop(scope);
    assert_eq!(f.budget.used(), 0);
}
#[test]
fn missing_proof_ordinary_lane_and_live_owner_do_not_mutate_published_state() {
    let mut f = fixture();
    f.budget = MemoryBudget::new(32 << 20, 0).unwrap();
    let scope = f.create().unwrap();
    f.publish(&scope, 0);
    let before = std::fs::read(&scope.core.lease_path).unwrap();
    assert!(matches!(
        recover(&f, [], 0, cp(0)),
        Err(Error::Backpressure)
    ));
    drop(scope);
    assert!(matches!(
        VerifiedAssetScope::recover::<[BlobDescriptor; 0]>(
            f.store.clone(),
            &f.budget,
            WORLD,
            None,
            0
        ),
        Err(Error::RecoveryRequired)
    ));
    let budget = MemoryBudget::new(32 << 20, 30 << 20).unwrap();
    let held = budget.reserve(512 << 10, MemoryClass::Ordinary).unwrap();
    assert!(matches!(
        VerifiedAssetScope::recover(
            f.store.clone(),
            &budget,
            WORLD,
            Some(Recovery {
                checkpoint: cp(0),
                references: []
            }),
            0
        ),
        Err(Error::Backpressure)
    ));
    assert_eq!(budget.used(), 512 << 10);
    drop(held);
    assert_eq!(
        std::fs::read(lease_store::path(f.store.root(), WORLD)).unwrap(),
        before
    );
}
#[test]
fn bounded_manifest_corruption_duplicate_records_and_shared_inode_are_rejected() {
    let f = fixture();
    published(&f);
    let path = lease_store::path(f.store.root(), WORLD);
    let original = std::fs::read(&path).unwrap();
    for mode in 0..7 {
        let mut bytes = original.clone();
        match mode {
            0 => bytes.clear(),
            1 => bytes.truncate(87),
            2 => {
                bytes.pop();
            }
            3 => bytes[88] ^= 1,
            4 => {
                bytes[8..12].copy_from_slice(&8193u32.to_le_bytes());
            }
            5 => {
                bytes.extend_from_slice(&original[88..]);
                bytes[8..12].copy_from_slice(&2u32.to_le_bytes());
                checksum(&mut bytes);
            }
            _ => {
                bytes[12] = 2;
                checksum(&mut bytes);
            }
        }
        std::fs::write(&path, &bytes).unwrap();
        assert_retention_recovery_err(recover(&f, [], 0, cp(0)), "recover(&f, [], 0, cp(0))");
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }
    std::fs::write(&path, &original).unwrap();
    std::fs::hard_link(&path, f.store.root().join("shared")).unwrap();
    assert_retention_recovery_err(recover(&f, [], 0, cp(0)), "recover(&f, [], 0, cp(0))");
}
fn checksum(bytes: &mut [u8]) {
    let mut hash = blake3::Hasher::new();
    hash.update(&bytes[..56]);
    hash.update(&bytes[88..]);
    bytes[56..88].copy_from_slice(hash.finalize().as_bytes());
}
#[test]
fn missing_published_pin_is_not_healed_and_lost_scope_needs_staging_metadata() {
    let f = fixture();
    published(&f);
    let path = lease_store::path(f.store.root(), WORLD);
    let scope = format!("orthogonal-verified-{}", hex::encode(WORLD));
    let pin = f
        .store
        .pin_scope_shard_path(&scope, &hex::encode(live(&f).cid))
        .unwrap();
    std::fs::remove_file(&pin).unwrap();
    assert_retention_recovery_err(
        recover(&f, [live(&f)], 0, cp(0)),
        "recover(&f, [live(&f)], 0, cp(0))",
    );
    assert!(!pin.exists());
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_file(path.with_extension("owner")).unwrap();
    assert!(matches!(
        recover(&f, [live(&f)], 0, cp(0)),
        Err(Error::RecoveryRequired)
    ));
    assert!(!path.exists());
    assert!(!path.with_extension("owner").exists());
    assert!(matches!(f.create(), Err(Error::RecoveryRequired)));
}
#[test]
fn retirement_sync_failures_poison_and_restart_does_not_trust_stale_permanent_rows() {
    let f = fixture();
    published(&f);
    let mut scope = recover(&f, [live(&f)], 0, cp(0)).unwrap();
    Arc::get_mut(&mut scope.core).unwrap().lease_path = f.store.root().join("blocked");
    std::fs::create_dir(&scope.core.lease_path).unwrap();
    assert_retention_recovery_err(
        scope.reconcile(cp(1), [], 1000),
        "scope.reconcile(cp(1), [], 1000)",
    );
    assert_retention_recovery_err(
        scope.contains(&live(&f).cid, 8, 0),
        "scope.contains(&live(&f).cid, 8, 0)",
    );
    f.alive();
    drop(scope);
    let scope = recover(&f, [], 1000, cp(0)).unwrap();
    f.store.prune_orphan_blobs().unwrap();
    assert!(!f.store.has(&hex::encode(live(&f).cid)).unwrap());
    drop(scope);
}
#[test]
fn raw_and_legacy_recovery_keep_the_same_gc_and_retirement_contract() {
    use std::{io::Write, sync::mpsc, time::Duration};
    for legacy in [false, true] {
        let f = fixture();
        drop(f.create().unwrap()); // Proven first scope: persist the empty O7LEASE2 before recovery.
        let data = vec![b'a'; 262145];
        let cid = *blake3::hash(&data).as_bytes();
        let hash = hex::encode(cid);
        let path = f.store.blob_path(&hash).unwrap();
        if legacy {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let mut encoder = zstd::stream::Encoder::new(Vec::new(), 3).unwrap();
            encoder.window_log(18).unwrap();
            encoder.write_all(&data).unwrap();
            let mut bytes = b"O7CBLOB1".to_vec();
            bytes.extend_from_slice(&(data.len() as u64).to_le_bytes());
            bytes.extend_from_slice(hash.as_bytes());
            bytes.extend_from_slice(&encoder.finish().unwrap());
            std::fs::write(&path, bytes).unwrap();
            let Err(zstd_err) = f.store.has_verified_blob_with_len(&cid, data.len() as u32) else {
                panic!("corrupt zstd blob must fail verified read");
            };
            assert!(!format!("{zstd_err:?}").is_empty());
        } else {
            // Raw storage is deliberately not a trusted publisher receipt.
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, &data).unwrap();
        }
        let reference = BlobDescriptor {
            cid,
            byte_len: data.len() as u32,
            expiry: None,
        };
        let (entered, wait) = mpsc::channel();
        let (release, proceed) = mpsc::channel();
        let store = f.store.clone();
        let budget = f.budget.clone();
        let recovery = std::thread::spawn(move || {
            let references = std::iter::once_with(move || {
                entered.send(()).unwrap();
                proceed.recv().unwrap();
                reference
            });
            VerifiedAssetScope::recover(
                store,
                &budget,
                WORLD,
                Some(Recovery {
                    checkpoint: cp(0),
                    references,
                }),
                0,
            )
        });
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
        let (started, starting) = mpsc::channel();
        let (done, finished) = mpsc::channel();
        let store = f.store.clone();
        let gc = std::thread::spawn(move || {
            started.send(()).unwrap();
            done.send(store.prune_orphan_blobs()).unwrap();
        });
        starting.recv().unwrap();
        assert!(matches!(
            finished.recv_timeout(Duration::from_millis(50)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        release.send(()).unwrap();
        let scope = recovery.join().unwrap().unwrap();
        finished
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        gc.join().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), data);
        assert!(f.store.has(&hash).unwrap());
        scope.reconcile(cp(1), [], 0).unwrap();
        f.store.prune_orphan_blobs().unwrap();
        assert!(!f.store.has(&hash).unwrap());
    }
}

#[test]
fn pin_directory_alias_and_bad_cold_object_preserve_the_original_evidence() {
    let f = fixture();
    published(&f);
    let root = f.store.root().join(crate::PIN_SCOPES_DIR);
    let original = f.store.root().join("original-pins");
    std::fs::rename(&root, &original).unwrap();
    std::os::unix::fs::symlink(&original, &root).unwrap();
    assert_retention_recovery_err(
        recover(&f, [live(&f)], 0, cp(0)),
        "recover(&f, [live(&f)], 0, cp(0))",
    );
    assert_eq!(std::fs::read_dir(&original).unwrap().count(), 1);
    let f = fixture();
    drop(f.create().unwrap()); // Empty metadata, not a fabricated cached payload receipt.
    let path = f.store.blob_path(&hex::encode(live(&f).cid)).unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"wrong bytes").unwrap();
    assert_retention_recovery_err(
        recover(&f, [live(&f)], 0, cp(0)),
        "recover(&f, [live(&f)], 0, cp(0))",
    );
    assert_eq!(std::fs::read(path).unwrap(), b"wrong bytes");
}

#[test]
fn startup_pin_and_temporary_inventory_are_bounded_before_cleanup() {
    let f = fixture();
    let scope = format!("orthogonal-verified-{}", hex::encode(WORLD));
    let dir = f.store.pin_scope_dir(&scope).unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    for i in 0..=MAX_PUBLICATIONS {
        std::fs::write(
            dir.join(format!("{}.tmp-1-1-{i}", "ab".repeat(32))),
            b"partial",
        )
        .unwrap();
    }
    assert!(matches!(
        scan_pins(&f.store, &scope, None),
        Err(Error::Backpressure)
    ));
    std::fs::remove_dir_all(&dir).unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    for i in 0..=MAX_RECOVERY_PINS {
        std::fs::write(dir.join(format!("{i:064x}.json")), b"{}").unwrap();
    }
    assert!(matches!(
        scan_pins(&f.store, &scope, None),
        Err(Error::Backpressure)
    ));
}

#[test]
fn lost_manifest_never_retires_acknowledged_unconsumed_upload() {
    let f = fixture();
    published(&f);
    std::fs::remove_file(lease_store::path(f.store.root(), WORLD)).unwrap();
    assert_retention_recovery_err(recover(&f, [], 1, cp(0)), "recover(&f, [], 1, cp(0))");
    f.store.prune_orphan_blobs().unwrap();
    f.alive();
}

#[test]
fn missing_staging_metadata_never_becomes_an_empty_scope() {
    let mut failures = Vec::new();
    for lost in 0..4 {
        let f = fixture();
        published(&f); // ACK at tick0 promises staging through tick600.
        let manifest = lease_store::path(f.store.root(), WORLD);
        let owner = manifest.with_extension("owner");
        let pins = f
            .store
            .pin_scope_dir(&format!("orthogonal-verified-{}", hex::encode(WORLD)))
            .unwrap();
        let blob = f.store.blob_path(&hex::encode(live(&f).cid)).unwrap();
        let original = std::fs::read(&blob).unwrap();
        std::fs::remove_file(&manifest).unwrap();
        if lost & 1 != 0 {
            std::fs::remove_file(&owner).unwrap();
        }
        if lost & 2 != 0 {
            std::fs::remove_dir_all(&pins).unwrap();
        }
        let result = recover(&f, [], 1, cp(0));
        if !matches!(result, Err(Error::RecoveryRequired))
            || manifest.exists()
            || owner.exists() != (lost & 1 == 0)
            || pins.exists() != (lost & 2 == 0)
        {
            failures.push(lost);
        }
        assert_eq!(std::fs::read(&blob).unwrap(), original);
        if pins.exists() {
            f.alive();
        } else {
            // No staging proof means independent GC is NOT authorized here.
            assert_eq!(
                f.store.get_verified(&hex::encode(live(&f).cid)).unwrap(),
                DATA
            );
        }
    }
    assert!(
        failures.is_empty(),
        "missing metadata opened/recreated scope in cases {failures:?}"
    );
}

#[test]
fn missing_or_replaced_owner_never_grants_a_second_live_scope() {
    let mut rejected = Vec::new();
    for replace in [false, true] {
        let mut f = fixture();
        f.budget = MemoryBudget::new(32 << 20, 0).unwrap();
        let original = f.create().unwrap();
        f.publish(&original, 0);
        let path = lease_store::path(f.store.root(), WORLD).with_extension("owner");
        let held_inode = std::fs::metadata(&path).unwrap().ino();
        if replace {
            let replacement = path.with_extension("replacement");
            std::fs::write(&replacement, []).unwrap();
            assert_ne!(std::fs::metadata(&replacement).unwrap().ino(), held_inode);
            std::fs::rename(replacement, &path).unwrap();
        } else {
            std::fs::remove_file(&path).unwrap();
        }
        // Public recovery must not establish another owner while original is
        // still alive. A per-transaction retention lock cannot replace it.
        let second = recover(&f, [], 0, cp(0));
        eprintln!(
            "replace={replace} accepted={} failure={:?}",
            second.is_ok(),
            second.as_ref().err()
        );
        rejected.push(matches!(second, Err(Error::RecoveryRequired)));
        drop(second);
        drop(original);
    }
    assert_eq!(
        rejected,
        [true, true],
        "missing/replaced live owner accepted"
    );
}

#[test]
fn damaged_scope_binding_stops_live_authority_and_preserves_staging() {
    for damage in 0..7 {
        let f = fixture();
        let scope = f.create().unwrap();
        f.publish(&scope, 0);
        let binding = scope.core.lease_path.with_extension("binding");
        let before = std::fs::read(&scope.core.lease_path).unwrap();
        let mut bytes = std::fs::read(&binding).unwrap();
        assert_eq!(bytes.len(), 28);
        match damage {
            0 => std::fs::remove_file(&binding).unwrap(),
            1 => std::fs::write(&binding, []).unwrap(),
            2 => std::fs::write(&binding, &bytes[..27]).unwrap(),
            3..=5 => {
                bytes[[0, 4, 20][damage - 3]] ^= 1;
                std::fs::write(&binding, bytes).unwrap();
            }
            _ => {
                std::fs::hard_link(&binding, binding.with_extension("extra")).unwrap();
            }
        }
        assert!(matches!(
            scope.renew_existing(live(&f).cid, DATA.len() as u32, 1),
            Err(Error::RecoveryRequired)
        ));
        assert!(matches!(scope.expire(1000), Err(Error::RecoveryRequired)));
        assert!(matches!(
            scope.begin_publication(1),
            Err(Error::RecoveryRequired)
        ));
        assert_eq!(std::fs::read(&scope.core.lease_path).unwrap(), before);
        f.alive();
        drop(scope);
        assert_retention_recovery_err(recover(&f, [], 0, cp(0)), "recover(&f, [], 0, cp(0))");
    }
}

#[test]
fn owner_identity_is_checked_after_initial_manifest_publication() {
    let f = fixture();
    let result =
        VerifiedAssetScope::create_with(f.store.clone(), &f.budget, WORLD, |path, entries| {
            lease_store::save(path, entries)?;
            std::fs::remove_file(path.with_extension("binding")).unwrap();
            Ok(())
        });
    assert!(matches!(result, Err(Error::RecoveryRequired)));
    let manifest = lease_store::path(f.store.root(), WORLD);
    let before = std::fs::read(&manifest).unwrap();
    assert!(matches!(
        recover(&f, [], 0, cp(0)),
        Err(Error::RecoveryRequired)
    ));
    assert_eq!(std::fs::read(&manifest).unwrap(), before);
}

#[test]
fn scope_owner_excludes_an_independent_process_after_replacement() {
    const CHILD: &str = "OASIS7_CAS_OWNER_CHILD";
    if let Some(root) = std::env::var_os(CHILD) {
        let scope = VerifiedAssetScope::recover(
            crate::LocalCasStore::new(std::path::PathBuf::from(root)),
            &MemoryBudget::new(32 << 20, 0).unwrap(),
            WORLD,
            Some(Recovery {
                checkpoint: cp(0),
                references: [],
            }),
            0,
        );
        if std::env::var_os("OASIS7_CAS_REPLACED").is_some() {
            assert!(matches!(scope, Err(Error::RecoveryRequired)));
        } else {
            assert!(matches!(scope, Err(Error::Backpressure)));
        }
        return;
    }
    for replace in [false, true] {
        let f = fixture();
        let scope = f.create().unwrap();
        f.publish(&scope, 0);
        if replace {
            let path = scope.core.lease_path.with_extension("owner");
            let temp = path.with_extension("replacement");
            std::fs::write(&temp, []).unwrap();
            assert_ne!(
                std::fs::metadata(&path).unwrap().ino(),
                std::fs::metadata(&temp).unwrap().ino()
            );
            std::fs::rename(temp, path).unwrap();
        }
        let log = f.store.root().join("child.log");
        let output = std::fs::File::create(&log).unwrap();
        let name = format!(
            "{}::scope_owner_excludes_an_independent_process_after_replacement",
            module_path!()
        );
        let name = name.split_once("::").unwrap().1;
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", name, "--nocapture"])
            .env(CHILD, f.store.root())
            .env_remove("OASIS7_CAS_REPLACED")
            .stdout(output.try_clone().unwrap())
            .stderr(output);
        if replace {
            command.env("OASIS7_CAS_REPLACED", "1");
        }
        let mut child = command.spawn().unwrap();
        let start = std::time::Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if start.elapsed() > std::time::Duration::from_secs(10) {
                let _ = child.kill();
                child.wait().unwrap();
                panic!(
                    "owner process timeout: {}",
                    std::fs::read_to_string(&log).unwrap()
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        let output = std::fs::read_to_string(&log).unwrap();
        assert!(
            status.success() && output.contains("1 passed; 0 failed; 0 ignored"),
            "{output}"
        );
        drop(scope);
    }
}

#[test]
fn references_iterator_cannot_bypass_owner_confirmation_or_retire_pins() {
    for recovery in [false, true] {
        let f = fixture();
        let scope = f.create().unwrap();
        f.publish(&scope, 0);
        let path = scope.core.lease_path.clone();
        let before = std::fs::read(&path).unwrap();
        let references = std::iter::from_fn(|| {
            std::fs::remove_file(path.with_extension("binding")).unwrap();
            None::<BlobDescriptor>
        });
        let result = if recovery {
            drop(scope);
            recover(&f, references, 1000, cp(1)).map(|_| ())
        } else {
            let result = scope.reconcile(cp(1), references, 1000);
            assert!(matches!(
                scope.contains(&live(&f).cid, DATA.len() as u32, 0),
                Err(Error::RecoveryRequired)
            ));
            result
        };
        assert!(matches!(result, Err(Error::RecoveryRequired)));
        assert_eq!(std::fs::read(&path).unwrap(), before);
        f.alive();
    }
}

fn assert_retention_recovery_err<T>(result: std::result::Result<T, Error>, context: &str) {
    let Err(err) = result else {
        panic!("expected RetentionError ({context}), got Ok");
    };
    match err {
        Error::Storage(msg) => assert!(!msg.is_empty(), "{context}: empty storage error"),
        Error::Invalid
        | Error::Backpressure
        | Error::MissingBlob
        | Error::MaintenanceRequired
        | Error::RecoveryRequired => {}
    }
}
