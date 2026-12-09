//! Physical expiry History Result seal and cache readback fixtures.
use super::*;
use oasis7_chain_runtime::incremental_cognition_history_store::seal_cognition_expiry_history_result_v2;
use oasis7_formal_protocol::{
    incremental_execution::SealWithFinalFactError, incremental_state::MerkleNodeReader,
    incremental_value::ValueNodeReader,
};

pub(super) fn hash_work() -> CognitionHeadHashWorkV1 {
    CognitionHeadHashWorkV1 {
        input_bytes_remaining: 16 << 20,
        hash_nodes_remaining: 1000000,
    }
}

pub(super) fn recover_parent_caches<
    V: oasis7_formal_protocol::incremental_value::ValueNodeReader,
>(
    view: &oasis7_proto::memory_budget::ReservedValue<AcceptedCognitionHistoryViewV1>,
    current: &oasis7_proto::memory_budget::ReservedValue<CognitionHistoryCurrentBindingV1>,
    read: &mut ValueReadContext<'_, V>,
) -> oasis7_proto::memory_budget::ReservedValue<BoundPersistedCognitionHeadCachesV2> {
    let mut caches = std::array::from_fn(|_| None);
    for (index, reference) in view.derived().unwrap().caches.into_iter().enumerate() {
        if let Some(id) = reference {
            caches[index] = Some(
                recover_cognition_head_cache_v1(id, read, &mut hash_work(), || false).unwrap(),
            );
        }
    }
    bind_persisted_cognition_head_caches_v2(
        caches,
        view,
        current,
        read.memory,
        &mut hash_work(),
        || false,
    )
    .unwrap()
}

pub(super) fn assert_seal(
    request: CognitionExpiryHistorySealV2<'_, '_>,
    mut caught: ExecutionTransaction<'_, impl MerkleNodeReader>,
    store: &IncrementalPageStore,
    source: &mut CognitionJournalFrontierReadV2<'_, '_, '_>,
    values: &mut ValueReadContext<'_, impl ValueNodeReader>,
    append: &CognitionJournalAppendV1,
    stale_current: bool,
) {
    let objects = source.objects;
    let memory = source.memory;
    let view = request.view;
    if stale_current {
        caught
            .append_fact(ExecutionFactRefV1 {
                kind: ExecutionFactKindV1::Event,
                id: [84; 32],
            })
            .unwrap();
    }
    let guard = caught.guard();
    let sealed = seal_cognition_expiry_history_result_v2(
        CognitionExpiryHistorySealV2 {
            guard: &guard,
            ..request
        },
        caught,
        store,
        &mut *source.io,
        &mut hash_work(),
        || false,
    );
    if stale_current {
        assert!(matches!(
            sealed,
            Err(SealWithFinalFactError::Execution(
                ExecutionError::StaleGuard
            ))
        ));
        return;
    }
    let sealed = sealed.unwrap();
    let result = sealed.record.facts.last().unwrap();
    assert_eq!(result.kind, ExecutionFactKindV1::Result);
    assert_eq!(sealed.record.facts.len(), 3);
    assert_eq!(
        sealed.record.facts[1].id,
        append.rows()[1].location.original
    );
    let original = objects
        .read_object_owned(&result.id, COGNITION_HISTORY_VIEW_V2_BYTES, &mut *source.io)
        .unwrap();
    let begin = COGNITION_HISTORY_VIEW_V2_MAGIC.len();
    let end = begin + COGNITION_HISTORY_VIEW_BYTES;
    assert_eq!(&original[..begin], COGNITION_HISTORY_VIEW_V2_MAGIC);
    let manifest = CognitionHistoryViewV1::from_canonical_bytes(
        &original[begin..end],
        memory,
        MemoryClass::Ordinary,
        || false,
    )
    .unwrap();
    assert_eq!(manifest.roots, sealed.record.after.digest().unwrap());
    assert_eq!(manifest.previous_view, Some(view.occurrence().location()));
    assert_eq!(manifest.revision, view.manifest().revision + 1);
    assert_eq!(&manifest.heads[0], request.current.head());
    assert_eq!(&manifest.heads[1..], &view.manifest().heads[1..]);
    assert_eq!(&manifest.indexes[0].root, append.index().root());
    assert_eq!(&manifest.indexes[1..], &view.manifest().indexes[1..]);
    assert_eq!(original[end], 1);
    let id: [u8; 32] = original[end + 1..end + 33].try_into().unwrap();
    let cache = recover_cognition_head_cache_v1(id, values, &mut hash_work(), || false).unwrap();
    assert_eq!(
        cache.state().body_bytes(),
        request.frontier.frontier().state().body_bytes()
    );
    let mut expected = view.derived().unwrap().clone();
    expected.caches[0] = Some(id);
    let expected = cognition_history_view_v2_bytes(&manifest, &expected, memory, || false).unwrap();
    assert_eq!(original.as_slice(), expected.as_slice());
}
