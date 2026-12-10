use super::*;
use crate::stage_s1::{
    anchored_writer::{AnchoredWriter, WalFence},
    prepared_original::prepare_stage_s1_original_frame,
    sequencer::LocalFlockSequencer,
};
use oasis7_cas::{
    CheckpointExport, PinnedCheckpoint,
    archive_manifest::{ArchiveManifestV1, ArchiveSegmentV1, WalOriginalV1},
    cold_wal_bundle::seal_wal_segment_to_cas,
};
use oasis7_formal_protocol::{
    incremental_state::{MerkleNodeReader, StateScanBudget},
    incremental_value::{ValueIoBudget, ValueNodeReader, ValueTreeError},
};
use oasis7_proto::{memory_budget::MemoryBudget, orthogonal_intent::BlobRefList};
use oasis7_wasm_abi::{CanonicalCborWorkV1, ModuleCallErrorCode, ModuleCallFailure};
use oasis7_world_state::{
    control_page_cbor::StageS1OriginalWrite,
    snapshot_view::{CheckpointNamespacePrefix, CheckpointNamespacePrefixWork, SnapshotView},
    world_event::{WorldEvent, WorldEventBody},
};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

#[path = "retired_archive_original_tests.rs"]
mod retirement;

const LIMITS: StageS1OriginalLimits = StageS1OriginalLimits {
    payload_bytes: 1 << 20,
    metadata_bytes: 1 << 20,
    event_bytes: 1 << 20,
};

struct Temporary(PathBuf);

impl Drop for Temporary {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn budget() -> AnchorRecoveryWork {
    AnchorRecoveryWork {
        metadata_ops: 256,
        frames: 16,
        bytes: 16 << 20,
    }
}

fn retain_checkpoint_roots(
    store: &LocalCasStore,
    directory: &Path,
    roots: &RootSetV1,
    memory: &MemoryBudget,
) -> [u8; 32] {
    let bytes = roots.canonical_bytes().unwrap();
    let shard = format!("checkpoint-{}", roots.simulation_tick);
    let path = directory.join(&shard);
    fs::write(&path, &bytes).unwrap();
    let cid = store
        .stage_checkpoint_file(
            "archive",
            &shard,
            &mut fs::File::open(path).unwrap(),
            CheckpointExport {
                world_id: &roots.world_id,
                epoch: roots.simulation_tick,
                byte_len: bytes.len() as u64,
                blake3: blake3::hash(&bytes),
                max_chunks: 1,
            },
            memory,
        )
        .unwrap();
    *blake3::Hash::from_hex(cid).unwrap().as_bytes()
}

fn restore_checkpoint_roots(
    store: &LocalCasStore,
    directory: &Path,
    epoch: u64,
    cid: [u8; 32],
    memory: &MemoryBudget,
) -> RootSetV1 {
    let mut output = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(directory.join(format!("private-restored-roots-{epoch}")))
        .unwrap();
    store
        .restore_checkpoint_file(
            "archive",
            &format!("checkpoint-{epoch}"),
            PinnedCheckpoint {
                world_id: "archive-world",
                epoch,
                manifest_cid: blake3::Hash::from_bytes(cid),
                max_bytes: 1024,
                max_chunks: 1,
            },
            &mut output,
            memory,
        )
        .unwrap();
    let mut bytes = Vec::new();
    output.read_to_end(&mut bytes).unwrap();
    RootSetV1::from_canonical_bytes(&bytes).unwrap()
}

struct EmptyNamespacePages(MemoryBudget);

impl MerkleNodeReader for EmptyNamespacePages {
    type Node = Vec<u8>;

    fn allocation_budget(&self) -> Option<&MemoryBudget> {
        Some(&self.0)
    }

    fn allocation_class(&self) -> Option<MemoryClass> {
        Some(MemoryClass::Ordinary)
    }

