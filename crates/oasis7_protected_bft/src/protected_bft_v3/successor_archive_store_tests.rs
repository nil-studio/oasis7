//! Actual public-material archive I/O only. These tests establish neither
//! protocol authority, protected custody nor a canonical World commit.
use super::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub(in super::super) struct Scratch(PathBuf);
impl Scratch {
    pub(in super::super) fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "oasis7-successor-public-io-{}-{nonce}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn path(&self) -> &Path {
        &self.0
    }
    pub(in super::super) fn store(&self) -> LocalBftSuccessorArchiveStoreV1 {
        LocalBftSuccessorArchiveStoreV1::new(LocalCasStore::new(self.path().join("cas"))).unwrap()
    }
    pub(in super::super) fn blob(&self, reference: &BftSuccessorWindowArchiveRefV1) -> PathBuf {
        LocalCasStore::new(self.path().join("cas"))
            .blobs_dir()
            .join(format!("{}.blob", reference.digest))
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn assert_archive_err<T>(result: Result<T, BftSignerErrorV3>, expected_substring: &str) {
    let Err(err) = result else {
        panic!("expected BftSignerErrorV3 containing {expected_substring:?}");
    };
    assert!(
        err.0.contains(expected_substring),
        "expected {expected_substring:?} in {:?}",
        err.0
    );
}

#[test]
fn archive_publishes_one_scoped_pin_per_object_without_touching_legacy_pins() {
    let root = Scratch::new();
    let store = root.store();
    let cas = LocalCasStore::new(root.path().join("cas"));
    let old = cas.put_bytes(b"legacy protected blob").unwrap();
    cas.pin(&old).unwrap();
    let legacy_before = fs::read(cas.pins_path()).unwrap();
    let orphan = cas.put_bytes(b"unreferenced old blob").unwrap();
    let reference = store.persist_object(b"scoped original", 1024).unwrap();
    let expected = std::collections::BTreeSet::from([reference.digest.clone()]);
    cas.verify_pin_scope_shard(SUCCESSOR_ARCHIVE_PIN_SCOPE, &reference.digest, &expected)
        .unwrap();
    let shard = cas
        .pin_scope_shard_path(SUCCESSOR_ARCHIVE_PIN_SCOPE, &reference.digest)
        .unwrap();
    let before = fs::read(&shard).unwrap();
    assert_eq!(
        store.persist_object(b"scoped original", 1024).unwrap(),
        reference
    );
    assert_eq!(fs::read(&shard).unwrap(), before);
    assert_eq!(fs::read(cas.pins_path()).unwrap(), legacy_before);
    assert!(cas.prune_orphan_blobs().unwrap() > 0);
    assert!(cas.has(&old).unwrap());
    assert!(cas.has(&reference.digest).unwrap());
    assert!(!cas.has(&orphan).unwrap());
}

#[cfg(unix)]
#[test]
fn huge_sparse_legacy_pin_file_is_never_read_or_rewritten_by_archive_persist() {
    let root = Scratch::new();
    let cas = LocalCasStore::new(root.path().join("cas"));
    fs::create_dir_all(cas.root()).unwrap();
    let sparse = fs::File::create(cas.pins_path()).unwrap();
    sparse.set_len(8 * 1024 * 1024 * 1024).unwrap();
    let original = b"new independent archive with huge legacy pins";
    let reference = root.store().persist_object(original, 256).unwrap();
    assert_eq!(
        fs::metadata(cas.pins_path()).unwrap().len(),
        8 * 1024 * 1024 * 1024
    );
    assert_eq!(root.store().load_object(&reference, 256).unwrap(), original);
    cas.verify_pin_scope_shard(
        SUCCESSOR_ARCHIVE_PIN_SCOPE,
        &reference.digest,
        &std::collections::BTreeSet::from([reference.digest.clone()]),
    )
    .unwrap();
}

#[test]
fn damaged_existing_archive_pin_is_not_silently_repaired() {
    let root = Scratch::new();
    let store = root.store();
    let data = b"original retained object";
    let reference = store.persist_object(data, 1024).unwrap();
    let pin = store
        .store
        .pin_scope_shard_path(SUCCESSOR_ARCHIVE_PIN_SCOPE, &reference.digest)
        .unwrap();
    for corrupted in [b"{bad".to_vec(), vec![b' '; 8192]] {
        fs::write(&pin, &corrupted).unwrap();
        assert_archive_err(store.persist_object(data, 1024), "successor archive CAS: ");
        assert_eq!(fs::read(&pin).unwrap(), corrupted);
    }
}

#[cfg(unix)]
#[test]
fn archive_rejects_aliased_existing_pin_and_parent_without_writing_targets() {
    use std::os::unix::fs::symlink;
    let root = Scratch::new();
    let external = Scratch::new();
    let store = root.store();
    let data = b"object with original pin";
    let reference = store.persist_object(data, 1024).unwrap();
    let pin = store
        .store
        .pin_scope_shard_path(SUCCESSOR_ARCHIVE_PIN_SCOPE, &reference.digest)
        .unwrap();
    let target = external.path().join("outside.json");
    fs::write(&target, b"keep external bytes").unwrap();
    fs::remove_file(&pin).unwrap();
    symlink(&target, &pin).unwrap();
    assert_archive_err(
        store.persist_object(data, 1024),
        "successor archive path contains a link",
    );
    assert_eq!(fs::read(&target).unwrap(), b"keep external bytes");
    fs::remove_file(&pin).unwrap();
    fs::hard_link(&target, &pin).unwrap();
    assert_archive_err(store.persist_object(data, 1024), "successor archive CAS: ");
    assert_eq!(fs::read(&target).unwrap(), b"keep external bytes");
    fs::remove_file(&pin).unwrap();
    let scope = pin.parent().unwrap();
    let saved = root.path().join("detached-scope");
    fs::rename(scope, &saved).unwrap();
    symlink(external.path(), scope).unwrap();
    assert_archive_err(
        store.persist_object(b"another object", 1024),
        "successor archive path contains a link",
    );
    assert_eq!(fs::read(&target).unwrap(), b"keep external bytes");
}

#[test]
fn typed_raw_objects_keep_caller_limits_and_fresh_reopen_without_state_authority() {
    let root = Scratch::new();
    let bytes = vec![b'p'; 8192];
    let reference = root.store().persist_object(&bytes, bytes.len()).unwrap();
    let reopened = root.store();
    assert_eq!(
        reopened.load_object(&reference, bytes.len()).unwrap(),
        bytes
    );
    assert_archive_err(
        reopened.load_object(&reference, bytes.len() - 1),
        "successor public archive read bound",
    );
    assert_archive_err(
        reopened.load_public_state(&reference),
        "trailing bytes in BFT V3 CBOR",
    );
    assert_archive_err(
        reopened.persist_object(b"payload", 0),
        "successor object limit must be within 512 MiB",
    );
    assert_archive_err(
        reopened.persist_object(b"payload", 512 * 1024 * 1024 + 1),
        "successor object limit must be within 512 MiB",
    );
    assert_eq!(
        reopened.load_object(&reference, bytes.len()).unwrap(),
        bytes
    );
    let blob = root.blob(&reference);
    let mut corrupted = fs::read(&blob).unwrap();
    let last = corrupted.last_mut().unwrap();
    *last ^= 0xff;
    fs::write(&blob, corrupted).unwrap();
    assert_archive_err(
        reopened.load_object(&reference, bytes.len()),
        "successor archive CAS: ",
    );
}

#[test]
fn independent_reopen_keeps_exact_original_bytes_and_duplicate_publication() {
    let root = Scratch::new();
    // Exercise both raw and compressed CAS disk formats through the adapter,
    // without depending on a particular compressed representation or length.
    for original in [b"original public material".to_vec(), vec![b'a'; 64 * 1024]] {
        let reference = {
            let store = root.store();
            let reference = store.persist_bytes(&original).unwrap();
            assert_eq!(reference.digest, blake3::hash(&original).to_hex().as_str());
            assert_eq!(reference.bytes, original.len() as u64);
            reference
        };
        let disk_before = fs::read(root.blob(&reference)).unwrap();
        let reopened = root.store();
        assert_eq!(reopened.load_bytes(&reference).unwrap(), original);
        assert_eq!(reopened.persist_bytes(&original).unwrap(), reference);
        assert_eq!(
            fs::read(root.blob(&reference)).unwrap(),
            disk_before,
            "same-reference publication must not replace the original immutable object"
        );
    }
}

#[test]
fn exact_streaming_readback_rejects_wrong_bytes_lengths_and_fresh_disk_changes() {
    let root = Scratch::new();
    let store = root.store();
    for original in [b"raw original".to_vec(), vec![63; 128 * 1024]] {
        let reference = store.persist_object(&original, original.len()).unwrap();
        store
            .verify_object_bytes(&reference, &original, original.len())
            .unwrap();
        let mut wrong = original.clone();
        *wrong.last_mut().unwrap() ^= 1;
        assert_archive_err(
            store.verify_object_bytes(&reference, &wrong, original.len()),
            "archive reread bytes changed",
        );
        assert_archive_err(
            store.verify_object_bytes(&reference, &original[..original.len() - 1], original.len()),
            "successor archive reread length mismatch",
        );
        assert_archive_err(
            store.verify_object_bytes(&reference, &original, original.len() - 1),
            "successor public archive read bound",
        );
        let mut forged = reference.clone();
        forged.bytes += 1;
        assert_archive_err(
            store.verify_object_bytes(&forged, &original, original.len() + 1),
            "successor archive reread length mismatch",
        );
        let path = root.blob(&reference);
        let disk = fs::read(&path).unwrap();
        for broken in [&disk[..disk.len() - 1], b"changed disk bytes".as_slice()] {
            fs::write(&path, broken).unwrap();
            assert_archive_err(
                store.verify_object_bytes(&reference, &original, original.len()),
                "successor archive CAS: ",
            );
            assert_eq!(fs::read(&path).unwrap(), broken);
        }
    }
}

#[test]
fn near_capacity_original_cas_readback_keeps_exact_buffer_capacity() {
    let root = Scratch::new();
    let mut original = vec![33; 66 * 1024 * 1024 - 17];
    for compressible in [true, false] {
        if !compressible {
            let mut state = 0x3141_5926_5358_9793u64;
            for chunk in original.chunks_mut(8) {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                chunk.copy_from_slice(&state.to_le_bytes()[..chunk.len()]);
            }
        }
        let reference = root
            .store()
            .persist_object(&original, original.len())
            .unwrap();
        let path = root.blob(&reference);
        assert_eq!(
            fs::metadata(&path).unwrap().len() < original.len() as u64,
            compressible
        );
        let reopened = root.store();
        let reread = reopened.load_object(&reference, original.len()).unwrap();
        assert_eq!(reread, original);
        assert_eq!(
            reread.capacity(),
            original.len(),
            "cold read must not grow to 128 MiB"
        );
        drop(reread);
        assert_eq!(
            reopened.persist_object(&original, original.len()).unwrap(),
            reference
        );
        let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
        let truncated = file.metadata().unwrap().len() - 1;
        file.set_len(truncated).unwrap();
        drop(file);
        assert_archive_err(
            reopened.load_object(&reference, original.len()),
            "successor archive CAS: ",
        );
        assert_archive_err(
            reopened.persist_object(&original, original.len()),
            "successor archive CAS: ",
        );
        assert_eq!(fs::metadata(&path).unwrap().len(), truncated);
    }
}

#[test]
fn corrupt_existing_hash_path_is_not_accepted_or_silently_repaired_by_put() {
    let root = Scratch::new();
    let original = b"exact original public bytes";
    let store = root.store();
    let reference = store.persist_bytes(original).unwrap();
    let path = root.blob(&reference);
    let corrupt = vec![b'x'; original.len()];
    fs::write(&path, &corrupt).unwrap();
    assert_archive_err(store.load_bytes(&reference), "successor archive CAS: ");
    assert_archive_err(
        root.store().persist_bytes(original),
        "successor archive CAS: ",
    );
    assert_eq!(
        fs::read(path).unwrap(),
        corrupt,
        "rejected persistence must not conceal corruption by overwriting it"
    );
}

#[test]
fn compressed_existing_object_is_reread_after_its_payload_changes() {
    let root = Scratch::new();
    let original = vec![b'z'; 64 * 1024];
    let store = root.store();
    let reference = store.persist_bytes(&original).unwrap();
    // Read through CAS first: this deliberately warms the existing range cache.
    // A later cache hit cannot stand in for fresh checkpoint-preparation I/O.
    assert_eq!(
        store
            .store
            .get_range(&reference.digest, 0, original.len())
            .unwrap(),
        (original.clone(), true)
    );
    let path = root.blob(&reference);
    let mut corrupt = fs::read(&path).unwrap();
    assert!(
        corrupt.starts_with(b"O7CBLOB1"),
        "fixture must genuinely enter compressed CAS storage"
    );
    assert!(
        corrupt.len() > 80,
        "the compressed object must have payload beyond its fixed header"
    );
    // Preserve exact file length and the CAS header, but make the encoded
    // payload deterministically cease to be a zstd frame.
    corrupt[80..].fill(0);
    fs::write(&path, &corrupt).unwrap();
    assert_archive_err(
        root.store().persist_bytes(&original),
        "successor archive CAS: ",
    );
    assert_archive_err(store.load_bytes(&reference), "successor archive CAS: ");
    assert_eq!(fs::read(path).unwrap(), corrupt);
}

#[test]
fn truncation_and_forged_reference_lengths_fail_closed() {
    let root = Scratch::new();
    let store = root.store();
    let original = b"bounded original material";
    let reference = store.persist_bytes(original).unwrap();
    let mut forged = reference.clone();
    forged.bytes += 1;
    assert_archive_err(
        store.load_bytes(&forged),
        "successor archive object length/hash mismatch",
    );
    forged.bytes = reference.bytes - 1;
    assert_archive_err(store.load_bytes(&forged), "successor archive CAS: ");
    forged.bytes = 0;
    assert_archive_err(store.load_bytes(&forged), "successor archive object bound");
    forged.bytes = BFT_SIGNER_MAX_FRAME_BYTES_V3 as u64 + 1;
    assert_archive_err(
        store.load_bytes(&forged),
        "successor public archive read bound",
    );
    fs::OpenOptions::new()
        .write(true)
        .open(root.blob(&reference))
        .unwrap()
        .set_len(reference.bytes - 1)
        .unwrap();
    assert_archive_err(
        root.store().load_bytes(&reference),
        "successor archive CAS: ",
    );
    assert_archive_err(
        root.store().persist_bytes(original),
        "successor archive CAS: ",
    );
}

#[cfg(unix)]
#[test]
fn enormous_sparse_blob_does_not_determine_the_read_allocation() {
    use std::os::unix::fs::MetadataExt;
    let root = Scratch::new();
    let store = root.store();
    let reference = store
        .persist_bytes(b"small authenticated reference")
        .unwrap();
    let path = root.blob(&reference);
    let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
    let sparse_len = 8_u64 * 1024 * 1024 * 1024;
    file.set_len(sparse_len).unwrap();
    drop(file);
    let metadata = fs::metadata(&path).unwrap();
    assert_eq!(metadata.len(), sparse_len);
    assert!(
        metadata.blocks().saturating_mul(512) < 1024 * 1024,
        "the hostile disk-length fixture must remain sparse rather than occupy the cache disk"
    );
    // The committed ref is tiny. get_range/decode must cap its read by that ref,
    // detect the extra bytes, and reject instead of allocating disk-length RAM.
    assert_archive_err(
        root.store().load_bytes(&reference),
        "successor archive encoded length bound",
    );
    assert_eq!(fs::metadata(path).unwrap().len(), sparse_len);
}

#[test]
fn archive_configuration_rejects_sha256_and_parent_traversal_without_publication() {
    let root = Scratch::new();
    assert_archive_err(
        LocalBftSuccessorArchiveStoreV1::new(LocalCasStore::new_with_hash_algorithm(
            root.path().join("sha256"),
            HashAlgorithm::Sha256,
        )),
        "successor archive requires a BLAKE3 CAS without parent traversal",
    );
    assert!(!root.path().join("sha256").exists());
    assert_archive_err(
        LocalBftSuccessorArchiveStoreV1::new(LocalCasStore::new(
            root.path().join("unused").join("..").join("escape"),
        )),
        "successor archive requires a BLAKE3 CAS without parent traversal",
    );
    assert!(!root.path().join("unused").exists());
    assert!(!root.path().join("escape").exists());
    let store = root.store();
    let invalid = BftSuccessorWindowArchiveRefV1 {
        digest: "../outside".into(),
        bytes: 1,
    };
    assert_archive_err(
        store.load_bytes(&invalid),
        "successor window requires a lowercase 32-byte hash",
    );
}

#[cfg(unix)]
#[test]
fn a_replaced_blobs_directory_cannot_alias_the_live_store_after_a_warm_read() {
    use std::os::unix::fs::symlink;
    let live = Scratch::new();
    let archive = Scratch::new();
    let original = b"same content does not prove an independent archive";
    let live_store = live.store();
    let reference = live_store.persist_bytes(original).unwrap();
    let archived = archive.store();
    assert_eq!(archived.persist_bytes(original).unwrap(), reference);
    assert_eq!(archived.load_bytes(&reference).unwrap(), original);
    let live_blob = live.blob(&reference);
    let live_before = fs::read(&live_blob).unwrap();
    let blob_directory = archived.store.blobs_dir().to_path_buf();
    fs::rename(
        &blob_directory,
        archive.path().join("retained-original-blobs"),
    )
    .unwrap();
    symlink(live_store.store.blobs_dir(), &blob_directory).unwrap();
    assert_archive_err(archived.load_bytes(&reference), "successor archive I/O: ");
    assert_archive_err(
        archived.persist_bytes(original),
        "successor archive path contains a link",
    );
    assert_eq!(fs::read(live_blob).unwrap(), live_before);
}

#[cfg(unix)]
#[test]
fn blob_symlink_is_rejected_on_load_and_persist_without_modifying_target() {
    use std::os::unix::fs::symlink;
    let root = Scratch::new();
    let target_root = Scratch::new();
    let original = b"original public symlink target";
    let reference = root.store().persist_bytes(original).unwrap();
    let blob = root.blob(&reference);
    let target = target_root.path().join("target");
    fs::write(&target, original).unwrap();
    fs::remove_file(&blob).unwrap();
    symlink(&target, &blob).unwrap();
    assert_archive_err(
        root.store().load_bytes(&reference),
        "successor archive I/O: ",
    );
    assert_archive_err(
        root.store().persist_bytes(original),
        "CAS blob is not a regular file",
    );
    assert_eq!(fs::read(&target).unwrap(), original);
    assert!(
        fs::symlink_metadata(&blob)
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

#[test]
fn manifest_cold_read_requires_canonical_metadata_and_original_domain_root() {
    use super::super::{
        BftSuccessorWindowArchiveEntryV1, BftSuccessorWindowArchiveKindV1,
        BftSuccessorWindowArchiveManifestV1, BftSuccessorWindowArchiveUsageV1,
        BftSuccessorWindowSourceV1,
    };

    let scratch = Scratch::new();
    let store = scratch.store();
    let original = store.persist_object(b"original", 32).unwrap();
    let source = BftSuccessorWindowSourceV1 {
        scope: oasis7_bft_protocol::v2::BftScopeV2 {
            world_id: "world".into(),
            chain_id: "chain".into(),
            genesis_hash: "01".repeat(32),
        },
        binding_digest: "02".repeat(32),
        handoff_position: 2,
        handoff_record_id: "03".repeat(32),
        handoff_snapshot_root: "04".repeat(32),
        target_digest: "05".repeat(32),
        activation_digest: "06".repeat(32),
        material_identity: "07".repeat(32),
    };
    let manifest = BftSuccessorWindowArchiveManifestV1 {
        public_index: None,
        schema_version: 1,
        source,
        kind: BftSuccessorWindowArchiveKindV1::Execution,
        segment_sequence: 1,
        predecessor_root: None,
        first_height: 3,
        last_height: 3,
        entries: vec![BftSuccessorWindowArchiveEntryV1 {
            identity_digest: "08".repeat(32),
            object: original.clone(),
        }],
        usage: BftSuccessorWindowArchiveUsageV1 {
            segments: 1,
            objects: 1,
            total_bytes: original.bytes,
        },
    };
    let archive_root = manifest.digest().unwrap();
    let reference = store.persist_manifest(&manifest).unwrap();
    drop(store);

    let reopened = scratch.store();
    let verified = reopened.load_manifest(&reference, &archive_root).unwrap();
    assert_eq!(verified, manifest);
    assert_eq!(
        reopened
            .load_object(&verified.entries[0].object, 32)
            .unwrap(),
        b"original"
    );
    assert_archive_err(
        reopened.load_manifest(&reference, &reference.digest),
        "successor archive manifest root differs",
    );
    assert_archive_err(
        reopened.load_manifest(&original, &archive_root),
        "truncated BFT V3 CBOR string",
    );

    let mut changed = manifest;
    let mut alias = changed.entries[0].clone();
    alias.identity_digest = "09".repeat(32);
    changed.entries.push(alias);
    changed
        .validate()
        .expect("duplicate object reference with identical byte length is valid");
    changed.entries[1].object.bytes += 1;
    assert_archive_err(
        reopened.persist_manifest(&changed),
        "successor archive digest has conflicting lengths",
    );
}
