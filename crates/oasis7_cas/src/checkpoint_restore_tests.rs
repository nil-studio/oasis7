use super::*;
use crate::{BlobStore, CHECKPOINT_CHUNK_BYTES, CheckpointExport};
use std::{
    fs::{self, OpenOptions},
    io::Read,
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
        let mut input = vec![42; CHECKPOINT_CHUNK_BYTES];
        input.push(7);
        Self::with_input(input)
    }

    fn with_input(input: Vec<u8>) -> Self {
        let root = crate::tests::temp_dir("checkpoint-restore");
        fs::create_dir(&root).unwrap();
        let store = LocalCasStore::new(root.join("cas"));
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

#[test]
fn raw_checkpoint_chunk_with_magic_does_not_admit_a_compressed_decoder() {
    let mut original = vec![0; 96];
    original[..crate::COMPRESSED_BLOB_MAGIC.len()].copy_from_slice(crate::COMPRESSED_BLOB_MAGIC);
    let fixture = Fixture::with_input(original);
    let manifest = fixture.manifest();
    let chunk = &manifest.chunks[0];
    assert_eq!(
        fs::read(fixture.store.blob_path(&chunk.content_hash).unwrap()).unwrap(),
        fixture.input
    );
    let memory = MemoryBudget::new(crate::verified_retention::PREPARATION_BYTES - 1, 0).unwrap();
    let mut output = fixture.output("raw-magic");
    let restored = fixture
        .store
        .restore_checkpoint_file("archive", "4", fixture.descriptor(), &mut output, &memory)
        .unwrap();
    assert_eq!(restored.blake3, blake3::hash(&fixture.input));
    let mut bytes = Vec::new();
    output.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, fixture.input);
    assert_eq!(memory.used(), 0);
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
fn checkpoint_physical_read_budget_charges_the_manifest_and_every_chunk() {
    let fixture = Fixture::new();
    let manifest = fixture.manifest();
    let manifest_cid = fixture.cid.to_hex();
    let physical_bytes = std::iter::once(manifest_cid.as_str())
        .chain(
            manifest
                .chunks
                .iter()
                .map(|chunk| chunk.content_hash.as_str()),
        )
        .map(|cid| {
            fs::metadata(fixture.store.blob_path(cid).unwrap())
                .unwrap()
                .len()
                + 1
        })
        .sum::<u64>();

    let mut exact = physical_bytes;
    let mut output = fixture.output("restored-exact-physical");
    let restored = fixture
        .store
        .restore_paid_checkpoint_file(
            "archive",
            "4",
            fixture.descriptor(),
            &mut output,
            &fixture.memory,
            CheckpointReadBudget {
                physical_bytes: &mut exact,
                charge_work: &mut |_, _| Ok(()),
            },
        )
        .unwrap();
    assert_eq!(exact, 0);
    assert_eq!(restored.byte_len, fixture.input.len() as u64);
    assert_eq!(
        fs::read(fixture.root.join("restored-exact-physical")).unwrap(),
        fixture.input
    );

    let mut short = physical_bytes - 1;
    let mut output = fixture.output("restored-short-physical");
    let error = fixture
        .store
        .restore_paid_checkpoint_file(
            "archive",
            "4",
            fixture.descriptor(),
            &mut output,
            &fixture.memory,
            CheckpointReadBudget {
                physical_bytes: &mut short,
                charge_work: &mut |_, _| Ok(()),
            },
        )
        .unwrap_err();
    assert!(matches!(
        error,
        WorldError::DistributedValidationFailed { reason }
            if reason == "retained local blob physical read budget"
    ));
    assert_eq!(output.metadata().unwrap().len(), 0);
    assert_eq!(output.stream_position().unwrap(), 0);
    assert_eq!(fixture.memory.used(), 0);

    let mut physical = physical_bytes;
    let mut output = fixture.output("restored-stopped-before-final-chunk");
    let error = fixture
        .store
        .restore_paid_checkpoint_file(
            "archive",
            "4",
            fixture.descriptor(),
            &mut output,
            &fixture.memory,
            CheckpointReadBudget {
                physical_bytes: &mut physical,
                charge_work: &mut |visits, bytes| {
                    if (visits, bytes) == (4, 4) {
                        return Err(std::io::Error::other("checkpoint test cancellation"));
                    }
                    Ok(())
                },
            },
        )
        .unwrap_err();
    assert!(matches!(error, WorldError::Io(message) if message == "checkpoint test cancellation"));
    let final_cid = &manifest.chunks.last().unwrap().content_hash;
    assert_eq!(
        physical,
        fs::metadata(fixture.store.blob_path(final_cid).unwrap())
            .unwrap()
            .len()
            + 1
    );
    assert_eq!(output.metadata().unwrap().len(), 0);
    assert_eq!(output.stream_position().unwrap(), 0);
    assert_eq!(fixture.memory.used(), 0);
}

#[test]
fn checkpoint_rejects_a_physically_oversized_valid_compressed_chunk() {
    let fixture = Fixture::new();
    let manifest = fixture.manifest();
    let first = &manifest.chunks[0];
    let path = fixture.store.blob_path(&first.content_hash).unwrap();
    let mut encoded = fs::read(&path).unwrap();
    assert!(encoded.starts_with(crate::COMPRESSED_BLOB_MAGIC));
    let padding = zstd::zstd_safe::compress_bound(CHECKPOINT_CHUNK_BYTES);
    // A valid zstd skippable frame contributes bytes without changing the CID.
    encoded.extend_from_slice(&0x184D2A50_u32.to_le_bytes());
    encoded.extend_from_slice(&(padding as u32).to_le_bytes());
    encoded.resize(encoded.len() + padding, 0);
    fs::write(&path, &encoded).unwrap();
    assert_eq!(
        fixture.store.get_verified(&first.content_hash).unwrap(),
        &fixture.input[..CHECKPOINT_CHUNK_BYTES]
    );
    let mut output = fixture.output("oversized-physical-checkpoint");
    let error = fixture
        .store
        .restore_checkpoint_file(
            "archive",
            "4",
            fixture.descriptor(),
            &mut output,
            &fixture.memory,
        )
        .unwrap_err();
    assert!(matches!(
        error,
        WorldError::DistributedValidationFailed { reason }
            if reason == "retained local blob physical length"
    ));
    assert_eq!(output.metadata().unwrap().len(), 0);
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
        assert_checkpoint_restore_err(
            &fixture.store.restore_checkpoint_file(
                "archive",
                shard,
                descriptor,
                &mut output,
                &fixture.memory,
            ),
            "fixture .store .restore_checkpoint_file(\"archive\", shard, descriptor,...",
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
    assert_checkpoint_restore_err(
        &fixture.store.restore_checkpoint_file(
            "archive",
            "4",
            fixture.descriptor(),
            &mut output,
            &fixture.memory,
        ),
        "fixture .store .restore_checkpoint_file( \"archive\", \"4\", fixture.desc...",
    );
    assert_eq!(output.metadata().unwrap().len(), 0);
    assert_eq!(fixture.memory.used(), 0);
    assert_eq!(fs::read(suffix).unwrap(), b"damaged checkpoint");

    output.write_all(b"preserve existing file").unwrap();
    assert_checkpoint_restore_err(
        &fixture.store.restore_checkpoint_file(
            "archive",
            "4",
            fixture.descriptor(),
            &mut output,
            &fixture.memory,
        ),
        "fixture .store .restore_checkpoint_file( \"archive\", \"4\", fixture.desc...",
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

fn assert_checkpoint_restore_err<T, E: std::fmt::Debug>(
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
