use super::*;
use crate::incremental_semantic_key::SemanticKeyBudget;
use crate::incremental_test_pages as pages;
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
    assert!(matches!(
        select_runtime_history_window_v1(&evicted, 0, 1, &memory, || false),
        Err(ValueTreeError::Invalid("Runtime History index"))
    ));
    assert!(matches!(
        select_runtime_history_window_v1(&parent, u64::MAX, 2, &memory, || false),
        Err(ValueTreeError::Invalid(
            "Runtime History capsule framing/window"
        ))
    ));

    // Corrupt the actual physical root after a successful qualification.
    // The cached structural owner never substitutes for actual point IO.
    pages.remove(
        blake3::Hash::from_hex(&before.root.node_root)
            .unwrap()
            .as_bytes(),
    );
    assert!(matches!(
        read_runtime_history_index_point_v1(
            RuntimeHistoryLaneV1::Journal,
            &before,
            31,
            &mut read,
            &mut work()
        ),
        Err(ValueTreeError::Invalid("typed fixture missing page"))
    ));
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
    assert!(matches!(
        qualify_runtime_history_index_v1(
            RuntimeHistoryLaneV1::Tick,
            &window,
            &mut read,
            &mut work()
        ),
        Err(ValueTreeError::Invalid("Runtime History index"))
    ));
    let mut limited = work();
    limited.cells_remaining = 1;
    assert!(matches!(
        qualify_runtime_history_index_v1(
            RuntimeHistoryLaneV1::Journal,
            &window,
            &mut read,
            &mut limited
        ),
        Err(ValueTreeError::ResourceLimited(
            "Runtime History index cells"
        ))
    ));
    assert!(matches!(
        read_runtime_history_index_point_v1(
            RuntimeHistoryLaneV1::Journal,
            &window,
            2,
            &mut read,
            &mut work()
        ),
        Err(ValueTreeError::Invalid("Runtime History index"))
    ));
    let q = qualify_runtime_history_index_v1(
        RuntimeHistoryLaneV1::Journal,
        &window,
        &mut read,
        &mut work(),
    )
    .unwrap();
    assert!(matches!(
        select_runtime_history_window_v1(&q, 0, 2, &memory, || true),
        Err(ValueTreeError::Cancelled)
    ));
    assert!(matches!(
        readmit_runtime_history_index_ordinary_v1(&q, &window, &memory, || false),
        Err(ValueTreeError::Invalid("Runtime History index"))
    ));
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
    assert!(matches!(
        RuntimeHistoryManifestV1::from_canonical_bytes(&forged),
        Err(ValueTreeError::Invalid(
            "Runtime History capsule framing/window"
        ))
    ));
    let mut invalid = manifest.clone();
    invalid.lanes[0].start = u64::MAX;
    invalid.lanes[0].count = 1;
    assert!(matches!(
        invalid.canonical_bytes(),
        Err(ValueTreeError::Invalid(
            "Runtime History capsule framing/window"
        ))
    ));
    assert!(matches!(
        RuntimeHistoryManifestV1::from_canonical_bytes(&bytes[..bytes.len() - 1]),
        Err(ValueTreeError::Invalid(
            "Runtime History capsule framing/window"
        ))
    ));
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
        let requalified =
            qualify_runtime_history_index_v1(lane, &after, &mut after_read, &mut work())
                .expect("appended runtime history index must re-qualify");
        assert_eq!(requalified.window(), &after);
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
    assert!(matches!(
        bad,
        Err(MemberRecordError::Value(ValueTreeError::Invalid(
            "Runtime History index"
        )))
    ));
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
    assert!(matches!(
        bad,
        Err(MemberRecordError::Value(ValueTreeError::Invalid(
            "Runtime History index"
        )))
    ));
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
    assert!(matches!(
        cancelled,
        Err(MemberRecordError::Value(ValueTreeError::Cancelled))
    ));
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

