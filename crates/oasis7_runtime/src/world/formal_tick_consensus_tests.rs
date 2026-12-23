//! Mechanical retention/restore tests use explicit cfg(test) parent tokens.
//! They do not attest external authority or provider trust.
use super::*;
#[test]
fn formal_tick_prefix_keeps_bounded_hot_tail_restores_and_queries_original_records() {
    let mut world = World::new();
    world.initialize_empty_formal_history().unwrap();
    let nodes = SharedMemoryNodes::default();
    attach_test_parent(&mut world, Arc::new(nodes.clone()));
    world.step().unwrap();
    let original = world.latest_tick_consensus_record().unwrap().clone();
    for _ in 0..74 {
        attach_test_parent(&mut world, Arc::new(nodes.clone()));
        world.step().unwrap();
        let plan = world.prepare_formal_retention_candidate().unwrap();
        persist_retention_delta(&nodes, &plan);
        world.apply_formal_retention_plan(&plan).unwrap();
    }
    assert_eq!(world.tick_consensus_record_count(), 75);
    assert_eq!(world.tick_consensus_records().len(), 32);
    assert_eq!(
        world.read_tick_consensus_record(1).unwrap(),
        Some(original.clone())
    );
    assert_eq!(
        world
            .read_tick_consensus_at_tick(original.block.header.tick)
            .unwrap(),
        Some(original.clone())
    );
    let snapshot = world.snapshot();
    assert_eq!(snapshot.tick_consensus_archived_record_count, 43);
    assert_eq!(snapshot.tick_consensus_total_record_count, 75);
    let bytes = serde_cbor::to_vec(&snapshot).unwrap();
    let parent = crate::world::formal_parent_test_support::verified_parent_for_snapshot(&bytes);
    assert_tick_consensus_err(
        &World::from_snapshot(snapshot.clone(), world.journal.clone()),
        "World::from_snapshot(snapshot.clone(), world.journal.clone())",
    );
    let restored = World::from_verified_formal_snapshot(
        snapshot.clone(),
        world.journal.clone(),
        parent.clone(),
        Arc::new(nodes.clone()),
    )
    .unwrap();
    assert_eq!(restored.tick_consensus_records().len(), 32);
    assert_eq!(
        restored.read_tick_consensus_record(1).unwrap(),
        Some(original)
    );
    assert_tick_consensus_err(
        &World::from_verified_formal_snapshot(
            snapshot.clone(),
            world.journal.clone(),
            parent.clone(),
            Arc::new(EmptyNodes),
        ),
        "World::from_verified_formal_snapshot( snapshot.clone(), world.journal...",
    );
    assert_tick_consensus_err(
        &World::from_verified_formal_snapshot(
            snapshot,
            world.journal.clone(),
            parent,
            Arc::new(CorruptNodes),
        ),
        "World::from_verified_formal_snapshot( snapshot, world.journal.clone()...",
    );
}
#[test]
fn formal_tick_prefix_rejects_rewritten_qualified_record_before_archive() {
    let mut world = World::new();
    world.initialize_empty_formal_history().unwrap();
    let nodes = SharedMemoryNodes::default();
    for _ in 0..35 {
        world.step().unwrap();
    }
    attach_test_parent(&mut world, Arc::new(nodes.clone()));
    let parent = world
        .formal_history_reader
        .as_ref()
        .unwrap()
        .parent
        .clone()
        .unwrap();
    world.step().unwrap();
    world.tick_consensus_records[0]
        .certificate
        .signatures
        .clear();
    assert_tick_consensus_err(
        &world.prepare_formal_tick_consensus_archive(&parent, &nodes),
        "world .prepare_formal_tick_consensus_archive(&parent, &nodes)",
    );
}

fn assert_tick_consensus_err<T, E: std::fmt::Debug>(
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
