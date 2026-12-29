use super::*;
use crate::stage_s1::dedup_table::SequenceDecision;
use std::{fs::OpenOptions, path::PathBuf};

struct CheckpointFile(PathBuf);

impl CheckpointFile {
    fn create(case: &str) -> (Self, File) {
        static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("o7-dedup-{case}-{}-{id}", std::process::id()));
        let file = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        (Self(path), file)
    }
}

impl Drop for CheckpointFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn memory() -> MemoryBudget {
    MemoryBudget::new(DedupTable::allocation_bytes() + 8192, 0).unwrap()
}

fn binding() -> DedupCheckpointBinding {
    DedupCheckpointBinding {
        scope: WalScope::new("checkpoint-world", "checkpoint-genesis").unwrap(),
        tick: 42,
        ledger: [31; 32],
    }
}

fn paid_table(pool: &MemoryBudget) -> DedupTable {
    let mut table = DedupTable::new_paid(pool).unwrap();
    let mut slots: Vec<_> = (0..SLOTS_PER_BUFFER as u32 + 1)
        .map(|epoch| DedupSlot64 {
            last_seq: 1,
            session_epoch: epoch,
            outcome_code: 7,
            last_active_window: 53,
            actor_key_digest: [39; 16],
            receipt_hash: [epoch as u8; 32],
        })
        .collect();
    // Deliberately share an initial index bucket with epoch 0.
    slots.last_mut().unwrap().session_epoch = BUCKETS as u32;
    let second = DedupSlot64 {
        last_seq: 2,
        outcome_code: 12,
        receipt_hash: [84; 32],
        ..slots[0]
    };
    slots.push(second);
    table
        .prepare_publish_batch(&slots, pool, &mut |_, _| Ok(()))
        .unwrap()
        .install();
    table
}

#[test]
fn physical_dedup_checkpoint_roundtrips_original_warm_watermarks_and_collisions() {
    let pool = memory();
    let table = paid_table(&pool);
    let (path, mut file) = CheckpointFile::create("roundtrip");
    let digest = table
        .write_checkpoint(&mut file, binding(), &pool, &mut |_, _| Ok(()))
        .unwrap();
    assert_eq!(file.stream_position().unwrap(), 0);
    drop(file);
    let original = std::fs::read(&path.0).unwrap();
    assert_eq!(blake3::hash(&original), digest);
    assert_eq!(original.len(), HEADER_BYTES + 65 * SLOT_BYTES);
    assert_eq!(&original[..4], MAGIC);
    assert_eq!(&original[36..44], &42u64.to_le_bytes());
    assert_eq!(
        &original[HEADER_BYTES..HEADER_BYTES + 8],
        &2u64.to_le_bytes()
    );
    let expected = table.slots().to_vec();
    drop(table);

    let mut file = File::open(&path.0).unwrap();
    let restored =
        DedupTable::read_checkpoint(&mut file, binding(), digest, &pool, &mut |_, _| Ok(()))
            .unwrap();
    assert_eq!(restored.slots(), expected);
    assert!(restored.uses_paid_budget(&pool));
    assert_eq!(pool.used(), DedupTable::allocation_bytes());
    assert_eq!(
        restored.classify(&[39; 16], 0, 2),
        SequenceDecision::Cached(expected[0])
    );
    assert_eq!(
        restored.classify(&[39; 16], BUCKETS as u32, 1),
        SequenceDecision::Cached(expected[64])
    );
    assert_eq!(
        restored.classify(&[39; 16], 0, 3),
        SequenceDecision::Execute
    );
    drop(restored);
    assert_eq!(pool.used(), 0);

    let mut total_bytes = 0;
    drop(
        DedupTable::read_checkpoint(&mut file, binding(), digest, &pool, &mut |_, bytes| {
            total_bytes += bytes;
            Ok(())
        })
        .unwrap(),
    );
    // The final EOF read costs one byte. Stop one byte short of the last
    // separately funded index and slot installation, after all prior rows.
    let mut bytes_remaining = total_bytes - 2;
    let mut stopped_install = false;
    let error =
        DedupTable::read_checkpoint(&mut file, binding(), digest, &pool, &mut |steps, bytes| {
            let Some(left) = bytes_remaining.checked_sub(bytes) else {
                stopped_install = steps == 1 && bytes == (2 * SLOT_BYTES + size_of::<u32>()) as u64;
                return Err(io::Error::other("stop before install"));
            };
            bytes_remaining = left;
            Ok(())
        })
        .err()
        .unwrap();
    assert_eq!(error.to_string(), "stop before install");
    assert!(stopped_install);
    assert_eq!(pool.used(), 0);
}