#[test]
fn runtime_history_qualified_point_consumes_real_four_lane_pages_and_selected_windows() {
    let memory = MemoryBudget::new(128 << 20, 8 << 20).unwrap();
    let pages = Pages::with_limit(&memory, 32768);
    for lane in RuntimeHistoryLaneV1::ALL {
        let before = install_lane(&pages, &memory, lane, 4);
        let mut quota = io();
        let mut keys = SemanticKeyBudget {
            bytes_remaining: 1 << 20,
        };
        let mut read = context(&pages, &memory, &before, &mut quota, &mut keys);
        let qualified =
            qualify_runtime_history_index_v1(lane, &before, &mut read, &mut work()).unwrap();
        let selected =
            select_runtime_history_window_v1(&qualified, 1, 2, &memory, || false).unwrap();
        let retained = memory.used();
        let point =
            read_qualified_runtime_history_index_point_v1(&selected, 2, &mut read, &mut work())
                .unwrap();
        assert_eq!(point.lane(), lane);
        assert_eq!(point.root(), &before.root);
        assert_eq!(point.ordinal(), 2);
        assert_eq!(point.row(), row(2));
        assert_eq!(point.allocation_class(), MemoryClass::Ordinary);
        assert!(point.uses_budget(&memory));
        assert!(memory.used() > retained);
        drop(point);
        assert_eq!(memory.used(), retained);
        for outside in [0, 3, 4] {
            assert!(matches!(
                read_qualified_runtime_history_index_point_v1(
                    &selected,
                    outside,
                    &mut read,
                    &mut work(),
                ),
                Err(ValueTreeError::Invalid("Runtime History index"))
            ));
        }
        let mut exhausted = work();
        exhausted.cells_remaining = 0;
        assert!(matches!(
            read_qualified_runtime_history_index_point_v1(&selected, 2, &mut read, &mut exhausted,),
            Err(ValueTreeError::ResourceLimited(
                "Runtime History index cells"
            ))
        ));
        assert_eq!(memory.used(), retained);
    }
}

#[test]
fn runtime_history_qualified_point_rejects_foreign_pool_wrong_root_and_missing_page() {
    let memory = MemoryBudget::new(128 << 20, 8 << 20).unwrap();
    let foreign = MemoryBudget::new(128 << 20, 8 << 20).unwrap();
    let pages = Pages::with_limit(&memory, 32768);
    let before = install_lane(&pages, &memory, RuntimeHistoryLaneV1::Journal, 2);
    let other = install_lane(&pages, &memory, RuntimeHistoryLaneV1::Snapshot, 2);
    let mut quota = io();
    let mut keys = SemanticKeyBudget {
        bytes_remaining: 1 << 20,
    };
    let mut read = context(&pages, &memory, &before, &mut quota, &mut keys);
    let selected = qualify_runtime_history_index_v1(
        RuntimeHistoryLaneV1::Journal,
        &before,
        &mut read,
        &mut work(),
    )
    .unwrap();
    let retained = memory.used();

    let mut other_io = io();
    let mut other_keys = SemanticKeyBudget {
        bytes_remaining: 1 << 20,
    };
    let mut wrong_root = context(&pages, &memory, &other, &mut other_io, &mut other_keys);
    assert!(matches!(
        read_qualified_runtime_history_index_point_v1(&selected, 1, &mut wrong_root, &mut work(),),
        Err(ValueTreeError::Invalid("Runtime History index"))
    ));

    let mut foreign_io = io();
    let mut foreign_keys = SemanticKeyBudget {
        bytes_remaining: 1 << 20,
    };
    let mut foreign_read = context(
        &pages,
        &foreign,
        &before,
        &mut foreign_io,
        &mut foreign_keys,
    );
    assert!(matches!(
        read_qualified_runtime_history_index_point_v1(&selected, 1, &mut foreign_read, &mut work(),),
        Err(ValueTreeError::Invalid(_))
    ));
    assert_eq!(memory.used(), retained);

    pages.remove(
        blake3::Hash::from_hex(&before.root.node_root)
            .unwrap()
            .as_bytes(),
    );
    // Removing the physical page releases its own reservation.
    let after_remove = memory.used();
    assert!(after_remove < retained);
    assert!(matches!(
        read_qualified_runtime_history_index_point_v1(&selected, 1, &mut read, &mut work(),),
        Err(ValueTreeError::Invalid("typed fixture missing page"))
    ));
    assert_eq!(memory.used(), after_remove);
}

