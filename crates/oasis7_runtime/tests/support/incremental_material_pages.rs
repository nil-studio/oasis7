use super::*;
#[allow(clippy::duplicate_mod)]
#[path = "incremental_family_pages_harness.rs"]
mod pages_harness;

fn physical() -> PageIoBudget {
    super::physical_scope()
}

pub(super) fn state_error(e: impl std::fmt::Display) -> ValueTreeError {
    ValueTreeError::Io(std::io::Error::other(e.to_string()))
}

pages_harness::impl_buffered_family_pages_case! {
    case: MaterialPagesCase,
    pages: MaterialFamilyPagesV1,
    label: "material records",
    max_pages: 8_192,
    mark_fn: mark_material_family_pages_v1,
    transfer_fn: transfer_material_family_pages_v1,
    work: |max_pages| MaterialPagesWorkV1 {
        outer_scan: &mut scan(),
        inner_scan: &mut scan(),
        cells: &mut 8192,
        max_payload_bytes: 165,
        max_pages,
    },
    seed: |store, producer| seed(store, producer, &source()),
    assert_pages: |result, _| {
        assert_eq!(result.qualification().record_counts(), [1, 2]);
        assert!(result.page_count() > 0);
    },
    recover: |roots, context| {
        let proof = qualify_material_family_v1(
            roots,
            context,
            &mut scan(),
            &mut scan(),
            &mut 8192,
            165,
        )
        .unwrap();
        assert_eq!(proof.record_counts(), [1, 2]);
        context.root = roots
            .state
            .iter()
            .find(|root| root.namespace == StateNamespaceV1::Authorization)
            .unwrap();
        let record = open_qualified_material_record_v1(
            MaterialRecordKeyV1::Transfer(u64::MAX),
            roots,
            &proof,
            context,
        )
        .unwrap()
        .unwrap();
        let mut bytes = Vec::new();
        let value = read_qualified_material_cell_v1(
            MaterialCellRequestV1 {
                key: MaterialRecordKeyV1::Transfer(u64::MAX),
                cell: MaterialCellV1::RouteId,
                qualification: &record,
            },
            context,
            165,
            &mut bytes,
        )
        .unwrap();
        assert_eq!(value, Some(MaterialValueV1::Text { utf8_bytes: 0 }));
        assert!(bytes.is_empty());
    },
}

#[test]
fn typed_material_pages_transfer_to_two_buffered_formats_then_cold_recover() {
    pages_harness::run_two_format_transfer_and_cold_recovery(&MaterialPagesCase);
}
