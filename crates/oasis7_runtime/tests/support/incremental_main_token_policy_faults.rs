use super::*;
#[path = "incremental_overlay_faults_harness.rs"]
mod faults_harness;
use faults_harness::{FaultChangeKind, run_overlay_getter_and_put_faults};

#[test]
fn getter_independently_bounds_noop_and_real_put_failures_abort_prior_success() {
    let column = MainTokenConfigColumnV1::Decimals;
    run_overlay_getter_and_put_faults(
        "main token policy after physical put",
        (4096, 2 << 20),
        |store, memory| seed(store, memory, &source()),
        |roots, ctx| {
            let family = qualify_main_token_policy_family_v1(
                roots,
                ctx,
                &mut scan(),
                &mut scan(),
                &mut 8192,
                165,
            )
            .unwrap();
            open_qualified_main_token_policy_record_v1(
                MainTokenPolicyKeyV1::Config,
                roots,
                &family,
                ctx,
            )
            .unwrap()
            .unwrap()
        },
        |qualification, kind, overlay, write, guard, live| {
            let (expected, after) = match kind {
                FaultChangeKind::InitialReset | FaultChangeKind::WrongExpected => (
                    MainTokenPolicyValueRefV1::U64(255),
                    MainTokenPolicyValueRefV1::U64(0),
                ),
                FaultChangeKind::NoopZero => (
                    MainTokenPolicyValueRefV1::U64(0),
                    MainTokenPolicyValueRefV1::U64(0),
                ),
                FaultChangeKind::Mutate(mode) => (
                    MainTokenPolicyValueRefV1::U64(0),
                    MainTokenPolicyValueRefV1::U64(100 + mode as u64),
                ),
                FaultChangeKind::WrongDomain => (
                    MainTokenPolicyValueRefV1::U64(0),
                    MainTokenPolicyValueRefV1::Text("wrong domain"),
                ),
            };
            change_qualified_main_token_policy_cell_v1(
                MainTokenPolicyCellChangeV1 {
                    key: MainTokenPolicyKeyV1::Config,
                    cell: MainTokenPolicyCellV1::Config(column),
                    qualification,
                    expected,
                    after,
                    max_pending_node_bytes: 4 << 20,
                    max_current_payload_bytes: 165,
                },
                overlay,
                write,
                guard,
                live,
            )
        },
        |proof, overlay, guard, live| {
            assert_eq!(
                read_qualified_main_token_policy_cell_overlay_v1(
                    MainTokenPolicyCellRequestV1 {
                        key: MainTokenPolicyKeyV1::Config,
                        cell: MainTokenPolicyCellV1::Config(column),
                        qualification: proof,
                    },
                    overlay,
                    165,
                    &mut std::io::sink(),
                    guard,
                    live,
                )
                .unwrap(),
                MainTokenPolicyValueV1::Unsigned(0)
            );
        },
    );
}
