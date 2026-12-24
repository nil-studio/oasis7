#![allow(unused_imports, dead_code)]
use super::*;

#[test]
fn administrative_root_set_and_transition_match_frozen_manual_encoding() {
    fn expected_roots(height: u64) -> Vec<u8> {
        let mut payload = 13u16.to_be_bytes().to_vec();
        payload.extend_from_slice(b"fixture-world");
        payload.extend_from_slice(&[8; 32]);
        payload.extend_from_slice(&height.to_be_bytes());
        payload.extend_from_slice(&0u64.to_be_bytes());
        let empty = hex::decode("647e04d7deacf195db202f3836807908b9c7061687033623b3fa1da1e1a83d96")
            .unwrap();
        for namespace in 1..=6u16 {
            payload.extend_from_slice(b"oasis7.iws.state-root.v1\0");
            payload.extend_from_slice(&42u32.to_be_bytes());
            payload.extend_from_slice(&namespace.to_be_bytes());
            payload.extend_from_slice(&0u64.to_be_bytes());
            payload.extend_from_slice(&empty);
        }
        let mut bytes = b"oasis7.iws.root-set.v1\0".to_vec();
        bytes.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        bytes.extend(payload);
        bytes
    }
    let memory = memory();
    let pages = Pages::default();
    let parent = empty_parent();
    let live = parent.fence().unwrap();
    assert_eq!(parent.roots.canonical_bytes().unwrap(), expected_roots(0));
    let txn = ExecutionTransaction::begin(parent, [1; 32], &pages, &memory, limits()).unwrap();
    let guard = txn.guard();
    let prepared = txn.seal(&guard, &live, 0).unwrap();
    let mut payload = [7u8; 32].to_vec();
    payload.extend_from_slice(&[1; 32]);
    payload.extend_from_slice(&[9; 32]);
    payload.extend_from_slice(&3u64.to_be_bytes());
    for roots in [expected_roots(0), expected_roots(1)] {
        payload.extend_from_slice(&(roots.len() as u16).to_be_bytes());
        payload.extend(roots);
    }
    payload.extend_from_slice(&[0; 6]);
    let mut expected = b"oasis7.iws.transition.v1\0".to_vec();
    expected.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    expected.extend(payload);
    let actual = prepared
        .record
        .canonical_bytes(&memory, MemoryClass::Ordinary)
        .unwrap();
    assert_eq!(*actual, expected);
    assert_eq!(
        hex::encode(prepared.record.before.digest().unwrap()),
        "b2f9a7f75db45951e3f4fde15054337e72f9737472dc2a6956966bbea02e56d3"
    );
    assert_eq!(
        hex::encode(prepared.record.after.digest().unwrap()),
        "e081129e1adf2cd3bd3f6dab7eabcd49b3319cc5db97d9bf0b55005425d5aea4"
    );
    assert_eq!(
        blake3::hash(&actual).to_hex().as_str(),
        "bff56725591b2266c72faa4b92959df4589053e81bd6bcf29bf4ab6bce7b1830"
    );
}

#[test]
fn coalesced_write_and_read_order_does_not_change_transition_bytes() {
    let memory = memory();
    let pages = Pages::default();
    let parent = empty_parent();
    let live = parent.fence().unwrap();
    let mut first =
        ExecutionTransaction::begin(parent.clone(), [1; 32], &pages, &memory, limits()).unwrap();
    let mut second =
        ExecutionTransaction::begin(parent, [1; 32], &pages, &memory, limits()).unwrap();
    for key in [b"a", b"b", b"c"] {
        first
            .write(StateNamespaceV1::Business, key, Some([1; 32]))
            .unwrap();
        first
            .write(StateNamespaceV1::Business, key, Some([2; 32]))
            .unwrap();
    }
    for key in [b"c", b"b", b"a"] {
        second
            .write(StateNamespaceV1::Business, key, Some([2; 32]))
            .unwrap();
    }
    let first_guard = first.guard();
    let second_guard = second.guard();
    let first = first.seal(&first_guard, &live, 0).unwrap();
    let second = second.seal(&second_guard, &live, 0).unwrap();
    assert_eq!(*first, *second);
    assert_eq!(
        *first
            .record
            .canonical_bytes(&memory, MemoryClass::Ordinary)
            .unwrap(),
        *second
            .record
            .canonical_bytes(&memory, MemoryClass::Ordinary)
            .unwrap()
    );
}

