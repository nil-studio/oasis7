use super::*;
#[path = "incremental_final_root_put_harness.rs"]
mod put_harness;
use put_harness::{FinalRootPutConfig, run_final_real_root_put_case};

fn exercise(compression: PageCompression) {
    let key = FactoryAuthorityRecordKeyV1 {
        kind: FactoryAuthorityRecordKindV1::Site,
        id: " outer-site\0界 ",
    };
    run_final_real_root_put_case(
        compression,
        FinalRootPutConfig {
            namespace: StateNamespaceV1::Business,
            use_read_memo_fast: true,
            initial_expected_u64: u64::MAX,
            label: "factory",
        },
        |store, memory| {
            let top = seed(&source(), store, memory);
            let mut roots = RootSetV1::empty("factory-final-put".into(), [0x84; 32]).unwrap();
            roots.state[0] = top;
            roots
        },
        |roots, ctx| {
            let family = qualify_factory_authority_family_v1(
                roots,
                ctx,
                &mut scan(),
                &mut scan(),
                &mut 8192,
                165,
            )
            .unwrap();
            open_qualified_factory_authority_record_v1(key, roots, &family, ctx)
                .unwrap()
                .unwrap()
        },
        |qualification, expected, after, read, write, guard, live| {
            change_qualified_factory_authority_cell_v1(
                FactoryAuthorityCellChangeV1 {
                    key,
                    cell: FactoryAuthorityCellV1::AuthorityRevision,
                    qualification,
                    expected: Some(FactoryAuthorityCellValueRefV1::U64(expected)),
                    after: Some(FactoryAuthorityCellValueRefV1::U64(after)),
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
