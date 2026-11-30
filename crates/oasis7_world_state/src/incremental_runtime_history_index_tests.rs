use super::*;
use crate::incremental_semantic_key::SemanticKeyBudget;
#[path = "../tests/support/crisis_current_pages.rs"]
mod pages;
use oasis7_formal_protocol::incremental_value::ValueReadContext;
use pages::{Pages, Writer, io};
fn work() -> RuntimeHistoryIndexWorkV1 {
    RuntimeHistoryIndexWorkV1 {
        cells_remaining: 100000,
        max_pending_node_bytes: 1 << 20,
    }
}
fn row(n: u64) -> RuntimeHistoryIndexRowV1 {
    RuntimeHistoryIndexRowV1 {
        location: FactLocationV1 {
            height: n / 8,
            ordinal: n % 8,
            original: *blake3::hash(&n.to_be_bytes()).as_bytes(),
        },
        encoded_bytes: 128 + n,
    }
}
fn install(pages: &Pages, memory: &MemoryBudget, count: u64) -> RuntimeHistoryWindowV1 {
    install_lane(pages, memory, RuntimeHistoryLaneV1::Journal, count)
}
fn install_lane(
    pages: &Pages,
    memory: &MemoryBudget,
    lane: RuntimeHistoryLaneV1,
    count: u64,
) -> RuntimeHistoryWindowV1 {
    let root = prepare_runtime_history_index_v1(
        lane,
        count,
        (0..count).map(|n| Ok(row(n))),
        &mut MemberRecordWriteContext {
            sink: &mut Writer(pages),
            memory,
            io: &mut io(),
            key_work: &mut SemanticKeyBudget {
                bytes_remaining: 1 << 20,
            },
            limits: MemberRecordLimitsV1 {
                semantic_bytes: 4096,
                payload_bytes: 8192,
                record_bytes: 8192,
            },
            cancelled: || false,
        },
        &mut work(),
    )
    .unwrap();
    RuntimeHistoryWindowV1 {
        root,
        total: count,
        start: 0,
        count,
    }
}
fn context<'a>(
    pages: &'a Pages,
    memory: &'a MemoryBudget,
    window: &'a RuntimeHistoryWindowV1,
    quota: &'a mut oasis7_formal_protocol::incremental_value::ValueIoBudget,
    keys: &'a mut SemanticKeyBudget,
) -> WorldFieldReadContextV1<
    'a,
    Pages,
    Pages,
    impl FnMut() -> Option<ValueTreeError>,
    impl FnMut() -> bool,