    fn read_node(&self, _: &str, _: usize) -> Result<Option<Self::Node>, String> {
        Ok(None)
    }
}

impl ValueNodeReader for EmptyNamespacePages {
    fn read_node(
        &self,
        _: &[u8; 32],
        _: usize,
        _: &MemoryBudget,
        _: MemoryClass,
    ) -> Result<Arc<ReservedValue<Vec<u8>>>, ValueTreeError> {
        Err(ValueTreeError::Invalid(
            "unexpected page in empty namespace",
        ))
    }
}

impl ValueNodeWriter for EmptyNamespacePages {
    fn put_node(&mut self, _: [u8; 32], _: ReservedValue<Vec<u8>>) -> Result<(), ValueTreeError> {
        panic!("empty namespace did not have any physical pages")
    }
}

fn retain_terminal_namespace<C: FnMut() -> bool>(
    store: &LocalCasStore,
    directory: &Path,
    roots: &RootSetV1,
    memory: &MemoryBudget,
    ctx: &mut ControlPageContext<'_, C>,
) -> (blake3::Hash, CheckpointNamespacePrefix) {
    let capture = memory
        .reserve(8192, MemoryClass::Ordinary)
        .unwrap()
        .retain(roots.clone());
    let view = SnapshotView::new_bounded(
        Arc::new(capture),
        Arc::new(EmptyNamespacePages(memory.clone())),
        ctx,
    )
    .unwrap();
    let mut image_file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(directory.join("latest-namespace"))
        .unwrap();
    let image = view
        .export_checkpoint_namespace_prefix(
            &mut image_file,
            memory,
            &mut CheckpointNamespacePrefixWork {
                root_visits_remaining: 100_000,
                root_bytes_remaining: 1 << 20,
                state: StateScanBudget {
                    nodes_remaining: 1024,
                    read_bytes_remaining: 1 << 20,
                    leaves_remaining: 16,
                },
                values: ValueIoBudget {
                    nodes_remaining: 0,
                    read_bytes_remaining: 0,
                    write_bytes_remaining: 0,
                },
                max_logical_value_bytes: 1 << 20,
                output_bytes_remaining: 1 << 20,
            },
            || false,
        )
        .unwrap();
    let cid = store
        .stage_checkpoint_file(
            "archive",
            "namespace-latest",
            &mut image_file,
            CheckpointExport {
                world_id: &roots.world_id,
                epoch: roots.height,
                byte_len: image.byte_len,
                blake3: image.blake3,
                max_chunks: 1,
            },
            memory,
        )
        .unwrap();
    (blake3::Hash::from_hex(cid).unwrap(), image)
}

#[test]
fn sealed_cas_manifest_links_three_real_wal_segments_from_the_checkpoint() {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let root_path = Temporary(std::env::temp_dir().join(format!(
        "o7-archived-original-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )));
    let lock = LocalFlockSequencer::acquire(&root_path.0).unwrap();
    let scope = WalScope::new("archive-world", "genesis").unwrap();
    let store = LocalCasStore::new(root_path.0.join("cas"));
    let memory = MemoryBudget::new(32 << 20, 0).unwrap();
    let mut quota = ValueIoBudget {
        nodes_remaining: 0,
        read_bytes_remaining: 0,
        write_bytes_remaining: 0,
    };
    let mut ctx = ControlPageContext::new(
        &memory,
        &mut quota,
        CanonicalCborWorkV1 {
            visits_remaining: 1 << 24,
            bytes_remaining: 1 << 29,
            max_depth: 48,
            max_map_keys: 4096,
            max_key_bytes: 4096,
        },
        1000,
        || false,
    )
    .unwrap();
    let mut roots = RootSetV1::empty("archive-world".into(), [1; 32]).unwrap();
    let mut previous_roots = roots.canonical_bytes().unwrap();
    let mut checkpoint_cids = vec![retain_checkpoint_roots(
        &store,
        &root_path.0,
        &roots,
        &memory,
    )];
    let genesis_ledger = [3; 32];
    let mut ledger = genesis_ledger;
    let mut writer = AnchoredWriter::create_genesis(
        &root_path.0.join("wal"),
        scope,
        ledger,
        WalFence::Local(&lock),
    )
    .unwrap();
    for tick in 1..=4 {
        roots.simulation_tick = tick;
        let next_roots = roots.canonical_bytes().unwrap();
        let events = [WorldEvent {
            id: tick,
            time: tick,
            caused_by: None,
            body: WorldEventBody::ModuleCallFailed(ModuleCallFailure {
                module_id: "factory".into(),
                trace_id: "settled".into(),
                code: ModuleCallErrorCode::Trap,
                detail: "recorded failure".into(),
            }),
        }];
        let state = hex::encode([4 + tick as u8; 32]);
        let receipts = hex::encode([8 + tick as u8; 32]);
        let authorization = hex::encode([5; 32]);
        let (frame, next_ledger) = prepare_stage_s1_original_frame(
            &mut ctx,
            &StageS1OriginalWrite {
                identity: StageS1OriginalExpectation {
                    tick,
                    leader_epoch: 1,
                    parent_ledger: ledger,
                },
                deterministic_time_ms: tick * 1000,
                parent_roots: &previous_roots,
                next_roots: &next_roots,
                state_root: &state,
                authorization_root: &authorization,
                receipts_root: &receipts,
                operations: &[],
                events: &events,
                tail: 0..events.len(),
                consumed: &BlobRefList::default(),
            },
            LIMITS,
        )
        .unwrap();
        writer
            .commit_prepared(frame, next_ledger, WalFence::Local(&lock))
            .unwrap();
        ledger = next_ledger;
        previous_roots = next_roots;
        if tick >= 2 {
            writer
                .seal_at_checkpoint(tick, ledger, &mut budget(), WalFence::Local(&lock))
                .unwrap();
            checkpoint_cids.push(retain_checkpoint_roots(
                &store,
                &root_path.0,
                &roots,
                &memory,
            ));
        }
    }
    let mut segments = Vec::new();
    let mut boundary_source = None;
    for index in 1..=3 {
        let mut original = writer
            .open_sealed_segment(
                index,
                &memory,
                &mut budget(),
                WalFence::Local(&lock),
                |parent_ledger, frame| {
                    let record = ctx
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
                    Ok(record.metadata().ledger)
                },
            )
            .unwrap();
        let info = original.info();
        let bundle = seal_wal_segment_to_cas(
            &store,
            "archive",
            WalOriginalV1 {
                byte_len: info.byte_len,
                hash: info.byte_digest,
            },
            &mut original,
        )
        .unwrap();
        segments.push(ArchiveSegmentV1 {
            first_tick: info.first_tick,
            last_tick: info.last_tick,
            start_root: [3 + info.first_tick as u8; 32],
            end_root: [4 + info.last_tick as u8; 32],
            wal_segment_index: index,
            base_checkpoint_cid: checkpoint_cids[index as usize - 1],
            end_receipts_root: [8 + info.last_tick as u8; 32],
            bundle,
        });
        if index == 3 {
            boundary_source = Some(original);
        }
    }
    let manifest = ArchiveManifestV1::new(scope.scope_digest(), [4; 32], None, segments).unwrap();
    let manifest_cid = store
        .persist_archive_manifest("archive", &manifest, 3, &memory)
        .unwrap();
    let (terminal_cid, terminal_image) =
        retain_terminal_namespace(&store, &root_path.0, &roots, &memory, &mut ctx);
    store.prune_orphan_blobs().unwrap();
    let store = LocalCasStore::new(store.root());
    let recovered_roots =
        restore_checkpoint_roots(&store, &root_path.0, 0, checkpoint_cids[0], &memory);
    let checkpoint = ArchivedOriginalParent {
        checkpoint_cid: checkpoint_cids[0],
        durable_tick: 0,
        ledger: genesis_ledger,
        wal_link: ArchivedWalLink::default(),
        roots: &recovered_roots,
        state_root: [4; 32],
    };
    let select = || ArchivedOriginalSelection {
        pin_scope: "archive",
        wal_scope: scope,
        manifest_cid,
        maximum_segments: 3,
        segments: 1..=3,
    };
    let mut physical_bytes = 1 << 20;
    let mut frame_work = budget();
    let mut seen = 0;
    let endpoint = scan_archived_originals(
        &store,
        select(),
        checkpoint,
        ArchivedOriginalWork {
            physical_bytes: &mut physical_bytes,
            frame_work: &mut frame_work,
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
    assert_eq!(seen, 4);
    assert_eq!(endpoint.tick, 4);
    assert_eq!(endpoint.ledger, ledger);
    assert_eq!(endpoint.wal_link.epoch, 1);
    assert_ne!(endpoint.wal_link.seal, [0; 32]);
    assert_eq!(
        endpoint.canonical_roots_digest,
        *blake3::hash(&previous_roots).as_bytes()
    );
    assert_eq!(endpoint.state_root, [8; 32]);
    assert_eq!(endpoint.receipts_root, [12; 32]);

    let first_end = scan_archived_originals(
        &store,
        ArchivedOriginalSelection {
            segments: 1..=1,
            ..select()
        },
        checkpoint,
        ArchivedOriginalWork {
            physical_bytes: &mut physical_bytes,
            frame_work: &mut budget(),
            original_limits: LIMITS,
        },
        &mut ctx,
        |_, _| Ok(()),
    )
    .unwrap();
    let second_checkpoint_roots = restore_checkpoint_roots(
        &store,
        &root_path.0,
        first_end.tick,
        checkpoint_cids[1],
        &memory,
    );
    let second_checkpoint = ArchivedOriginalParent {
        checkpoint_cid: checkpoint_cids[1],
        durable_tick: first_end.tick,
        ledger: first_end.ledger,
        wal_link: first_end.wal_link,
        roots: &second_checkpoint_roots,
        state_root: first_end.state_root,
    };
    let mut suffix_ticks = Vec::new();
    let suffix = scan_archived_originals(
        &store,
        ArchivedOriginalSelection {
            segments: 2..=3,
            ..select()
        },
        second_checkpoint,
        ArchivedOriginalWork {
            physical_bytes: &mut physical_bytes,
            frame_work: &mut budget(),
            original_limits: LIMITS,
        },
        &mut ctx,
        |original, _| {
            suffix_ticks.push(original.metadata().tick);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(suffix_ticks, [3, 4]);
    assert_eq!(suffix, endpoint);

    let inventory = boundary_source
        .unwrap()
        .prepare_archive_inventory(manifest_cid, *terminal_cid.as_bytes(), &mut budget())
        .unwrap();
    let named_inventory = root_path.0.join("wal/INVENTORY");
    let before = fs::read(&named_inventory).unwrap();
    let mut next_roots = roots.clone();
    next_roots.simulation_tick = 5;
    let canonical = next_roots.canonical_bytes().unwrap();
    let events = [WorldEvent {
        id: 5,
        time: 5,
        caused_by: None,
        body: WorldEventBody::ModuleCallFailed(ModuleCallFailure {
            module_id: "factory".into(),
            trace_id: "warm-tail".into(),
            code: ModuleCallErrorCode::Trap,
            detail: "retained after checkpoint".into(),
        }),
    }];
    let (frame, warm_ledger) = prepare_stage_s1_original_frame(
        &mut ctx,
        &StageS1OriginalWrite {
            identity: StageS1OriginalExpectation {
                tick: 5,
                leader_epoch: 1,
                parent_ledger: ledger,
            },
            deterministic_time_ms: 5000,
            parent_roots: &previous_roots,
            next_roots: &canonical,
            state_root: &hex::encode([9; 32]),
            authorization_root: &hex::encode([5; 32]),
            receipts_root: &hex::encode([13; 32]),
            operations: &[],
            events: &events,
            tail: 0..events.len(),
            consumed: &BlobRefList::default(),
        },
        LIMITS,
    )
    .unwrap();
    writer
        .commit_prepared(frame, warm_ledger, WalFence::Local(&lock))
        .unwrap();
    let mut check_work = budget();
    let mut checked = check_retained_archive_boundary(
        &store,
        ArchivedOriginalSelection {
            segments: 2..=3,
            ..select()
        },
        second_checkpoint,
        LiveArchiveBoundary {
            writer: &mut writer,
            inventory: &inventory,
            fence: WalFence::Local(&lock),
        },
        ArchivedOriginalWork {
            physical_bytes: &mut physical_bytes,
            frame_work: &mut check_work,
            original_limits: LIMITS,
        },
        &mut ctx,
    )
    .unwrap();
    assert_eq!(*checked.endpoint(), endpoint);
    assert!(check_work.frames < budget().frames);
    assert!(check_work.metadata_ops < budget().metadata_ops);
    assert_eq!(fs::read(&named_inventory).unwrap(), before);

    let mut staged = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(root_path.0.join("staged-terminal-namespace"))
        .unwrap();
    let mut pages = EmptyNamespacePages(memory.clone());
    let selected = || ArchivedNamespaceCheckpoint {
        pin_scope: "archive",
        pin_shard: "namespace-latest",
        checkpoint: PinnedCheckpoint {
            world_id: &roots.world_id,
            epoch: roots.height,
            manifest_cid: terminal_cid,
            max_bytes: terminal_image.byte_len,
            max_chunks: 1,
        },
        image: &terminal_image,
    };
    let mut other = selected();
    other.checkpoint.manifest_cid = blake3::Hash::from_bytes(checkpoint_cids[3]);
    let remaining = physical_bytes;
    assert!(
        checked
            .restore_latest_namespace(
                other,
                &mut staged,
                &mut pages,
                &mut physical_bytes,
                &mut ctx
            )
            .is_err()
    );
    assert_eq!(physical_bytes, remaining);
    assert_eq!(staged.metadata().unwrap().len(), 0);

    let wrong_image = CheckpointNamespacePrefix {
        byte_len: terminal_image.byte_len,
        blake3: terminal_image.blake3,
        root_set_digest: blake3::hash(b"different terminal RootSet"),
    };
    let mut other = selected();
    other.image = &wrong_image;
    assert!(
        checked
            .restore_latest_namespace(
                other,
                &mut staged,
                &mut pages,
                &mut physical_bytes,
                &mut ctx
            )
            .is_err()
    );
    assert_eq!(physical_bytes, remaining);
    assert_eq!(staged.metadata().unwrap().len(), 0);

    let mut restored = checked
        .restore_latest_namespace(
            selected(),
            &mut staged,
            &mut pages,
            &mut physical_bytes,
            &mut ctx,
        )
        .unwrap();
    assert_eq!(restored.roots(), &roots);
    assert_eq!(staged.metadata().unwrap().len(), terminal_image.byte_len);
    assert!(physical_bytes < remaining);

    let mut visited = Vec::new();
    let warm = restored
        .scan_committed_suffix(
            WalFence::Local(&lock),
            &mut budget(),
            LIMITS,
            &mut ctx,
            |original, _| {
                assert_eq!(original.metadata().parent_ledger, ledger);
                assert_eq!(original.events()[0].id, 5);
                visited.push(original.metadata().tick);
                Ok(())
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(visited, [5]);
    assert_eq!(
        warm,
        WarmOriginalEndpoint {
            tick: 5,
            ledger: warm_ledger,
            canonical_roots_digest: *blake3::hash(&canonical).as_bytes(),
            state_root: [9; 32],
            authorization_root: [5; 32],
            receipts_root: [13; 32],
        }
    );
    assert_eq!(fs::read(&named_inventory).unwrap(), before);

    drop(restored);
    let mut wrong_segments = manifest.segments().to_vec();
    wrong_segments[2].end_receipts_root = [99; 32];
    let wrong_manifest =
        ArchiveManifestV1::new(scope.scope_digest(), [4; 32], None, wrong_segments).unwrap();
    let wrong_cid = store
        .persist_archive_manifest("archive", &wrong_manifest, 3, &memory)
        .unwrap();
    let wrong_selection = ArchivedOriginalSelection {
        manifest_cid: wrong_cid,
        ..select()
    };
    let remaining = physical_bytes;
    assert!(
        check_retained_archive_boundary(
            &store,
            ArchivedOriginalSelection {
                manifest_cid: wrong_cid,
                ..select()
            },
            checkpoint,
            LiveArchiveBoundary {
                writer: &mut writer,
                inventory: &inventory,
                fence: WalFence::Local(&lock),
            },
            ArchivedOriginalWork {
                physical_bytes: &mut physical_bytes,
                frame_work: &mut budget(),
                original_limits: LIMITS,
            },
            &mut ctx,
        )
        .is_err()
    );
    assert_eq!(physical_bytes, remaining);
    assert_eq!(fs::read(&named_inventory).unwrap(), before);
    assert!(!writer.is_poisoned());
    let mut provisional = 0;
    assert!(
        scan_archived_originals(
            &store,
            wrong_selection,
            checkpoint,
            ArchivedOriginalWork {
                physical_bytes: &mut physical_bytes,
                frame_work: &mut budget(),
                original_limits: LIMITS
            },
            &mut ctx,
            |_, _| {
                provisional += 1;
                Ok(())
            },
        )
        .is_err()
    );
    assert_eq!(provisional, 3);
    let foreign_roots = RootSetV1::empty("foreign-world".into(), [1; 32]).unwrap();
    let foreign = ArchivedOriginalParent {
        roots: &foreign_roots,
        ..checkpoint
    };
    assert!(
        scan_archived_originals(
            &store,
            select(),
            foreign,
            ArchivedOriginalWork {
                physical_bytes: &mut physical_bytes,
                frame_work: &mut budget(),
                original_limits: LIMITS,
            },
            &mut ctx,
            |_, _| panic!("foreign RootSet reached the consumer")
        )
        .is_err()
    );
    retirement::check_retirement_preflight(
        &root_path.0,
        &store,
        &mut writer,
        &inventory,
        scope,
        &lock,
        &mut ctx,
    );
}
