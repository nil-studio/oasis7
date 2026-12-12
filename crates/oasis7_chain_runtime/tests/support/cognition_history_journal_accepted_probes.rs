//! Actual empty and populated signed Journal prefixes.
use super::*;
#[path = "cognition_history_journal_digest_advance.rs"]
pub(super) mod digest_advance;
use oasis7_chain_runtime::incremental_cognition_history_store::{
    CognitionAcceptedJournalProbeErrorV2, CognitionAcceptedJournalProbeLookupV2,
    CognitionAcceptedJournalProbeRequestV2, CognitionAcceptedJournalProbeWorkV2,
    prepare_cognition_accepted_journal_probes_v2,
};
use oasis7_formal_protocol::{
    incremental_execution::ExecutionFence, incremental_material::CoreError,
    incremental_state::MerkleNodeReader, incremental_value::ValueNodeReader,
};

pub(super) fn prefix_work() -> CognitionAcceptedJournalProbeWorkV2 {
    CognitionAcceptedJournalProbeWorkV2 {
        index: index_work(),
        core: core_budget(),
        facts: facts(),
        journal: CognitionJournalFrontierWorkV2 {
            cbor: cbor_work(),
            head: hash_work(),
        },
        provenance_bytes_remaining: 1 << 20,
    }
}

fn lookup<'a>(
    request: &CognitionAcceptedJournalProbeRequestV2<'a>,
    live: &'a ExecutionFence,
    memory: &'a MemoryBudget,
) -> CognitionAcceptedJournalProbeLookupV2<'a> {
    CognitionAcceptedJournalProbeLookupV2 {
        head: request.head,
        live,
        memory,
    }
}

pub(super) fn assert_empty<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    request: CognitionAcceptedJournalProbeRequestV2<'_>,
    transaction: &ExecutionTransaction<'_, M>,
    read: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    source: &mut CognitionJournalFrontierReadV2<'_, '_, '_>,
) {
    let queries = [[11; 32]];
    let mut work = prefix_work();
    // The empty prefix needs no Catalog or Fact reads and no flat hash.
    work.core.objects_remaining = 0;
    work.facts.facts_remaining = 0;
    work.journal.head.hash_nodes_remaining = 0;
    work.provenance_bytes_remaining = 0;
    let result = prepare_cognition_accepted_journal_probes_v2(
        request,
        &queries,
        read,
        source,
        &mut work,
        || false,
    )
    .unwrap();
    assert_eq!(
        result
            .prefix_match(
                0,
                lookup(&request, &transaction.parent_fence(), source.memory),
                transaction,
                &mut work.journal.cbor,
                || false
            )
            .unwrap(),
        Some((queries[0], false))
    );
}

pub(super) fn assert_nonempty<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    request: CognitionAcceptedJournalProbeRequestV2<'_>,
    checks: [([u8; 32], bool); 3],
    transaction: &ExecutionTransaction<'_, M>,
    read: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    source: &mut CognitionJournalFrontierReadV2<'_, '_, '_>,
) {
    let mut checks = checks;
    checks.sort_unstable_by_key(|(digest, _)| *digest);
    let queries = checks.map(|(digest, _)| digest);
    let live = transaction.parent_fence();
    let memory = source.memory;
    let mut work = prefix_work();
    work.facts.facts_remaining = 2;
    let result = prepare_cognition_accepted_journal_probes_v2(
        request,
        &queries,
        read,
        source,
        &mut work,
        || false,
    )
    .unwrap();
    assert_eq!(work.facts.facts_remaining, 0);
    for (ordinal, expected) in checks.into_iter().enumerate() {
        assert_eq!(
            result
                .prefix_match(
                    ordinal,
                    lookup(&request, &live, memory),
                    transaction,
                    &mut work.journal.cbor,
                    || false,
                )
                .unwrap(),
            Some(expected)
        );
    }
    let foreign = MemoryBudget::new(1 << 20, 0).unwrap();
    assert!(matches!(
        result.prefix_match(
            0,
            lookup(&request, &live, &foreign),
            transaction,
            &mut work.journal.cbor,
            || false
        ),
        Err(CognitionAcceptedJournalProbeErrorV2::Journal(
            WorldFieldOverlayErrorV1::Value(ValueTreeError::Invalid(
                "Cognition accepted Journal query source"
            ))
        ))
    ));
    drop(result);

    let mut late = prefix_work();
    late.facts.facts_remaining = 1;
    let before = memory.used();
    assert!(matches!(
        prepare_cognition_accepted_journal_probes_v2(
            request,
            &queries,
            read,
            source,
            &mut late,
            || false
        ),
        Err(CognitionAcceptedJournalProbeErrorV2::Occurrence(
            CoreError::ResourceLimited("event fact occurrence allowance")
        ))
    ));
    assert_eq!(late.facts.facts_remaining, 0);
    assert_eq!(memory.used(), before);
}

pub(super) fn assert_retained_index<M, R, E, C, W, D>(
    request: CognitionAcceptedJournalProbeRequestV2<'_>,
    checks: [([u8; 32], Option<CognitionHistoryIndexRowV1>); 3],
    transaction: &ExecutionTransaction<'_, M>,
    read: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, D>,
    source: &mut CognitionJournalFrontierReadV2<'_, '_, '_>,
) where
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: oasis7_formal_protocol::incremental_state::StatePageWriter,
    D: FnMut() -> bool,
{
    use oasis7_chain_runtime::incremental_cognition_history_store::{
        RetainedCognitionJournalDigestWorkV1, prepare_retained_cognition_journal_digest_index_v1,
    };
    let mut work = RetainedCognitionJournalDigestWorkV1 {
        prefix: prefix_work(),
        map: CognitionJournalDigestMapWorkV1 {
            cells_remaining: 3,
            max_pending_node_bytes: 1 << 20,
        },
    };
    let index = prepare_retained_cognition_journal_digest_index_v1(
        request,
        read,
        write,
        source,
        &mut work,
        || false,
    )
    .unwrap();
    assert_eq!(work.map.cells_remaining, 0);
    let live = transaction.parent_fence();
    // A warm point read has no source original stream or Fact allowance.
    work.prefix.facts.facts_remaining = 0;
    for (digest, expected) in checks {
        work.map.cells_remaining = 1;
        assert_eq!(
            index
                .read(
                    &digest,
                    lookup(&request, &live, source.memory),
                    transaction,
                    read,
                    &mut work,
                )
                .unwrap(),
            expected,
        );
    }
    assert!(matches!(
        index.read(
            &checks[0].0,
            lookup(&request, &live, source.memory),
            transaction,
            read,
            &mut work,
        ),
        Err(CognitionAcceptedJournalProbeErrorV2::Journal(
            WorldFieldOverlayErrorV1::Value(ValueTreeError::ResourceLimited(
                "Cognition Journal digest-map cells"
            ))
        ))
    ));
}
