use super::*;
use crate::stage_s1::SealedWalSegment;
use oasis7_cas::archive_manifest::{ArchiveBundleV1, ArchiveManifestPrefixSelection};

fn full_wal_work() -> AnchorRecoveryWork {
    AnchorRecoveryWork {
        metadata_ops: 1024,
        ..budget()
    }
}

fn retain_sealed_cut<C: FnMut() -> bool>(
    writer: &mut AnchoredWriter,
    lock: &LocalFlockSequencer,
    store: &LocalCasStore,
    index: u64,
    ctx: &mut ControlPageContext<'_, C>,
) -> (SealedWalSegment, ArchiveBundleV1) {
    let memory = ctx.memory_budget().clone();
    let mut sealed = writer
        .open_sealed_segment(
            index,
            &memory,
            &mut full_wal_work(),
            WalFence::Local(lock),
            |parent_ledger, frame| {
                let original = ctx
                    .decode_stage_s1_original_record(
                        &frame.payload,
                        StageS1OriginalExpectation {
                            tick: frame.tick,
                            leader_epoch: frame.epoch,
                            parent_ledger,
                        },
                        LIMITS,
                    )
                    .map_err(io::Error::other)?;
                Ok(original.metadata().ledger)
            },
        )
        .unwrap();
    let info = sealed.info();
    let bundle = seal_wal_segment_to_cas(
        store,
        "archive",
        WalOriginalV1 {
            byte_len: info.byte_len,
            hash: info.byte_digest,
        },
        &mut sealed,
    )
    .unwrap();
    (sealed, bundle)
}

