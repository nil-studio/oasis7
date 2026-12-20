use super::*;
#[allow(clippy::duplicate_mod)]
#[path = "incremental_put_fault_harness.rs"]
mod put_fault_harness;

#[test]
fn capability_real_put_and_admission_failures_poison_successful_prefix() {
    use RuntimeCapabilityValueRefV1 as V;
    let key = RuntimeCapabilityRecordKeyV1 {
        kind: RuntimeCapabilityRecordKindV1::Budget,
        id: "agent-key",
    };
    put_fault_harness::run_put_fault_suite(
        (
            6,
            StateNamespaceV1::Authorization,
            "after real capability typed put",
        ),
        (physical(), logical(), limits(), state_error),
        || {
            let dir = Directory::new();
            let ops = dir.0.join("ops");
            (dir, ops)
        },
        seed,
        |roots, ctx| {
            let family = qualify_runtime_capability_family_v1(
                roots,
                ctx,
                &mut scan(),
                &mut scan(),
                &mut 1000,
                165,
            )
            .unwrap();
            open_qualified_runtime_capability_record_v1(key, roots, &family, ctx)
                .unwrap()
                .unwrap()
        },
        |budget, overlay, write, live| {
            let guard = overlay.transaction.guard();
            *budget = change_qualified_runtime_capability_cell_v1(
                RuntimeCapabilityPointChangeV1 {
                    request: RuntimeCapabilityPointRequestV1 {
                        key,
                        column: RuntimeCapabilityColumnV1::RemainingUnits,
                        qualification: budget,
                    },
                    expected: V::Signed(i64::MIN),
                    after: V::Signed(17),
                    max_current_payload_bytes: 165,
                    max_pending_node_bytes: 4 << 20,
                },
                overlay,
                write,
                &guard,
                live,
            )
            .unwrap()
            .unwrap();
        },
        |mode, budget, overlay, write, guard, live| {
            let column = if mode == 4 {
                RuntimeCapabilityColumnV1::State
            } else {
                RuntimeCapabilityColumnV1::ReservedUnits
            };
            change_qualified_runtime_capability_cell_v1(
                RuntimeCapabilityPointChangeV1 {
                    request: RuntimeCapabilityPointRequestV1 {
                        key,
                        column,
                        qualification: budget,
                    },
                    expected: V::Signed(0),
                    after: V::Signed(1),
                    max_current_payload_bytes: 165,
                    max_pending_node_bytes: 4 << 20,
                },
                overlay,
                write,
                guard,
                live,
            )
            .map(|_| ())
        },
    );
}
