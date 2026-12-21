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
            "agent authority physical page missing",
        )),
        E::Corrupt(reason) => ValueTreeError::Invalid(reason),
        E::UnsupportedPlatform => ValueTreeError::Invalid("agent authority physical platform"),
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
            .agent_intent_ledger
            .get_mut(" outer intent ")
            .unwrap()
            .summary = "界".repeat(22_000);
    }
    let summary = original.agent_intent_ledger[" outer intent "]
        .summary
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
    let key = AgentAuthorityRecordKeyV1 {
        kind: AgentAuthorityRecordKindV1::IntentLedger,
        id: " outer intent ",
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
    let family = qualify_agent_authority_family_v1(
        &roots,
        &mut context,
        &mut work().scan,
        &mut work().scan,
        &mut 8192,
        1 << 20,
    )
    .unwrap();
    let base = open_qualified_agent_authority_record_v1(key, &roots, &family, &mut context)
        .unwrap()
        .unwrap();
    for (column, expected, expected_value, expected_bytes) in [
        (
            IntentFieldV1::EventSeq,
            AgentAuthorityValueRefV1::U64(18),
            AgentAuthorityValueV1::Unsigned(18),
            "",
        ),
        (
            IntentFieldV1::Summary,
            AgentAuthorityValueRefV1::Text(summary),
            AgentAuthorityValueV1::Text {
                utf8_bytes: summary.len() as u64,
            },
            summary,
        ),
        (
            IntentFieldV1::TargetId,
            AgentAuthorityValueRefV1::Unit,
            AgentAuthorityValueV1::Unit,
            "",
        ),
        (
            IntentFieldV1::EffectIntentId,
            AgentAuthorityValueRefV1::Text(""),
            AgentAuthorityValueV1::Text { utf8_bytes: 0 },
            "",
        ),
        (
            IntentFieldV1::IntentTick,
            AgentAuthorityValueRefV1::U64(0),
            AgentAuthorityValueV1::Unsigned(0),
            "",
        ),
    ] {
        if long_text && column != IntentFieldV1::Summary {
            continue;
        }
        let cell = AgentAuthorityCellV1::Column(AgentAuthorityColumnV1::Intent(column));
        run_noop_calibration_modes!(
            label: "agent_authority",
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
                change_qualified_agent_authority_cell_v1(
                    AgentAuthorityCellChangeV1 {
                        key,
                        cell: AgentAuthorityCellV1::Column(AgentAuthorityColumnV1::Intent(
                            IntentFieldV1::EventSeq,
                        )),
                        qualification: &base,
                        expected: AgentAuthorityValueRefV1::U64(17),
                        after: AgentAuthorityValueRefV1::U64(18),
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
                read_qualified_agent_authority_cell_overlay_v1(
                    AgentAuthorityCellRequestV1 {
                        key,
                        cell,
                        qualification: proof,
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
                change_qualified_agent_authority_cell_v1(
                    AgentAuthorityCellChangeV1 {
                        key,
                        cell,
                        qualification: proof,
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
