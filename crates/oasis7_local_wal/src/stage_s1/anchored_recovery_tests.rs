use super::super::anchored_writer::tests::{Fixture, frame, temporary_root};
use super::*;
impl Fixture {
    fn recover(
        &self,
        work: &mut AnchorRecoveryWork,
        apply: impl FnMut(&WalFrame) -> io::Result<[u8; 32]>,
    ) -> io::Result<AnchoredWriter> {
        AnchoredWriter::recover_genesis(
            &self.path(),
            self.scope,
            [1; 32],
            work,
            WalFence::Local(&self.lock),
            apply,
        )
    }
}
fn work() -> AnchorRecoveryWork {
    AnchorRecoveryWork {
        metadata_ops: 100,
        frames: 100,
        bytes: 100_000_000,
    }
}
#[test]
fn linked_recovery_lends_the_native_scope_and_exact_predecessors_after_fence_admission() {
    let f = Fixture::new();
    let mut writer = f.writer().unwrap();
    let first = frame(1);
    let second = frame(2);
    let initial = [1; 32];
    let first_ledger = ledger(&first).unwrap();
    let second_ledger = ledger(&second).unwrap();
    for (frame, hash) in [(&first, first_ledger), (&second, second_ledger)] {
        writer
            .commit(frame, hash, WalFence::Local(&f.lock))
            .unwrap();
    }
    drop(writer);
    let memory = MemoryBudget::new(1024, 512).unwrap();
    let mut short = work();
    short.bytes = WalFence::Local(&f.lock).binding_check_work().1 - 1;
    assert_anchored_wal_recovery_err(
        AnchoredWriter::recover_genesis_paid_linked(
            &f.path(),
            f.scope,
            initial,
            &memory,
            &mut short,
            WalFence::Local(&f.lock),
            |_, _, _| panic!("short fence work cannot visit the original"),
        ),
        "AnchoredWriter::recover_genesis_paid_linked( &f.path(), f.scope, initial",
    );
    let mut seen = Vec::new();
    let (writer, final_ledger) = AnchoredWriter::recover_genesis_paid_linked(
        &f.path(),
        f.scope,
        initial,
        &memory,
        &mut work(),
        WalFence::Local(&f.lock),
        |world, prior, frame| {
            assert_eq!(world, f.scope.wire);
            seen.push((frame.tick, prior));
            ledger(frame)
        },
    )
    .unwrap();
    assert_eq!(seen, [(1, initial), (2, first_ledger)]);
    assert_eq!(writer.last_tick(), 2);
    assert_eq!(final_ledger, second_ledger);
    assert_eq!(memory.used(), 0);
}

#[test]
fn linked_recovery_never_adopts_a_complete_frame_above_the_guard() {
    let f = Fixture::new();
    let mut writer = f.writer().unwrap();
    let first = frame(1);
    let second = frame(2);
    writer
        .commit(&first, ledger(&first).unwrap(), WalFence::Local(&f.lock))
        .unwrap();
    drop(writer);
    let segment = segment_path(&f.path(), 1);
    let mut file = fs::OpenOptions::new().append(true).open(&segment).unwrap();
    file.write_all(&second.encode().unwrap()).unwrap();
    file.sync_data().unwrap();
    drop(file);
    let before = fs::read(&segment).unwrap();
    let memory = MemoryBudget::new(1024, 512).unwrap();
    let mut visited = 0;
    let Err(error) = AnchoredWriter::recover_genesis_paid_linked(
        &f.path(),
        f.scope,
        [1; 32],
        &memory,
        &mut work(),
        WalFence::Local(&f.lock),
        |_, _, observed| {
            assert_eq!(observed, &first);
            visited += 1;
            ledger(observed)
        },
    ) else {
        panic!("only Runtime replay can adopt the pending complete frame");
    };
    assert_eq!(
        error.to_string(),
        "anchored WAL complete suffix requires Runtime replay"
    );
    assert_eq!(visited, 1);
    assert_eq!(fs::read(&segment).unwrap(), before);
    assert_eq!(memory.used(), 0);

    let writer = AnchoredWriter::recover_genesis_paid(
        &f.path(),
        f.scope,
        [1; 32],
        &memory,
        &mut work(),
        WalFence::Local(&f.lock),
        ledger,
    )
    .unwrap();
    assert_eq!(writer.last_tick(), 2);
    assert_ne!(fs::read(&segment).unwrap(), before);
}

