use super::governance_scale_fixture::*;
#[allow(clippy::duplicate_mod)]
#[path = "incremental_family_pages_harness.rs"]
mod pages_harness;
use oasis7_runtime::incremental_field_overlay::WorldFieldOverlayContextV1;
use std::cell::Cell;

fn physical() -> PageIoBudget {
    physical_scope()
}

fn state_error(e: oasis7_distfs::incremental_page_store::PageStoreError) -> ValueTreeError {
    pages_harness::page_store_state_error(
        e,
        "governance physical page missing",
        "governance physical platform",
    )
}

pub(crate) fn exercise(
    compressions: &[PageCompression],
    text_sizes: [usize; 2],
    expanded_members: usize,
) {
    assert_eq!(text_sizes[0], 8_000);
    assert!(text_sizes[1] > 2 * VALUE_CHUNK_BYTES);
    assert!(expanded_members > 0);
    for &compression in compressions {
        let directory = Directory::new();
        let memory = MemoryBudget::new(64 << 20, 8 << 20).unwrap();
        let store = IncrementalPageStore::create(
            &directory.0.join("point-pages"),
            memory.clone(),
            compression,
        )
        .unwrap();
        let mut observed = Vec::new();
        for text_bytes in text_sizes {
            let mut original = source();
            original
                .governance_proposals
                .get_mut(" outer proposal ")
                .unwrap()
                .description = "x".repeat(text_bytes);
            if text_bytes > 8_000 {
                let proposal = original
                    .governance_proposals
                    .get_mut(" outer proposal ")
                    .unwrap();
                let snapshot = proposal
                    .vote_weight_snapshot
                    .values()
                    .next()
                    .unwrap()
                    .clone();
                for i in 0..expanded_members {
                    proposal
                        .vote_weight_snapshot
                        .insert(format!("unchanged snapshot {i}"), snapshot.clone());
                    proposal.options.push(format!("unchanged option {i}"));
                }
            }
            // Explicit full-GEN setup: one finite write allowance derived from
            // emitted cells and the 256-depth COW path/pack-publication bound.
            // Receiver IO and its fixed-delta counters below are unchanged.
            let mut cells = 6u64;
            for source in original
                .governance_identity_profiles
                .values()
                .map(GovernanceRecordRefV1::Identity)
                .chain(
                    original
                        .governance_proposals
                        .values()
                        .map(GovernanceRecordRefV1::Proposal),
                )
                .chain(
                    original
                        .governance_votes
                        .values()
                        .map(GovernanceRecordRefV1::Vote),
                )
            {
                cells += 2; // child Metadata and outer RootRef
                visit_governance_record_v1(source, |_, _| -> Result<(), MemberRecordError> {
                    cells += 1;
                    Ok(())
                })
                .unwrap();
            }
            let mut genesis_scope = physical_scope();
            genesis_scope.writes_remaining = cells.checked_mul(2048).unwrap();
            let before = seed_with_physical(&store, &memory, &original, genesis_scope);
            let parent = ExecutionParent {
                roots: before.clone(),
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
            let top = before
                .state
                .iter()
                .find(|r| r.namespace == StateNamespaceV1::Business)
                .unwrap();
            let mut ctx = WorldFieldReadContextV1 {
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
                &before,
                &mut ctx,
                &mut work().scan,
                &mut work().scan,
                &mut 8192,
                1 << 20,
            )
            .unwrap();
            let mut proofs = Vec::new();
            for key in [
                GovernanceRecordKeyV1 {
                    kind: GovernanceRecordKindV1::Proposal,
                    id: " outer proposal ",
                },
                GovernanceRecordKeyV1 {
                    kind: GovernanceRecordKindV1::Identity,
                    id: " outer identity ",
                },
                GovernanceRecordKeyV1 {
                    kind: GovernanceRecordKindV1::Vote,
                    id: "",
                },
            ] {
                ctx.root = before
                    .state
                    .iter()
                    .find(|r| r.namespace == key.kind.namespace())
                    .unwrap();
                proofs.push(
                    open_qualified_governance_record_v1(key, &before, &family, &mut ctx)
                        .unwrap()
                        .unwrap(),
                );
            }
            let mut tx = ExecutionTransaction::begin(
                parent.clone(),
                [6; 32],
                &state,
                &memory,
                TransactionLimits {
                    max_reads: 160,
                    max_writes: 32,
                    max_facts: 4,
                    max_pending_node_bytes: 4 << 20,
                },
            )
            .unwrap();
            let mut overlay_io = logical();
            let mut overlay_keys = SemanticKeyBudget {
                bytes_remaining: 1 << 20,
            };
            let mut overlay = WorldFieldOverlayContextV1 {
                transaction: &mut tx,
                values: ValueReadContext {
                    source: &values,
                    memory: &memory,
                    class: MemoryClass::Ordinary,
                    io: &mut overlay_io,
                },
                key_work: &mut overlay_keys,
                semantic_bytes: 1024,
                record_bytes: 2 << 20,
                take_state_error: || state.take_read_error().map(state_error),
                cancelled: || false,
            };
            let mut writer = store.value_session(physical_scope());
            let mut write_io = logical();
            let mut write_keys = SemanticKeyBudget {
                bytes_remaining: 1 << 20,
            };
            let mut write = MemberRecordWriteContext {
                sink: &mut writer,
                memory: &memory,
                io: &mut write_io,
                key_work: &mut write_keys,
                limits: MemberRecordLimitsV1 {
                    semantic_bytes: 1024,
                    payload_bytes: 4096,
                    record_bytes: 2 << 20,
                },
                cancelled: || false,
            };
            let key = GovernanceRecordKeyV1 {
                kind: GovernanceRecordKindV1::Proposal,
                id: " outer proposal ",
            };
            let guard = overlay.transaction.guard();
            let _proof = change_qualified_governance_cell_v1(
                GovernanceCellChangeV1 {
                    key,
                    cell: GovernanceCellV1::Column(GovernanceColumnV1::WinningWeight),
                    qualification: &proofs[0],
                    expected: Some(GovernanceValueRefV1::U64(u64::MAX)),
                    after: Some(GovernanceValueRefV1::U64(18)),
                    max_current_payload_bytes: 8,
                    max_pending_node_bytes: 4 << 20,
                },
                &mut overlay,
                &mut write,
                &guard,
                &live,
            )
            .unwrap()
            .unwrap();
            let guard = tx.guard();
            let sealed = tx.seal(&guard, &live, 1).unwrap();
            let state2 = store
                .state_session(physical_scope(), MemoryClass::Ordinary)
                .unwrap();
            let counted_state = pages_harness::CountState {
                source: &state2,
                calls: Cell::new(0),
                bytes: Cell::new(0),
            };
            let values2 = store.value_session(physical_scope());
            let counted_values = pages_harness::CountValue {
                source: &values2,
                calls: Cell::new(0),
                bytes: Cell::new(0),
            };
            let verifier = TransitionVerifier {
                parent: &parent,
                operation: [6; 32],
                source: &counted_state,
                memory: &memory,
                class: MemoryClass::Ordinary,
                max_pending_node_bytes: 4 << 20,
            };
            let mut receiver = WorldFieldReadContextV1 {
                root: &sealed.record.after.state[0],
                state: &counted_state,
                values: ValueReadContext {
                    source: &counted_values,
                    memory: &memory,
                    class: MemoryClass::Ordinary,
                    io: &mut logical(),
                },
                key_work: &mut SemanticKeyBudget {
                    bytes_remaining: 1 << 20,
                },
                semantic_bytes: 1024,
                record_bytes: 2 << 20,
                take_state_error: || state2.take_read_error().map(state_error),
                cancelled: || false,
            };
            let accepted = accept_governance_transition_v1(
                &family,
                &verifier,
                &sealed.record,
                &mut receiver,
                &mut work().scan,
                &mut 8192,
                8,
            )
            .unwrap();
            assert_eq!(accepted.record_counts(), [1, 1, 1]);
            let calls = counted_state.calls.get() + counted_values.calls.get();
            let bytes = counted_state.bytes.get() + counted_values.bytes.get();
            eprintln!(
                "governance scalar codec={compression:?} unchanged_text={text_bytes} expanded_members={} state={}/{} value={}/{} total={calls}/{bytes}",
                if text_bytes > 8_000 {
                    expanded_members
                } else {
                    0
                },
                counted_state.calls.get(),
                counted_state.bytes.get(),
                counted_values.calls.get(),
                counted_values.bytes.get()
            );
            observed.push((calls, bytes));
        }
        pages_harness::assert_page_read_scaling(&observed);
    }
}
