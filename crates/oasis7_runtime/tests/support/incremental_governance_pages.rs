#![cfg_attr(not(feature = "test_tier_full"), allow(dead_code, unused_imports))]
use super::*;
#[path = "incremental_family_pages_harness.rs"]
mod pages_harness;

fn physical() -> PageIoBudget {
    super::physical_scope()
}

pub(super) fn state_error(
    e: oasis7_distfs_incremental::incremental_page_store::PageStoreError,
) -> ValueTreeError {
    pages_harness::page_store_state_error(
        e,
        "governance physical page missing",
        "governance physical platform",
    )
}

pages_harness::impl_buffered_family_pages_case! {
    case: GovernancePagesCase,
    pages: GovernanceFamilyPagesV1,
    label: "governance records",
    max_pages: 16_384,
    mark_fn: mark_governance_family_pages_v1,
    transfer_fn: transfer_governance_family_pages_v1,
    work: |max_pages| GovernancePagesWorkV1 {
        outer_scan: &mut work().scan,
        inner_scan: &mut work().scan,
        cells: &mut 8192,
        max_payload_bytes: 165,
        max_pages,
    },
    seed: |store, producer| seed(store, producer, &source()),
    assert_pages: |result, _| {
        assert_eq!(result.qualification().record_counts(), [1, 1, 1]);
        assert!(result.page_count() > 0);
    },
    recover: |roots, context| {
        let proof = qualify_governance_family_v1(
            roots, context, &mut work().scan, &mut work().scan, &mut 8192, 165,
        ).unwrap();
        assert_eq!(proof.record_counts(), [1, 1, 1]);
        context.root = roots.state.iter().find(|r| r.namespace == StateNamespaceV1::Authorization).unwrap();
        let key = GovernanceRecordKeyV1 { kind: GovernanceRecordKindV1::Proposal, id: " outer proposal " };
        let record = open_qualified_governance_record_v1(key, roots, &proof, context).unwrap().unwrap();
        let mut bytes = Vec::new();
        let cell = GovernanceCellV1::Column(GovernanceColumnV1::WinningOption);
        let value = read_qualified_governance_cell_v1(
            GovernanceCellRequestV1 { key, cell, qualification: &record },
            context, 165, &mut bytes,
        ).unwrap();
        assert_eq!(value, GovernanceValueV1::Text { utf8_bytes: 0 });
        assert!(bytes.is_empty());
    },
}

#[cfg(feature = "test_tier_full")]
#[test]
fn typed_governance_pages_transfer_to_two_buffered_formats_then_cold_recover() {
    pages_harness::run_two_format_transfer_and_cold_recovery(&GovernancePagesCase);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn low_pool_tracking_retains_exact_memory_error() {
    let directory = Directory::new();
    let paths = [
        directory.0.join("limited-raw-only"),
        directory.0.join("limited-zstd-only"),
    ];
    assert!(
        pages_harness::transfer_pair(&GovernancePagesCase, &paths, 8 << 20, true, false).is_none()
    );
}