#[test]
fn runtime_journal_domain_original_joins_actual_signed_event_and_physical_index() {
    use crate::incremental_domain_event_proof::{
        DomainEventProofContextV1, DomainEventProofRequestV1, test_support,
        verify_domain_event_occurrence_v1,
    };
    use oasis7_wasm_abi::CanonicalCborWorkV1;
    let memory = MemoryBudget::new(128 << 20, 8 << 20).unwrap();
    let pages = Pages::with_limit(&memory, 32768);
    let event = oasis7_world_state::WorldEvent {
        id: 88,
        time: 11,
        caused_by: None,
        body: oasis7_world_state::WorldEventBody::Domain(
            oasis7_world_state::DomainEvent::ActionAccepted {
                action_id: 27,
                action_kind: "signed-original".into(),
                actor_id: "agent".into(),
                eta_ticks: 0,
                notes: vec!["physical journal".into()],
            },
        ),
    };
    let accepted = test_support::provenance(&event, &memory);
    let mut proof_context = DomainEventProofContextV1::new(
        &memory,
        MemoryClass::Ordinary,
        CanonicalCborWorkV1 {
            visits_remaining: 1_000_000,
            bytes_remaining: 1 << 20,
            max_depth: 64,
            max_map_keys: 64,
            max_key_bytes: 4096,
        },
        || false,
    );
    let proof = verify_domain_event_occurrence_v1(
        &DomainEventProofRequestV1 {
            event: &event,
            occurrence: &accepted,
            expected_head_record: accepted.head_record_id(),
            expected_roots: accepted.roots_id(),
        },
        &mut proof_context,
    )
    .unwrap();
    let row = RuntimeHistoryIndexRowV1 {
        location: accepted.location(),
        encoded_bytes: accepted.original_bytes(),
    };
    let physical = prepare_runtime_history_index_v1(
        RuntimeHistoryLaneV1::Journal,
        1,
        [Ok(row)],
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
    let window = RuntimeHistoryWindowV1 {
        root: physical,
        total: 1,
        start: 0,
        count: 1,
    };
    let mut quota = io();
    let mut keys = SemanticKeyBudget {
        bytes_remaining: 1 << 20,
    };
    let mut read = context(&pages, &memory, &window, &mut quota, &mut keys);
    let qualified = qualify_runtime_history_index_v1(
        RuntimeHistoryLaneV1::Journal,
        &window,
        &mut read,
        &mut work(),
    )
    .unwrap();
    let point =
        read_qualified_runtime_history_index_point_v1(&qualified, 0, &mut read, &mut work())
            .unwrap();
    let joined =
        bind_runtime_journal_domain_original_v1(point, proof, &memory, &mut work(), || false)
            .unwrap();
    assert!(joined.uses_budget(&memory));
    assert_eq!(joined.row(), row);
    assert_eq!(joined.ordinal(), 0);
    assert_eq!(joined.root(), &window.root);
    assert!(std::ptr::eq(joined.event(), &event));
    assert_eq!(joined.head_record_id(), accepted.head_record_id());
    assert_eq!(joined.roots_id(), accepted.roots_id());
    assert!(matches!(
        joined.domain(),
        oasis7_world_state::DomainEvent::ActionAccepted { action_id: 27, .. }
    ));
}

#[test]
fn runtime_journal_domain_original_rejects_wrong_lane_bytes_pool_and_cancel() {
    use crate::incremental_domain_event_proof::{
        DomainEventProofContextV1, DomainEventProofRequestV1, VerifiedDomainEventOccurrenceV1,
        test_support, verify_domain_event_occurrence_v1,
    };
    use oasis7_formal_protocol::incremental_material::VerifiedEventFactOccurrenceV1;
    use oasis7_wasm_abi::CanonicalCborWorkV1;
    let memory = MemoryBudget::new(128 << 20, 8 << 20).unwrap();
    let foreign = MemoryBudget::new(128 << 20, 8 << 20).unwrap();
    let pages = Pages::with_limit(&memory, 32768);
    let event = oasis7_world_state::WorldEvent {
        id: 7,
        time: 1,
        caused_by: None,
        body: oasis7_world_state::WorldEventBody::Domain(
            oasis7_world_state::DomainEvent::ActionAccepted {
                action_id: 7,
                action_kind: "signed".into(),
                actor_id: "agent".into(),
                eta_ticks: 0,
                notes: Vec::new(),
            },
        ),
    };
    let accepted = test_support::provenance(&event, &memory);
    fn semantic<'a>(
        event: &'a oasis7_world_state::WorldEvent,
        accepted: &'a ReservedValue<VerifiedEventFactOccurrenceV1>,
        memory: &MemoryBudget,
    ) -> ReservedValue<VerifiedDomainEventOccurrenceV1<'a>> {
        let mut context = DomainEventProofContextV1::new(
            memory,
            MemoryClass::Ordinary,
            CanonicalCborWorkV1 {
                visits_remaining: 1_000_000,
                bytes_remaining: 1 << 20,
                max_depth: 64,
                max_map_keys: 64,
                max_key_bytes: 4096,
            },
            || false,
        );
        verify_domain_event_occurrence_v1(
            &DomainEventProofRequestV1 {
                event,
                occurrence: accepted,
                expected_head_record: accepted.head_record_id(),
                expected_roots: accepted.roots_id(),
            },
            &mut context,
        )
        .unwrap()
    }
    let make_point = |lane: RuntimeHistoryLaneV1, row: RuntimeHistoryIndexRowV1| {
        let physical = prepare_runtime_history_index_v1(
            lane,
            1,
            [Ok(row)],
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
        let window = RuntimeHistoryWindowV1 {
            root: physical,
            total: 1,
            start: 0,
            count: 1,
        };
        let mut quota = io();
        let mut keys = SemanticKeyBudget {
            bytes_remaining: 1 << 20,
        };
        let mut read = context(&pages, &memory, &window, &mut quota, &mut keys);
        let selected =
            qualify_runtime_history_index_v1(lane, &window, &mut read, &mut work()).unwrap();
        read_qualified_runtime_history_index_point_v1(&selected, 0, &mut read, &mut work()).unwrap()
    };
    let valid = RuntimeHistoryIndexRowV1 {
        location: accepted.location(),
        encoded_bytes: accepted.original_bytes(),
    };
    assert!(matches!(
        bind_runtime_journal_domain_original_v1(
            make_point(RuntimeHistoryLaneV1::Snapshot, valid),
            semantic(&event, &accepted, &memory),
            &memory,
            &mut work(),
            || false,
        ),
        Err(ValueTreeError::Invalid(
            "Runtime Journal Domain original binding"
        ))
    ));
    assert!(matches!(
        bind_runtime_journal_domain_original_v1(
            make_point(
                RuntimeHistoryLaneV1::Journal,
                RuntimeHistoryIndexRowV1 {
                    encoded_bytes: valid.encoded_bytes + 1,
                    ..valid
                }
            ),
            semantic(&event, &accepted, &memory),
            &memory,
            &mut work(),
            || false,
        ),
        Err(ValueTreeError::Invalid(
            "Runtime Journal Domain original binding"
        ))
    ));
    assert!(matches!(
        bind_runtime_journal_domain_original_v1(
            make_point(
                RuntimeHistoryLaneV1::Journal,
                RuntimeHistoryIndexRowV1 {
                    location: FactLocationV1 {
                        original: [0x55; 32],
                        ..valid.location
                    },
                    ..valid
                }
            ),
            semantic(&event, &accepted, &memory),
            &memory,
            &mut work(),
            || false,
        ),
        Err(ValueTreeError::Invalid(
            "Runtime Journal Domain original binding"
        ))
    ));
    assert!(matches!(
        bind_runtime_journal_domain_original_v1(
            make_point(RuntimeHistoryLaneV1::Journal, valid),
            semantic(&event, &accepted, &memory),
            &foreign,
            &mut work(),
            || false,
        ),
        Err(ValueTreeError::Invalid(
            "Runtime Journal Domain original binding"
        ))
    ));
    assert!(matches!(
        bind_runtime_journal_domain_original_v1(
            make_point(RuntimeHistoryLaneV1::Journal, valid),
            semantic(&event, &accepted, &memory),
            &memory,
            &mut work(),
            || true,
        ),
        Err(ValueTreeError::Cancelled)
    ));
    let mut exhausted = work();
    exhausted.cells_remaining = 0;
    assert!(matches!(
        bind_runtime_journal_domain_original_v1(
            make_point(RuntimeHistoryLaneV1::Journal, valid),
            semantic(&event, &accepted, &memory),
            &memory,
            &mut exhausted,
            || false,
        ),
        Err(ValueTreeError::ResourceLimited(
            "Runtime History index cells"
        ))
    ));
}