> {
    WorldFieldReadContextV1 {
        root: &window.root,
        state: pages,
        values: ValueReadContext {
            source: pages,
            memory,
            class: MemoryClass::Ordinary,
            io: quota,
        },
        key_work: keys,
        semantic_bytes: 4096,
        record_bytes: 8192,
        take_state_error: || None,
        cancelled: || false,
    }
}
#[test]
fn runtime_history_index_real_genesis_and_windows_preserve_immutable_original_rows() {
    let memory = MemoryBudget::new(128 << 20, 8 << 20).unwrap();
    let pages = Pages::with_limit(&memory, 32768);
    let before = install(&pages, &memory, 32);
    let mut quota = io();
    let mut keys = SemanticKeyBudget {
        bytes_remaining: 1 << 20,
    };
    let mut read = context(&pages, &memory, &before, &mut quota, &mut keys);
    let parent = qualify_runtime_history_index_v1(
        RuntimeHistoryLaneV1::Journal,
        &before,
        &mut read,
        &mut work(),
    )
    .unwrap();
    let evicted = select_runtime_history_window_v1(&parent, 16, 16, &memory, || false).unwrap();
    assert_eq!(evicted.window().root, before.root);
    assert_eq!(evicted.window().start, 16);
    assert_eq!(evicted.window().count, 16);
    let truncated = select_runtime_history_window_v1(&parent, 0, 16, &memory, || false).unwrap();
    assert_eq!(truncated.window().root, before.root);
    assert_eq!(truncated.window().end().unwrap(), 16);
    assert_eq!(parent.lineage(), None);
    for ordinal in 0..32 {
        assert_eq!(
            read_runtime_history_index_point_v1(
                RuntimeHistoryLaneV1::Journal,
                &before,
                ordinal,
                &mut read,
                &mut work()
            )
            .unwrap(),
            row(ordinal)
        );
    }
    assert!(select_runtime_history_window_v1(&evicted, 0, 1, &memory, || false).is_err());
    assert!(select_runtime_history_window_v1(&parent, u64::MAX, 2, &memory, || false).is_err());

    // Corrupt the actual physical root after a successful qualification.
    // The cached structural owner never substitutes for actual point IO.
    pages.remove(
        blake3::Hash::from_hex(&before.root.node_root)
            .unwrap()
            .as_bytes(),
    );
    assert!(
        read_runtime_history_index_point_v1(
            RuntimeHistoryLaneV1::Journal,
            &before,
            31,
            &mut read,
            &mut work()
        )
        .is_err()
    );
}
#[test]
fn runtime_history_index_finite_work_and_cross_lane_keys_fail_closed() {
    let memory = MemoryBudget::new(64 << 20, 8 << 20).unwrap();
    let pages = Pages::with_limit(&memory, 32768);
    let window = install(&pages, &memory, 2);
    let mut quota = io();
    let mut keys = SemanticKeyBudget {
        bytes_remaining: 1 << 20,
    };
    let mut read = context(&pages, &memory, &window, &mut quota, &mut keys);
    assert!(
        qualify_runtime_history_index_v1(
            RuntimeHistoryLaneV1::Tick,
            &window,
            &mut read,
            &mut work()
        )
        .is_err()
    );
    let mut limited = work();
    limited.cells_remaining = 1;
    assert!(
        qualify_runtime_history_index_v1(
            RuntimeHistoryLaneV1::Journal,
            &window,
            &mut read,
            &mut limited
        )
        .is_err()
    );
    assert!(
        read_runtime_history_index_point_v1(
            RuntimeHistoryLaneV1::Journal,
            &window,
            2,
            &mut read,
            &mut work()
        )
        .is_err()
    );
    let q = qualify_runtime_history_index_v1(
        RuntimeHistoryLaneV1::Journal,
        &window,
        &mut read,
        &mut work(),
    )
    .unwrap();
    assert!(select_runtime_history_window_v1(&q, 0, 2, &memory, || true).is_err());
    assert!(readmit_runtime_history_index_ordinary_v1(&q, &window, &memory, || false).is_err());
}
#[test]
fn runtime_history_capsule_optional_zero_and_window_bounds_preserve_exact_framing() {
    let memory = MemoryBudget::new(64 << 20, 8 << 20).unwrap();
    let pages = Pages::with_limit(&memory, 32768);
    let lanes = RuntimeHistoryLaneV1::ALL.map(|lane| install_lane(&pages, &memory, lane, 2));
    for lane in RuntimeHistoryLaneV1::ALL {
        let window = &lanes[lane.index()];
        let mut quota = io();
        let mut keys = SemanticKeyBudget {
            bytes_remaining: 1 << 20,
        };
        let mut read = context(&pages, &memory, window, &mut quota, &mut keys);
        let qualified =
            qualify_runtime_history_index_v1(lane, window, &mut read, &mut work()).unwrap();
        assert_eq!(qualified.lane(), lane);
        assert_eq!(
            read_runtime_history_index_point_v1(lane, window, 1, &mut read, &mut work()).unwrap(),
            row(1)
        );
    }
    let manifest = RuntimeHistoryManifestV1 {
        roots: [7; 32],
        previous_view: Some([0; 32]),
        lanes,
        max_snapshots: 2,
        archived_tick_count: 0,
    };
    let bytes = manifest.canonical_bytes().unwrap();
    assert_eq!(
        RuntimeHistoryManifestV1::from_canonical_bytes(&bytes).unwrap(),
        manifest
    );
    let mut absent = manifest.clone();
    absent.previous_view = None;
    assert_ne!(absent.canonical_bytes().unwrap(), bytes);
    let mut forged = absent.canonical_bytes().unwrap();
    forged[RUNTIME_HISTORY_MAGIC_V1.len() + 32 + 1] = 1;
    assert!(RuntimeHistoryManifestV1::from_canonical_bytes(&forged).is_err());
    let mut invalid = manifest.clone();
    invalid.lanes[0].start = u64::MAX;
    invalid.lanes[0].count = 1;
    assert!(invalid.canonical_bytes().is_err());
    assert!(RuntimeHistoryManifestV1::from_canonical_bytes(&bytes[..bytes.len() - 1]).is_err());
}

