#![allow(unused_imports, dead_code)]
use super::*;

#[test]
fn nested_lookup_uses_the_outer_scan_nodes_bytes_and_leaf_allowance() {
    let keys: [&[u8]; 3] = [b"a", b"b", b"c"];
    let (root, source) = source(&keys);

    let mut scan_io = io();
    let start_reads = source.reads.get();
    scan(&root, &source, &mut scan_io, |_| Ok::<_, ()>(()), || false).unwrap();
    let scan_reads = source.reads.get() - start_reads;
    let scan_bytes = (1 << 24) - scan_io.read_bytes_remaining;

    let start_reads = source.reads.get();
    assert!(root.get(b"a", &source).unwrap().is_some());
    let point_reads = source.reads.get() - start_reads;
    assert!(point_reads > 0);

    let exact_nodes = scan_reads + point_reads;
    let mut exact_io = StateScanBudget {
        nodes_remaining: exact_nodes,
        read_bytes_remaining: scan_bytes + (1 << 16),
        leaves_remaining: 3,
    };
    let before = source.reads.get();
    let mut looked_up = false;
    assert_eq!(
        StateScanContext {
            source: &source,
            memory: &source.memory,
            class: MemoryClass::Ordinary,
            io: &mut exact_io,
        }
        .visit_entries_with_reader(
            &root,
            |_, guarded| {
                if !looked_up {
                    looked_up = true;
                    assert!(
                        root.get(b"a", guarded)
                            .map_err(|_| "nested lookup")?
                            .is_some()
                    );
                }
                Ok::<_, &'static str>(())
            },
            || false,
        )
        .unwrap(),
        3
    );
    assert_eq!(source.reads.get() - before, exact_nodes);
    assert_eq!(exact_io.nodes_remaining, 0);
    assert_eq!(exact_io.leaves_remaining, 0);

    let mut one_fewer_node = StateScanBudget {
        nodes_remaining: exact_nodes - 1,
        read_bytes_remaining: scan_bytes + (1 << 16),
        leaves_remaining: 3,
    };
    let mut looked_up = false;
    assert!(matches!(
        StateScanContext {
            source: &source,
            memory: &source.memory,
            class: MemoryClass::Ordinary,
            io: &mut one_fewer_node,
        }
        .visit_entries_with_reader(
            &root,
            |_, guarded| {
                if !looked_up {
                    looked_up = true;
                    root.get(b"a", guarded)
                        .map(|_| ())
                        .map_err(|_| "nested lookup")?;
                }
                Ok::<(), &'static str>(())
            },
            || false,
        ),
        Err(StateScanError::ResourceLimited)
    ));

    let mut one_fewer_byte = StateScanBudget {
        nodes_remaining: exact_nodes,
        read_bytes_remaining: scan_bytes + (1 << 16),
        leaves_remaining: 3,
    };
    let mut looked_up = false;
    // Measure the exact successful combined read first so that the failing
    // budget differs by only one byte, independent of tree shape.
    let initial = one_fewer_byte.read_bytes_remaining;
    StateScanContext {
        source: &source,
        memory: &source.memory,
        class: MemoryClass::Ordinary,
        io: &mut one_fewer_byte,
    }
    .visit_entries_with_reader(
        &root,
        |_, guarded| {
            if !looked_up {
                looked_up = true;
                root.get(b"a", guarded)
                    .map(|_| ())
                    .map_err(|_| "nested lookup")?;
            }
            Ok::<(), &'static str>(())
        },
        || false,
    )
    .unwrap();
    let combined_bytes = initial - one_fewer_byte.read_bytes_remaining;
    let mut short_bytes = StateScanBudget {
        nodes_remaining: exact_nodes,
        read_bytes_remaining: combined_bytes - 1,
        leaves_remaining: 3,
    };
    let mut looked_up = false;
    assert!(matches!(
        StateScanContext {
            source: &source,
            memory: &source.memory,
            class: MemoryClass::Ordinary,
            io: &mut short_bytes,
        }
        .visit_entries_with_reader(
            &root,
            |_, guarded| {
                if !looked_up {
                    looked_up = true;
                    root.get(b"a", guarded)
                        .map(|_| ())
                        .map_err(|_| "nested lookup")?;
                }
                Ok::<(), &'static str>(())
            },
            || false,
        ),
        Err(StateScanError::ResourceLimited)
    ));
}

