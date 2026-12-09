use super::*;
use crate::{BlobStore, CHECKPOINT_CHUNK_BYTES, CheckpointExport};
use std::{
    fs::{self, OpenOptions},
    path::{Path, PathBuf},
};

struct Fixture {
    root: PathBuf,
    store: LocalCasStore,
    input: Vec<u8>,
    cid: blake3::Hash,
    memory: MemoryBudget,
}

impl Fixture {
    fn new() -> Self {
        let root = crate::tests::temp_dir("checkpoint-restore");
        fs::create_dir(&root).unwrap();
        let store = LocalCasStore::new(root.join("cas"));
        let mut input = vec![42; CHECKPOINT_CHUNK_BYTES];
        input.push(7);
        let path = root.join("source");
        fs::write(&path, &input).unwrap();
        let memory = MemoryBudget::new(
            2 * CHECKPOINT_CHUNK_BYTES
                + CHECKPOINT_READ_SCRATCH_BYTES
                + MANIFEST_SERDE_INITIAL_BYTES
                + (MANIFEST_HEADER_BOUND + 2 * MANIFEST_ROW_BOUND)
                    * MANIFEST_CANONICAL_SCRATCH_FACTOR
                + crate::verified_retention::PREPARATION_BYTES,
            0,
        )
        .unwrap();
        let hash = store
            .stage_checkpoint_file(
                "archive",
                "4",
                &mut File::open(path).unwrap(),
                CheckpointExport {
                    world_id: "world-1",
                    epoch: 4,
                    byte_len: input.len() as u64,
                    blake3: blake3::hash(&input),
                    max_chunks: 2,
                },
                &memory,
            )
            .unwrap();
        Self {
            root,
            store,
            input,
            cid: blake3::Hash::from_hex(hash).unwrap(),
            memory,
        }
    }

    fn descriptor(&self) -> PinnedCheckpoint<'static> {
        PinnedCheckpoint {
            world_id: "world-1",
            epoch: 4,
            manifest_cid: self.cid,
            max_bytes: self.input.len() as u64,
            max_chunks: 2,
        }
    }

    fn output(&self, name: &str) -> File {
        empty_file(&self.root.join(name))
    }

    fn manifest(&self) -> SnapshotManifest {
        serde_cbor::from_slice(&self.store.get_verified(self.cid.to_hex().as_str()).unwrap())
            .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn empty_file(path: &Path) -> File {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(path)
        .unwrap()
}

#[test]
fn checkpoint_restore_survives_gc_and_reopens_the_exact_stream() {
    let fixture = Fixture::new();
    let store = LocalCasStore::new(fixture.store.root());
    let garbage = store.put_bytes(b"obsolete material").unwrap();
    assert!(store.prune_unpinned(0).unwrap() > 0);
    assert!(!store.has(&garbage).unwrap());
    let mut output = fixture.output("replay");
    let actual = store
        .restore_checkpoint_file(
            "archive",
            "4",
            fixture.descriptor(),
            &mut output,
            &fixture.memory,
        )
        .unwrap();
    assert_eq!(actual.byte_len, fixture.input.len() as u64);
    assert_eq!(actual.blake3, blake3::hash(&fixture.input));
    let mut bytes = Vec::new();
    output.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, fixture.input);
    assert_eq!(fixture.memory.used(), 0);
}

#[test]
fn checkpoint_restore_refuses_wrong_owner_missing_pin_and_smaller_allowances() {
    let fixture = Fixture::new();
    let smaller_bytes = (fixture.input.len() - 1) as u64;
    let mut output = fixture.output("replay");
    for (shard, descriptor) in [
        (
            "4",
            PinnedCheckpoint {
                world_id: "different-world",
                ..fixture.descriptor()
            },
        ),
        (
            "4",
            PinnedCheckpoint {
                max_bytes: smaller_bytes,
                ..fixture.descriptor()
            },
        ),
        (
            "4",
            PinnedCheckpoint {
                max_chunks: 1,
                ..fixture.descriptor()
            },
        ),
        ("missing", fixture.descriptor()),
    ] {
        assert!(
            fixture
                .store
                .restore_checkpoint_file("archive", shard, descriptor, &mut output, &fixture.memory)
                .is_err()
        );
        assert_eq!(output.metadata().unwrap().len(), 0);
        assert_eq!(fixture.memory.used(), 0);
    }
}

#[test]
fn checkpoint_restore_discards_a_verified_prefix_when_later_bytes_are_corrupt() {
    let fixture = Fixture::new();
    let manifest = fixture.manifest();
    let suffix = fixture
        .store
        .blob_path(&manifest.chunks.last().unwrap().content_hash)
        .unwrap();
    fs::write(&suffix, b"damaged checkpoint").unwrap();
    let mut output = fixture.output("replay");
    assert!(
        fixture
            .store
            .restore_checkpoint_file(
                "archive",
                "4",
                fixture.descriptor(),
                &mut output,
                &fixture.memory,
            )
            .is_err()
    );
    assert_eq!(output.metadata().unwrap().len(), 0);
    assert_eq!(fixture.memory.used(), 0);
    assert_eq!(fs::read(suffix).unwrap(), b"damaged checkpoint");

    output.write_all(b"preserve existing file").unwrap();
    assert!(
        fixture
            .store
            .restore_checkpoint_file(
                "archive",
                "4",
                fixture.descriptor(),
                &mut output,
                &fixture.memory,
            )
            .is_err()
    );
    output.rewind().unwrap();
    let mut bytes = Vec::new();
    output.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"preserve existing file");
}

#[test]
fn checkpoint_restore_precharges_the_legacy_decoder_before_writing_output() {
    let fixture = Fixture::new();
    let manifest = fixture.manifest();
    let first = fixture
        .store
        .blob_path(&manifest.chunks[0].content_hash)
        .unwrap();
    assert!(
        fs::read(first)
            .unwrap()
            .starts_with(crate::COMPRESSED_BLOB_MAGIC)
    );
    let single_pass = MemoryBudget::new(
        2 * CHECKPOINT_CHUNK_BYTES
            + CHECKPOINT_READ_SCRATCH_BYTES
            + MANIFEST_SERDE_INITIAL_BYTES
            + (MANIFEST_HEADER_BOUND + 2 * MANIFEST_ROW_BOUND) * MANIFEST_CANONICAL_SCRATCH_FACTOR,
        0,
    )
    .unwrap();
    let mut output = fixture.output("short-decoder");
    let error = fixture
        .store
        .restore_checkpoint_file(
            "archive",
            "4",
            fixture.descriptor(),
            &mut output,
            &single_pass,
        )
        .unwrap_err();
    assert!(matches!(
        error,
        WorldError::DistributedValidationFailed { reason }
            if reason == "checkpoint compressed decoder exceeds memory budget"
    ));
    assert_eq!(output.metadata().unwrap().len(), 0);
    assert_eq!(single_pass.used(), 0);
}