#[test]
fn derived_archive_successor_uses_selected_checkpoint_and_real_sealed_originals() {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let directory = Temporary(std::env::temp_dir().join(format!(
        "o7-archive-next-sealed-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed),
    )));
    let root = &directory.0;
    let wal = root.join("wal");
    let memory = MemoryBudget::new(32 << 20, 0).unwrap();
    let scope = WalScope::new("archive-world", "genesis").unwrap();
    let initial = [3; 32];
    let genesis = RootSetV1::empty("archive-world".into(), [1; 32]).unwrap();
    let quota = || ValueIoBudget {
        nodes_remaining: 1024,
        read_bytes_remaining: 1 << 20,
        write_bytes_remaining: 1 << 20,
    };
    let paid = || CanonicalCborWorkV1 {
        visits_remaining: 1 << 24,
        bytes_remaining: 1 << 29,
        max_depth: 48,
        max_map_keys: 4096,
        max_key_bytes: 4096,
    };
    let (parent_cid, c_cid, prefix, digest, successor, sealed_roots) = {
        let lock = LocalFlockSequencer::acquire(root).unwrap();
        let store = LocalCasStore::new(root.join("cas"));
        let mut q = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut q, paid(), 1000, || false).unwrap();
        let parent_cid = retain_checkpoint_roots(&store, root, &genesis, &memory);
        let (c_roots, pages) = checkpoint_fixture_page(&genesis, b"selected C material", &memory);
        let (c_cid, _) = retain_namespace(&store, root, &c_roots, &memory, &mut ctx, pages);
        let mut writer =
            AnchoredWriter::create_genesis(&wal, scope, initial, WalFence::Local(&lock)).unwrap();
        let (frame, c_ledger) = cut_original(&mut ctx, &genesis, &c_roots, initial, 1);
        writer
            .commit_prepared(frame, c_ledger, WalFence::Local(&lock))
            .unwrap();
        writer
            .seal_at_checkpoint(1, c_ledger, &mut full_wal_work(), WalFence::Local(&lock))
            .unwrap();
        let (first, prefix_bundle) = retain_sealed_cut(&mut writer, &lock, &store, 1, &mut ctx);
        let prefix = ArchiveSegmentV1 {
            first_tick: 1,
            last_tick: 1,
            start_root: [4; 32],
            end_root: [5; 32],
            wal_segment_index: 1,
            base_checkpoint_cid: parent_cid,
            end_receipts_root: [11; 32],
            bundle: prefix_bundle,
        };
        let manifest =
            ArchiveManifestV1::new(scope.scope_digest(), [4; 32], None, vec![prefix]).unwrap();
        let digest = store
            .persist_archive_manifest("archive", &manifest, 1, &memory)
            .unwrap();
        let inventory = first
            .prepare_archive_inventory(digest, *c_cid.as_bytes(), &mut full_wal_work())
            .unwrap();
        writer
            .publish_archive_with_checkpoint_heads(
                inventory,
                &mut full_wal_work(),
                WalFence::Local(&lock),
            )
            .unwrap();
        drop(first);

        let mut roots = c_roots;
        let mut ledger = c_ledger;
        for tick in 2..=3 {
            let mut next = roots.clone();
            next.height += 1;
            next.simulation_tick += 1;
            let (frame, next_ledger) = cut_original(&mut ctx, &roots, &next, ledger, tick);
            writer
                .commit_prepared(frame, next_ledger, WalFence::Local(&lock))
                .unwrap();
            roots = next;
            ledger = next_ledger;
        }
        writer
            .seal_at_checkpoint(3, ledger, &mut full_wal_work(), WalFence::Local(&lock))
            .unwrap();
        let (_, successor) = retain_sealed_cut(&mut writer, &lock, &store, 2, &mut ctx);
        let mut warm_roots = roots.clone();
        warm_roots.height += 1;
        warm_roots.simulation_tick += 1;
        let (frame, warm_ledger) = cut_original(&mut ctx, &roots, &warm_roots, ledger, 4);
        writer
            .commit_prepared(frame, warm_ledger, WalFence::Local(&lock))
            .unwrap();
        (
            parent_cid,
            *c_cid.as_bytes(),
            prefix,
            digest,
            successor,
            roots,
        )
    };

    // Observe the retained bytes outside the live writer. Even a valid,
    // continuous fork in this same store must not replace its selected prefix.
    let store = LocalCasStore::new(root.join("cas"));
    let fork = ArchiveManifestV1::new(
        scope.scope_digest(),
        [4; 32],
        None,
        vec![ArchiveSegmentV1 {
            end_receipts_root: [99; 32],
            ..prefix
        }],
    )
    .unwrap();
    let fork_cid = store
        .persist_archive_manifest("archive", &fork, 1, &memory)
        .unwrap();
    assert_ne!(fork_cid, digest);
    let observe = |manifest_cid| {
        store
            .read_retained_archive_prefix(
                ArchiveManifestPrefixSelection {
                    pin_scope: "archive",
                    wal_scope: scope.scope_digest(),
                    manifest_cid,
                },
                1,
                &memory,
                CheckpointReadBudget {
                    physical_bytes: &mut (1 << 20),
                    charge_work: &mut |_, _| Ok(()),
                },
            )
            .unwrap()
    };
    let retained = observe(digest);
    let other = observe(fork_cid);
    let lock = LocalFlockSequencer::acquire(root).unwrap();
    let parent = ArchivedOriginalParent {
        checkpoint_cid: parent_cid,
        durable_tick: 0,
        ledger: initial,
        wal_link: ArchivedWalLink::default(),
        roots: &genesis,
        state_root: [4; 32],
    };
    let mut scratch = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(root.join("isolated-checkpoint"))
        .unwrap();
    let mut pages = NamespacePages {
        memory: memory.clone(),
        nodes: BTreeMap::new(),
    };
    let mut restore_io = quota();
    let mut restore =
        ControlPageContext::new(&memory, &mut restore_io, paid(), 1000, || false).unwrap();
    let mut cut = recover_cold_archive_cut(
        &store,
        ColdArchiveSource {
            genesis_ref: "genesis",
            pin_scope: "archive",
            checkpoint_shard: "namespace-latest",
            first_segment: 1,
            maximum_segments: 1,
            max_checkpoint_bytes: 1 << 20,
            max_checkpoint_chunks: 1,
        },
        parent,
        &lock,
        ColdArchiveStaging {
            scratch: &mut scratch,
            pages: &mut pages,
        },
        ArchivedOriginalWork {
            physical_bytes: &mut (1 << 20),
            frame_work: &mut full_wal_work(),
            original_limits: LIMITS,
        },
        &mut restore,
    )
    .unwrap();
    assert!(!pages.nodes.is_empty());
    assert_eq!(cut.observed_wal_tick(), 4);
    assert_eq!(cut.committed_original().state_root, [8; 32]);
    assert_ne!(
        cut.selected_root_digest(),
        cut.committed_original().canonical_roots_digest
    );

    let observed_names = [
        "ARCHIVE_HEAD",
        "LATEST_CHECKPOINT",
        "wal/INVENTORY",
        "wal/wal_00000000000000000002.seg",
        "wal/wal_00000000000000000003.seg",
    ];
    let read_originals = || observed_names.map(|name| fs::read(root.join(name)).unwrap());
    let original_files = read_originals();
    let mut attempt = |bundle, physical: &mut u64, cancel_at: Option<usize>| {
        let polls = Cell::new(0);
        let mut q = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut q, paid(), 1000, || {
            polls.set(polls.get() + 1);
            Some(polls.get()) == cancel_at
        })
        .unwrap();
        polls.set(0);
        let result = cut.prepare_next_sealed_entry(
            bundle,
            ArchivedOriginalWork {
                physical_bytes: physical,
                frame_work: &mut full_wal_work(),
                original_limits: LIMITS,
            },
            &mut ctx,
        );
        (result, polls.get())
    };
    let mut allowance = 1 << 20;
    assert!(matches!(
        attempt(prefix.bundle, &mut allowance, None).0,
        Err(ColdArchiveCutError::Wal(error)) if error.kind() == io::ErrorKind::InvalidData
    ));
    assert_eq!(allowance, 1 << 20, "wrong original cannot debit CAS");
    assert!(matches!(
        attempt(successor, &mut 0, None).0,
        Err(ColdArchiveCutError::Archive(_))
    ));
    let (entry, polls) = attempt(successor, &mut allowance, None);
    let exact = (1 << 20) - allowance;
    assert!(exact > 0);
    let mut short = exact - 1;
    assert!(matches!(
        attempt(successor, &mut short, None).0,
        Err(ColdArchiveCutError::Archive(_))
    ));
    let mut inclusive = exact;
    let entry = entry.unwrap();
    assert_eq!(attempt(successor, &mut inclusive, None).0.unwrap(), entry);
    assert_eq!(inclusive, 0);
    assert_eq!(
        entry,
        ArchiveSegmentV1 {
            first_tick: 2,
            last_tick: 3,
            start_root: [5; 32],
            end_root: [7; 32],
            wal_segment_index: 2,
            base_checkpoint_cid: c_cid,
            end_receipts_root: [13; 32],
            bundle: successor,
        }
    );
    assert!(matches!(
        attempt(successor, &mut (1 << 20), Some(polls)).0,
        Err(ColdArchiveCutError::Control(_))
    ));
    assert_eq!(read_originals(), original_files);

    // Exercise the existing retained reader against the derived row.
    let mut prepare = |observed: &_, maximum, cancel_at: Option<usize>| {
        let mut q = quota();
        let polls = Cell::new(0);
        let mut ctx = ControlPageContext::new(&memory, &mut q, paid(), 1000, || {
            polls.set(polls.get() + 1);
            Some(polls.get()) == cancel_at
        })
        .unwrap();
        polls.set(0);
        let result = cut.prepare_next_archive_manifest(
            observed,
            successor,
            maximum,
            ArchivedOriginalWork {
                physical_bytes: &mut (1 << 20),
                frame_work: &mut full_wal_work(),
                original_limits: LIMITS,
            },
            &mut ctx,
        );
        assert_eq!(ctx.is_poisoned(), result.is_err());
        (result, polls.get())
    };
    let before = memory.used();
    assert!(matches!(
        prepare(&other, 2, None).0,
        Err(ColdArchiveCutError::Archive(_))
    ));
    assert!(matches!(
        prepare(&retained, 1, None).0,
        Err(ColdArchiveCutError::Archive(_))
    ));
    assert_eq!(memory.used(), before);
    let (manifest, polls) = prepare(&retained, 2, None);
    let manifest = manifest.unwrap();
    assert_eq!(manifest.previous_manifest_cid(), Some(digest));
    assert_eq!(manifest.segments(), &[prefix, entry]);
    assert_eq!(memory.used() - before, manifest.reserved_bytes());
    assert!(matches!(
        prepare(&retained, 2, Some(polls)).0,
        Err(ColdArchiveCutError::Control(_))
    ));
    assert_eq!(memory.used() - before, manifest.reserved_bytes());
    assert_eq!(read_originals(), original_files);
    let cid = store
        .persist_archive_manifest("archive", &manifest, 2, &memory)
        .unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, paid(), 1000, || false).unwrap();
    let endpoint = scan_archived_originals(
        &store,
        ArchivedOriginalSelection {
            pin_scope: "archive",
            wal_scope: scope,
            manifest_cid: cid,
            maximum_segments: 2,
            segments: 1..=2,
        },
        parent,
        ArchivedOriginalWork {
            physical_bytes: &mut (1 << 20),
            frame_work: &mut full_wal_work(),
            original_limits: LIMITS,
        },
        &mut ctx,
        |_, _| Ok(()),
    )
    .unwrap();
    assert_eq!(endpoint.tick, 3);
    assert_eq!(
        endpoint.canonical_roots_digest,
        *blake3::hash(&sealed_roots.canonical_bytes().unwrap()).as_bytes()
    );
    assert_eq!(read_originals(), original_files);
}

