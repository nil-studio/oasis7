use super::*;
#[path = "incremental_family_pages_harness.rs"]
mod pages_harness;
use pages_harness::{
    FamilyPagesCase, run_sink_faults_and_missing_typed_children,
    run_two_format_transfer_and_cold_recovery,
};

struct FixedEconomyPagesCase;

impl FamilyPagesCase for FixedEconomyPagesCase {
    type Pages = FixedEconomyFamilyPagesV1;
    const LABEL: &'static str = "fixed economy";

    fn seed(&self, store: &IncrementalPageStore, memory: &MemoryBudget) -> RootSetV1 {
        seed(store, memory)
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
        mark_fixed_economy_family_pages_v1(
            roots,
            context,
            &mut FixedEconomyPagesWorkV1 {
                outer_scan: &mut scan(),
                inner_scan: &mut scan(),
                cells: &mut 8192,
                max_pages: if zero_limit { 0 } else { 8192 },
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
        transfer_fixed_economy_family_pages_v1(
            roots,
            context,
            &mut FixedEconomyPagesWorkV1 {
                outer_scan: &mut scan(),
                inner_scan: &mut scan(),
                cells: &mut 8192,
                max_pages: 8192,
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
        _memory: &MemoryBudget,
        context: &mut WorldFieldReadContextV1<'a, M, R, E, C>,
    ) where
        M: MerkleNodeReader,
        R: ValueNodeReader,
        E: FnMut() -> Option<ValueTreeError>,
        C: FnMut() -> bool,
    {
        let proof =
            qualify_fixed_economy_family_v1(roots, context, &mut scan(), &mut scan(), &mut 8192)
                .unwrap();
        proof.validate_binding(&roots.digest().unwrap()).unwrap();
        context.root = roots
            .state
            .iter()
            .find(|root| root.namespace == StateNamespaceV1::Authorization)
            .unwrap();
        let record = open_qualified_fixed_economy_record_v1(
            FixedEconomyFieldV1::RewardSignatureGovernancePolicy,
            roots,
            &proof,
            context,
        )
        .unwrap();
        let value = read_qualified_fixed_economy_cell_v1(
            FixedEconomyCellRequestV1 {
                column: FixedEconomyColumnV1::RequireMintsigV2,
                qualification: &record,
            },
            context,
        )
        .unwrap();
        assert_eq!(value, FixedEconomyValueV1::Bool(true));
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
        inspect_fixed_economy_root_v1(FixedEconomyFieldV1::MainTokenSupply, context)
            .unwrap()
            .node_root
            .clone()
    }
}

#[test]
fn typed_fixed_economy_pages_transfer_to_two_buffered_formats_then_cold_recover() {
    run_two_format_transfer_and_cold_recovery(&FixedEconomyPagesCase);
}

#[test]
fn fixed_economy_page_collection_rejects_real_sink_faults_and_missing_typed_children() {
    run_sink_faults_and_missing_typed_children(&FixedEconomyPagesCase);
}