#[test]
fn runtime_history_append_updates_real_tail_without_mutating_old_root() {
    let memory = MemoryBudget::new(128 << 20, 8 << 20).unwrap();
    let pages = Pages::with_limit(&memory, 32768);
    for lane in RuntimeHistoryLaneV1::ALL {
        let before = install_lane(&pages, &memory, lane, 2);
        let mut quota = io();
        let mut keys = SemanticKeyBudget {
            bytes_remaining: 1 << 20,
        };
        let mut read = context(&pages, &memory, &before, &mut quota, &mut keys);
        let parent =
            qualify_runtime_history_index_v1(lane, &before, &mut read, &mut work()).unwrap();
        let appended = prepare_runtime_history_index_append_v1(
            &parent,
            row(2),
            &mut read,
            &mut MemberRecordWriteContext {
                sink: &mut Writer(&pages),
                memory: &memory,
                io: &mut io(),
                key_work: &mut SemanticKeyBudget {
                    bytes_remaining: 1 << 20,
                },
                limits: MemberRecordLimitsV1 {
                    semantic_bytes: 4096,
                    payload_bytes: 8192,
                    record_bytes: 8192,
                },
                cancelled: || false,
            },
            &mut work(),
        )
        .unwrap();
        let after = appended.window().clone();
        assert_eq!(after.total, 3);
        assert_eq!(after.count, 3);
        assert_ne!(after.root, before.root);
        assert_eq!(
            read_runtime_history_index_point_v1(lane, &before, 1, &mut read, &mut work()).unwrap(),
            row(1)
        );
        drop(read);
        let mut quota = io();
        let mut keys = SemanticKeyBudget {
            bytes_remaining: 1 << 20,
        };
        let mut after_read = context(&pages, &memory, &after, &mut quota, &mut keys);
        assert_eq!(
            read_runtime_history_index_point_v1(lane, &after, 2, &mut after_read, &mut work())
                .unwrap(),
            row(2)
        );
        assert!(
            qualify_runtime_history_index_v1(lane, &after, &mut after_read, &mut work()).is_ok()
        );
    }
}

#[test]
fn runtime_history_append_refuses_foreign_pool_non_tail_and_cancel() {
    let memory = MemoryBudget::new(128 << 20, 8 << 20).unwrap();
    let other = MemoryBudget::new(128 << 20, 8 << 20).unwrap();
    let pages = Pages::with_limit(&memory, 32768);
    let before = install(&pages, &memory, 2);
    let mut quota = io();
    let mut keys = SemanticKeyBudget {
        bytes_remaining: 1 << 20,
    };
    let mut read = context(&pages, &memory, &before, &mut quota, &mut keys);
    let parent = qualify_runtime_history_index_v1(
        RuntimeHistoryLaneV1::Journal,
        &before,
        &mut read,
        &mut work(),
    )
    .unwrap();
    let bad = prepare_runtime_history_index_append_v1(
        &parent,
        row(2),
        &mut read,
        &mut MemberRecordWriteContext {
            sink: &mut Writer(&pages),
            memory: &other,
            io: &mut io(),
            key_work: &mut SemanticKeyBudget {
                bytes_remaining: 1 << 20,
            },
            limits: MemberRecordLimitsV1 {
                semantic_bytes: 4096,
                payload_bytes: 8192,
                record_bytes: 8192,
            },
            cancelled: || false,
        },
        &mut work(),
    );
    assert!(bad.is_err());
    let truncated = select_runtime_history_window_v1(&parent, 0, 1, &memory, || false).unwrap();
    let bad = prepare_runtime_history_index_append_v1(
        &truncated,
        row(2),
        &mut read,
        &mut MemberRecordWriteContext {
            sink: &mut Writer(&pages),
            memory: &memory,
            io: &mut io(),
            key_work: &mut SemanticKeyBudget {
                bytes_remaining: 1 << 20,
            },
            limits: MemberRecordLimitsV1 {
                semantic_bytes: 4096,
                payload_bytes: 8192,
                record_bytes: 8192,
            },
            cancelled: || false,
        },
        &mut work(),
    );
    assert!(bad.is_err());
    let cancelled = prepare_runtime_history_index_append_v1(
        &parent,
        row(2),
        &mut read,
        &mut MemberRecordWriteContext {
            sink: &mut Writer(&pages),
            memory: &memory,
            io: &mut io(),
            key_work: &mut SemanticKeyBudget {
                bytes_remaining: 1 << 20,
            },
            limits: MemberRecordLimitsV1 {
                semantic_bytes: 4096,
                payload_bytes: 8192,
                record_bytes: 8192,
            },
            cancelled: || true,
        },
        &mut work(),
    );
    assert!(cancelled.is_err());
    assert_eq!(
        read_runtime_history_index_point_v1(
            RuntimeHistoryLaneV1::Journal,
            &before,
            1,
            &mut read,
            &mut work()
        )
        .unwrap(),
        row(1)
    );
}
