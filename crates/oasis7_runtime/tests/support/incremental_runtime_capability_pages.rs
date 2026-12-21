use super::*;
#[allow(clippy::duplicate_mod)]
#[path = "incremental_family_pages_harness.rs"]
mod pages_harness;

fn physical() -> PageIoBudget {
    super::physical()
}

pub(super) fn state_error(
    e: oasis7_distfs_incremental::incremental_page_store::PageStoreError,
) -> ValueTreeError {
    pages_harness::page_store_state_error(
        e,
        "runtime capability physical page missing",
        "runtime capability physical platform",
    )
}

pages_harness::impl_buffered_family_pages_case! {
    case: RuntimeCapabilityPagesCase,
    pages: RuntimeCapabilityFamilyPagesV1,
    label: "runtime capability records",
    // 72 logical leaves: <=257 sparse-state pages each, plus one
    // Value descriptor + leaf each (every member frame <4096 <64KiB).
    max_pages: 72 * (257 + 2),
    mark_fn: mark_runtime_capability_family_pages_v1,
    transfer_fn: transfer_runtime_capability_family_pages_v1,
    work: |max_pages| RuntimeCapabilityPagesWorkV1 {
        outer_scan: &mut scan(),
        inner_scan: &mut scan(),
        cells: &mut 8192,
        max_payload_bytes: 165,
        max_pages,
    },
    seed: |store, producer| seed(store, producer),
    assert_pages: |result, roots| {
        result
            .qualification()
            .validate_binding(&roots.digest().unwrap())
            .unwrap();
        assert!(result.page_count() > 0);
        eprintln!(
            "capability pages actual={} structural bound={}",
            result.page_count(),
            72 * (257 + 2)
        );
    },
    recover: |roots, context| {
        let proof = qualify_runtime_capability_family_v1(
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
            .find(|r| r.namespace == StateNamespaceV1::Authorization)
            .unwrap();
        let key = RuntimeCapabilityRecordKeyV1 {
            kind: RuntimeCapabilityRecordKindV1::Budget,
            id: "agent-key",
        };
        let record = open_qualified_runtime_capability_record_v1(key, roots, &proof, context)
            .unwrap()
            .unwrap();
        let value = read_qualified_runtime_capability_cell_v1(
            RuntimeCapabilityCellRequestV1 {
                key,
                column: RuntimeCapabilityColumnV1::RemainingUnits,
                qualification: &record,
            },
            roots,
            context,
            165,
            &mut std::io::sink(),
        )
        .unwrap();
        assert_eq!(value, RuntimeCapabilityValueV1::Signed(i64::MIN));
    },
}

#[test]
fn typed_runtime_capability_pages_transfer_to_two_buffered_formats_then_cold_recover() {
    pages_harness::run_two_format_transfer_and_cold_recovery(&RuntimeCapabilityPagesCase);
}
