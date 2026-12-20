use super::scheduler_fixture::*;
#[allow(clippy::duplicate_mod)]
#[path = "incremental_scaling_and_genesis_harness.rs"]
mod scaling_harness;
#[allow(clippy::duplicate_mod)]
#[path = "incremental_unchanged_value_scaling_harness.rs"]
mod unchanged_harness;

pub(crate) fn exercise_unchanged_cursor(sizes: &[usize]) {
    let mut samples = Vec::new();
    for &length in sizes {
        let directory = Directory::new();
        let path = directory.0.join("scale");
        let original = "c".repeat(length);
        let memory = MemoryBudget::new(24 << 20, 4 << 20).unwrap();
        let store =
            IncrementalPageStore::create(&path, memory.clone(), PageCompression::Raw).unwrap();
        let roots = seed_cursor(&store, &memory, Some(&original));
        drop(original);
        let recovery = store
            .state_session(physical(), MemoryClass::Recovery)
            .unwrap();
        let recovered_values = store.value_session(physical());
        let (mut io, mut keys) = (logical(), unchanged_harness::default_key_budget());
        let mut bootstrap = read_ctx!(
            roots
                .state
                .iter()
                .find(|r| r.namespace == StateNamespaceV1::Scheduler)
                .unwrap(),
            &recovery,
            &recovered_values,
            &memory,
            MemoryClass::Recovery,
            &mut io,
            &mut keys
        );
        bootstrap.record_bytes = 4096.max(length as u64 + 4096);
        let family = qualify_runtime_scheduler_controls_v1(
            &roots,
            &mut bootstrap,
            &mut scan(),
            &mut scan(),
            &mut 1000,
            length as u64,
        )
        .unwrap();
        let family =
            readmit_runtime_scheduler_controls_ordinary_v1(&family, &roots, &memory, || false)
                .unwrap();
        let cursor = WorldFieldKeyV1::new(
            FieldDescriptor {
                owner: FieldOwner::Runtime,
                name: "scheduler_cursor",
                shape: FieldShape::Value,
                destination: FieldDestination::State(StateNamespaceV1::Scheduler),
            },
            WorldFieldRecordKindV1::Entry,
            Some(*blake3::hash(b"oasis7.iws.semantic-key.v1\0\0").as_bytes()),
        )
        .unwrap();
        let old = roots
            .state
            .iter()
            .find(|r| r.namespace == StateNamespaceV1::Scheduler)
            .unwrap()
            .get(cursor.as_bytes(), &recovery)
            .unwrap()
            .unwrap();

        let (sender, recv, max_read, (sr, sb, rr, rb)) =
            unchanged_harness::run_structural_unchanged_step(
                (&store, &memory, &roots),
                (
                    StateNamespaceV1::Scheduler,
                    old,
                    "unchanged cursor root read forbidden",
                ),
                ("scheduler", "cursor", length),
                (physical(), logical(), limits(), state_error),
                |overlay, write, guard, live| {
                    assert!(
                        change_qualified_runtime_scheduler_scalar_v1(
                            RuntimeSchedulerScalarChangeV1 {
                                field: RuntimeSchedulerScalarV1::MaxPendingActions,
                                qualification: &family,
                                expected: RuntimeSchedulerControlValueRefV1::U64(usize::MAX as u64),
                                after: RuntimeSchedulerControlValueRefV1::U64(0),
                                max_current_payload_bytes: 165,
                            },
                            overlay,
                            write,
                            guard,
                            live,
                        )
                        .unwrap()
                    );
                },
                |verifier, record, ctx| {
                    accept_runtime_scheduler_controls_transition_v1(
                        &family, verifier, record, ctx, &mut 128, 165,
                    )
                    .unwrap()
                    .validate_binding(&record.after.digest().unwrap())
                    .unwrap();
                },
            );
        samples.push((sender, recv, max_read, sr, sb, rr, rb));
    }
    unchanged_harness::assert_uniform_samples(&samples, "fixed delta");
}
