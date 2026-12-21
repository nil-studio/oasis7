use super::*;
#[allow(clippy::duplicate_mod)]
#[path = "incremental_family_pages_harness.rs"]
mod pages_harness;

fn physical() -> oasis7_distfs_incremental::incremental_page_store::PageIoBudget {
    super::physical_scope()
}

pub(super) fn state_error(
    e: oasis7_distfs_incremental::incremental_page_store::PageStoreError,
) -> ValueTreeError {
    pages_harness::page_store_state_error(
        e,
        "factory authority physical page missing",
        "factory authority physical platform",
    )
}

pages_harness::impl_buffered_family_pages_case! {
    case: FactoryAuthorityPagesCase,
    pages: FactoryAuthorityFamilyPagesV1,
    label: "factory authority records",
    caller_admission: 128 << 10,
    max_pages: 16_384,
    mark_fn: mark_factory_authority_family_pages_v1,
    transfer_fn: transfer_factory_authority_family_pages_v1,
    work: |max_pages| FactoryAuthorityPagesWorkV1 {
        outer_scan: &mut scan(),
        inner_scan: &mut scan(),
        cells: &mut 8192,
        max_payload_bytes: 165,
        max_pages,
    },
    seed: |store, producer| {
        let _source_admission = producer.reserve(128 << 10, MemoryClass::Ordinary).unwrap();
        let top = seed(&source(), store, producer);
        let mut roots = RootSetV1::empty("factory-authority-pages".into(), [0x79; 32]).unwrap();
        roots.state[0] = top;
        roots
    },
    assert_pages: |result, _| {
        assert_eq!(result.qualification().record_counts(), [1, 3]);
        assert!(result.page_count() > 0);
    },
    recover: |roots, context| {
        let proof = qualify_factory_authority_family_v1(
            roots,
            context,
            &mut scan(),
            &mut scan(),
            &mut 8192,
            165,
        )
        .unwrap();
        assert_eq!(proof.record_counts(), [1, 3]);
        let key = FactoryAuthorityRecordKeyV1 {
            kind: FactoryAuthorityRecordKindV1::Power,
            id: "empty",
        };
        let record = open_qualified_factory_authority_record_v1(key, roots, &proof, context)
            .unwrap()
            .unwrap();
        let mut bytes = Vec::new();
        let value = read_qualified_factory_authority_cell_v1(
            FactoryAuthorityCellRequestV1 {
                key,
                cell: FactoryAuthorityCellV1::SourceModuleId,
                qualification: &record,
            },
            context,
            165,
            &mut bytes,
        )
        .unwrap();
        assert_eq!(value, Some(FactoryAuthorityValueV1::Text { utf8_bytes: 0 }));
        assert!(bytes.is_empty());
    },
}

#[test]
fn typed_factory_authority_pages_transfer_to_two_buffered_formats_then_cold_recover() {
    pages_harness::run_two_format_transfer_and_cold_recovery(&FactoryAuthorityPagesCase);
}
