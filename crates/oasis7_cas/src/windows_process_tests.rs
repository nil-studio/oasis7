use super::tests::{DATA, Fixture, WORLD};
use super::*;
use crate::BlobStore;
use std::{
    io::Write,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

fn recover(f: &Fixture) -> Result<VerifiedAssetScope> {
    VerifiedAssetScope::recover(
        f.store.clone(),
        &f.budget,
        WORLD,
        Some(Recovery {
            checkpoint: RetentionCheckpoint {
                commit_tick: 1,
                root_digest: [1; 32],
            },
            references: [],
        }),
        1,
    )
}
struct Publisher(Child);
impl Publisher {
    fn start(f: &Fixture, wait_only: bool) -> Self {
        let child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "verified_retention::windows_process_tests::publisher_child",
                "--nocapture",
            ])
            .env("O7_CAS_CHILD_ROOT", f.store.root())
            .env("O7_CAS_CHILD_WAIT_ONLY", if wait_only { "1" } else { "0" })
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let mut process = Self(child);
        let limit = Instant::now() + Duration::from_secs(10);
        while !f.store.root().join("ready").exists() {
            assert!(
                process.0.try_wait().unwrap().is_none(),
                "publisher exited before ACK"
            );
            assert!(Instant::now() < limit, "publisher did not ACK");
            std::thread::sleep(Duration::from_millis(5));
        }
        process
    }
    fn kill(&mut self) {
        self.0.kill().unwrap();
        assert!(!self.0.wait().unwrap().success());
    }
}
impl Drop for Publisher {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
#[test]
fn publisher_child() {
    let Some(path) = std::env::var_os("O7_CAS_CHILD_ROOT") else {
        return;
    };
    let mut f = Fixture::new();
    f.store = LocalCasStore::new(path);
    let scope = if std::env::var("O7_CAS_CHILD_WAIT_ONLY").unwrap() == "1" {
        None
    } else {
        let scope = f.create().unwrap();
        f.publish(&scope, 10);
        Some(scope)
    };
    std::fs::write(f.store.root().join("ready"), b"ACK").unwrap();
    let mut byte = [0];
    std::io::Read::read_exact(&mut std::io::stdin(), &mut byte).unwrap();
    drop(scope);
}
#[test]
fn windows_cas_killed_publisher_recovers_ack_ttl_and_real_read_lease_gc() {
    let mut f = Fixture::new();
    f.budget = MemoryBudget::new(32 << 20, 0).unwrap();
    let mut child = Publisher::start(&f, false);
    assert!(matches!(recover(&f), Err(Error::Backpressure)));
    assert!(matches!(f.create(), Err(Error::RecoveryRequired)));
    assert!(child.0.try_wait().unwrap().is_none());
    child.kill();
    let scope = recover(&f).unwrap();
    let asset = *f.refs().iter().next().unwrap();
    let receipt = scope
        .stream_verified_asset(&asset, 610, |bytes| {
            assert_eq!(bytes, DATA);
            assert!(matches!(scope.expire(611), Err(Error::Backpressure)));
            f.alive();
            Ok(())
        })
        .unwrap();
    assert_eq!(
        (receipt.cid(), receipt.byte_len()),
        (asset.cid, asset.byte_len)
    );
    assert_eq!(scope.expire(610).unwrap(), 0);
    assert_eq!(scope.expire(611).unwrap(), 1);
    f.store.prune_orphan_blobs().unwrap();
    assert!(!f.store.has(&hex::encode(asset.cid)).unwrap());
    drop(scope);
    assert_eq!(f.budget.used(), 0);
}
#[test]
fn windows_cas_known_owner_binding_and_manifest_damage_never_heal() {
    for damage in 0..9 {
        let mut f = Fixture::new();
        f.budget = MemoryBudget::new(32 << 20, 0).unwrap();
        let scope = f.create().unwrap();
        f.publish(&scope, 10);
        let manifest = scope.core.lease_path.clone();
        let owner = manifest.with_extension("owner");
        let binding = manifest.with_extension("binding");
        let old = std::fs::read(&binding).unwrap();
        assert_eq!(old.len(), if cfg!(windows) { 44 } else { 28 });
        assert_eq!(&old[..4], if cfg!(windows) { b"O7C2" } else { b"O7C1" });
        let actual = owner::identity(&owner::open(&owner, false, false).unwrap()).unwrap();
        assert_eq!(
            &old[20..],
            if cfg!(windows) {
                &actual[..]
            } else {
                &actual[8..]
            }
        );
        let mut unrelated = Publisher::start(&f, true);
        drop(scope);
        let reopened = recover(&f).unwrap();
        assert!(unrelated.0.try_wait().unwrap().is_none());
        drop(reopened);
        unrelated.kill();
        match damage {
            0 => std::fs::remove_file(&owner).unwrap(),
            1 => std::fs::remove_file(&binding).unwrap(),
            2 => std::fs::write(&binding, &old[..old.len() - 1]).unwrap(),
            3 => {
                let mut wrong = old.clone();
                wrong[20] ^= 1;
                std::fs::write(&binding, wrong).unwrap();
            }
            4 => std::fs::remove_file(&manifest).unwrap(),
            6 => std::fs::write(&owner, b"partial owner").unwrap(),
            7 => {
                let mut wrong = old.clone();
                wrong[4] ^= 1;
                std::fs::write(&binding, wrong).unwrap();
            }
            8 => {
                let mut wrong = old.clone();
                let last = wrong.len() - 1;
                wrong[last] ^= 1;
                std::fs::write(&binding, wrong).unwrap();
            }
            _ => {
                let replacement = owner.with_extension("new");
                std::fs::write(&replacement, []).unwrap();
                std::fs::remove_file(&owner).unwrap();
                std::fs::rename(replacement, &owner).unwrap();
            }
        }
        let evidence =
            [owner, binding, manifest].map(|path| (path.clone(), std::fs::read(path).ok()));
        assert!(recover(&f).is_err(), "damage {damage}");
        for (path, before) in evidence {
            assert_eq!(std::fs::read(path).ok(), before);
        }
        f.alive();
        assert_eq!(f.budget.used(), 0);
    }
}
#[test]
fn windows_cas_unknown_manifest_publish_keeps_pins_and_namespace_failures_do_not_ack() {
    let mut f = Fixture::new();
    f.budget = MemoryBudget::new(32 << 20, 0).unwrap();
    let scope = f.create().unwrap();
    f.publish(&scope, 10);
    let data = vec![17; 1024 * 1024];
    let cid = *blake3::hash(&data).as_bytes();
    let mut encoder = zstd::stream::Encoder::new(Vec::new(), 3).unwrap();
    encoder.window_log(23).unwrap();
    encoder.write_all(&data).unwrap();
    let mut legacy = b"O7CBLOB1".to_vec();
    legacy.extend_from_slice(&(data.len() as u64).to_le_bytes());
    legacy.extend_from_slice(hex::encode(cid).as_bytes());
    legacy.extend(encoder.finish().unwrap());
    let path = f.store.blob_path(&hex::encode(cid)).unwrap();
    std::fs::write(&path, legacy).unwrap();
    assert!(
        f.store
            .normalize_legacy_blob(&cid, data.len() as u32)
            .unwrap()
    );
    assert!(
        scope
            .begin_publication(10)
            .unwrap()
            .commit_existing(cid, data.len() as u32)
            .unwrap()
    );
    let asset = oasis7_proto::orthogonal_intent::BlobRef {
        cid,
        byte_len: data.len() as u32,
        kind: oasis7_proto::orthogonal_intent::BlobKind::Blueprint,
    };
    let mut count = 0;
    scope
        .stream_verified_asset(&asset, 610, |bytes| {
            assert!(bytes.len() <= 64 * 1024);
            assert_eq!(bytes, &data[count..count + bytes.len()]);
            count += bytes.len();
            Ok(())
        })
        .unwrap();
    assert_eq!(count, data.len());
    junction_rejected_without_target_writes(&f);
    deletion_failure_preserves_pin_until_authoritative_recovery();
    let before = std::fs::read(&scope.core.lease_path).unwrap();
    std::fs::create_dir(scope.core.lease_path.with_extension("pending")).unwrap();
    assert!(
        scope
            .renew_existing(f.refs().iter().next().unwrap().cid, DATA.len() as u32, 20)
            .is_err()
    );
    assert_eq!(std::fs::read(&scope.core.lease_path).unwrap(), before);
    assert!(scope.expire(1000).is_err());
    f.alive();
    let destination = f.store.root().join("not-a-file");
    std::fs::create_dir(&destination).unwrap();
    assert!(crate::write_file_atomic(&destination, |file| file.write_all(DATA)).is_err());
    assert!(destination.is_dir());
    for suffix in ["alias:ads", "NUL", "trailing."] {
        let invalid = LocalCasStore::new(f.store.root().join(suffix));
        assert_eq!(
            VerifiedAssetScope::create_new(invalid, &f.budget, WORLD).is_err(),
            cfg!(windows)
        );
    }
}

fn junction_rejected_without_target_writes(f: &Fixture) {
    let target = f.store.root().join("empty-target");
    std::fs::create_dir(&target).unwrap();
    let alias = f.store.root().join("junction");
    let mut command = Command::new(if cfg!(windows) { "cmd" } else { "ln" });
    if cfg!(windows) {
        command
            .args(["/C", "mklink", "/J"])
            .arg(&alias)
            .arg(&target);
    } else {
        command.arg("-s").arg(&target).arg(&alias);
    }
    assert!(command.stdout(Stdio::null()).status().unwrap().success());
    let result = VerifiedAssetScope::create_new(LocalCasStore::new(&alias), &f.budget, WORLD);
    assert!(result.is_err());
    drop(result);
    assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
    if cfg!(windows) {
        std::fs::remove_dir(&alias).unwrap();
    } else {
        std::fs::remove_file(&alias).unwrap();
    }
}

fn deletion_failure_preserves_pin_until_authoritative_recovery() {
    let mut f = Fixture::new();
    f.budget = MemoryBudget::new(32 << 20, 0).unwrap();
    let scope = f.create().unwrap();
    f.publish(&scope, 10);
    let hash = blake3::hash(DATA).to_hex().to_string();
    let pin = f
        .store
        .pin_scope_shard_path(&scope.core.scope, &hash)
        .unwrap();
    let blocker = owner::open(&pin, false, false).unwrap();
    let before = std::fs::read(&scope.core.lease_path).unwrap();
    let result = scope.expire(611);
    assert_eq!(result.is_err(), cfg!(windows));
    if !cfg!(windows) {
        assert_eq!(result.unwrap(), 1);
        f.store.prune_orphan_blobs().unwrap();
        assert!(!f.store.has(&hash).unwrap());
        drop(blocker);
        drop(scope);
        assert_eq!(f.budget.used(), 0);
        return;
    }
    assert_eq!(std::fs::read(&scope.core.lease_path).unwrap(), before);
    assert!(pin.is_file());
    f.alive();
    assert_eq!(f.budget.used(), INDEX_BYTES);
    drop(blocker);
    drop(scope);
    let recovered = recover(&f).unwrap();
    assert_eq!(recovered.expire(611).unwrap(), 1);
    f.store.prune_orphan_blobs().unwrap();
    assert!(!f.store.has(&hash).unwrap());
    drop(recovered);
    assert_eq!(f.budget.used(), 0);
}
