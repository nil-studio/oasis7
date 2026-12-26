use super::*;
#[path = "incremental_overlay_faults_harness.rs"]
mod faults_harness;
use faults_harness::{FaultChangeKind, run_overlay_getter_and_put_faults};

#[test]
fn getter_independently_bounds_noop_and_real_put_failures_abort_prior_success() {
    let column = FixedEconomyColumnV1::TotalSupply;
    run_overlay_getter_and_put_faults(
        "fixed economy after physical put",
        (1024, 4096),
        seed,
        |roots, ctx| {
            let family =
                qualify_fixed_economy_family_v1(roots, ctx, &mut scan(), &mut scan(), &mut 1000)
                    .unwrap();
            open_qualified_fixed_economy_record_v1(
                FixedEconomyFieldV1::MainTokenSupply,
                roots,
                &family,
                ctx,
            )
            .unwrap()
        },
        |qualification, kind, overlay, write, guard, live| {
            let (expected, after) = match kind {
                FaultChangeKind::InitialReset | FaultChangeKind::WrongExpected => (
                    FixedEconomyValueV1::U128(u128::from(u64::MAX)),
                    FixedEconomyValueV1::U128(0),
                ),
                FaultChangeKind::NoopZero => {
                    (FixedEconomyValueV1::U128(0), FixedEconomyValueV1::U128(0))
                }
                FaultChangeKind::Mutate(mode) => (
                    FixedEconomyValueV1::U128(0),
                    FixedEconomyValueV1::U128(1000 + mode as u128),
                ),
                FaultChangeKind::WrongDomain => (
                    FixedEconomyValueV1::U128(0),
                    FixedEconomyValueV1::Bool(true),
                ),
            };
            change_qualified_fixed_economy_cell_v1(
                FixedEconomyCellChangeV1 {
                    column,
                    qualification,
                    expected,
                    after,
                    max_pending_node_bytes: 4 << 20,
                },
                overlay,
                write,
                guard,
                live,
            )
        },
        |proof, overlay, guard, live| {
            assert_eq!(
                read_qualified_fixed_economy_overlay_v1(
                    FixedEconomyCellRequestV1 {
                        column,
                        qualification: proof,
                    },
                    overlay,
                    guard,
                    live,
                )
                .unwrap(),
                FixedEconomyValueV1::U128(0)
            );
        },
    );
}
