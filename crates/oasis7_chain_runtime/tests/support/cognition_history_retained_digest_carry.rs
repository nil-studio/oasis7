//! An actual response-only accepted extension must retain its empty Journal.
use super::*;
use oasis7_chain_runtime::incremental_cognition_history_store::{
    CognitionAcceptedJournalProbeErrorV2, CognitionAcceptedJournalProbeLookupV2,
    CognitionAcceptedJournalProbeRequestV2, CognitionAcceptedJournalProbeWorkV2,
    CognitionJournalFrontierWorkV2, RetainedCognitionJournalDigestWorkV1,
    prepare_retained_cognition_journal_digest_index_v1,
};
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionParent, ExecutionTransaction, TransactionLimits},
    incremental_material::VerifiedFactHistoryExtensionV1,
    incremental_state::{MerkleNodeReader, StatePageWriter},
    incremental_value::ValueNodeReader,
};
use oasis7_proto::memory_budget::ReservedValue;
use oasis7_world_incremental::{
    incremental_cognition_history_cbor::CognitionHistoryCborWorkV1,
    incremental_cognition_lifecycle_qualification_v2::{
        CognitionJournalAppendParentRequestV2, bind_cognition_journal_append_parent_v2,
    },
    incremental_field_overlay::WorldFieldOverlayErrorV1,
};

pub(super) struct DigestCarryFixture<'a> {
    pub before: CognitionJournalAppendParentRequestV2<'a>,
    pub after: CognitionJournalAppendParentRequestV2<'a>,
    pub extension: &'a ReservedValue<VerifiedFactHistoryExtensionV1>,
    pub old_head: &'a formal::VerifiedFormalCommitV1,
    pub new_head: &'a formal::VerifiedFormalCommitV1,
    pub old_roots: &'a RootSetV1,
    pub successor: ExecutionParent,
}

pub(super) fn assert_unchanged_digest_carry<M, R, E, C, W, D>(
    fixture: DigestCarryFixture<'_>,
    read: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, D>,
    source: &mut CognitionJournalFrontierReadV2<'_, '_, '_>,
) where
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: StatePageWriter,
    D: FnMut() -> bool,
{
    let memory = source.memory;
    let before = bind_cognition_journal_append_parent_v2(fixture.before, memory, || false).unwrap();
    let after = bind_cognition_journal_append_parent_v2(fixture.after, memory, || false).unwrap();
    let mut work = RetainedCognitionJournalDigestWorkV1 {
        prefix: CognitionAcceptedJournalProbeWorkV2 {
            index: CognitionHistoryIndexWorkV1 {
                cells_remaining: 0,
                max_pending_node_bytes: 0,
            },
            core: core_budget(),
            facts: facts(),
            journal: CognitionJournalFrontierWorkV2 {
                cbor: CognitionHistoryCborWorkV1 {
                    bytes_remaining: 1 << 20,
                    nodes_remaining: 0,
                    source_reads_remaining: 0,
                    key_bytes_remaining: 1 << 20,
                    max_depth: 16,
                    max_key_bytes: 4096,
                },
                head: super::super::normal_accept::hash_work(),
            },
            provenance_bytes_remaining: 0,
        },
        map: CognitionJournalDigestMapWorkV1 {
            cells_remaining: 1,
            max_pending_node_bytes: 0,
        },
    };
    let map = prepare_retained_cognition_journal_digest_index_v1(
        CognitionAcceptedJournalProbeRequestV2 {
            head: fixture.old_head,
            roots: fixture.old_roots,
            selected: fixture.before.view,
            index: fixture.before.journal,
            parent: &before,
        },
        read,
        write,
        source,
        &mut work,
        || false,
    )
    .unwrap();
    assert_eq!(work.map.cells_remaining, 0);
    let fence = fixture.successor.fence().unwrap();
    let tx = ExecutionTransaction::begin(
        fixture.successor,
        [71; 32],
        read.state,
        memory,
        TransactionLimits {
            max_reads: 2,
            max_writes: 1,
            max_facts: 1,
            max_pending_node_bytes: 1 << 20,
        },
    )
    .unwrap();
    let lookup = || CognitionAcceptedJournalProbeLookupV2 {
        head: fixture.new_head,
        live: &fence,
        memory,
    };
    assert!(matches!(
        map.read(&[77; 32], lookup(), &tx, read, &mut work),
        Err(CognitionAcceptedJournalProbeErrorV2::Journal(
            WorldFieldOverlayErrorV1::Value(ValueTreeError::Invalid(
                "retained Cognition Journal source"
            ))
        ))
    ));
    work.map.cells_remaining = 2;
    let advanced = map
        .carry_unchanged(
            CognitionUnchangedJournalDigestMapV1 {
                before: fixture.before.view,
                after: fixture.after.view,
                after_parent: &after,
                extension: fixture.extension,
            },
            memory,
            &mut work.map,
            || false,
        )
        .unwrap();
    assert_eq!(
        advanced
            .read(&[77; 32], lookup(), &tx, read, &mut work)
            .unwrap(),
        None
    );
    assert_eq!(work.map.cells_remaining, 0);
}