fn ledger(frame: &WalFrame) -> io::Result<[u8; 32]> {
    Ok([frame.tick as u8; 32])
}
#[test]
fn complete_extra_frames_and_short_tail_are_adopted_only_after_all_validation() {
    for tail in [1, 31, 40] {
        let f = Fixture::new();
        let mut writer = f.writer().unwrap();
        writer
            .commit(&frame(1), [1; 32], WalFence::Local(&f.lock))
            .unwrap();
        drop(writer);
        let path = segment_path(&f.path(), 1);
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        for tick in 2..=3 {
            file.write_all(&frame(tick).encode().unwrap()).unwrap();
        }
        file.write_all(&frame(4).encode().unwrap()[..tail]).unwrap();
        file.sync_all().unwrap();
        let original = fs::read(&path).unwrap();
        assert_anchored_wal_recovery_err(
            f.recover(&mut work(), |value| {
                if value.tick == 3 {
                    Err(invalid())
                } else {
                    ledger(value)
                }
            }),
            "f.recover(&mut work(), |value| if value.tick == 3 { Err(invalid()) } els",
        );
        assert_eq!(fs::read(&path).unwrap(), original);
        let mut seen = Vec::new();
        let mut recovered = f
            .recover(&mut work(), |value| {
                seen.push(value.tick);
                ledger(value)
            })
            .unwrap();
        assert_eq!(seen, [1, 2, 3]);
        assert_eq!(recovered.last_tick(), 3);
        assert_eq!(
            fs::metadata(&path).unwrap().len(),
            PREFIX_LEN + 3 * frame(1).encode().unwrap().len() as u64
        );
        recovered
            .commit(&frame(4), [4; 32], WalFence::Local(&f.lock))
            .unwrap();
        drop(recovered);
        assert_eq!(f.recover(&mut work(), ledger).unwrap().last_tick(), 4);
    }
}
#[test]
fn acknowledged_body_loss_bad_header_and_continuous_work_never_repair() {
    for damage in 0..6 {
        let f = Fixture::new();
        let mut writer = f.writer().unwrap();
        for tick in 1..=2 {
            writer
                .commit(&frame(tick), [tick as u8; 32], WalFence::Local(&f.lock))
                .unwrap();
        }
        drop(writer);
        let path = segment_path(&f.path(), 1);
        let mut bytes = fs::read(&path).unwrap();
        let mut budget = work();
        match damage {
            0 => bytes.truncate(PREFIX_LEN as usize),
            1 => bytes.truncate(bytes.len() - 1),
            2 => bytes[PREFIX_LEN as usize + 4] ^= 1,
            3 => budget.frames = 1,
            4 => {
                budget.bytes =
                    PREFIX_LEN + INVENTORY_LEN as u64 + frame(1).encode().unwrap().len() as u64
            }
            _ => budget.metadata_ops = 1,
        }
        fs::write(&path, &bytes).unwrap();
        assert_anchored_wal_recovery_err(
            f.recover(&mut budget, ledger),
            &format!("damage {damage}"),
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
        if damage == 3 {
            assert_eq!(budget.frames, 0);
        }
    }
}
#[test]
fn unpublished_rotation_prefix_is_validated_before_namespace_cleanup() {
    for damage in 0..5 {
        let f = Fixture::new();
        let mut writer = f.writer().unwrap();
        writer
            .commit(&frame(1), [1; 32], WalFence::Local(&f.lock))
            .unwrap();
        let next = Header {
            scope: f.scope.digest,
            index: 2,
            previous: 1,
            previous_seal: writer.guard.seal(writer.header),
            base_tick: 1,
            base_epoch: 1,
            base_ledger: [1; 32],
        };
        drop(writer);
        let path = segment_path(&f.path(), 2);
        let mut bytes = next.encode().to_vec();
        bytes.extend_from_slice(&Guard::initial(next).encode(next));
        if damage == 1 {
            bytes[1] ^= 1;
        }
        if damage == 2 {
            bytes.extend_from_slice(&frame(2).encode().unwrap());
        }
        fs::write(&path, &bytes).unwrap();
        let tmp = f.path().join("INVENTORY.tmp");
        let mut inventory = Inventory {
            scope: f.scope.digest,
            active: 2,
            header_digest: next.digest(),
        }
        .encode();
        if damage == 3 {
            inventory[1] ^= 1;
        }
        fs::write(&tmp, inventory).unwrap();
        let result = f.recover(&mut work(), |value| {
            if damage == 4 {
                Err(invalid())
            } else {
                ledger(value)
            }
        });
        if damage == 0 {
            assert_eq!(result.unwrap().last_tick(), 1);
            assert!(!path.exists());
            assert!(!tmp.exists());
        } else {
            assert_anchored_wal_recovery_err(result, "result");
            assert_eq!(fs::read(&path).unwrap(), bytes);
            assert_eq!(fs::read(&tmp).unwrap(), inventory);
        }
    }
}

#[test]
fn whole_segment_inventory_loss_and_cross_segment_work_fail_closed() {
    for damage in 0..5 {
        let f = Fixture::new();
        let mut writer = f.writer().unwrap();
        for tick in 1..=8 {
            writer
                .commit(
                    &WalFrame {
                        epoch: 1,
                        tick,
                        payload: vec![tick as u8; command_wal::MAX_PAYLOAD],
                    },
                    [tick as u8; 32],
                    WalFence::Local(&f.lock),
                )
                .unwrap();
        }
        drop(writer);
        assert_eq!(read_inventory(&f.path(), f.scope).unwrap().active, 2);
        match damage {
            0 => fs::remove_file(segment_path(&f.path(), 1)).unwrap(),
            1 => fs::remove_file(segment_path(&f.path(), 2)).unwrap(),
            2 => fs::remove_file(f.path().join("INVENTORY")).unwrap(),
            3 => {
                let mut file = open_regular(&segment_path(&f.path(), 2), false).unwrap();
                file.seek(SeekFrom::Start(HEADER_LEN as u64)).unwrap();
                file.write_all(&[0; GUARD_LEN]).unwrap();
            }
            _ => (),
        }
        let names: Vec<_> = fs::read_dir(f.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        let original: Vec<_> = names
            .iter()
            .map(|n| fs::read(f.path().join(n)).unwrap())
            .collect();
        let mut budget = work();
        if damage == 4 {
            budget.frames = 7;
        }
        assert_anchored_wal_recovery_err(
            f.recover(&mut budget, ledger),
            "f.recover(&mut budget, ledger)",
        );
        for (name, bytes) in names.iter().zip(original) {
            assert_eq!(fs::read(f.path().join(name)).unwrap(), bytes);
        }
        if damage == 4 {
            assert_eq!(budget.frames, 0);
        }
    }
}

#[test]
fn recovery_flush_failure_never_returns_a_writer_even_for_an_intact_guard() {
    for suffix in [false, true] {
        let f = Fixture::new();
        let mut writer = f.writer().unwrap();
        writer
            .commit(&frame(1), [1; 32], WalFence::Local(&f.lock))
            .unwrap();
        drop(writer);
        if suffix {
            let mut file = fs::OpenOptions::new()
                .append(true)
                .open(segment_path(&f.path(), 1))
                .unwrap();
            file.write_all(&frame(2).encode().unwrap()).unwrap();
        }
        let mut calls = 0;
        assert_anchored_wal_recovery_err(
            AnchoredWriter::recover_with_sync(
                &f.path(),
                f.scope,
                [1; 32],
                &mut work(),
                WalFence::Local(&f.lock),
                ledger,
                |_| {
                    calls += 1;
                    Err(io::Error::other("uncertain recovery flush"))
                },
            ),
            "AnchoredWriter::recover_with_sync( &f.path(), f.scope, [1; 32], &mut wor",
        );
        assert_eq!(calls, 1);
        assert_eq!(
            f.recover(&mut work(), ledger).unwrap().last_tick(),
            if suffix { 2 } else { 1 }
        );
    }
}

#[test]
fn fenced_future_epoch_short_headers_and_unknown_names_preserve_evidence() {
    let mut accepted = Vec::new();
    for damage in 0..10 {
        let root = temporary_root();
        fs::create_dir(&root).unwrap();
        let scope = WalScope::new("world", "genesis").unwrap();
        let lease = super::super::sequencer::EpochFencedSequencer::acquire(
            &root.join("LEASE"),
            scope.wire,
            0,
            100,
        )
        .unwrap();
        let directory = root.join("wal");
        drop(
            AnchoredWriter::create_genesis(&directory, scope, [1; 32], WalFence::Fenced(&lease, 1))
                .unwrap(),
        );
        let path = segment_path(&directory, 1);
        match damage {
            0..=6 => {
                let bytes = WalFrame {
                    epoch: if damage < 3 { 2 } else { 0 },
                    ..frame(1)
                }
                .encode()
                .unwrap();
                fs::OpenOptions::new()
                    .append(true)
                    .open(&path)
                    .unwrap()
                    .write_all(&bytes[..[24, 31, 40, 132, 24, 31, 40][damage]])
                    .unwrap();
            }
            7 => fs::write(directory.join("unrecognized"), b"keep").unwrap(),
            8 => std::os::unix::fs::symlink(&path, segment_path(&directory, 2)).unwrap(),
            _ => {
                let mut file = open_regular(&path, false).unwrap();
                let (header, _) = read_prefix(&mut file, scope, 1).unwrap();
                let mut guard = Guard::initial(header);
                guard.epoch = 2;
                guard.tick = 1;
                guard.end = PREFIX_LEN + 32;
                file.seek(SeekFrom::Start(HEADER_LEN as u64)).unwrap();
                file.write_all(&guard.encode(header)).unwrap();
            }
        }
        let original = fs::read(&path).unwrap();
        let mut callbacks = 0;
        let result = AnchoredWriter::recover_genesis(
            &directory,
            scope,
            [1; 32],
            &mut work(),
            WalFence::Fenced(&lease, 1),
            |frame| {
                callbacks += 1;
                ledger(frame)
            },
        );
        if result.is_ok() || callbacks != 0 || fs::read(&path).unwrap() != original {
            accepted.push(damage);
        }
        drop(lease);
        fs::remove_dir_all(root).unwrap();
    }
    assert!(
        accepted.is_empty(),
        "accepted/changed fenced cases: {accepted:?}"
    );
}

#[test]
fn local_zero_epoch_remains_valid() {
    let f = Fixture::new();
    let value = WalFrame {
        epoch: 0,
        ..frame(1)
    };
    f.writer()
        .unwrap()
        .commit(&value, [1; 32], WalFence::Local(&f.lock))
        .unwrap();
    let mut seen = Vec::new();
    let recovered = f
        .recover(&mut work(), |value| {
            seen.push(value.epoch);
            ledger(value)
        })
        .unwrap();
    assert_eq!(seen, [0]);
    assert_eq!(recovered.last_tick(), 1);
}

#[test]
fn paid_anchored_recovery_precharges_originals_and_the_whole_zero_suffix() {
    use oasis7_proto::memory_budget::MemoryClass;

    for tail in [24u64, 8192 * 2 + 23] {
        let f = Fixture::new();
        let mut writer = f.writer().unwrap();
        let first = frame(1);
        writer
            .commit(&first, [1; 32], WalFence::Local(&f.lock))
            .unwrap();
        drop(writer);
        let segment = segment_path(&f.path(), 1);
        let acknowledged = fs::read(&segment).unwrap();
        let file = fs::OpenOptions::new().write(true).open(&segment).unwrap();
        file.set_len(acknowledged.len() as u64 + tail).unwrap();
        file.sync_all().unwrap();
        drop(file);
        let padded = fs::read(&segment).unwrap();
        let ordinary = 512;
        let short_memory = MemoryBudget::new(ordinary + first.payload.len() - 1, 99).unwrap();
        let _occupied = short_memory
            .reserve(ordinary, MemoryClass::Ordinary)
            .unwrap();
        let result = AnchoredWriter::recover_genesis_paid(
            &f.path(),
            f.scope,
            [1; 32],
            &short_memory,
            &mut work(),
            WalFence::Local(&f.lock),
            |_| panic!("unfunded original must not reach replay"),
        );
        assert_anchored_wal_recovery_err(result, "result");
        assert_eq!(short_memory.used(), ordinary);
        assert_eq!(fs::read(&segment).unwrap(), padded);

        let memory = MemoryBudget::new(ordinary + first.payload.len(), 100).unwrap();
        let _occupied = memory.reserve(ordinary, MemoryClass::Ordinary).unwrap();
        let mut short_work = work();
        short_work.bytes = INVENTORY_LEN as u64 + padded.len() as u64 - 1;
        assert_anchored_wal_recovery_err(
            AnchoredWriter::recover_genesis_paid(
                &f.path(),
                f.scope,
                [1; 32],
                &memory,
                &mut short_work,
                WalFence::Local(&f.lock),
                ledger,
            ),
            "AnchoredWriter::recover_genesis_paid( &f.path(), f.scope, [1; 32], &memo",
        );
        assert_eq!(fs::read(&segment).unwrap(), padded);
        let mut seen = 0;
        let writer = AnchoredWriter::recover_genesis_paid(
            &f.path(),
            f.scope,
            [1; 32],
            &memory,
            &mut work(),
            WalFence::Local(&f.lock),
            |original| {
                assert_eq!(memory.used(), ordinary + first.payload.len());
                assert_eq!(original, &first);
                seen += 1;
                ledger(original)
            },
        )
        .unwrap();
        assert_eq!(writer.last_tick(), 1);
        assert_eq!(seen, 1);
        assert_eq!(memory.used(), ordinary);
        assert_eq!(fs::read(&segment).unwrap(), acknowledged);
    }
}

#[test]
fn paid_anchored_recovery_never_repairs_acknowledged_zeros_or_a_complete_bad_frame() {
    for damage in 0..3 {
        let f = Fixture::new();
        let mut writer = f.writer().unwrap();
        writer
            .commit(&frame(1), [1; 32], WalFence::Local(&f.lock))
            .unwrap();
        let segment = segment_path(&f.path(), 1);
        let first_end = fs::metadata(&segment).unwrap().len() as usize;
        if damage == 0 {
            writer
                .commit(&frame(2), [2; 32], WalFence::Local(&f.lock))
                .unwrap();
        }
        drop(writer);
        let mut original = fs::read(&segment).unwrap();
        match damage {
            0 => original[first_end..].fill(0),
            1 => {
                original.resize(first_end + 8192, 0);
                *original.last_mut().unwrap() = 1;
            }
            _ => {
                let mut complete = frame(2).encode().unwrap();
                *complete.last_mut().unwrap() ^= 1;
                original.extend(complete);
            }
        }
        fs::write(&segment, &original).unwrap();
        let memory = MemoryBudget::new(1024, 512).unwrap();
        let error = AnchoredWriter::recover_genesis_paid(
            &f.path(),
            f.scope,
            [1; 32],
            &memory,
            &mut work(),
            WalFence::Local(&f.lock),
            ledger,
        )
        .err()
        .expect("the original must remain available for explicit recovery");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(fs::read(&segment).unwrap(), original);
        assert_eq!(memory.used(), 0);
    }
}

#[allow(dead_code)]
fn assert_anchored_wal_recovery_err<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected anchored WAL recovery rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}
