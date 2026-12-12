//! Changed suffixes from the actual signed Journal continuation fixture.
use super::*;
use oasis7_chain_runtime::incremental_cognition_history_store::{
    CognitionAcceptedJournalProbeErrorV2, CognitionAcceptedJournalProbeLookupV2,
    RetainedCognitionJournalDigestAdvanceV1, RetainedCognitionJournalDigestAdvanceWorkV1,
    RetainedCognitionJournalDigestIndexV1, RetainedCognitionJournalDigestWorkV1,
    prepare_retained_cognition_journal_digest_index_v1,
};
use oasis7_formal_protocol::{
    incremental_state::{MerkleNodeReader, StatePageWriter},
    incremental_value::ValueNodeReader,
};

pub(in super::super) fn prepare_empty<M, R, E, C, W, D>(
    request: CognitionAcceptedJournalProbeRequestV2<'_>,
    transaction: &ExecutionTransaction<'_, M>,
    read: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, D>,
    source: &mut CognitionJournalFrontierReadV2<'_, '_, '_>,
) -> RetainedCognitionJournalDigestIndexV1
where
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: StatePageWriter,
    D: FnMut() -> bool,
{
    super::assert_empty(request, transaction, read, source);
    let mut work = RetainedCognitionJournalDigestWorkV1 {
        prefix: super::prefix_work(),
        map: CognitionJournalDigestMapWorkV1 {
            cells_remaining: 1,
            max_pending_node_bytes: 0,
        },
    };
    prepare_retained_cognition_journal_digest_index_v1(
        request,
        read,
        write,
        source,
        &mut work,
        || false,
    )
    .unwrap()
}

fn advance_work(cells: u64) -> RetainedCognitionJournalDigestAdvanceWorkV1 {
    let mut prefix = super::prefix_work();
    prefix.facts.facts_remaining = 2;
    RetainedCognitionJournalDigestAdvanceWorkV1 {
        retained: RetainedCognitionJournalDigestWorkV1 {
            prefix,
            map: CognitionJournalDigestMapWorkV1 {
                cells_remaining: 3,
                max_pending_node_bytes: 1 << 20,
            },
        },
        locator_replay: CognitionHistoryIndexWorkV1 {
            cells_remaining: cells,
            max_pending_node_bytes: 1 << 20,
        },
    }
}

pub(in super::super) fn assert_advance<M, R, E, C, W, D>(
    map: &RetainedCognitionJournalDigestIndexV1,
    request: RetainedCognitionJournalDigestAdvanceV1<'_>,
    successor: ExecutionParent,
    expected: CognitionHistoryIndexRowV1,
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
    let mut short = advance_work(7);
    let before = memory.used();
    assert!(matches!(
        map.advance(request, read, write, source, &mut short, || false),
        Err(CognitionAcceptedJournalProbeErrorV2::DigestMap(
            MemberRecordError::Value(ValueTreeError::ResourceLimited(
                "Cognition History index cells"
            ))
        ))
    ));
    assert_eq!(short.retained.prefix.facts.facts_remaining, 0);
    assert_eq!(memory.used(), before);

    let mut exact = advance_work(8);
    let after = map
        .advance(request, read, write, source, &mut exact, || false)
        .unwrap();
    assert_eq!(exact.locator_replay.cells_remaining, 0);
    assert_eq!(exact.retained.prefix.facts.facts_remaining, 0);
    assert_eq!(exact.retained.map.cells_remaining, 0);
    let last = request.after.parent.last_event_digest().unwrap();
    let fence = successor.fence().unwrap();
    let transaction = ExecutionTransaction::begin(
        successor,
        [83; 32],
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
        head: request.after.head,
        live: &fence,
        memory,
    };
    assert!(matches!(
        map.read(&last, lookup(), &transaction, read, &mut exact.retained),
        Err(CognitionAcceptedJournalProbeErrorV2::Journal(
            WorldFieldOverlayErrorV1::Value(ValueTreeError::Invalid(
                "retained Cognition Journal source"
            ))
        ))
    ));
    exact.retained.map.cells_remaining = 1;
    assert_eq!(
        after
            .read(&last, lookup(), &transaction, read, &mut exact.retained)
            .unwrap(),
        Some(expected),
    );
    assert_eq!(exact.retained.map.cells_remaining, 0);
}
