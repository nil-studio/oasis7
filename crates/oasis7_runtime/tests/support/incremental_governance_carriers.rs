use super::*;
#[path = "incremental_source_carriers_harness.rs"]
mod carriers_harness;
use carriers_harness::{
    CarrierTransferCtx, SourceCarriersTransfer, run_source_carriers_case,
    run_typed_transfer_state_contract_case,
};
use oasis7_distfs_incremental::incremental_page_store::ValuePageSession;

struct GovernanceCarriers;

impl SourceCarriersTransfer for GovernanceCarriers {
    const NAMESPACE: StateNamespaceV1 = StateNamespaceV1::Authorization;
    const USE_READ_MEMO_FAST: bool = false;
    const LABEL: &'static str = "governance";

    fn seed(&self, store: &IncrementalPageStore, memory: &MemoryBudget) -> RootSetV1 {
        seed(store, memory, &source())
    }

    fn transfer_pages<M: MerkleNodeReader, R: ValueNodeReader>(
        &self,
        roots: &RootSetV1,
        context: &mut CarrierTransferCtx<'_, M, R>,
        sink: &mut ValuePageSession<'_>,
    ) -> Result<(), ValueTreeError> {
        transfer_governance_family_pages_v1(
            roots,
            context,
            &mut GovernancePagesWorkV1 {
                outer_scan: &mut work().scan,
                inner_scan: &mut work().scan,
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
    let key = GovernanceRecordKeyV1 {
        kind: GovernanceRecordKindV1::Proposal,
        id: " outer proposal ",
    };
    let cell = GovernanceCellV1::Column(GovernanceColumnV1::WinningWeight);
    run_source_carriers_case(
        &GovernanceCarriers,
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
        |base, overlay, write, guard, live| {
            change_qualified_governance_cell_v1(
                GovernanceCellChangeV1 {
                    key,
                    cell,
                    qualification: base,
                    expected: Some(GovernanceValueRefV1::U64(u64::MAX)),
                    after: Some(GovernanceValueRefV1::U64(18)),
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
            read_qualified_governance_cell_overlay_v1(
                GovernanceCellRequestV1 {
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
    run_typed_transfer_state_contract_case(&GovernanceCarriers);
}
