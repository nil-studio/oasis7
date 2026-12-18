use super::*;
#[path = "incremental_final_root_put_harness.rs"]
mod put_harness;
use put_harness::{FinalRootPutConfig, run_final_real_root_put_case};

fn exercise(compression: PageCompression) {
    let key = GovernanceRecordKeyV1 {
        kind: GovernanceRecordKindV1::Proposal,
        id: " outer proposal ",
    };
    let cell = GovernanceCellV1::Column(GovernanceColumnV1::WinningWeight);
    run_final_real_root_put_case(
        compression,
        FinalRootPutConfig {
            namespace: StateNamespaceV1::Authorization,
            use_read_memo_fast: false,
            initial_expected_u64: u64::MAX,
            label: "governance",
        },
        |store, memory| seed(store, memory, &source()),
        |roots, ctx| {
            let family = qualify_governance_family_v1(
                roots,
                ctx,
                &mut work().scan,
                &mut work().scan,
                &mut 8192,
                165,
            )
            .unwrap();
            open_qualified_governance_record_v1(key, roots, &family, ctx)
                .unwrap()
                .unwrap()
        },
        |qualification, expected, after, read, write, guard, live| {
            change_qualified_governance_cell_v1(
                GovernanceCellChangeV1 {
                    key,
                    cell,
                    qualification,
                    expected: Some(GovernanceValueRefV1::U64(expected)),
                    after: Some(GovernanceValueRefV1::U64(after)),
                    max_current_payload_bytes: 8,
                    max_pending_node_bytes: 4 << 20,
                },
                read,
                write,
                guard,
                live,
            )
        },
    );
}

#[test]
fn final_real_root_put_cancel_or_failure_never_seals_successful_prefix() {
    exercise(PageCompression::Raw);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn final_real_root_put_cancel_or_failure_never_seals_successful_prefix_zstd() {
    exercise(PageCompression::Zstd);
}
