use super::*;
use oasis7_runtime::incremental_field_overlay::{
    WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1,
};
#[macro_use]
#[path = "incremental_overlay_noop_harness.rs"]
mod noop_harness;
fn state_error(
    e: oasis7_distfs_incremental::incremental_page_store::PageStoreError,
) -> ValueTreeError {
    use oasis7_distfs_incremental::incremental_page_store::PageStoreError as E;
    match e {
        E::Memory(error) => ValueTreeError::Memory(error),
        E::ResourceLimited(reason) => ValueTreeError::ResourceLimited(reason),
        E::Cancelled => ValueTreeError::Cancelled,
        E::Io(error) => ValueTreeError::Io(error),
        E::Missing(_) => ValueTreeError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "governance physical page missing",
        )),
        E::Corrupt(reason) => ValueTreeError::Invalid(reason),
        E::UnsupportedPlatform => ValueTreeError::Invalid("governance physical platform"),
    }
}
fn check_noop_boundary(long_text: bool) {
    let directory = Directory::new();
    let memory = MemoryBudget::new(64 << 20, 8 << 20).unwrap();
    let store = IncrementalPageStore::create(
        &directory.0.join("overlay"),
        memory.clone(),
        PageCompression::Raw,
    )
    .unwrap();
    let _caller = memory.reserve(2 << 20, MemoryClass::Ordinary).unwrap();
    let mut original = source();
    if long_text {
        original
            .governance_proposals
            .get_mut(" outer proposal ")
            .unwrap()
            .description = "界".repeat(22_000);
    }
    let summary = original.governance_proposals[" outer proposal "]
        .description
        .as_str();
    let roots = seed(&store, &memory, &original);
    let parent = ExecutionParent {
        roots: roots.clone(),
        commit: [4; 32],
        authority: AuthorityBinding {
            token: [5; 32],
            epoch: 7,
        },
    };
    let live = parent.fence().unwrap();
    let state = store
        .state_session(physical_scope(), MemoryClass::Ordinary)
        .unwrap();
    let values = store.value_session(physical_scope());
    let mut io = logical();
    let mut keys = SemanticKeyBudget {
        bytes_remaining: 1 << 20,
    };
    let top = roots
        .state
        .iter()
        .find(|root| root.namespace == StateNamespaceV1::Authorization)
        .unwrap();
    let key = GovernanceRecordKeyV1 {
        kind: GovernanceRecordKindV1::Identity,
        id: " outer identity ",
    };
    let mut context = WorldFieldReadContextV1 {
        root: top,
        state: &state,
        values: ValueReadContext {
            source: &values,
            memory: &memory,
            class: MemoryClass::Ordinary,
            io: &mut io,
        },
        key_work: &mut keys,
        semantic_bytes: 1024,
        record_bytes: 2 << 20,
        take_state_error: || state.take_read_error().map(state_error),
        cancelled: || false,
    };
    let family = qualify_governance_family_v1(
        &roots,
        &mut context,
        &mut work().scan,
        &mut work().scan,
        &mut 8192,
        1 << 20,
    )
    .unwrap();
    let base = open_qualified_governance_record_v1(key, &roots, &family, &mut context)
        .unwrap()
        .unwrap();
    let proposal_key = GovernanceRecordKeyV1 {
        kind: GovernanceRecordKindV1::Proposal,
        id: " outer proposal ",
    };
    let proposal_base =
        open_qualified_governance_record_v1(proposal_key, &roots, &family, &mut context)
            .unwrap()
            .unwrap();
    use GovernanceCellV1 as G;
    use GovernanceColumnV1 as F;
    use GovernanceSnapshotColumnV1 as S;
    for (target_key, cell, expected, expected_value, expected_bytes) in [
        (
            key,
            G::Column(F::StakeLocked),
            Some(GovernanceValueRefV1::U64(7)),
            Some(GovernanceValueV1::Unsigned(7)),
            "",
        ),
        (
            proposal_key,
            G::Column(F::FinalizedAt),
            Some(GovernanceValueRefV1::Unit),
            Some(GovernanceValueV1::Unit),
            "",
        ),
        (
            proposal_key,
            G::Snapshot(" raw snapshot key ", S::ReputationScore),
            Some(GovernanceValueRefV1::I64(i64::MIN)),
            Some(GovernanceValueV1::Signed(i64::MIN)),
            "",
        ),
        (
            proposal_key,
            G::Option(1),
            Some(GovernanceValueRefV1::Text("")),
            Some(GovernanceValueV1::Text { utf8_bytes: 0 }),
            "",
        ),
        (
            proposal_key,
            G::Snapshot(" absent member ", S::AgentId),
            None,
            None,
            "",
        ),
        (
            proposal_key,
            G::Column(F::Description),
            Some(GovernanceValueRefV1::Text(summary)),
            Some(GovernanceValueV1::Text {
                utf8_bytes: summary.len() as u64,
            }),
            summary,
        ),
    ] {
        if (long_text && cell != G::Column(F::Description))
            || (!long_text && cell == G::Column(F::Description))
        {
            continue;
        }
        run_noop_calibration_modes!(
            label: "governance",
            store: store,
            memory: memory,
            parent: parent,
            live: live,
            record_bytes: 2 << 20,
            payload_bytes: 1 << 20,
            cell: cell,
            expected_value: expected_value,
            expected_bytes: expected_bytes,
            reserve_output: true,
            setup_proof: |overlay, write, guard| {
                change_qualified_governance_cell_v1(
                    GovernanceCellChangeV1 {
                        key,
                        cell: GovernanceCellV1::Column(GovernanceColumnV1::StakeLocked),
                        qualification: &base,
                        expected: Some(GovernanceValueRefV1::U64(u64::MAX)),
                        after: Some(GovernanceValueRefV1::U64(7)),
                        max_current_payload_bytes: 1 << 20,
                        max_pending_node_bytes: 4 << 20,
                    },
                    overlay,
                    write,
                    &guard,
                    &live,
                )
                .unwrap()
                .unwrap()
            },
            read_cell: |overlay, proof, output, guard| {
                let target_proof = if target_key.kind == GovernanceRecordKindV1::Identity {
                    proof
                } else {
                    &proposal_base
                };
                read_qualified_governance_cell_overlay_v1(
                    GovernanceCellRequestV1 {
                        key: target_key,
                        cell,
                        qualification: target_proof,
                    },
                    overlay,
                    1 << 20,
                    output,
                    &guard,
                    &live,
                )
                .unwrap()
            },
            noop_change: |overlay, write, proof, guard| {
                let target_proof = if target_key.kind == GovernanceRecordKindV1::Identity {
                    proof
                } else {
                    &proposal_base
                };
                change_qualified_governance_cell_v1(
                    GovernanceCellChangeV1 {
                        key: target_key,
                        cell,
                        qualification: target_proof,
                        expected,
                        after: expected,
                        max_current_payload_bytes: 1 << 20,
                        max_pending_node_bytes: 4 << 20,
                    },
                    overlay,
                    write,
                    &guard,
                    &live,
                )
            },
        );
    }
}

#[test]
fn overlay_getter_sees_prefix_and_independently_calibrates_noop_final_poll() {
    check_noop_boundary(false)
}
#[test]
fn long_original_text_noop_checks_cancellation_after_full_equal_comparison() {
    check_noop_boundary(true)
}