#[test]
fn dedup_checkpoint_work_stop_rolls_back_and_a_foreign_budget_cannot_export() {
    let pool = memory();
    let table = paid_table(&pool);
    let (_path, mut file) = CheckpointFile::create("bounded");
    assert!(
        table
            .write_checkpoint(&mut file, binding(), &memory(), &mut |_, _| Ok(()))
            .is_err()
    );
    let mut bytes = 3 * (HEADER_BYTES + 64 * SLOT_BYTES) as u64;
    let error = table
        .write_checkpoint(&mut file, binding(), &pool, &mut |_, amount| {
            bytes = bytes
                .checked_sub(amount)
                .ok_or_else(|| io::Error::other("stop"))?;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(error.to_string(), "stop");
    assert_eq!(file.metadata().unwrap().len(), 0);
    assert_eq!(file.stream_position().unwrap(), 0);

    file.write_all(b"original").unwrap();
    assert!(
        table
            .write_checkpoint(&mut file, binding(), &pool, &mut |_, _| Ok(()))
            .is_err()
    );
    file.rewind().unwrap();
    let mut original = [0; 8];
    file.read_exact(&mut original).unwrap();
    assert_eq!(&original, b"original");
}

#[test]
fn dedup_checkpoint_rejects_a_wrong_binding_digest_duplicate_or_truncated_image() {
    let pool = memory();
    let table = paid_table(&pool);
    let (_path, mut file) = CheckpointFile::create("reject");
    let digest = table
        .write_checkpoint(&mut file, binding(), &pool, &mut |_, _| Ok(()))
        .unwrap();
    let mut original = Vec::new();
    file.read_to_end(&mut original).unwrap();
    drop(table);

    let read_bad = |file: &mut File, checkpoint_binding, expected, reason| {
        let result =
            DedupTable::read_checkpoint(file, checkpoint_binding, expected, &pool, &mut |_, _| {
                Ok(())
            });
        assert_eq!(result.err().unwrap().to_string(), reason);
        assert_eq!(pool.used(), 0);
    };
    for other in [
        DedupCheckpointBinding {
            tick: 41,
            ..binding()
        },
        DedupCheckpointBinding {
            ledger: [0; 32],
            ..binding()
        },
        DedupCheckpointBinding {
            scope: WalScope::new("other-world", "checkpoint-genesis").unwrap(),
            ..binding()
        },
    ] {
        read_bad(
            &mut file,
            other,
            digest,
            "dedup checkpoint binding or length",
        );
    }

    read_bad(
        &mut file,
        binding(),
        blake3::hash(b"unrelated"),
        "dedup checkpoint digest or trailing bytes",
    );
    let mut duplicate = original.clone();
    duplicate.copy_within(
        HEADER_BYTES..HEADER_BYTES + SLOT_BYTES,
        HEADER_BYTES + 64 * SLOT_BYTES,
    );
    file.rewind().unwrap();
    file.write_all(&duplicate).unwrap();
    read_bad(
        &mut file,
        binding(),
        blake3::hash(&duplicate),
        "dedup checkpoint duplicate session",
    );

    file.set_len((original.len() - 1) as u64).unwrap();
    read_bad(
        &mut file,
        binding(),
        digest,
        "dedup checkpoint binding or length",
    );
}