#[test]
fn resource_failure_cannot_seal_a_partial_transaction() {
    let memory = memory();
    let pages = Pages::default();
    let parent = empty_parent();
    let live = parent.fence().unwrap();
    let mut caps = limits();
    caps.max_writes = 1;
    let mut txn = ExecutionTransaction::begin(parent, [1; 32], &pages, &memory, caps).unwrap();
    txn.write(StateNamespaceV1::Business, b"debit", Some([1; 32]))
        .unwrap();
    assert!(matches!(
        txn.write(
            StateNamespaceV1::Effects,
            b"required-receipt",
            Some([2; 32])
        ),
        Err(ExecutionError::ResourceLimited(_))
    ));
    let guard = txn.guard();
    assert!(
        matches!(txn.seal(&guard, &live, 0), Err(ExecutionError::Aborted)),
        "must not publish debit without required receipt after a quota failure"
    );
}

#[test]
fn missing_parent_page_and_memory_failure_also_prevent_partial_seal() {
    let memory = memory();
    let mut pages = Pages::default();
    let parent = empty_parent();
    let live = parent.fence().unwrap();
    let mut first =
        ExecutionTransaction::begin(parent.clone(), [1; 32], &pages, &memory, limits()).unwrap();
    first
        .write(StateNamespaceV1::Business, b"balance", Some([1; 32]))
        .unwrap();
    let guard = first.guard();
    let committed = first.seal(&guard, &live, 0).unwrap();
    pages.persist(&committed, &memory);
    let parent = ExecutionParent {
        commit: [101; 32],
        roots: committed.record.after.clone(),
        authority: parent.authority,
    };
    let live = parent.fence().unwrap();
    pages.nodes.remove(
        &parent
            .roots
            .state_root(StateNamespaceV1::Business)
            .node_root,
    );
    let mut txn = ExecutionTransaction::begin(parent, [2; 32], &pages, &memory, limits()).unwrap();
    txn.write(StateNamespaceV1::Effects, b"receipt", Some([2; 32]))
        .unwrap();
    assert!(matches!(
        txn.read(StateNamespaceV1::Business, b"balance"),
        Err(ExecutionError::Tree(_))
    ));
    let reads = pages.reads.get();
    assert!(matches!(
        txn.read(StateNamespaceV1::Effects, b"receipt"),
        Err(ExecutionError::Aborted)
    ));
    assert_eq!(pages.reads.get(), reads);
    let guard = txn.guard();
    assert!(matches!(
        txn.seal(&guard, &live, 0),
        Err(ExecutionError::Aborted)
    ));

    let limit = 128 * 1024;
    let tiny = MemoryBudget::new(limit, 0).unwrap();
    let original = empty_parent();
    let live = original.fence().unwrap();
    let source = Pages::default();
    let mut txn = ExecutionTransaction::begin(original, [3; 32], &source, &tiny, limits()).unwrap();
    // Leave exactly one one-byte-key entry after the actual owner/domain fees.
    // This boundary does not assume an architecture-specific identity layout.
    let pressure = tiny
        .reserve(limit - tiny.used() - 513, MemoryClass::Ordinary)
        .unwrap();
    assert_eq!(limit - tiny.used(), 513);
    txn.write(StateNamespaceV1::Business, b"a", Some([1; 32]))
        .unwrap();
    assert_eq!(tiny.used(), limit);
    assert!(matches!(
        txn.append_fact(fact(ExecutionFactKindV1::Result, 3)),
        Err(ExecutionError::Memory(_))
    ));
    let guard = txn.guard();
    assert!(matches!(
        txn.seal(&guard, &live, 0),
        Err(ExecutionError::Aborted)
    ));
    drop(guard);
    assert_eq!(tiny.used(), pressure.bytes());
    drop(pressure);
    assert_eq!(tiny.used(), 0);
}

#[test]
fn caught_reader_panic_cannot_reenable_partial_seal() {
    struct Panics;
    impl MerkleNodeReader for Panics {
        type Node = Vec<u8>;
        fn read_node(&self, _digest: &str, _max_bytes: usize) -> Result<Option<Vec<u8>>, String> {
            panic!("injected reader panic")
        }
    }
    let memory = memory();
    let pages = Pages::default();
    let parent = empty_parent();
    let live = parent.fence().unwrap();
    let mut initial =
        ExecutionTransaction::begin(parent.clone(), [1; 32], &pages, &memory, limits()).unwrap();
    initial
        .write(StateNamespaceV1::Business, b"balance", Some([1; 32]))
        .unwrap();
    let guard = initial.guard();
    let first = initial.seal(&guard, &live, 0).unwrap();
    let parent = ExecutionParent {
        commit: [101; 32],
        roots: first.record.after.clone(),
        authority: parent.authority,
    };
    let live = parent.fence().unwrap();
    let mut txn = ExecutionTransaction::begin(parent, [2; 32], &Panics, &memory, limits()).unwrap();
    txn.write(StateNamespaceV1::Effects, b"receipt", Some([2; 32]))
        .unwrap();
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        txn.read(StateNamespaceV1::Business, b"balance")
    }));
    let Err(panic_payload) = panic else {
        panic!("reader must panic");
    };
    assert_eq!(
        panic_payload.downcast_ref::<&str>(),
        Some(&"injected reader panic")
    );
    let guard = txn.guard();
    assert!(
        matches!(txn.seal(&guard, &live, 0), Err(ExecutionError::Aborted)),
        "caught panic must leave transaction aborted"
    );
}