#[test]
fn nested_lookup_errors_and_cancellation_are_not_treated_as_absence() {
    let (root, source) = source(&[b"a"]);
    let missing = StateRootV1 {
        namespace: root.namespace,
        node_root: "ff".repeat(32),
        leaf_count: 1,
    };
    let mut missing_io = io();
    assert!(matches!(
        StateScanContext {
            source: &source,
            memory: &source.memory,
            class: MemoryClass::Ordinary,
            io: &mut missing_io,
        }
        .visit_entries_with_reader(
            &root,
            |_, guarded| {
                missing
                    .get(b"absent", guarded)
                    .map(|_| ())
                    .map_err(|_| "missing nested tree")
            },
            || false,
        ),
        Err(StateScanError::Visitor("missing nested tree"))
    ));

    let mut cancel_io = io();
    let mut checks = 0;
    assert!(matches!(
        StateScanContext {
            source: &source,
            memory: &source.memory,
            class: MemoryClass::Ordinary,
            io: &mut cancel_io,
        }
        .visit_entries_with_reader(
            &root,
            |_, guarded| {
                root.get(b"a", guarded)
                    .map(|_| ())
                    .map_err(|_| "nested cancelled lookup")
            },
            || {
                checks += 1;
                checks == 3
            },
        ),
        Err(StateScanError::Cancelled)
    ));
}

#[test]
fn caught_nested_cancellation_is_sticky_and_cannot_become_resource_limited() {
    let (root, source) = source(&[b"a"]);

    // Calibrate the outer traversal and one complete point read independently,
    // then leave exactly enough node allowance for the post-cancel lookup to
    // read the tree once. A third lookup would otherwise reach the node limit.
    let mut scan_io = io();
    let before_scan = source.reads.get();
    scan(&root, &source, &mut scan_io, |_| Ok::<_, ()>(()), || false).unwrap();
    let scan_reads = source.reads.get() - before_scan;

    let before_point = source.reads.get();
    assert!(root.get(b"a", &source).unwrap().is_some());
    let point_reads = source.reads.get() - before_point;
    assert!(point_reads > 0);

    let mut limited = StateScanBudget {
        nodes_remaining: scan_reads + point_reads,
        read_bytes_remaining: 1 << 24,
        leaves_remaining: 1,
    };
    let cancel_next_read = Cell::new(false);
    let mut first_lookup_failed = None;
    let mut followup_lookups_failed = [None, None];
    let mut reads_after_cancellation = None;
    let mut reads_after_followups = None;
    let result = StateScanContext {
        source: &source,
        memory: &source.memory,
        class: MemoryClass::Ordinary,
        io: &mut limited,
    }
    .visit_entries_with_reader(
        &root,
        |_, reader| {
            cancel_next_read.set(true);
            first_lookup_failed = Some(matches!(
                reader.get(&root, b"a"),
                Err(StateScanError::Cancelled)
            ));
            let reads = source.reads.get();
            reads_after_cancellation = Some(reads);

            // A caught cancellation stays the dominant result even after the
            // remaining scan allowances and Ordinary memory have been
            // exhausted. A follow-up point lookup must not read more pages.
            reader.nodes.set(0);
            reader.bytes.set(0);
            let ordinary_limit = (16 << 20) - (1 << 20);
            let memory_used = source.memory.used();
            assert!(memory_used <= ordinary_limit);
            let _memory_pressure = source
                .memory
                .reserve(ordinary_limit - memory_used, MemoryClass::Ordinary)
                .unwrap();

            // A visitor is permitted to catch a failed sibling lookup. The
            // scan reader must still reject every later lookup without I/O.
            followup_lookups_failed = [
                Some(matches!(
                    reader.get(&root, b"a"),
                    Err(StateScanError::Cancelled)
                )),
                Some(matches!(
                    reader.get(&root, b"a"),
                    Err(StateScanError::Cancelled)
                )),
            ];
            reads_after_followups = Some(source.reads.get());
            Ok::<_, ()>(())
        },
        || cancel_next_read.replace(false),
    );

    assert!(
        matches!(&result, Err(StateScanError::Cancelled)),
        "terminal scan result: {result:?}"
    );
    assert_eq!(first_lookup_failed, Some(true));
    assert_eq!(followup_lookups_failed, [Some(true), Some(true)]);
    assert_eq!(reads_after_cancellation, reads_after_followups);
}

