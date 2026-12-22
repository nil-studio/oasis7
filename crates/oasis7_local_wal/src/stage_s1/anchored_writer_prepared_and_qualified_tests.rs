#![allow(unused_imports, dead_code)]
use super::*;

#[test]
fn prepared_original_appends_the_legacy_bytes_and_replays_the_durable_guard() {
    use oasis7_proto::memory_budget::MemoryBudget;
    let fixture = Fixture::new();
    let mut writer = fixture.writer().unwrap();
    let original = frame(1);
    let expected = original.encode().unwrap();
    let memory = MemoryBudget::new(expected.len(), 0).unwrap();
    let mut remaining = (5u64, 492u64);
    let prepared = PreparedWalFrame::prepare_with_work(
        original.tick,
        original.epoch,
        &original.payload,
        &memory,
        |visits, bytes| {
            remaining.0 = remaining.0.checked_sub(visits).unwrap();
            remaining.1 = remaining.1.checked_sub(bytes).unwrap();
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(remaining, (0, 0));
    assert_eq!(prepared.encoded(), expected);
    assert_eq!(memory.used(), expected.len());

    let mut syncs = 0;
    writer
        .commit_frame_with_io(
            AppendFrame::Prepared(&prepared),
            [2; 32],
            WalFence::Local(&fixture.lock),
            |file| {
                assert_eq!(memory.used(), expected.len());
                syncs += 1;
                file.sync_data()
            },
            &mut |_| Ok(()),
        )
        .unwrap();
    assert_eq!(syncs, 1);
    drop(prepared);
    assert_eq!(memory.used(), 0);
    let path = segment_path(&fixture.path(), 1);
    let raw = fs::read(path).unwrap();
    assert_eq!(&raw[PREFIX_LEN as usize..], expected);
    assert_eq!(writer.guard.frame_digest, hash(&[], &expected));

    let mut replayed = 0;
    writer
        .scan_committed(
            &memory,
            &mut AnchorRecoveryWork {
                frames: 1,
                metadata_ops: 256,
                bytes: 1 << 20,
            },
            WalFence::Local(&fixture.lock),
            |actual| {
                assert_eq!(actual, &original);
                assert_eq!(memory.used(), original.payload.len());
                replayed += 1;
                Ok([2; 32])
            },
        )
        .unwrap();
    assert_eq!(replayed, 1);
    assert_eq!(memory.used(), 0);
}

#[test]
fn denied_preparation_and_stale_prepared_frame_leave_the_anchored_file_unchanged() {
    use oasis7_proto::memory_budget::MemoryBudget;
    let fixture = Fixture::new();
    let mut writer = fixture.writer().unwrap();
    let path = segment_path(&fixture.path(), 1);
    let before = fs::read(&path).unwrap();
    let original = frame(1);
    let length = original.encode().unwrap().len();
    let memory = MemoryBudget::new(length, 0).unwrap();
    let short = MemoryBudget::new(length - 1, 0).unwrap();

    assert_err_contains(
        PreparedWalFrame::prepare_with_work(1, 1, &original.payload, &short, |_, _| Ok(())),
        "MemoryLimitExceeded",
    );
    assert_eq!(short.used(), 0);
    assert_err_contains(
        PreparedWalFrame::prepare_with_work(1, 1, &original.payload, &memory, |_, bytes| {
            if bytes > 491 {
                return Err(io::Error::other("work exhausted"));
            }
            Ok(())
        }),
        "work exhausted",
    );
    assert_eq!(memory.used(), 0);
    let canceled =
        PreparedWalFrame::prepare_with_work(1, 1, &original.payload, &memory, |visits, _| {
            if visits == 0 {
                assert_eq!(memory.used(), length);
                return Err(io::Error::new(io::ErrorKind::Interrupted, "canceled"));
            }
            Ok(())
        });
    assert_eq!(canceled.err().unwrap().kind(), io::ErrorKind::Interrupted);
    assert_eq!(memory.used(), 0);

    let stale =
        PreparedWalFrame::prepare_with_work(0, 1, &original.payload, &memory, |_, _| Ok(()))
            .unwrap();
    assert_err_contains(
        writer.commit_prepared(stale, [2; 32], WalFence::Local(&fixture.lock)),
        "invalid anchored WAL",
    );
    assert_eq!(memory.used(), 0);
    assert_eq!(writer.last_tick(), 0);
    assert!(!writer.is_poisoned());
    assert_eq!(before, fs::read(&path).unwrap());

    let next = PreparedWalFrame::prepare_with_work(1, 1, &original.payload, &memory, |_, _| Ok(()))
        .unwrap();
    writer
        .commit_prepared(next, [2; 32], WalFence::Local(&fixture.lock))
        .unwrap();
    assert_eq!(writer.last_tick(), 1);
    assert_eq!(memory.used(), 0);
}

#[test]
fn intent_endpoint_prepays_the_actual_local_and_fenced_binding_reads() {
    let local = Fixture::new();
    let mut local_writer = local.writer().unwrap();
    let local_record = fs::metadata(local.root.join("BINDING")).unwrap().len();
    let local_required = local_record + INVENTORY_LEN as u64 + PREFIX_LEN;
    let mut seen = None;
    assert_err_contains(
        local_writer.qualify_intent_endpoint(WalFence::Local(&local.lock), |visits, bytes| {
            seen = Some((visits, bytes));
            if bytes > local_required - 1 {
                return Err(io::Error::other("short endpoint work"));
            }
            Ok(())
        }),
        "short endpoint work",
    );
    assert_eq!(seen, Some((64, local_required)));
    assert_eq!(
        local_writer
            .qualify_intent_endpoint(WalFence::Local(&local.lock), |_, bytes| {
                assert_eq!(bytes, local_required);
                Ok(())
            })
            .unwrap(),
        (local.scope.wire, 0)
    );

    let original = frame(1);
    let ledger = *blake3::hash(&original.payload).as_bytes();
    local_writer
        .commit(&original, ledger, WalFence::Local(&local.lock))
        .unwrap();
    let qualified = local_writer
        .qualify_intent_tip(WalFence::Local(&local.lock), |visits, bytes| {
            assert_eq!(
                (visits, bytes),
                (65, local_required + size_of::<QualifiedIntentTip>() as u64)
            );
            Ok(())
        })
        .unwrap();
    assert_eq!(qualified.world(), local.scope.wire);
    assert_eq!(qualified.tick(), original.tick);
    assert_eq!(qualified.committed_epoch(), original.epoch);
    assert_eq!(qualified.ledger(), ledger);
    assert_eq!(qualified.fence_epoch(), None);

    let binding = local.root.join("BINDING");
    let previous = fs::read(&binding).unwrap();
    fs::write(&binding, &previous[..previous.len() - 1]).unwrap();
    let short = local_writer
        .qualify_intent_tip(WalFence::Local(&local.lock), |_, bytes| {
            assert_eq!(
                bytes,
                local_required + size_of::<QualifiedIntentTip>() as u64
            );
            Err(io::Error::other("short tip work"))
        })
        .unwrap_err();
    assert_eq!(short.to_string(), "short tip work");
    assert!(!local_writer.is_poisoned());
    fs::write(binding, previous).unwrap();

    let root = temporary_root();
    fs::create_dir_all(&root).unwrap();
    let leaf = "epoch-lease-".to_owned() + &"x".repeat(220);
    let lease = EpochFencedSequencer::acquire(&root.join(leaf), local.scope.wire, 1, 100).unwrap();
    let mut fenced = AnchoredWriter::create_genesis(
        &root.join("wal"),
        local.scope,
        [1; 32],
        WalFence::Fenced(&lease, 2),
    )
    .unwrap();
    let record = fs::metadata(root.join("BINDING")).unwrap().len();
    let required = 2 * record + 32 + INVENTORY_LEN as u64 + PREFIX_LEN;
    let mut seen = None;
    assert_err_contains(
        fenced.qualify_intent_endpoint(WalFence::Fenced(&lease, 3), |visits, bytes| {
            seen = Some((visits, bytes));
            if bytes > required - 1 {
                return Err(io::Error::other("short endpoint work"));
            }
            Ok(())
        }),
        "short endpoint work",
    );
    assert_eq!(seen, Some((96, required)));
    assert_eq!(
        fenced
            .qualify_intent_endpoint(WalFence::Fenced(&lease, 3), |_, bytes| {
                assert_eq!(bytes, required);
                Ok(())
            })
            .unwrap(),
        (local.scope.wire, 0)
    );
    let qualified = fenced
        .qualify_intent_tip(WalFence::Fenced(&lease, 3), |visits, bytes| {
            assert_eq!(
                (visits, bytes),
                (97, required + size_of::<QualifiedIntentTip>() as u64)
            );
            Ok(())
        })
        .unwrap();
    assert_eq!(qualified.tick(), 0);
    assert_eq!(qualified.ledger(), [1; 32]);
    assert_eq!(qualified.committed_epoch(), 0);
    assert_eq!(qualified.fence_epoch(), Some(1));
    drop(fenced);
    drop(lease);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn qualified_append_rechecks_the_original_writer_before_changing_durable_bytes() {
    let fixture = Fixture::new();
    let mut writer = fixture.writer().unwrap();
    let frame = frame(1);
    let memory = MemoryBudget::new(1024, 0).unwrap();
    let path = segment_path(&fixture.path(), 1);
    let original = fs::read(&path).unwrap();
    let record = fs::metadata(fixture.root.join("BINDING")).unwrap().len();
    let required = record + 4 * (INVENTORY_LEN as u64 + PREFIX_LEN) + 736;
    let prepare = || {
        PreparedWalFrame::prepare_with_work(
            frame.tick,
            frame.epoch,
            &frame.payload,
            &memory,
            |_, _| Ok(()),
        )
        .unwrap()
    };

    let binding = fixture.root.join("BINDING");
    let before = fs::read(&binding).unwrap();
    let admission = writer
        .qualify_intent_append(WalFence::Local(&fixture.lock), |_, _| Ok(()))
        .unwrap();
    assert_eq!(admission.tip().ledger(), [1; 32]);
    assert_eq!(admission.tip().tick(), 0);
    fs::write(&binding, &before[..before.len() - 1]).unwrap();
    let short = admission
        .commit_prepared(
            prepare(),
            [2; 32],
            WalFence::Local(&fixture.lock),
            |visits, bytes| {
                assert_eq!((visits, bytes), (72, required));
                Err(io::Error::other("short final work"))
            },
        )
        .unwrap_err();
    assert_eq!(short.to_string(), "short final work");
    assert_eq!(memory.used(), 0);
    assert!(!writer.is_poisoned());
    assert_eq!(fs::read(&path).unwrap(), original);
    fs::write(&binding, before).unwrap();

    let foreign = Fixture::new();
    let _foreign_writer = foreign.writer().unwrap();
    assert_err_contains(
        writer
            .qualify_intent_append(WalFence::Local(&fixture.lock), |_, _| Ok(()))
            .unwrap()
            .commit_prepared(
                prepare(),
                [2; 32],
                WalFence::Local(&foreign.lock),
                |_, _| Ok(()),
            ),
        "WAL fence directory mismatch",
    );
    assert_eq!(memory.used(), 0);
    assert_eq!(writer.last_tick(), 0);
    assert!(!writer.is_poisoned());
    assert_eq!(fs::read(&path).unwrap(), original);

    writer
        .qualify_intent_append(WalFence::Local(&fixture.lock), |_, _| Ok(()))
        .unwrap()
        .commit_prepared(
            prepare(),
            [2; 32],
            WalFence::Local(&fixture.lock),
            |visits, bytes| {
                assert_eq!((visits, bytes), (72, required));
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(memory.used(), 0);
    assert_eq!(writer.last_tick(), 1);
    let physical = fs::read(&path).unwrap();
    assert_eq!(&physical[PREFIX_LEN as usize..], &frame.encode().unwrap());
    assert_eq!(writer.guard.ledger, [2; 32]);
}

#[test]
fn qualified_append_refuses_a_new_physical_lease_generation() {
    let root = temporary_root();
    fs::create_dir_all(&root).unwrap();
    let scope = WalScope::new("world", "genesis").unwrap();
    let lease_path = root.join("lease");
    let original = EpochFencedSequencer::acquire(&lease_path, scope.wire, 1, 100).unwrap();
    let directory = root.join("wal");
    let mut writer =
        AnchoredWriter::create_genesis(&directory, scope, [1; 32], WalFence::Fenced(&original, 2))
            .unwrap();
    let path = segment_path(&directory, 1);
    let before = fs::read(&path).unwrap();
    let memory = MemoryBudget::new(1024, 0).unwrap();
    let payload = frame(1).payload;
    let prepare =
        || PreparedWalFrame::prepare_with_work(1, 2, &payload, &memory, |_, _| Ok(())).unwrap();
    let admitted = writer
        .qualify_intent_append(WalFence::Fenced(&original, 3), |_, _| Ok(()))
        .unwrap();
    assert_eq!(admitted.tip().fence_epoch(), Some(1));
    let successor = EpochFencedSequencer::acquire(&lease_path, scope.wire, 101, 200).unwrap();
    let stale = admitted
        .commit_prepared(
            prepare(),
            [2; 32],
            WalFence::Fenced(&successor, 102),
            |_, _| Ok(()),
        )
        .unwrap_err();
    assert_eq!(stale.to_string(), "StaleEpochRejected");
    assert_eq!(memory.used(), 0);
    assert_eq!(writer.last_tick(), 0);
    assert!(!writer.is_poisoned());
    assert_eq!(fs::read(&path).unwrap(), before);

    let admitted = writer
        .qualify_intent_append(WalFence::Fenced(&successor, 103), |_, _| Ok(()))
        .unwrap();
    assert_eq!(admitted.tip().fence_epoch(), Some(2));
    admitted
        .commit_prepared(
            prepare(),
            [2; 32],
            WalFence::Fenced(&successor, 104),
            |_, _| Ok(()),
        )
        .unwrap();
    assert_eq!(memory.used(), 0);
    assert_eq!(writer.last_tick(), 1);
    assert_eq!(writer.guard.epoch, 2);
    drop(writer);
    drop(successor);
    drop(original);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn qualified_append_prepays_the_actual_segment_rotation() {
    let fixture = Fixture::new();
    let mut writer = fixture.writer().unwrap();
    let mut large = WalFrame {
        epoch: 1,
        tick: 1,
        payload: vec![9; command_wal::MAX_PAYLOAD],
    };
    for tick in 1..=7 {
        large.tick = tick;
        writer
            .commit(&large, [tick as u8; 32], WalFence::Local(&fixture.lock))
            .unwrap();
    }
    large.tick = 8;
    let remaining = (command_wal::SEGMENT_BYTES - writer.guard.end) as usize;
    large
        .payload
        .truncate(remaining - command_wal::HEADER_BYTES);
    writer
        .commit(&large, [8; 32], WalFence::Local(&fixture.lock))
        .unwrap();
    drop(large);
    assert_eq!(writer.guard.end, command_wal::SEGMENT_BYTES);
    let sealed = writer.guard;
    let inventory_path = fixture.path().join("INVENTORY");
    let original_inventory = fs::read(&inventory_path).unwrap();
    let next_path = segment_path(&fixture.path(), 2);
    let small = frame(9);
    let memory = MemoryBudget::new(1024, 0).unwrap();
    let prepare = || {
        PreparedWalFrame::prepare_with_work(9, 1, &small.payload, &memory, |_, _| Ok(())).unwrap()
    };
    let binding = fs::metadata(fixture.root.join("BINDING")).unwrap().len();
    let required = binding + 16 * (INVENTORY_LEN as u64 + PREFIX_LEN) + 736;
    let short = writer
        .qualify_intent_append(WalFence::Local(&fixture.lock), |_, _| Ok(()))
        .unwrap()
        .commit_prepared(
            prepare(),
            [9; 32],
            WalFence::Local(&fixture.lock),
            |visits, bytes| {
                assert_eq!((visits, bytes), (104, required));
                assert!(bytes > required - 1);
                Err(io::Error::other("short rotation work"))
            },
        )
        .unwrap_err();
    assert_eq!(short.to_string(), "short rotation work");
    assert_eq!(writer.guard, sealed);
    assert_eq!(memory.used(), 0);
    assert!(!writer.is_poisoned());
    assert!(!next_path.exists());
    assert_eq!(fs::read(&inventory_path).unwrap(), original_inventory);

    writer
        .qualify_intent_append(WalFence::Local(&fixture.lock), |_, _| Ok(()))
        .unwrap()
        .commit_prepared(
            prepare(),
            [9; 32],
            WalFence::Local(&fixture.lock),
            |visits, bytes| {
                assert_eq!((visits, bytes), (104, required));
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(
        read_inventory(&fixture.path(), fixture.scope)
            .unwrap()
            .active,
        2
    );
    assert_eq!(writer.header.previous, 1);
    assert_eq!(writer.header.base_tick, 8);
    assert_eq!(writer.header.base_ledger, [8; 32]);
    assert_eq!(writer.guard.ledger, [9; 32]);
    assert_eq!(writer.last_tick(), 9);
    assert_eq!(memory.used(), 0);
    assert_eq!(
        &fs::read(next_path).unwrap()[PREFIX_LEN as usize..],
        &small.encode().unwrap()
    );
}
