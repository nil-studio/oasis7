use super::*;
#[allow(clippy::duplicate_mod)]
#[path = "incremental_put_fault_harness.rs"]
mod put_fault_harness;

#[test]
fn real_scalar_and_rootref_put_failures_poison_successful_prefix() {
    use RuntimeSchedulerControlValueRefV1 as V;
    put_fault_harness::run_put_fault_suite(
        (
            4,
            StateNamespaceV1::Scheduler,
            "after real scheduler typed put",
        ),
        (physical(), logical(), limits(), state_error),
        || {
            let dir = Directory::new();
            let ops = dir.0.join("ops");
            (dir, ops)
        },
        seed,
        |roots, ctx| {
            let family = qualify_runtime_scheduler_controls_v1(
                roots,
                ctx,
                &mut scan(),
                &mut scan(),
                &mut 1000,
                32,
            )
            .unwrap();
            let routing = open_qualified_runtime_routing_v1(roots, &family, ctx).unwrap();
            (family, routing)
        },
        |(family, _), overlay, write, live| {
            let guard = overlay.transaction.guard();
            assert!(
                change_qualified_runtime_scheduler_scalar_v1(
                    RuntimeSchedulerScalarChangeV1 {
                        field: RuntimeSchedulerScalarV1::PendingEffectsEvicted,
                        qualification: family,
                        expected: V::U64(0),
                        after: V::U64(1),
                        max_current_payload_bytes: 8,
                    },
                    overlay,
                    write,
                    &guard,
                    live,
                )
                .unwrap()
            );
        },
        |mode, (family, routing), overlay, write, guard, live| {
            if mode < 2 {
                change_qualified_runtime_scheduler_scalar_v1(
                    RuntimeSchedulerScalarChangeV1 {
                        field: RuntimeSchedulerScalarV1::MaxPendingActions,
                        qualification: family,
                        expected: V::U64(usize::MAX as u64),
                        after: V::U64(0),
                        max_current_payload_bytes: 8,
                    },
                    overlay,
                    write,
                    guard,
                    live,
                )
                .map(|_| ())
            } else {
                change_qualified_runtime_routing_column_v1(
                    RuntimeRoutingChangeV1 {
                        column: RuntimeRoutingColumnV1::RoutingCount,
                        family,
                        qualification: routing,
                        expected: V::U64(29),
                        after: V::U64(30),
                        max_pending_node_bytes: 4 << 20,
                    },
                    overlay,
                    write,
                    guard,
                    live,
                )
                .map(|_| ())
            }
        },
    );
}
