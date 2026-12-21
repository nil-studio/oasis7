use super::*;
#[path = "incremental_source_carriers_harness.rs"]
mod carriers_harness;
use carriers_harness::{
    CarrierTransferCtx, SourceCarriersTransfer, run_source_carriers_case,
    run_typed_transfer_state_contract_case,
};
use oasis7_distfs_incremental::incremental_page_store::ValuePageSession;

struct FactoryAuthorityCarriers;

impl SourceCarriersTransfer for FactoryAuthorityCarriers {
    const NAMESPACE: StateNamespaceV1 = StateNamespaceV1::Business;
    const USE_READ_MEMO_FAST: bool = true;
    const LABEL: &'static str = "factory";

    fn seed(&self, store: &IncrementalPageStore, memory: &MemoryBudget) -> RootSetV1 {
        let top = seed(&source(), store, memory);
        let mut roots = RootSetV1::empty("factory-carrier".into(), [0x86; 32]).unwrap();
        roots.state[0] = top;
        roots
    }

    fn transfer_pages<M: MerkleNodeReader, R: ValueNodeReader>(
        &self,
        roots: &RootSetV1,
        context: &mut CarrierTransferCtx<'_, M, R>,
        sink: &mut ValuePageSession<'_>,
    ) -> Result<(), ValueTreeError> {
        transfer_factory_authority_family_pages_v1(
            roots,
            context,
            &mut FactoryAuthorityPagesWorkV1 {
                outer_scan: &mut scan(),
                inner_scan: &mut scan(),
                cells: &mut 100_000,
                max_payload_bytes: 165,
                max_pages: 16_384,
            },
            sink,
        )
        .map(|_| ())
    }
}

#[test]
fn source_carriers_require_caller_pool_and_full_capacity() {
    let key = FactoryAuthorityRecordKeyV1 {
        kind: FactoryAuthorityRecordKindV1::Site,
        id: " outer-site\0界 ",
    };
    let cell = FactoryAuthorityCellV1::AuthorityRevision;
    run_source_carriers_case(
        &FactoryAuthorityCarriers,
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
        |base, overlay, write, guard, live| {
            change_qualified_factory_authority_cell_v1(
                FactoryAuthorityCellChangeV1 {
                    key,
                    cell,
                    qualification: base,
                    expected: Some(FactoryAuthorityCellValueRefV1::U64(u64::MAX)),
                    after: Some(FactoryAuthorityCellValueRefV1::U64(18)),
                    max_current_payload_bytes: 165,
                    max_pending_node_bytes: 4 << 20,
                },
                overlay,
                write,
                guard,
                live,
            )
            .unwrap()
            .unwrap()
        },
        |proof, overlay, guard, live| {
            read_qualified_factory_authority_cell_overlay_v1(
                FactoryAuthorityCellRequestV1 {
                    key,
                    cell,
                    qualification: proof,
                },
                overlay,
                165,
                &mut std::io::sink(),
                guard,
                live,
            )
            .map(|_| ())
        },
    );
}

#[test]
fn typed_transfer_rejects_state_reader_foreign_pool_and_wrong_class() {
    run_typed_transfer_state_contract_case(&FactoryAuthorityCarriers);
}
