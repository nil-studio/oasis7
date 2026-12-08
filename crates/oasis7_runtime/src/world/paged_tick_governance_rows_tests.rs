use super::*;
use crate::world::paged_actions::tests::{quota, work};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::{control_page_cbor::ControlPageContext, manifest::Manifest};

fn manifest(version: u64, label: &str) -> Manifest {
    Manifest {
        version,
        content: serde_json::json!({"settings": {"label": label}}),
    }
}

#[test]
fn manifest_reads_latest_owner_and_replacement_drops_old_value_before_its_fee() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut page_quota = quota();
    let mut ctx =
        ControlPageContext::new(&memory, &mut page_quota, work(), 1_000_000, || false).unwrap();
    let base = crate::world::World::new();
    let other = crate::world::World::new();
    let mut rows = GovernanceRows::new(&base, &mut ctx).unwrap();
    let context_bytes = memory.used();

    assert!(rows.projection_base_matches(&base));
    assert!(!rows.projection_base_matches(&other));
    assert!(std::ptr::eq(
        rows.manifest(&mut ctx).unwrap(),
        base.manifest()
    ));

    let first = manifest(2, "first");
    let first_owner = ctx
        .clone_tick_world_manifest_graph(&first, 1 << 18)
        .unwrap();
    rows.contribute_manifest(first_owner, &mut ctx).unwrap();
    let after_first = memory.used();
    assert!(after_first > context_bytes);
    assert_eq!(rows.manifest(&mut ctx).unwrap(), &first);

    let second = manifest(3, "second\n\"escaped\"");
    let second_owner = ctx
        .clone_tick_world_manifest_graph(&second, 1 << 18)
        .unwrap();
    let both_owners = memory.used();
    rows.contribute_manifest(second_owner, &mut ctx).unwrap();
    assert!(memory.used() < both_owners);
    assert_eq!(rows.manifest(&mut ctx).unwrap(), &second);

    drop(rows);
    assert_eq!(memory.used(), context_bytes);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn foreign_pool_owner_is_rejected_and_latest_manifest_remains_unchanged() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let foreign_memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut page_quota = quota();
    let mut ctx =
        ControlPageContext::new(&memory, &mut page_quota, work(), 1_000_000, || false).unwrap();
    let base = crate::world::World::new();
    let mut rows = GovernanceRows::new(&base, &mut ctx).unwrap();
    let first = manifest(2, "kept");
    let first_owner = ctx
        .clone_tick_world_manifest_graph(&first, 1 << 18)
        .unwrap();
    rows.contribute_manifest(first_owner, &mut ctx).unwrap();

    let mut foreign_quota = quota();
    let mut foreign_ctx = ControlPageContext::new(
        &foreign_memory,
        &mut foreign_quota,
        work(),
        1_000_000,
        || false,
    )
    .unwrap();
    let foreign_context_bytes = foreign_memory.used();
    let rejected = manifest(9, "foreign");
    let foreign_owner = foreign_ctx
        .clone_tick_world_manifest_graph(&rejected, 1 << 18)
        .unwrap();
    assert!(foreign_memory.used() > foreign_context_bytes);

    assert!(
        rows.contribute_manifest(foreign_owner, &mut foreign_ctx)
            .is_err()
    );
    assert_eq!(foreign_memory.used(), foreign_context_bytes);
    assert_eq!(rows.manifest(&mut ctx).unwrap(), &first);

    drop(rows);
    drop(foreign_ctx);
    assert_eq!(foreign_memory.used(), 0);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn failed_work_admission_refunds_the_consumed_manifest_owner() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let base = crate::world::World::new();

    let mut setup_quota = quota();
    let mut setup_ctx =
        ControlPageContext::new(&memory, &mut setup_quota, work(), 1_000_000, || false).unwrap();
    let mut rows = GovernanceRows::new(&base, &mut setup_ctx).unwrap();
    drop(setup_ctx);

    let candidate = manifest(4, "must refund");
    let owner = {
        let mut owner_quota = quota();
        let mut owner_ctx =
            ControlPageContext::new(&memory, &mut owner_quota, work(), 1_000_000, || false)
                .unwrap();
        owner_ctx
            .clone_tick_world_manifest_graph(&candidate, 1 << 18)
            .unwrap()
    };
    let funded_owner_bytes = memory.used();

    let mut limited_work = work();
    limited_work.visits_remaining = 0;
    limited_work.bytes_remaining = 0;
    let mut limited_quota = quota();
    let mut limited_ctx =
        ControlPageContext::new(&memory, &mut limited_quota, limited_work, 1_000_000, || {
            false
        })
        .unwrap();
    let limited_context_bytes = memory.used() - funded_owner_bytes;

    assert!(rows.contribute_manifest(owner, &mut limited_ctx).is_err());
    assert_eq!(memory.used(), limited_context_bytes);
    drop(limited_ctx);
    assert_eq!(memory.used(), 0);

    drop(rows);
    assert_eq!(memory.used(), 0);
}
