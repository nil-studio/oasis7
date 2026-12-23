use super::*;
use std::cell::Cell;

pub(super) fn check_retirement_preflight<C: FnMut() -> bool>(
    root: &Path,
    store: &LocalCasStore,
    writer: &mut AnchoredWriter,
    inventory: &ArchiveInventoryV2,
    scope: WalScope,
    lock: &LocalFlockSequencer,
    ctx: &mut ControlPageContext<'_, C>,
) {
    let work_budget = || AnchorRecoveryWork {
        metadata_ops: 1024,
        ..budget()
    };
    writer
        .publish_archive_with_checkpoint_heads(
            *inventory,
            &mut work_budget(),
            WalFence::Local(lock),
        )
        .unwrap();
    let names = ["ARCHIVE_HEAD", "LATEST_CHECKPOINT", "wal/INVENTORY"];
    let selected = names.map(|name| fs::read(root.join(name)).unwrap());
    let original_path = root.join("wal/wal_00000000000000000001.seg");
    let original = fs::read(&original_path).unwrap();
    check_late_cancellation(
        store,
        writer,
        inventory,
        scope,
        lock,
        ctx.memory_budget(),
        original.len() as u64,
    );
    assert_eq!(fs::read(&original_path).unwrap(), original);
    assert_eq!(
        names.map(|name| fs::read(root.join(name)).unwrap()),
        selected
    );
    let mut check =
        |index, pin_scope, wal_scope, physical: &mut u64, work: &mut AnchorRecoveryWork| {
            verify_retired_archive_original(
                store,
                RetiredOriginalSelection {
                    pin_scope,
                    wal_scope,
                    maximum_segments: 3,
                    index,
                },
                LiveArchiveBoundary {
                    writer: &mut *writer,
                    inventory,
                    fence: WalFence::Local(lock),
                },
                physical,
                work,
                ctx,
            )
        };

    let mut physical = 1 << 20;
    for index in [1, 3] {
        let mut work = work_budget();
        let before = physical;
        check(index, "archive", scope, &mut physical, &mut work).unwrap();
        assert!(physical < before);
        assert!(work_budget().bytes - work.bytes >= original.len() as u64);
    }
    assert_eq!(fs::read(&original_path).unwrap(), original);

    let before = physical;
    assert_retired_archive_err(
        &check(4, "archive", scope, &mut physical, &mut work_budget()),
        "check(4, \"archive\", scope, &mut physical, &mut work_budget())",
    );
    assert_eq!(physical, before);
    let foreign_scope = WalScope::new("archive-world", "foreign-genesis").unwrap();
    assert_eq!(
        check(
            1,
            "archive",
            foreign_scope,
            &mut physical,
            &mut work_budget()
        )
        .unwrap_err(),
        WorldError::Io("retired original WAL scope".into())
    );
    assert_eq!(physical, before, "foreign WAL scope must not open CAS");
    assert_retired_archive_err(
        &check(
            1,
            "absent-pin-scope",
            scope,
            &mut physical,
            &mut work_budget(),
        ),
        "check( 1, \"absent-pin-scope\", scope, &mut physical, &mut work_budget() )",
    );
    assert_retired_archive_err(
        &check(1, "archive", scope, &mut 0, &mut work_budget()),
        "check(1, \"archive\", scope, &mut 0, &mut work_budget())",
    );
    let mut no_wal_work = work_budget();
    no_wal_work.bytes = 0;
    assert_retired_archive_err(
        &check(1, "archive", scope, &mut physical, &mut no_wal_work),
        "check(1, \"archive\", scope, &mut physical, &mut no_wal_work)",
    );

    let latest = root.join("LATEST_CHECKPOINT");
    fs::write(&latest, b"incomplete checkpoint").unwrap();
    let before = physical;
    assert_retired_archive_err(
        &check(1, "archive", scope, &mut physical, &mut work_budget()),
        "check(1, \"archive\", scope, &mut physical, &mut work_budget())",
    );
    assert_eq!(physical, before);
    fs::write(&latest, &selected[1]).unwrap();

    let mut different = original.clone();
    *different.last_mut().unwrap() ^= 1;
    fs::write(&original_path, &different).unwrap();
    let mismatch = check(1, "archive", scope, &mut physical, &mut work_budget()).unwrap_err();
    assert_eq!(
        mismatch,
        WorldError::Io("retired original WAL digest".into())
    );
    assert_eq!(fs::read(&original_path).unwrap(), different);

    let staged = root.join("fixture-retired-original");
    fs::rename(&original_path, &staged).unwrap();
    let absent = check(1, "archive", scope, &mut physical, &mut work_budget()).unwrap_err();
    assert_eq!(absent, WorldError::Io("retired original WAL absent".into()));
    assert!(!original_path.exists());
    assert_eq!(
        names.map(|name| fs::read(root.join(name)).unwrap()),
        selected
    );
}

fn check_late_cancellation(
    store: &LocalCasStore,
    writer: &mut AnchoredWriter,
    inventory: &ArchiveInventoryV2,
    scope: WalScope,
    lock: &LocalFlockSequencer,
    memory: &MemoryBudget,
    length: u64,
) {
    let mut run = |stop| {
        let mut quota = ValueIoBudget {
            nodes_remaining: 0,
            read_bytes_remaining: 0,
            write_bytes_remaining: 0,
        };
        let polls = Cell::new(0);
        let mut ctx = ControlPageContext::new(
            memory,
            &mut quota,
            CanonicalCborWorkV1 {
                visits_remaining: 1 << 16,
                bytes_remaining: 1 << 24,
                max_depth: 48,
                max_map_keys: 64,
                max_key_bytes: 512,
            },
            32,
            || {
                polls.set(polls.get() + 1);
                polls.get() == stop
            },
        )
        .unwrap();
        polls.set(0);
        let mut physical = 1 << 20;
        let mut work = AnchorRecoveryWork {
            metadata_ops: 1024,
            ..budget()
        };
        let result = verify_retired_archive_original(
            store,
            RetiredOriginalSelection {
                pin_scope: "archive",
                wal_scope: scope,
                maximum_segments: 3,
                index: 1,
            },
            LiveArchiveBoundary {
                writer: &mut *writer,
                inventory,
                fence: WalFence::Local(lock),
            },
            &mut physical,
            &mut work,
            &mut ctx,
        );
        (result, polls.get(), physical, work.bytes)
    };
    // One work charge polls three times. Before the guarded reader returns:
    // two preflight charges, two manifest charges, and init/chunk/EOF charges
    // for each of the two extents. Force cancellation at the first final poll.
    let through_read = 3 * (4 + 2 * (2 + length.div_ceil(4096)));
    let (result, completed_polls, complete_cas, complete_wal) = run(u64::MAX);
    result.unwrap();
    assert_eq!(completed_polls, through_read + 3);
    let (result, stopped_polls, stopped_cas, stopped_wal) = run(through_read + 1);
    assert!(matches!(result, Err(WorldError::Io(reason)) if reason.contains("Cancelled")));
    assert_eq!(stopped_polls, through_read + 1);
    assert_eq!((stopped_cas, stopped_wal), (complete_cas, complete_wal));
}

fn assert_retired_archive_err<T, E: std::fmt::Debug>(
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