#[test]
fn three_archive_publications_survive_each_gc_and_restore_the_latest_checkpoint() {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let directory = Temporary(std::env::temp_dir().join(format!(
        "o7-archive-gc-rounds-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed),
    )));
    let root = &directory.0;
    let wal = root.join("wal");
    let memory = MemoryBudget::new(32 << 20, 0).unwrap();
    let scope = WalScope::new("archive-world", "genesis").unwrap();
    let initial = [3; 32];
    let genesis = RootSetV1::empty("archive-world".into(), [1; 32]).unwrap();
    let quota = || ValueIoBudget {
        nodes_remaining: 1024,
        read_bytes_remaining: 1 << 20,
        write_bytes_remaining: 1 << 20,
    };
    let paid = || CanonicalCborWorkV1 {
        visits_remaining: 1 << 24,
        bytes_remaining: 1 << 29,
        max_depth: 48,
        max_map_keys: 4096,
        max_key_bytes: 4096,
    };

    use oasis7_cas::BlobStore;
    let (mut next, expected_pages) =
        checkpoint_fixture_page(&genesis, b"shared checkpoint page", &memory);
    let store = LocalCasStore::new(root.join("cas"));
    let lock = LocalFlockSequencer::acquire(root).unwrap();
    let parent_cid = retain_checkpoint_roots(&store, root, &genesis, &memory);
    let parent = ArchivedOriginalParent {
        checkpoint_cid: parent_cid,
        durable_tick: 0,
        ledger: initial,
        wal_link: ArchivedWalLink::default(),
        roots: &genesis,
        state_root: [4; 32],
    };

    let mut roots = genesis.clone();
    let mut ledger = initial;
    let mut base = parent_cid;
    let mut previous = None;
    let mut published: Vec<ArchiveInventoryV2> = Vec::new();
    let mut writer =
        AnchoredWriter::create_genesis(&wal, scope, initial, WalFence::Local(&lock)).unwrap();
    for tick in 1..=3 {
        let mut q = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut q, paid(), 1000, || false).unwrap();
        let (frame, end) = cut_original(&mut ctx, &roots, &next, ledger, tick);
        writer
            .commit_prepared(frame, end, WalFence::Local(&lock))
            .unwrap();
        writer
            .seal_at_checkpoint(tick, end, &mut full_wal_work(), WalFence::Local(&lock))
            .unwrap();
        let (sealed, bundle) = retain_sealed_cut(&mut writer, &lock, &store, tick, &mut ctx);
        let dir = root.join(format!("round-{tick}"));
        fs::create_dir(&dir).unwrap();
        let (cid, _) = retain_namespace_in_shard(
            &store,
            &dir,
            &format!("namespace-{tick}"),
            &next,
            &memory,
            &mut ctx,
            expected_pages.clone(),
        );
        let entry = ArchiveSegmentV1 {
            first_tick: tick,
            last_tick: tick,
            start_root: [3 + tick as u8; 32],
            end_root: [4 + tick as u8; 32],
            wal_segment_index: tick,
            base_checkpoint_cid: base,
            end_receipts_root: [10 + tick as u8; 32],
            bundle,
        };
        let count = tick as usize;
        let digest = if let Some(manifest_cid) = previous {
            let selection = ArchiveManifestPrefixSelection {
                pin_scope: "archive",
                wal_scope: scope.scope_digest(),
                manifest_cid,
            };
            let retained = store
                .read_retained_archive_prefix(
                    selection,
                    count - 1,
                    &memory,
                    CheckpointReadBudget {
                        physical_bytes: &mut (1 << 20),
                        charge_work: &mut |_, _| Ok(()),
                    },
                )
                .unwrap();
            let proposal = retained
                .prepare_successor(
                    &store,
                    selection,
                    entry,
                    count,
                    &memory,
                    &mut |visits, bytes| ctx.charge_work(visits, bytes).map_err(io::Error::other),
                )
                .unwrap();
            assert_eq!(proposal.previous_manifest_cid(), previous);
            store
                .persist_archive_manifest("archive", &proposal, count, &memory)
                .unwrap()
        } else {
            let manifest =
                ArchiveManifestV1::new(scope.scope_digest(), [4; 32], None, vec![entry]).unwrap();
            store
                .persist_archive_manifest("archive", &manifest, count, &memory)
                .unwrap()
        };
        let inventory = sealed
            .prepare_archive_inventory(digest, *cid.as_bytes(), &mut full_wal_work())
            .unwrap();
        writer
            .publish_archive_with_checkpoint_heads(
                inventory,
                &mut full_wal_work(),
                WalFence::Local(&lock),
            )
            .unwrap();
        drop(sealed);
        let orphan = store.put_bytes(&[0xff, tick as u8]).unwrap();
        assert!(store.prune_orphan_blobs().unwrap() > 0);
        let reopened = LocalCasStore::new(root.join("cas"));
        assert!(!reopened.has(&orphan).unwrap());
        // All segments covered by prior inventories remain
        // available, but the live writer must reject every stale selection.
        {
            let mut check = |candidate: &ArchiveInventoryV2, index, physical: &mut u64| {
                verify_retired_archive_original(
                    &reopened,
                    RetiredOriginalSelection {
                        pin_scope: "archive",
                        wal_scope: scope,
                        maximum_segments: count,
                        index,
                    },
                    LiveArchiveBoundary {
                        writer: &mut writer,
                        inventory: candidate,
                        fence: WalFence::Local(&lock),
                    },
                    physical,
                    &mut full_wal_work(),
                    &mut ctx,
                )
            };
            for stale in &published {
                for index in 1..=stale.retired_up_to_index() {
                    let mut physical = 1 << 20;
                    assert_eq!(
                        check(stale, index, &mut physical),
                        Err(WorldError::Io("retired original Inventory changed".into()))
                    );
                    assert_eq!(physical, 1 << 20);
                }
            }
            for index in 1..=tick {
                let mut physical = 1 << 20;
                check(&inventory, index, &mut physical).unwrap();
                assert!(physical < 1 << 20);
            }
        }
        published.push(inventory);
        let mut seen = 0;
        let endpoint = scan_archived_originals(
            &reopened,
            ArchivedOriginalSelection {
                pin_scope: "archive",
                wal_scope: scope,
                manifest_cid: digest,
                maximum_segments: count,
                segments: 1..=tick,
            },
            parent,
            ArchivedOriginalWork {
                physical_bytes: &mut (1 << 20),
                frame_work: &mut full_wal_work(),
                original_limits: LIMITS,
            },
            &mut ctx,
            |original, _| {
                seen += 1;
                assert_eq!(original.metadata().tick, seen);
                assert!(matches!(
                    &original.events()[0].body,
                    WorldEventBody::ModuleCallFailed(_)
                ));
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(seen, tick);
        assert_eq!(endpoint.ledger, end);
        assert_eq!(
            endpoint.canonical_roots_digest,
            *blake3::hash(&next.canonical_bytes().unwrap()).as_bytes()
        );
        previous = Some(digest);
        base = *cid.as_bytes();
        ledger = end;
        roots = next.clone();
        next.height += 1;
        next.simulation_tick += 1;
    }
    drop(writer);
    drop(lock);
    drop(store);
    let lock = LocalFlockSequencer::acquire(root).unwrap();
    let store = LocalCasStore::new(root.join("cas"));
    let mut scratch = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(root.join("isolated-checkpoint"))
        .unwrap();
    let mut pages = NamespacePages {
        memory: memory.clone(),
        nodes: BTreeMap::new(),
    };
    let mut restore_io = quota();
    let mut restore =
        ControlPageContext::new(&memory, &mut restore_io, paid(), 1000, || false).unwrap();
    let cut = recover_cold_archive_cut(
        &store,
        ColdArchiveSource {
            genesis_ref: "genesis",
            pin_scope: "archive",
            checkpoint_shard: "namespace-3",
            first_segment: 1,
            maximum_segments: 3,
            max_checkpoint_bytes: 1 << 20,
            max_checkpoint_chunks: 1,
        },
        parent,
        &lock,
        ColdArchiveStaging {
            scratch: &mut scratch,
            pages: &mut pages,
        },
        ArchivedOriginalWork {
            physical_bytes: &mut (1 << 20),
            frame_work: &mut full_wal_work(),
            original_limits: LIMITS,
        },
        &mut restore,
    )
    .unwrap();

    let canonical_roots_digest = *blake3::hash(&roots.canonical_bytes().unwrap()).as_bytes();
    assert_eq!(cut.observed_wal_tick(), 3);
    assert_eq!(cut.selected_root_digest(), canonical_roots_digest);
    assert_eq!(
        cut.committed_original(),
        &WarmOriginalEndpoint {
            tick: 3,
            ledger,
            canonical_roots_digest,
            state_root: [7; 32],
            authorization_root: [10; 32],
            receipts_root: [13; 32]
        }
    );
    assert!(!pages.nodes.is_empty());
    assert_eq!(pages.nodes.len(), expected_pages.nodes.len());
    for (key, expected) in &expected_pages.nodes {
        assert_eq!(pages.nodes[key].as_slice(), expected.as_slice());
    }
}
