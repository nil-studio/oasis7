use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "oasis7-prefix-pin-{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn published_pin_verification_preserves_gc_material_and_never_repairs_a_missing_shard() {
    let scratch = Scratch::new();
    let store = LocalCasStore::new(&scratch.0);
    let keep = store.put_bytes(b"durable prefix World").unwrap();
    let orphan = store.put_bytes(b"unpublished candidate").unwrap();
    let expected = BTreeSet::from([keep.clone()]);
    store
        .replace_pin_scope_shard("formal-prefix-test", "height-4", &expected)
        .unwrap();
    store
        .verify_pin_scope_shard("formal-prefix-test", "height-4", &expected)
        .unwrap();
    assert_pin_store_err(
        &store.verify_pin_scope_shard("formal-prefix-test", "height-4", &BTreeSet::from([orphan])),
        "store .verify_pin_scope_shard(\"formal-prefix-test\", \"height-4\", &...",
    );
    assert_eq!(
        store.list_pin_scope_shards("formal-prefix-test").unwrap(),
        vec!["height-4"]
    );
    assert!(store.prune_orphan_blobs().unwrap() > 0);
    assert!(store.has(&keep).unwrap());
    store
        .remove_pin_scope_shard("formal-prefix-test", "height-4")
        .unwrap();
    assert_pin_store_err(
        &store.verify_pin_scope_shard("formal-prefix-test", "height-4", &expected),
        "store .verify_pin_scope_shard(\"formal-prefix-test\", \"height-4\", &...",
    );
    assert!(
        store
            .list_pin_scope_shards("formal-prefix-test")
            .unwrap()
            .is_empty(),
        "verification must not republish the missing retention receipt"
    );
    assert!(store.prune_orphan_blobs().unwrap() > 0);
    assert!(!store.has(&keep).unwrap());
}

#[test]
fn pin_verification_rejects_oversized_and_malformed_retention_receipts() {
    let scratch = Scratch::new();
    let store = LocalCasStore::new(&scratch.0);
    let keep = store.put_bytes(b"pin material").unwrap();
    let expected = BTreeSet::from([keep]);
    store
        .replace_pin_scope_shard("formal-prefix-test", "height-5", &expected)
        .unwrap();
    let path = store
        .pin_scope_shard_path("formal-prefix-test", "height-5")
        .unwrap();
    for bytes in [b"{}".to_vec(), b"{broken".to_vec(), vec![b' '; 4096]] {
        fs::write(&path, bytes).unwrap();
        assert_pin_store_err(
            &store.verify_pin_scope_shard("formal-prefix-test", "height-5", &expected),
            "store .verify_pin_scope_shard(\"formal-prefix-test\", \"height-5\", &...",
        );
    }
}

#[cfg(unix)]
#[test]
fn pin_verification_rejects_symlink_and_shared_file_carriers() {
    use std::os::unix::fs::symlink;
    let scratch = Scratch::new();
    let store = LocalCasStore::new(&scratch.0);
    let keep = store.put_bytes(b"pin material").unwrap();
    let expected = BTreeSet::from([keep]);
    store
        .replace_pin_scope_shard("formal-prefix-test", "height-6", &expected)
        .unwrap();
    let path = store
        .pin_scope_shard_path("formal-prefix-test", "height-6")
        .unwrap();
    let shared = scratch.0.join("shared-pin.json");
    fs::rename(&path, &shared).unwrap();
    symlink(&shared, &path).unwrap();
    assert_pin_store_err(
        &store.verify_pin_scope_shard("formal-prefix-test", "height-6", &expected),
        "store .verify_pin_scope_shard(\"formal-prefix-test\", \"height-6\", &...",
    );
    fs::remove_file(&path).unwrap();
    fs::hard_link(&shared, &path).unwrap();
    assert_pin_store_err(
        &store.verify_pin_scope_shard("formal-prefix-test", "height-6", &expected),
        "store .verify_pin_scope_shard(\"formal-prefix-test\", \"height-6\", &...",
    );
}

#[cfg(unix)]
#[test]
fn list_pin_scope_shards_rejects_dangling_and_live_symlink_scope_dirs() {
    use std::os::unix::fs::symlink;
    let scratch = Scratch::new();
    let store = LocalCasStore::new(&scratch.0);
    assert!(
        store
            .list_pin_scope_shards("absent-scope")
            .expect("truly absent scope returns empty list")
            .is_empty()
    );

    let scopes_root = scratch.0.join(PIN_SCOPES_DIR);
    fs::create_dir_all(&scopes_root).unwrap();

    let dangling_scope = scopes_root.join("dangling-scope");
    symlink(scratch.0.join("missing-target"), &dangling_scope).unwrap();
    assert!(matches!(
        store.list_pin_scope_shards("dangling-scope"),
        Err(WorldError::DistributedValidationFailed { .. })
    ));

    let external_dir = scratch.0.join("external-scope");
    fs::create_dir_all(&external_dir).unwrap();
    fs::write(external_dir.join("height-1.json"), b"{\"pins\":[]}").unwrap();
    let live_symlink_scope = scopes_root.join("live-symlink-scope");
    symlink(&external_dir, &live_symlink_scope).unwrap();
    assert!(matches!(
        store.list_pin_scope_shards("live-symlink-scope"),
        Err(WorldError::DistributedValidationFailed { .. })
    ));
}

fn assert_pin_store_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