#[test]
fn guarded_get_spends_exact_node_and_byte_budget_without_leaf_visits() {
    let build_source = source;
    let (root, source) = build_source(&[b"a"]);

    let run = |nodes_remaining: u64, read_bytes_remaining: u64| {
        let nodes = Cell::new(nodes_remaining);
        let bytes = Cell::new(read_bytes_remaining);
        let leaves = Cell::new(7);
        let cancelled = RefCell::new(|| false);
        let stop = Cell::new(None);
        let reader = StateScanReader {
            source: &source,
            memory: &source.memory,
            class: MemoryClass::Ordinary,
            nodes: &nodes,
            bytes: &bytes,
            leaves: &leaves,
            cancelled: &cancelled,
            stop: &stop,
            failed: None,
        };
        let result = reader.get(&root, b"a");
        (result, nodes.get(), bytes.get(), leaves.get())
    };

    let initial_bytes = 1 << 24;
    let (result, nodes_left, bytes_left, leaves_left) = run(10_000, initial_bytes);
    let expected = result.unwrap();
    assert!(expected.is_some());
    let node_cost = 10_000 - nodes_left;
    let byte_cost = initial_bytes - bytes_left;
    assert!(node_cost > 0);
    assert!(byte_cost > 0);
    assert_eq!(leaves_left, 7);

    let (exact, nodes_left, bytes_left, leaves_left) = run(node_cost, byte_cost);
    assert!(exact.unwrap().is_some());
    assert_eq!(nodes_left, 0);
    assert_eq!(bytes_left, 0);
    assert_eq!(leaves_left, 7);

    assert!(matches!(
        run(node_cost - 1, byte_cost).0,
        Err(StateScanError::ResourceLimited)
    ));
    assert!(matches!(
        run(node_cost, byte_cost - 1).0,
        Err(StateScanError::ResourceLimited)
    ));

    assert_eq!(run(node_cost, byte_cost).0.unwrap(), expected);
    assert!(run(10_000, initial_bytes).0.unwrap().is_some());
    assert_eq!(run(10_000, initial_bytes).3, 7);

    let (cancelled_root, source) = build_source(&[b"a"]);
    let foreign_memory = MemoryBudget::new(2 << 20, 1 << 20).unwrap();
    let nodes = Cell::new(10_000);
    let bytes = Cell::new(1 << 24);
    let leaves = Cell::new(7);
    let cancelled = RefCell::new(|| false);
    let stop = Cell::new(None);
    let reader = StateScanReader {
        source: &source,
        memory: &foreign_memory,
        class: MemoryClass::Ordinary,
        nodes: &nodes,
        bytes: &bytes,
        leaves: &leaves,
        cancelled: &cancelled,
        stop: &stop,
        failed: None,
    };
    assert!(matches!(
        reader.get(&cancelled_root, b"a"),
        Err(StateScanError::Invalid("state scan source pool/class"))
    ));
    assert_eq!(source.reads.get(), 0);

    let mut other_namespace = cancelled_root.clone();
    other_namespace.namespace = StateNamespaceV1::Allocator;
    let nodes = Cell::new(10_000);
    let bytes = Cell::new(1 << 24);
    let leaves = Cell::new(7);
    let cancelled = RefCell::new(|| false);
    let stop = Cell::new(None);
    let reader = StateScanReader {
        source: &source,
        memory: &source.memory,
        class: MemoryClass::Ordinary,
        nodes: &nodes,
        bytes: &bytes,
        leaves: &leaves,
        cancelled: &cancelled,
        stop: &stop,
        failed: None,
    };
    assert_eq!(reader.get(&cancelled_root, b"missing").unwrap(), None);
    assert!(!matches!(
        reader.get(&other_namespace, b"a"),
        Ok(value) if value == expected
    ));
    assert_eq!(leaves.get(), 7);

    let ordinary_limit = (16 << 20) - (1 << 20);
    let memory_used = source.memory.used();
    let _memory_pressure = source
        .memory
        .reserve(ordinary_limit - memory_used, MemoryClass::Ordinary)
        .unwrap();
    let nodes = Cell::new(10_000);
    let bytes = Cell::new(1 << 24);
    let leaves = Cell::new(7);
    let cancelled = RefCell::new(|| false);
    let stop = Cell::new(None);
    let reader = StateScanReader {
        source: &source,
        memory: &source.memory,
        class: MemoryClass::Ordinary,
        nodes: &nodes,
        bytes: &bytes,
        leaves: &leaves,
        cancelled: &cancelled,
        stop: &stop,
        failed: None,
    };
    let reads_before_memory_error = source.reads.get();
    assert!(matches!(
        reader.get(&cancelled_root, b"a"),
        Err(StateScanError::Memory(_))
    ));
    assert_eq!(source.reads.get(), reads_before_memory_error);
}

