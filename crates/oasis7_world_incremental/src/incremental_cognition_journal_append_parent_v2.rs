//! Join the immutable accepted Journal append inputs from their actual owners.
use super::{CognitionLifecycleQualificationV2, binding, declared};
use crate::incremental_cognition_history::{
    AcceptedCognitionHistoryViewV1, BoundPersistedCognitionHeadCachesV2,
    CognitionHistoryCurrentBindingV1, CognitionHistoryFieldV1,
    CognitionHistoryIndexQualificationV1, CognitionOriginalIdentityStatusV1,
    IndexedCognitionOriginalV1,
};
use crate::incremental_cognition_history_hash_outboard::CognitionHeadHashStateV1;
use oasis7_formal_protocol::incremental_value::ValueTreeError;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
use std::mem::size_of;

#[derive(Clone, Copy)]
pub struct CognitionJournalAppendParentRequestV2<'a> {
    pub view: &'a ReservedValue<AcceptedCognitionHistoryViewV1>,
    pub current: &'a ReservedValue<CognitionHistoryCurrentBindingV1>,
    pub journal: &'a ReservedValue<CognitionHistoryIndexQualificationV1>,
    pub lifecycle: &'a ReservedValue<CognitionLifecycleQualificationV2>,
    pub caches: &'a ReservedValue<BoundPersistedCognitionHeadCachesV2>,
    pub last: Option<&'a ReservedValue<IndexedCognitionOriginalV1>>,
}

/// An immutable append predecessor for this exact accepted ordinary Journal.
/// This borrows the frontier owner's charged state through the preparation.
pub struct CognitionJournalAppendParentV2<'a> {
    roots: [u8; 32],
    head: [u8; 32],
    body: [u8; 32],
    sequence: u64,
    head_digest: Option<[u8; 32]>,
    count: u64,
    last_digest: Option<[u8; 32]>,
    frontier: &'a ReservedValue<CognitionHeadHashStateV1>,
    lifecycle: &'a ReservedValue<CognitionLifecycleQualificationV2>,
}

impl<'a> CognitionJournalAppendParentV2<'a> {
    pub fn roots_id(&self) -> [u8; 32] {
        self.roots
    }

    pub fn head_record_id(&self) -> [u8; 32] {
        self.head
    }

    pub fn head_body_id(&self) -> [u8; 32] {
        self.body
    }

    pub fn sequence(&self) -> u64 {
        self.sequence
    }

    pub fn head_digest(&self) -> Option<[u8; 32]> {
        self.head_digest
    }

    pub fn records(&self) -> u64 {
        self.count
    }

    pub fn last_event_digest(&self) -> Option<[u8; 32]> {
        self.last_digest
    }

    pub fn frontier(&self) -> &'a ReservedValue<CognitionHeadHashStateV1> {
        self.frontier
    }

    /// The exact lifecycle qualification already bound to this accepted parent.
    pub fn lifecycle(&self) -> &'a ReservedValue<CognitionLifecycleQualificationV2> {
        self.lifecycle
    }
}

pub fn bind_cognition_journal_append_parent_v2<'a>(
    request: CognitionJournalAppendParentRequestV2<'a>,
    memory: &MemoryBudget,
    mut cancelled: impl FnMut() -> bool,
) -> Result<ReservedValue<CognitionJournalAppendParentV2<'a>>, ValueTreeError> {
    if cancelled() {
        return Err(ValueTreeError::Cancelled);
    }
    let CognitionJournalAppendParentRequestV2 {
        view,
        current,
        journal,
        lifecycle,
        caches,
        last,
    } = request;
    binding(view, current, journal, memory)?;
    let roots = current.roots_id();
    let head = current.head_record_id();
    let body = view.occurrence().head_body_id();
    let count = journal.record_count();
    let declared_head = &view.manifest().heads[0];
    if !lifecycle.uses_budget(memory)
        || lifecycle.reserved_bytes() < size_of::<CognitionLifecycleQualificationV2>()
        || lifecycle.class != MemoryClass::Ordinary
        || lifecycle.head != head
        || lifecycle.roots != roots
        || lifecycle.records != count
        || &lifecycle.journal != journal.root()
        || lifecycle.root() != declared(view)?
        || !caches.uses_budget(memory)
        || caches.reserved_bytes() < size_of::<BoundPersistedCognitionHeadCachesV2>()
        || caches.roots_id() != roots
        || caches.head_record_id() != head
    {
        return Err(ValueTreeError::Invalid(
            "Cognition Journal append parent binding",
        ));
    }
    let expected_cache =
        view.derived()
            .and_then(|refs| refs.caches[0])
            .ok_or(ValueTreeError::Invalid(
                "Cognition Journal append parent cache",
            ))?;
    let cache = caches
        .cache(0)
        .filter(|cache| cache.id() == expected_cache)
        .ok_or(ValueTreeError::Invalid(
            "Cognition Journal append parent cache",
        ))?;
    if !cache.uses_budget(memory)
        || !cache.state().uses_budget(memory)
        || cache.state().allocation_class() != MemoryClass::Ordinary
    {
        return Err(ValueTreeError::Invalid(
            "Cognition Journal append parent cache",
        ));
    }
    let last_digest = match (count.checked_sub(1), last) {
        (None, None) if declared_head.sequence == 0 && cache.state().body_bytes() == 0 => None,
        (Some(ordinal), Some(last)) => {
            let semantic = last.schema().semantic();
            if !last.uses_budget(memory)
                || last.reserved_bytes() < size_of::<IndexedCognitionOriginalV1>()
                || last.ordinal() != ordinal
                || last.roots_id() != &roots
                || last.head_record_id() != &head
                || last.head_body_id() != &body
                || semantic.class() != MemoryClass::Ordinary
                || semantic.field() != CognitionHistoryFieldV1::JournalEvents
                || semantic.sequence() != Some(declared_head.sequence)
                || declared_head.digest.is_none()
            {
                return Err(ValueTreeError::Invalid(
                    "Cognition Journal append parent tail",
                ));
            }
            let CognitionOriginalIdentityStatusV1::DigestMatched(digest) =
                semantic.identity_status()
            else {
                return Err(ValueTreeError::Invalid(
                    "Cognition Journal append parent identity",
                ));
            };
            Some(digest)
        }
        _ => {
            return Err(ValueTreeError::Invalid(
                "Cognition Journal append parent tail",
            ));
        }
    };
    let fee = memory.reserve(
        size_of::<CognitionJournalAppendParentV2<'_>>(),
        MemoryClass::Ordinary,
    )?;
    if cancelled() {
        return Err(ValueTreeError::Cancelled);
    }
    Ok(fee.retain(CognitionJournalAppendParentV2 {
        roots,
        head,
        body,
        sequence: declared_head.sequence,
        head_digest: declared_head.digest,
        count,
        last_digest,
        frontier: cache.state(),
        lifecycle,
    }))
}
