use super::*;
use crate::stage_s1::{
    anchored_writer::{AnchoredWriter, WalFence},
    command_wal::WalFrame,
    sequencer::LocalFlockSequencer,
};
use oasis7_cas::{
    archive_manifest::{ArchiveManifestV1, ArchiveSegmentV1, WalOriginalV1},
    cold_wal_bundle::seal_wal_segment_to_cas,
};
use oasis7_formal_protocol::incremental_value::ValueIoBudget;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{CanonicalCborWorkV1, ModuleCallErrorCode, ModuleCallFailure};
use oasis7_world_state::world_event::{WorldEvent, WorldEventBody};
use serde::Serialize;
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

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

struct OriginalBytes<'a>(&'a [u8]);

impl Serialize for OriginalBytes<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(self.0)
    }
}

fn budget() -> AnchorRecoveryWork {
    AnchorRecoveryWork {
        metadata_ops: 256,
        frames: 16,
        bytes: 16 << 20,
    }
}

#[test]
fn sealed_cas_manifest_links_actual_original_wire_from_the_checkpoint() {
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
    let checkpoint = ArchivedOriginalParent {
        checkpoint_cid: [2; 32],
        durable_tick: 0,
        ledger: [3; 32],
        canonical_roots_digest: *blake3::hash(&previous_roots).as_bytes(),
        state_root: [4; 32],
    };
    let mut ledger = checkpoint.ledger;
    let mut writer = AnchoredWriter::create_genesis(
        &root_path.0.join("wal"),
        scope,
        ledger,
        WalFence::Local(&lock),
    )
    .unwrap();
    for tick in 1..=2 {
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
        let payload = ctx
            .canonical_bytes(
                &(
                    "oasis7.host.original.v1",
                    tick,
                    1u64,
                    tick * 1000,
                    &previous_roots,
                    &next_roots,
                    &state,
                    &authorization,
                    &receipts,
                    ledger,
                    events,
                    [] as [u8; 0],
                    (0usize, 1usize),
                    [None::<([u8; 32], u64, u8)>; 8],
                ),
                LIMITS.payload_bytes,
            )
            .unwrap();
        ledger = *blake3::hash(&payload).as_bytes();
        let sealed = ctx
            .canonical_bytes(
                &(
                    "oasis7.host.sealed-original.v1",
                    OriginalBytes(&payload),
                    ledger,
                ),
                LIMITS.payload_bytes,
            )
            .unwrap();
        writer
            .commit(
                &WalFrame {
                    epoch: 1,
                    tick,
                    payload: sealed.to_vec(),
                },
                ledger,
                WalFence::Local(&lock),
            )
            .unwrap();
        previous_roots = next_roots;
    }
    writer
        .seal_at_checkpoint(2, ledger, &mut budget(), WalFence::Local(&lock))
        .unwrap();
    let original = writer
        .open_sealed_segment(
            1,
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
        original,
    )
    .unwrap();
    let manifest = ArchiveManifestV1::new(
        scope.scope_digest(),
        [4; 32],
        None,
        vec![ArchiveSegmentV1 {
            first_tick: 1,
            last_tick: 2,
            start_root: [4; 32],
            end_root: [6; 32],
            wal_segment_index: 1,
            base_checkpoint_cid: checkpoint.checkpoint_cid,
            end_receipts_root: [10; 32],
            bundle,
        }],
    )
    .unwrap();
    let manifest_cid = store
        .persist_archive_manifest("archive", &manifest, 1, &memory)
        .unwrap();
    store.prune_orphan_blobs().unwrap();
    let store = LocalCasStore::new(store.root());
    let select = || ArchivedOriginalSelection {
        pin_scope: "archive",
        wal_scope: scope,
        manifest_cid,
        maximum_segments: 1,
        segment_index: 1,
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
    assert_eq!(seen, 2);
    assert_eq!(
        endpoint,
        ArchivedOriginalEndpoint {
            tick: 2,
            ledger,
            canonical_roots_digest: *blake3::hash(&previous_roots).as_bytes(),
            state_root: [6; 32],
            receipts_root: [10; 32]
        }
    );
    let mut wrong_segment = manifest.segments()[0];
    wrong_segment.end_receipts_root = [99; 32];
    let wrong_manifest =
        ArchiveManifestV1::new(scope.scope_digest(), [4; 32], None, vec![wrong_segment]).unwrap();
    let wrong_cid = store
        .persist_archive_manifest("archive", &wrong_manifest, 1, &memory)
        .unwrap();
    let wrong_selection = ArchivedOriginalSelection {
        manifest_cid: wrong_cid,
        ..select()
    };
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
    assert_eq!(provisional, 1);
    let foreign = ArchivedOriginalParent {
        canonical_roots_digest: [0; 32],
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
}
