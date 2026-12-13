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
    incremental_state::{MerkleNodeReader, StateDeltaV1, StateScanBudget, StateWriteV1},
    incremental_value::{ValueIoBudget, ValueNodeReader, ValueTreeError, write_value},
};
use oasis7_proto::{memory_budget::MemoryBudget, orthogonal_intent::BlobRefList};
use oasis7_wasm_abi::{CanonicalCborWorkV1, ModuleCallErrorCode, ModuleCallFailure};
use oasis7_world_state::{
    control_page_cbor::StageS1OriginalWrite,
    snapshot_view::{CheckpointNamespacePrefix, CheckpointNamespacePrefixWork, SnapshotView},
    world_event::{WorldEvent, WorldEventBody},
};
use std::{
    cell::Cell,
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

#[path = "retired_archive_original_tests.rs"]
mod retirement;
#[path = "cold_archive_successor_tests.rs"]
mod successor;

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

fn retain_namespace<C: FnMut() -> bool>(
    store: &LocalCasStore,
    directory: &Path,
    roots: &RootSetV1,
    memory: &MemoryBudget,
    ctx: &mut ControlPageContext<'_, C>,
    pages: impl MerkleNodeReader + ValueNodeReader + Send + Sync,
) -> (blake3::Hash, CheckpointNamespacePrefix) {
    let capture = memory
        .reserve(8192, MemoryClass::Ordinary)
        .unwrap()
        .retain(roots.clone());
    let view = SnapshotView::new_bounded(Arc::new(capture), Arc::new(pages), ctx).unwrap();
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
                    nodes_remaining: 1024,
                    read_bytes_remaining: 1 << 20,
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

#[derive(Clone)]
struct NamespacePages {
    memory: MemoryBudget,
    nodes: BTreeMap<[u8; 32], Arc<ReservedValue<Vec<u8>>>>,
}

struct NamespacePage(Arc<ReservedValue<Vec<u8>>>);

impl AsRef<[u8]> for NamespacePage {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl MerkleNodeReader for NamespacePages {
    type Node = NamespacePage;

    fn allocation_budget(&self) -> Option<&MemoryBudget> {
        Some(&self.memory)
    }

    fn allocation_class(&self) -> Option<MemoryClass> {
        Some(MemoryClass::Ordinary)
    }

    fn read_node(&self, id: &str, max: usize) -> Result<Option<Self::Node>, String> {
        let digest = blake3::Hash::from_hex(id).map_err(|error| error.to_string())?;
        match self.nodes.get(digest.as_bytes()) {
            Some(node) if node.len() <= max => Ok(Some(NamespacePage(Arc::clone(node)))),
            Some(_) => Err("namespace test page bound".into()),
            None => Ok(None),
        }
    }
}

impl ValueNodeReader for NamespacePages {
    fn read_node(
        &self,
        id: &[u8; 32],
        max: usize,
        memory: &MemoryBudget,
        class: MemoryClass,
    ) -> Result<Arc<ReservedValue<Vec<u8>>>, ValueTreeError> {
        self.nodes
            .get(id)
            .filter(|node| {
                node.len() <= max && node.uses_budget(memory) && class == MemoryClass::Ordinary
            })
            .cloned()
            .ok_or(ValueTreeError::Invalid("namespace test value page"))
    }
}

impl ValueNodeWriter for NamespacePages {
    fn put_node(
        &mut self,
        id: [u8; 32],
        node: ReservedValue<Vec<u8>>,
    ) -> Result<(), ValueTreeError> {
        assert_eq!(id, *blake3::hash(&node).as_bytes());
        assert!(node.uses_budget(&self.memory));
        self.nodes.insert(id, Arc::new(node));
        Ok(())
    }
}

fn checkpoint_fixture_page(
    parent: &RootSetV1,
    data: &[u8],
    memory: &MemoryBudget,
) -> (RootSetV1, NamespacePages) {
    let mut pages = NamespacePages {
        memory: memory.clone(),
        nodes: BTreeMap::new(),
    };
    let mut input = data;
    let value = write_value(
        &mut input,
        data.len() as u64,
        &mut pages,
        memory,
        &mut ValueIoBudget {
            nodes_remaining: 8,
            read_bytes_remaining: 4096,
            write_bytes_remaining: 4096,
        },
        || false,
    )
    .unwrap();
    let delta = StateDeltaV1::build(
        parent.state[0].clone(),
        vec![StateWriteV1 {
            key: b"cold-checkpoint-row".to_vec(),
            before: None,
            after: Some(value.digest().unwrap()),
        }],
        &pages,
        1 << 20,
    )
    .unwrap();
    for node in delta.new_nodes {
        pages
            .put_node(
                *blake3::Hash::from_hex(node.digest).unwrap().as_bytes(),
                memory
                    .reserve(node.bytes.capacity(), MemoryClass::Ordinary)
                    .unwrap()
                    .retain(node.bytes),
            )
            .unwrap();
    }
    let mut roots = parent.clone();
    roots.height = 19;
    roots.state[0] = delta.after;
    (roots, pages)
}

fn cut_original<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    roots: &RootSetV1,
    next: &RootSetV1,
    ledger: [u8; 32],
    tick: u64,
) -> (crate::stage_s1::command_wal::PreparedWalFrame, [u8; 32]) {
    let events = [WorldEvent {
        id: tick,
        time: next.simulation_tick,
        caused_by: None,
        body: WorldEventBody::ModuleCallFailed(ModuleCallFailure {
            module_id: "archive-fixture".into(),
            trace_id: "committed".into(),
            code: ModuleCallErrorCode::Trap,
            detail: "nonempty retained original".into(),
        }),
    }];
    prepare_stage_s1_original_frame(
        ctx,
        &StageS1OriginalWrite {
            identity: StageS1OriginalExpectation {
                tick,
                leader_epoch: 7,
                parent_ledger: ledger,
            },
            deterministic_time_ms: next.simulation_tick * 1000,
            parent_roots: &roots.canonical_bytes().unwrap(),
            next_roots: &next.canonical_bytes().unwrap(),
            state_root: &hex::encode([4 + tick as u8; 32]),
            authorization_root: &hex::encode([7 + tick as u8; 32]),
            receipts_root: &hex::encode([10 + tick as u8; 32]),
            operations: &[],
            events: &events,
            tail: 0..events.len(),
            consumed: &BlobRefList::default(),
        },
        LIMITS,
    )
    .unwrap()
}

#[test]
fn cold_archive_cut_reopens_actual_checkpoint_and_only_committed_originals() {
    check_cold_cut(false, false);
    check_cold_cut(false, true);
}

#[test]
fn cold_archive_cut_refuses_a_retained_image_from_the_wrong_original() {
    check_cold_cut(true, true);
}

fn check_cold_cut(wrong_image: bool, warm_tail: bool) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let directory = Temporary(std::env::temp_dir().join(format!(
        "o7-cold-archive-cut-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )));
    let root = &directory.0;
    let lock = LocalFlockSequencer::acquire(root).unwrap();
    let scope = WalScope::new("archive-world", "genesis").unwrap();
    let store = LocalCasStore::new(root.join("cas"));
    let memory = MemoryBudget::new(32 << 20, 0).unwrap();
    let budget = || AnchorRecoveryWork {
        metadata_ops: 1024,
        ..budget()
    };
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
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, paid(), 1000, || false).unwrap();
    let genesis = RootSetV1::empty("archive-world".into(), [1; 32]).unwrap();
    let genesis_cid = retain_checkpoint_roots(&store, root, &genesis, &memory);
    let initial = [3; 32];
    let checkpoint = ArchivedOriginalParent {
        checkpoint_cid: genesis_cid,
        durable_tick: 0,
        ledger: initial,
        wal_link: ArchivedWalLink::default(),
        roots: &genesis,
        state_root: [4; 32],
    };
    let (c_roots, expected_pages) = checkpoint_fixture_page(&genesis, b"actual C page", &memory);
    let (image_roots, image_pages) = if wrong_image {
        checkpoint_fixture_page(&genesis, b"different actual C page", &memory)
    } else {
        (c_roots.clone(), expected_pages.clone())
    };
    let (cid, _) = retain_namespace(&store, root, &image_roots, &memory, &mut ctx, image_pages);
    let mut writer =
        AnchoredWriter::create_genesis(&root.join("wal"), scope, initial, WalFence::Local(&lock))
            .unwrap();
    let (frame, c_ledger) = cut_original(&mut ctx, &genesis, &c_roots, initial, 1);
    writer
        .commit_prepared(frame, c_ledger, WalFence::Local(&lock))
        .unwrap();
    writer
        .seal_at_checkpoint(1, c_ledger, &mut budget(), WalFence::Local(&lock))
        .unwrap();
    let inventory = {
        let mut sealed = writer
            .open_sealed_segment(
                1,
                &memory,
                &mut budget(),
                WalFence::Local(&lock),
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
            &store,
            "archive",
            WalOriginalV1 {
                byte_len: info.byte_len,
                hash: info.byte_digest,
            },
            &mut sealed,
        )
        .unwrap();
        let manifest = ArchiveManifestV1::new(
            scope.scope_digest(),
            [4; 32],
            None,
            vec![ArchiveSegmentV1 {
                first_tick: 1,
                last_tick: 1,
                start_root: [4; 32],
                end_root: [5; 32],
                wal_segment_index: 1,
                base_checkpoint_cid: genesis_cid,
                end_receipts_root: [11; 32],
                bundle,
            }],
        )
        .unwrap();
        let digest = store
            .persist_archive_manifest("archive", &manifest, 1, &memory)
            .unwrap();
        sealed
            .prepare_archive_inventory(digest, *cid.as_bytes(), &mut budget())
            .unwrap()
    };
    writer
        .publish_archive_with_checkpoint_heads(inventory, &mut budget(), WalFence::Local(&lock))
        .unwrap();
    let mut t_roots = c_roots.clone();
    let mut t_ledger = c_ledger;
    if warm_tail {
        t_roots.height += 1;
        t_roots.simulation_tick += 1;
        let (frame, ledger) = cut_original(&mut ctx, &c_roots, &t_roots, c_ledger, 2);
        writer
            .commit_prepared(frame, ledger, WalFence::Local(&lock))
            .unwrap();
        t_ledger = ledger;
    }
    drop(writer);
    drop(lock);
    drop(store);
    drop(ctx);
    let lock = LocalFlockSequencer::acquire(root).unwrap();
    let store = LocalCasStore::new(root.join("cas"));
    let names = [
        "ARCHIVE_HEAD",
        "LATEST_CHECKPOINT",
        "wal/INVENTORY",
        "wal/wal_00000000000000000002.seg",
    ];
    if wrong_image {
        fs::OpenOptions::new()
            .append(true)
            .open(root.join(names[3]))
            .unwrap()
            .write_all(&[0; 7])
            .unwrap();
    }
    let before = names.map(|name| fs::read(root.join(name)).unwrap());
    let run = |name: &str, cancel_at, physical: &mut u64| {
        let mut scratch = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(root.join(name))
            .unwrap();
        let mut pages = NamespacePages {
            memory: memory.clone(),
            nodes: BTreeMap::new(),
        };
        let polls = Cell::new(0);
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, paid(), 1000, || {
            polls.set(polls.get() + 1);
            cancel_at == Some(polls.get())
        })
        .unwrap();
        polls.set(0);
        let result = recover_cold_archive_cut(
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
            checkpoint,
            &lock,
            ColdArchiveStaging {
                scratch: &mut scratch,
                pages: &mut pages,
            },
            ArchivedOriginalWork {
                physical_bytes: physical,
                frame_work: &mut budget(),
                original_limits: LIMITS,
            },
            &mut ctx,
        );
        (result, pages, polls.get())
    };
    let actual = || names.map(|name| fs::read(root.join(name)).unwrap());
    if wrong_image {
        let (result, staged, _) = run("wrong-image", None, &mut (1 << 20));
        assert!(matches!(
            result,
            Err(ColdArchiveCutError::Wal(error)) if error.kind() == io::ErrorKind::InvalidData
                && error.to_string() == "checkpoint namespace root digest"
        ));
        assert!(
            staged.nodes.is_empty(),
            "an unrelated image cannot stage pages"
        );
        assert_eq!(
            actual(),
            before,
            "the early rejection must not repair the physical tail"
        );
        return;
    }

    fs::remove_file(root.join(names[1])).unwrap();
    let physical = 1 << 20;
    let mut remaining = physical;
    let (result, staged, _) = run("pending-head", None, &mut remaining);
    assert!(
        matches!(result, Err(ColdArchiveCutError::Wal(error)) if error.kind() == io::ErrorKind::WouldBlock)
    );
    assert!(staged.nodes.is_empty());
    assert_eq!(remaining, physical, "no CAS reads under a provisional head");
    fs::write(root.join(names[1]), &before[1]).unwrap();

    let (result, staged, _) = run("physical-budget", None, &mut 0);
    assert!(matches!(result, Err(ColdArchiveCutError::Archive(_))));
    assert!(staged.nodes.is_empty());
    assert_eq!(actual(), before);

    let (result, staged, polls) = run("checked-image", None, &mut (1 << 20));
    let checked = result.unwrap();
    assert_eq!(
        checked.selected_root_digest(),
        *blake3::hash(&c_roots.canonical_bytes().unwrap()).as_bytes(),
    );
    assert_eq!(c_roots.state[0].leaf_count, 1);
    assert_eq!(staged.nodes.len(), expected_pages.nodes.len());
    for (key, expected) in &expected_pages.nodes {
        assert_eq!(staged.nodes[key].as_slice(), expected.as_slice());
    }
    let t_tick = 1 + u64::from(warm_tail);
    assert_eq!(checked.observed_wal_tick(), t_tick);
    assert_eq!(
        checked.committed_original(),
        &WarmOriginalEndpoint {
            tick: t_tick,
            ledger: t_ledger,
            canonical_roots_digest: *blake3::hash(&t_roots.canonical_bytes().unwrap()).as_bytes(),
            state_root: [4 + t_tick as u8; 32],
            authorization_root: [7 + t_tick as u8; 32],
            receipts_root: [10 + t_tick as u8; 32],
        },
    );
    drop(checked);
    let (result, _, _) = run("late-cancel", Some(polls), &mut (1 << 20));
    assert!(
        matches!(
            result,
            Err(ColdArchiveCutError::Control(
                oasis7_world_state::control_page_cbor::ControlPageError::Value(
                    ValueTreeError::Cancelled
                )
            ))
        ),
        "a final cancellation must not release the cut"
    );
    assert_eq!(
        actual(),
        before,
        "late cancel leaves this already clean WAL unchanged"
    );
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
    let (terminal_cid, terminal_image) = retain_namespace(
        &store,
        &root_path.0,
        &roots,
        &memory,
        &mut ctx,
        EmptyNamespacePages(memory.clone()),
    );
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
