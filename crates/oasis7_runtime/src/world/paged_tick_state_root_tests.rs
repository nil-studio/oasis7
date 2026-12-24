use super::*;
use crate::WorldEventBody;
use crate::world::paged_actions::tests::{
    bootstrap, limits, owner_world, pages, parent, quota, work,
};
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::manifest::{Manifest, ManifestUpdate};

#[test]
fn paid_prefix_root_matches_native_clock_and_latest_manifest() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let pages = pages(&memory);
    let owner = bootstrap(World::new(), &pages);
    let mut quota = quota();
    let mut ctx =
        ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, || false).unwrap();
    let owner = owner
        .bootstrap_effects(&mut pages.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap();
    let before = owner.roots().clone();
    let mut tx =
        ExecutionTransaction::begin(parent(before.clone()), [8; 32], &pages, &memory, limits())
            .unwrap();
    let mut sink = pages.clone();
    let control =
        IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 8 << 20).unwrap();
    let mut frame = TickFrame::begin(&owner, &control).unwrap();
    let mut hot = owner_world(&owner).clone();
    hot.state.time = frame.clock.time();
    {
        let root = frame.prefix_state_root(8 << 20).unwrap();
        assert_eq!(&*root, &hot.current_state_root_hash().unwrap());
        assert_ne!(
            &*root,
            &owner_world(&owner).current_state_root_hash().unwrap()
        );
    }

    let ledger = crate::MaterialLedgerId::agent("raw-material-owner");
    let raw = control
        .with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                frame
                    .materials
                    .prepare_raw_agent_material_write(&ledger, "ore", 0, 8 << 20, ctx)
            })
        })
        .unwrap();
    raw.apply(&mut frame.materials);
    hot.state
        .material_ledgers
        .entry(ledger)
        .or_default()
        .insert("ore".into(), 0);
    {
        let root = frame.prefix_state_root(8 << 20).unwrap();
        assert_eq!(&*root, &hot.current_state_root_hash().unwrap());
    }

    let manifest = Manifest {
        version: 101,
        content: serde_json::json!({"events": [{"rule": "new state"}]}),
    };
    let update = ManifestUpdate {
        manifest_hash: oasis7_world_state::util::hash_json(&manifest).unwrap(),
        manifest,
    };
    let expected = hot
        .append_event(WorldEventBody::ManifestUpdated(update.clone()), None)
        .unwrap();
    assert_eq!(
        frame.publish_governed_manifest(&update, 8 << 20).unwrap(),
        expected
    );
    {
        let root = frame.prefix_state_root(8 << 20).unwrap();
        assert!(root.uses_budget(&memory));
        assert_eq!(&*root, &hot.current_state_root_hash().unwrap());
    }
    assert_eq!(owner.roots(), &before);
    assert_paged_tick_state_root_err(&frame.prefix_state_root(1), "frame.prefix_state_root(1)");
    control.with_io(|tx, _, _, ctx| {
        assert!(ctx.is_poisoned());
        assert_paged_tick_state_root_err(
            &tx.contribute(|_| Ok::<_, PagedActionError>(())),
            "tx.contribute(|_| Ok::<_, PagedActionError>(()))",
        );
    });
    drop(frame);
    drop(control);
    drop(tx);
    drop(ctx);
    drop(owner);
    drop(sink);
    drop(pages);
    assert_eq!(memory.used(), 0);
}

fn assert_paged_tick_state_root_err<T, E: std::fmt::Debug>(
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