#[test]
fn fixed_root_pages_resume_after_authenticated_hash_path_without_duplicates() {
    let keys: [&[u8]; 6] = [b"amber", b"blue", b"copper", b"dune", b"ember", b"frost"];
    let (root, source) = source(&keys);
    let mut expected = keys.iter().map(|key| key.to_vec()).collect::<Vec<_>>();
    expected.sort_by_key(|key| key_digest(root.namespace, key).unwrap());

    let mut after = None;
    let mut actual = Vec::new();
    let mut pages = 0;
    loop {
        let mut allowance = io();
        let page = StateScanContext {
            source: &source,
            memory: &source.memory,
            class: MemoryClass::Ordinary,
            io: &mut allowance,
        }
        .visit_entries_page(
            &root,
            after,
            2,
            |entry| {
                actual.push(entry.key.clone());
                Ok::<_, ()>(())
            },
            || false,
        )
        .unwrap();
        pages += 1;
        after = page.last_key_digest;
        if !page.has_more {
            break;
        }
        assert_eq!(page.visited, 2);
        assert!(after.is_some());
        assert!(pages < 8, "page cursor must make forward progress");
    }
    assert_eq!(pages, 3);
    assert_eq!(actual, expected);
}

#[test]
fn fixed_root_page_errors_and_cancel_never_return_partial_page_metadata() {
    let (root, source) = source(&[b"a", b"b", b"c"]);
    let mut allowance = io();
    allowance.leaves_remaining = 1;
    let mut visited = Vec::new();
    assert!(matches!(
        StateScanContext {
            source: &source,
            memory: &source.memory,
            class: MemoryClass::Ordinary,
            io: &mut allowance,
        }
        .visit_entries_page(
            &root,
            None,
            2,
            |entry| {
                visited.push(entry.key.clone());
                Ok::<_, ()>(())
            },
            || false,
        ),
        Err(StateScanError::ResourceLimited)
    ));
    assert_eq!(visited.len(), 1);

    let mut allowance = io();
    let mut calls = 0;
    assert!(matches!(
        StateScanContext {
            source: &source,
            memory: &source.memory,
            class: MemoryClass::Ordinary,
            io: &mut allowance,
        }
        .visit_entries_page(
            &root,
            None,
            3,
            |_| Ok::<_, ()>(()),
            || {
                calls += 1;
                calls > 2
            },
        ),
        Err(StateScanError::Cancelled)
    ));
    let mut invalid_allowance = io();
    assert!(matches!(
        StateScanContext {
            source: &source,
            memory: &source.memory,
            class: MemoryClass::Ordinary,
            io: &mut invalid_allowance,
        }
        .visit_entries_page(&root, None, 0, |_| Ok::<_, ()>(()), || false),
        Err(StateScanError::Invalid(_))
    ));
}