#[test]
fn external_contribution_failures_cannot_seal_partial_reducers() {
    let base_parent = empty_parent();
    for mode in 0..4 {
        let pages = Pages::default();
        let memory = memory();
        let parent = base_parent.clone();
        let live = parent.fence().unwrap();
        let mut txn =
            ExecutionTransaction::begin(parent, [1; 32], &pages, &memory, limits()).unwrap();
        let initial_used = memory.used();
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            txn.contribute::<(), ExecutionError>(|txn| {
                txn.write(StateNamespaceV1::Business, b"debit", Some([1; 32]))?;
                match mode {
                    0 => Err(ExecutionError::ResourceLimited("serializer/sink")),
                    1 => panic!("sink panic"),
                    2 => {
                        let _ = txn.read(StateNamespaceV1::Business, &[0; 1025]);
                        Ok(())
                    }
                    _ => {
                        let _ = txn.contribute::<(), ExecutionError>(|_| {
                            Err(ExecutionError::Invalid("nested reducer"))
                        });
                        Ok(())
                    }
                }
            })
        }));
        assert!(!matches!(outcome, Ok(Ok(()))));
        let guard = txn.guard();
        assert!(matches!(
            txn.seal(&guard, &live, 0),
            Err(ExecutionError::Aborted)
        ));
        assert_eq!(memory.used(), initial_used - 64 * 1024); // retained identity and lineage
        drop(guard);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn successful_nested_contributions_share_overlay_and_revision() {
    let pages = Pages::default();
    let memory = memory();
    let parent = empty_parent();
    let live = parent.fence().unwrap();
    let mut txn = ExecutionTransaction::begin(parent, [1; 32], &pages, &memory, limits()).unwrap();
    let old = txn.guard();
    txn.contribute::<(), ExecutionError>(|txn| {
        txn.write(StateNamespaceV1::Business, b"debit", Some([1; 32]))?;
        txn.contribute(|txn| {
            assert_eq!(
                txn.read(StateNamespaceV1::Business, b"debit")?,
                Some([1; 32])
            );
            txn.write(StateNamespaceV1::Business, b"credit", Some([2; 32]))
        })
    })
    .unwrap();
    assert!(matches!(
        txn.validate_guard(&old, &live),
        Err(ExecutionError::StaleGuard)
    ));
    let guard = txn.guard();
    assert_eq!(txn.seal(&guard, &live, 0).unwrap().record.writes.len(), 2);
}

#[test]
fn first_parent_read_invalidates_guard_but_repeated_tracked_read_does_not() {
    let pages = Pages::default();
    let memory = memory();
    let parent = empty_parent();
    let live = parent.fence().unwrap();
    let mut txn = ExecutionTransaction::begin(parent, [1; 32], &pages, &memory, limits()).unwrap();
    let before_read = txn.guard();
    assert_eq!(
        txn.read(StateNamespaceV1::Business, b"lookup").unwrap(),
        None
    );
    assert!(matches!(
        txn.validate_guard(&before_read, &live),
        Err(ExecutionError::StaleGuard)
    ));
    let after_read = txn.guard();
    assert_eq!(
        txn.read(StateNamespaceV1::Business, b"lookup").unwrap(),
        None
    );
    txn.validate_guard(&after_read, &live).unwrap();
    assert!(matches!(
        txn.seal(&before_read, &live, 0),
        Err(ExecutionError::StaleGuard)
    ));
}

