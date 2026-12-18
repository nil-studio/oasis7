use super::*;
#[path = "incremental_family_pages_harness.rs"]
mod pages_harness;
use pages_harness::{
    FamilyPagesCase, run_sink_faults_and_missing_typed_children,
    run_two_format_transfer_and_cold_recovery,
};

struct RewardBudgetPagesCase;

impl FamilyPagesCase for RewardBudgetPagesCase {
    type Pages = RewardFamilyPagesV1;
    const LABEL: &'static str = "reward records";

    fn seed(&self, store: &IncrementalPageStore, memory: &MemoryBudget) -> RootSetV1 {
        seed(store, memory, &super::source())
    }

    fn mark_pages<M, R, E, C>(
        &self,
        roots: &RootSetV1,
        context: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
        zero_limit: bool,
    ) -> Result<Self::Pages, ValueTreeError>
    where
        M: MerkleNodeReader,
        R: ValueNodeReader,
        E: FnMut() -> Option<ValueTreeError>,
        C: FnMut() -> bool,
    {
        mark_reward_family_pages_v1(
            roots,
            context,
            &mut RewardPagesWorkV1 {
                outer_scan: &mut scan(),
                inner_scan: &mut scan(),
                cells: &mut 8192,
                max_pages: if zero_limit { 0 } else { 16384 },
                max_payload_bytes: 165,
            },
        )
    }

    fn transfer_pages<M, R, E, C, W>(
        &self,
        roots: &RootSetV1,
        context: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
        sink: &mut W,
    ) -> Result<Self::Pages, ValueTreeError>
    where
        M: MerkleNodeReader,
        R: ValueNodeReader,
        W: ValueNodeWriter,
        E: FnMut() -> Option<ValueTreeError>,
        C: FnMut() -> bool,
    {
        transfer_reward_family_pages_v1(
            roots,
            context,
            &mut RewardPagesWorkV1 {
                outer_scan: &mut scan(),
                inner_scan: &mut scan(),
                cells: &mut 8192,
                max_pages: 16384,
                max_payload_bytes: 165,
            },
            sink,
        )
    }

    fn assert_qualified_pages(&self, pages: &Self::Pages, roots: &RootSetV1) {
        pages
            .qualification()
            .validate_binding(&roots.digest().unwrap())
            .unwrap();
        assert!(pages.page_count() > 0);
    }

    fn visit_pages<F>(&self, pages: &Self::Pages, visit: F) -> Result<(), ValueTreeError>
    where
        F: FnMut(&[u8; 32]) -> Result<(), ValueTreeError>,
    {
        pages.visit_pages(visit)
    }

    fn verify_cold_recovery<'a, M, R, E, C>(
        &self,
        roots: &'a RootSetV1,
        memory: &MemoryBudget,
        context: &mut WorldFieldReadContextV1<'a, M, R, E, C>,
    ) where
        M: MerkleNodeReader,
        R: ValueNodeReader,
        E: FnMut() -> Option<ValueTreeError>,
        C: FnMut() -> bool,
    {
        let proof =
            qualify_reward_family_v1(roots, context, &mut scan(), &mut scan(), &mut 8192, 165)
                .unwrap();
        proof.validate_binding(&roots.digest().unwrap()).unwrap();
        context.root = roots
            .state
            .iter()
            .find(|root| root.namespace == StateNamespaceV1::Authorization)
            .unwrap();
        let record = open_qualified_reward_record_v1(
            RewardRecordKeyV1 {
                kind: RewardRecordKindV1::Mint,
                index: 0,
            },
            roots,
            &proof,
            context,
        )
        .unwrap()
        .unwrap();
        let mut output = Vec::new();
        let _output = memory.reserve(128, MemoryClass::Recovery).unwrap();
        let value = read_qualified_reward_cell_v1(
            RewardCellRequestV1 {
                key: RewardRecordKeyV1 {
                    kind: RewardRecordKindV1::Mint,
                    index: 0,
                },
                cell: RewardCellV1::Column(RewardColumnV1::NodeId),
                qualification: &record,
            },
            context,
            128,
            &mut output,
        )
        .unwrap();
        assert_eq!(value, Some(RewardValueV1::Text { utf8_bytes: 13 }));
        assert_eq!(output, " raw node Ω ".as_bytes());
    }

    fn inspect_missing_child_root<'a, M, R, E, C>(
        &self,
        roots: &'a RootSetV1,
        context: &mut WorldFieldReadContextV1<'a, M, R, E, C>,
    ) -> String
    where
        M: MerkleNodeReader,
        R: ValueNodeReader,
        E: FnMut() -> Option<ValueTreeError>,
        C: FnMut() -> bool,
    {
        context.root = roots
            .state
            .iter()
            .find(|r| r.namespace == StateNamespaceV1::Business)
            .unwrap();
        inspect_reward_record_root_v1(
            RewardRecordKeyV1 {
                kind: RewardRecordKindV1::Pool,
                index: 7,
            },
            context,
        )
        .unwrap()
        .unwrap()
        .node_root
        .clone()
    }
}

#[test]
fn typed_reward_pages_transfer_to_two_buffered_formats_then_cold_recover() {
    run_two_format_transfer_and_cold_recovery(&RewardBudgetPagesCase);
}

#[test]
fn reward_page_collection_rejects_real_sink_faults_and_missing_typed_children() {
    run_sink_faults_and_missing_typed_children(&RewardBudgetPagesCase);
}
