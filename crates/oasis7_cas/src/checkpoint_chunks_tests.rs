use super::*;
use crate::{BlobStore, assemble_snapshot, segment_snapshot};
use oasis7_proto::distributed_storage::SegmentConfig;
use std::path::PathBuf;

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path = crate::tests::temp_dir("checkpoint-chunks");
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn export(&self, bytes: &[u8]) -> File {
        let path = self.0.join("private-export");
        fs::write(&path, bytes).unwrap();
        File::open(path).unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn descriptor(bytes: &[u8]) -> CheckpointExport<'_> {
    CheckpointExport {
        world_id: "world-1",
        epoch: 42,
        byte_len: bytes.len() as u64,
        blake3: blake3::hash(bytes),
        max_chunks: 3,
    }
}

#[test]
fn checkpoint_shard_retains_the_existing_manifest_and_every_chunk() {
    let scratch = Scratch::new();
    let store = LocalCasStore::new(scratch.0.join("cas"));
    let reference = LocalCasStore::new(scratch.0.join("reference"));
    let snapshot = "a".repeat(2 * CHECKPOINT_CHUNK_BYTES + 22);
    let bytes = to_canonical_cbor(&snapshot).unwrap();
    let mut file = scratch.export(&bytes);
    let budget = MemoryBudget::new(CHECKPOINT_CHUNK_BYTES, 0).unwrap();
    let expected = segment_snapshot(
        &snapshot,
        "world-1",
        42,
        &reference,
        SegmentConfig {
            snapshot_chunk_bytes: CHECKPOINT_CHUNK_BYTES,
            ..SegmentConfig::default()
        },
    )
    .unwrap();

    let manifest_cid = store
        .stage_checkpoint_file("archive", "42", &mut file, descriptor(&bytes), &budget)
        .unwrap();
    assert_eq!(budget.used(), 0);
    // Use the same positioned file and the same immutable receipt after restart.
    let reopened = LocalCasStore::new(store.root());
    assert_eq!(
        reopened
            .stage_checkpoint_file("archive", "42", &mut file, descriptor(&bytes), &budget)
            .unwrap(),
        manifest_cid
    );
    let junk = reopened.put_bytes(b"unreferenced").unwrap();
    assert!(reopened.prune_unpinned(0).unwrap() > 0);
    assert!(!reopened.has(&junk).unwrap());

    let manifest_bytes = reopened.get_verified(&manifest_cid).unwrap();
    assert_eq!(manifest_bytes, to_canonical_cbor(&expected).unwrap());
    let manifest = serde_cbor::from_slice::<SnapshotManifest>(&manifest_bytes).unwrap();
    let expected_pins = manifest
        .chunks
        .iter()
        .map(|chunk| chunk.content_hash.clone())
        .chain([manifest_cid])
        .collect();
    reopened
        .verify_pin_scope_shard("archive", "42", &expected_pins)
        .unwrap();
    assert_eq!(
        assemble_snapshot::<String>(&manifest, &reopened).unwrap(),
        snapshot
    );
}

#[test]
fn wrong_length_digest_funding_or_chunk_limit_never_publishes_a_pin() {
    let scratch = Scratch::new();
    let store = LocalCasStore::new(scratch.0.join("cas"));
    let budget = MemoryBudget::new(CHECKPOINT_CHUNK_BYTES, 0).unwrap();
    let bytes = vec![7; CHECKPOINT_CHUNK_BYTES + 3];
    let mut expanded = bytes.clone();
    expanded.push(0);
    let wrong_body = vec![9; bytes.len()];

    for (input, expected) in [
        (&bytes[..bytes.len() - 1], descriptor(&bytes)),
        (&expanded[..], descriptor(&bytes)),
        (&bytes[..], descriptor(&wrong_body)),
        (
            &bytes[..],
            CheckpointExport {
                max_chunks: 1,
                ..descriptor(&bytes)
            },
        ),
    ] {
        let mut file = scratch.export(input);
        assert_checkpoint_chunks_err(
            &store.stage_checkpoint_file("archive", "42", &mut file, expected, &budget),
            "store .stage_checkpoint_file(\"archive\", \"42\", &mut file, expected, &b...",
        );
        assert_eq!(budget.used(), 0);
        assert!(store.list_effective_pins().unwrap().is_empty());
    }
    let mut file = scratch.export(&bytes);
    let small = MemoryBudget::new(CHECKPOINT_CHUNK_BYTES - 1, 0).unwrap();
    assert_checkpoint_chunks_err(
        &store.stage_checkpoint_file("archive", "42", &mut file, descriptor(&bytes), &small),
        "store .stage_checkpoint_file(\"archive\", \"42\", &mut file, descriptor(&...",
    );
    assert_eq!(small.used(), 0);
    assert!(store.list_effective_pins().unwrap().is_empty());
    assert!(store.prune_orphan_blobs().unwrap() > 0);
}

#[test]
fn conflicting_retry_cannot_replace_the_original_shard() {
    let scratch = Scratch::new();
    let store = LocalCasStore::new(scratch.0.join("cas"));
    let budget = MemoryBudget::new(64, 0).unwrap();
    let first = b"first checkpoint";
    let second = b"second checkpoint";
    let manifest_cid = store
        .stage_checkpoint_file(
            "archive",
            "42",
            &mut scratch.export(first),
            descriptor(first),
            &budget,
        )
        .unwrap();
    assert_checkpoint_chunks_err(
        &store.stage_checkpoint_file(
            "archive",
            "42",
            &mut scratch.export(second),
            descriptor(second),
            &budget,
        ),
        "store .stage_checkpoint_file( \"archive\", \"42\", &mut scratch.export(se...",
    );
    assert_eq!(budget.used(), 0);
    assert!(store.prune_orphan_blobs().unwrap() > 0);
    assert!(store.has(&manifest_cid).unwrap());
    assert_eq!(
        store
            .get_verified(&blake3::hash(first).to_string())
            .unwrap(),
        first
    );
    assert!(!store.has(&blake3::hash(second).to_string()).unwrap());
}

#[test]
fn oversized_descriptor_text_is_rejected_before_creating_storage() {
    let scratch = Scratch::new();
    let store = LocalCasStore::new(scratch.0.join("cas"));
    let bytes = b"a";
    let mut file = scratch.export(bytes);
    let budget = MemoryBudget::new(1, 0).unwrap();
    let long = "a".repeat(MAX_CHECKPOINT_WORLD_ID_BYTES + 1);

    for (world_id, scope, shard) in [
        (long.as_str(), "archive", "42"),
        ("world-1", long.as_str(), "42"),
        (
            "world-1",
            "archive",
            &long[..MAX_CHECKPOINT_PIN_COMPONENT_BYTES],
        ),
    ] {
        let export = CheckpointExport {
            world_id,
            ..descriptor(bytes)
        };
        assert_checkpoint_chunks_err(
            &store.stage_checkpoint_file(scope, shard, &mut file, export, &budget),
            "store .stage_checkpoint_file(scope, shard, &mut file, export, &budget)",
        );
        assert_eq!(budget.used(), 0);
        assert!(!store.root().exists());
    }
}

fn assert_checkpoint_chunks_err<T, E: std::fmt::Debug>(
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