#[test]
fn execution_rejects_same_pool_sources_with_a_different_allocation_class() {
    struct Classified<'a> {
        pages: &'a Pages,
        memory: Option<&'a MemoryBudget>,
        class: Option<MemoryClass>,
    }
    impl MerkleNodeReader for Classified<'_> {
        type Node = Vec<u8>;
        fn read_node(&self, id: &str, max: usize) -> Result<Option<Self::Node>, String> {
            self.pages.read_node(id, max)
        }
        fn allocation_budget(&self) -> Option<&MemoryBudget> {
            self.memory
        }
        fn allocation_class(&self) -> Option<MemoryClass> {
            self.class
        }
    }
    let pages = Pages::default();
    let memory = memory();
    let parent = empty_parent();
    let recovery = Classified {
        pages: &pages,
        memory: Some(&memory),
        class: Some(MemoryClass::Recovery),
    };
    assert!(matches!(
        ExecutionTransaction::begin(parent.clone(), [1; 32], &recovery, &memory, limits()),
        Err(ExecutionError::Invalid(_))
    ));
    for (pool, class) in [(Some(&memory), None), (None, Some(MemoryClass::Ordinary))] {
        let source = Classified {
            pages: &pages,
            memory: pool,
            class,
        };
        assert!(matches!(
            ExecutionTransaction::begin(parent.clone(), [1; 32], &source, &memory, limits()),
            Err(ExecutionError::Invalid(_))
        ));
    }
    let live = parent.fence().unwrap();
    let txn =
        ExecutionTransaction::begin(parent.clone(), [1; 32], &pages, &memory, limits()).unwrap();
    let guard = txn.guard();
    let prepared = txn.seal(&guard, &live, 0).unwrap();
    for (source_class, verifier_class) in [
        (MemoryClass::Recovery, MemoryClass::Ordinary),
        (MemoryClass::Ordinary, MemoryClass::Recovery),
    ] {
        let source = Classified {
            pages: &pages,
            memory: Some(&memory),
            class: Some(source_class),
        };
        let before = memory.used();
        assert!(matches!(
            TransitionVerifier {
                parent: &parent,
                operation: [1; 32],
                source: &source,
                memory: &memory,
                class: verifier_class,
                max_pending_node_bytes: 32 << 20
            }
            .verify(&prepared.record),
            Err(ExecutionError::Invalid(_))
        ));
        assert_eq!(memory.used(), before);
    }
}

#[test]
fn pending_write_inspection_scopes_namespace_and_preserves_guard_on_callback_error() {
    let pages = Pages::default();
    let memory = memory();
    let mut txn =
        ExecutionTransaction::begin(empty_parent(), [1; 32], &pages, &memory, limits()).unwrap();
    txn.write(StateNamespaceV1::Business, b"b", Some([2; 32]))
        .unwrap();
    txn.write(StateNamespaceV1::Business, b"a", Some([1; 32]))
        .unwrap();
    txn.write(StateNamespaceV1::Scheduler, b"wake", Some([3; 32]))
        .unwrap();
    let guard = txn.guard();
    let live = txn.parent_fence();
    let mut allowance = 3;
    let mut seen = Vec::new();
    let result = txn.visit_pending_writes::<ExecutionError>(
        StateNamespaceV1::Business,
        &mut allowance,
        || Ok(()),
        |key, _, _| {
            seen.push(key.to_vec());
            Err(ExecutionError::Invalid("visitor failure"))
        },
    );
    assert!(matches!(
        result,
        Err(ExecutionError::Invalid("visitor failure"))
    ));
    assert_eq!(seen, vec![b"a".to_vec()]);
    assert_eq!(allowance, 2);
    txn.validate_guard(&guard, &live).unwrap();
    seen.clear();
    txn.visit_pending_writes::<ExecutionError>(
        StateNamespaceV1::Business,
        &mut allowance,
        || Ok(()),
        |key, _, _| {
            seen.push(key.to_vec());
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(seen, vec![b"a".to_vec(), b"b".to_vec()]);
    assert_eq!(allowance, 0);
    let mut allowance = 1;
    assert!(matches!(
        txn.visit_pending_writes::<ExecutionError>(
            StateNamespaceV1::Scheduler,
            &mut allowance,
            || Err(ExecutionError::Invalid("cancelled before visit")),
            |_, _, _| panic!("cancelled visit"),
        ),
        Err(ExecutionError::Invalid("cancelled before visit"))
    ));
    assert_eq!(allowance, 1);
    let cancelled = Cell::new(false);
    let mut allowance = 1;
    assert!(matches!(
        txn.visit_pending_writes::<ExecutionError>(
            StateNamespaceV1::Scheduler,
            &mut allowance,
            || if cancelled.get() {
                Err(ExecutionError::Invalid("last callback cancelled"))
            } else {
                Ok(())
            },
            |_, _, _| {
                cancelled.set(true);
                Ok(())
            },
        ),
        Err(ExecutionError::Invalid("last callback cancelled"))
    ));
    assert_eq!(allowance, 0);
    txn.validate_guard(&guard, &live).unwrap();
}
