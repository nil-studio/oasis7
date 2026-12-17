use super::*;
#[path = "incremental_family_pages_harness.rs"]
mod pages_harness;
use pages_harness::{
    FamilyPagesCase, run_sink_faults_and_missing_typed_children,
    run_two_format_transfer_and_cold_recovery,
};

struct MainTokenPolicyPagesCase;

impl FamilyPagesCase for MainTokenPolicyPagesCase {
    type Pages = MainTokenPolicyFamilyPagesV1;
    const LABEL: &'static str = "main token policy records";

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
        mark_main_token_policy_family_pages_v1(
            roots,
            context,
            &mut MainTokenPolicyPagesWorkV1 {
                outer_scan: &mut scan(),
                inner_scan: &mut scan(),
                cells: &mut 8192,
                max_pages: if zero_limit { 0 } else { 32768 },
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
        transfer_main_token_policy_family_pages_v1(
            roots,
            context,
            &mut MainTokenPolicyPagesWorkV1 {
                outer_scan: &mut scan(),
                inner_scan: &mut scan(),
                cells: &mut 8192,
                max_pages: 32768,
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
        let proof = qualify_main_token_policy_family_v1(
            roots,
            context,
            &mut scan(),
            &mut scan(),
            &mut 8192,
            165,
        )
        .unwrap();
        proof.validate_binding(&roots.digest().unwrap()).unwrap();
        context.root = roots
            .state
            .iter()
            .find(|root| root.namespace == StateNamespaceV1::Business)
            .unwrap();
        let record = open_qualified_main_token_policy_record_v1(
            MainTokenPolicyKeyV1::Config,
            roots,
            &proof,
            context,
        )
        .unwrap()
        .unwrap();
        let mut output = Vec::new();
        let _output = memory.reserve(128, MemoryClass::Recovery).unwrap();
        let value = read_qualified_main_token_policy_cell_v1(
            MainTokenPolicyCellRequestV1 {
                key: MainTokenPolicyKeyV1::Config,
                cell: MainTokenPolicyCellV1::Config(MainTokenConfigColumnV1::Symbol),
                qualification: &record,
            },
            context,
            128,
            &mut output,
        )
        .unwrap();
        assert_eq!(value, MainTokenPolicyValueV1::Text { utf8_bytes: 4 });
        assert_eq!(output, " Ω ".as_bytes());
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
        inspect_main_token_policy_record_root_v1(MainTokenPolicyKeyV1::Config, context)
            .unwrap()
            .unwrap()
            .node_root
            .clone()
    }
}

#[test]
fn typed_main_token_policy_pages_transfer_to_two_buffered_formats_then_cold_recover() {
    run_two_format_transfer_and_cold_recovery(&MainTokenPolicyPagesCase);
}

#[test]
fn main_token_policy_page_collection_rejects_real_sink_faults_and_missing_typed_children() {
    run_sink_faults_and_missing_typed_children(&MainTokenPolicyPagesCase);
}
