use super::{base, certificate, revoke};
use crate::stage_s1::{
    anchored_writer::{AnchorRecoveryWork, AnchoredWriter, WalFence, WalScope},
    dedup_table::DedupTable,
    sequencer::LocalFlockSequencer,
};
use crate::world::{
    paged_actions::tests::{Pages, bootstrap_with_roots, limits, pages, quota, work},
    stage_s1_batch::{FactoryGenesis, FactoryInput, FactoryParent, FactoryProfile, FactoryStorage},
};
use oasis7_cas::{LocalCasStore, verified_retention::VerifiedAssetScope};
use oasis7_formal_protocol::incremental_execution::RootSetV1;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use oasis7_world_state::{
    control_page_cbor::{ControlPageContext, StageS1OriginalLimits},
    session_delegation::SessionAuthorityOriginal,
};
use std::{
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

struct Storage(Pages);

impl FactoryStorage for Storage {
    type Visible<'a> = Pages;
    type Sink<'a> = Pages;

    fn visible<'a>(&'a mut self, _: &'a AtomicBool) -> Self::Visible<'a> {
        self.0.clone()
    }

    fn begin<'a>(
        &'a mut self,
        _: &'a AtomicBool,
        _: &'a mut dyn FnMut() -> bool,
    ) -> std::io::Result<Self::Sink<'a>> {
        Ok(self.0.clone())
    }

    fn finish(_: Self::Sink<'_>) -> std::io::Result<()> {
        Ok(())
    }
}

struct Directory(PathBuf);

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn authority_only_standalone_batches_return_receipts_and_recover_without_advancing_clock() {
    let world = base();
    let cert = certificate(&world, 72, 0);
    let revocation = revoke(&cert);
    let certificate = cert.encode();
    let clock = world.state.time;
    let actions = world.next_action_id;
    let world_scope = WalScope::new(
        &world.chain_resource_manifest.world_id,
        world
            .chain_resource_manifest
            .genesis_ref
            .as_deref()
            .unwrap(),
    )
    .unwrap();
    let directory = Directory(
        std::env::temp_dir().join(format!("o7-authority-only-batch-{}", std::process::id())),
    );
    let lock = LocalFlockSequencer::acquire(&directory.0).unwrap();
    let fence = || WalFence::Local(&lock);
    let wal = directory.0.join("wal");
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let pages = pages(&memory);
    let mut storage = Storage(pages.clone());
    let assets = VerifiedAssetScope::create_new(
        LocalCasStore::new(directory.0.join("cas")),
        &memory,
        cert.world_id,
    )
    .unwrap();
    let mut roots =
        RootSetV1::empty(world.chain_resource_manifest.world_id.clone(), [9; 32]).unwrap();
    roots.simulation_tick = clock;
    let bootstrap = || {
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        bootstrap_with_roots(world.clone(), &pages, &roots)
            .bootstrap_effects(&mut pages.clone(), &mut ctx)
            .ok()
            .unwrap()
    };
    let mut runtime = bootstrap();
    let cancelled = AtomicBool::new(false);
    let profile = || FactoryProfile {
        transaction: limits(),
        original: StageS1OriginalLimits {
            payload_bytes: 2 << 20,
            metadata_bytes: 1 << 20,
            event_bytes: 1 << 20,
        },
        maximum_owned: 8 << 20,
        executable: WorkerExecutableV1::FixturePath(Path::new("no-authority-only-worker")),
        worker: WorkerLimitsV1 {
            address_space_bytes: 8 << 20,
            max_request_bytes: 8 << 20,
            max_output_bytes: 8 << 20,
            wall_time_ms: 1000,
        },
        cancelled: &cancelled,
    };
    let mut writer = AnchoredWriter::create_genesis(&wal, world_scope, [0; 32], fence()).unwrap();
    let mut binding = writer
        .qualify_intent_append(fence(), |_, _| Ok(()))
        .unwrap()
        .tip()
        .dedup_binding();
    let mut table = DedupTable::new_paid(&memory).unwrap();

    for authority in [
        &[][..],
        &[SessionAuthorityOriginal::Register(&certificate)][..],
    ] {
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        assert!(
            runtime
                .prepare_stage_s1_batch(
                    FactoryParent {
                        append: writer
                            .qualify_intent_append(fence(), |_, _| Ok(()))
                            .unwrap(),
                        fence: fence(),
                        binding: &mut binding,
                        table: &mut table,
                    },
                    FactoryInput {
                        authority,
                        wires: &[],
                        assets: &assets
                    },
                    profile(),
                    &mut storage,
                    &mut ctx,
                )
                .is_err()
        );
        assert_eq!(writer.last_tick(), 0);
    }
    for (index, original) in [
        SessionAuthorityOriginal::Register(&certificate),
        SessionAuthorityOriginal::Revoke(&revocation),
    ]
    .into_iter()
    .enumerate()
    {
        let tick = index as u64 + 1;
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let receipts = runtime
            .prepare_stage_s1_authority_batch(
                FactoryParent {
                    append: writer
                        .qualify_intent_append(fence(), |_, _| Ok(()))
                        .unwrap(),
                    fence: fence(),
                    binding: &mut binding,
                    table: &mut table,
                },
                FactoryInput {
                    authority: &[original],
                    wires: &[],
                    assets: &assets,
                },
                profile(),
                &mut storage,
                &mut ctx,
            )
            .unwrap();
        assert_eq!(receipts.len(), 1);
        let receipt = &receipts[0];
        assert_eq!(receipt.actor_pubkey, cert.actor_id);
        assert_eq!(receipt.commit_tick.get(), tick);
        assert_eq!(receipt.session_epoch, index as u32);
        assert!(!receipt.repeated);
        let event = runtime.state().world.journal.events.last().unwrap();
        assert_eq!(event.time, clock);
        assert_eq!(
            ctx.canonical_sha256(event).unwrap().as_str(),
            hex::encode(receipt.receipt_hash)
        );
        assert_eq!(runtime.roots().simulation_tick, clock);
        assert_eq!(runtime.roots().height, tick);
        assert_eq!(runtime.state().world.next_action_id, actions);
        assert_eq!(writer.last_tick(), tick);
        assert_eq!(binding.tick, tick);
        assert!(table.slots().is_empty());
    }
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut recovery_work = AnchorRecoveryWork {
        metadata_ops: 100_000,
        frames: 16,
        bytes: 32 << 20,
    };
    drop(writer);
    let recovered = bootstrap()
        .recover_stage_s1_batches(
            FactoryGenesis {
                directory: &wal,
                scope: world_scope,
                fence: fence(),
                work: &mut recovery_work,
            },
            profile,
            &mut storage,
            &mut ctx,
        )
        .unwrap();
    assert_eq!(recovered.writer.last_tick(), 2);
    assert_eq!(recovered.binding, binding);
    assert!(recovered.table.slots().is_empty());
    assert_eq!(recovered.runtime.roots(), runtime.roots());
    assert_eq!(
        recovered.runtime.state().world.journal,
        runtime.state().world.journal
    );
    let authority = recovered
        .runtime
        .state()
        .world
        .stage_s1_session_authority(cert.world_id, cert.actor_id, 2)
        .unwrap()
        .unwrap();
    assert!(!authority.active);
    assert_eq!(authority.active_session_epoch, 1);
}
