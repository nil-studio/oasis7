//! Detached, paid native digest-to-original Journal map. It does not certify
//! the legacy flat head or supply ordinary World readiness on its own.
use super::*;
use crate::{
    incremental_cognition_lifecycle_qualification_v2::CognitionJournalAppendParentV2,
    incremental_field_member::{
        MemberPayloadRefV1, MemberRecordError, MemberRecordWriteContext, write_member_record_v1,
    },
    incremental_field_read::WorldFieldReadContextV1,
    incremental_projection::{FieldDescriptor, FieldDestination, FieldOwner, FieldShape},
    incremental_record_tree as tree,
    incremental_world_field_key::WorldFieldRecordKindV1,
};
use oasis7_formal_protocol::{
    incremental_execution::ExecutionError,
    incremental_material::{CoreError, VerifiedFactHistoryExtensionV1, inherit_fact_occurrence_v1},
    incremental_state::{MerkleNodeReader, StateNamespaceV1, StatePageWriter, StateRootV1},
    incremental_value::{ValueNodeReader, ValueTreeError},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, ReservedValue};

const OWNER_BYTES: usize = 8 << 10;
const LABELS: tree::RecordTreeLabelsV1 = tree::RecordTreeLabelsV1 {
    read: "Cognition Journal digest-map read",
    pending: "Cognition Journal digest-map pending",
    tree: "Cognition Journal digest-map tree",
    digest: "Cognition Journal digest-map key digest",
    read_allowance: "Cognition Journal digest-map read allowance",
    admission: "Cognition Journal digest-map admission",
    bound: "Cognition Journal digest-map bound",
    producer_pool: "Cognition Journal digest-map pool",
    page: "Cognition Journal digest-map page",
    write_allowance: "Cognition Journal digest-map write allowance",
};
const FIELD: FieldDescriptor = FieldDescriptor {
    owner: FieldOwner::Cognition,
    name: "history.journal.digest.index.v1",
    destination: FieldDestination::State(StateNamespaceV1::Artifacts),
    shape: FieldShape::ByteMap,
};

fn invalid() -> ValueTreeError {
    ValueTreeError::Invalid("Cognition Journal digest-map source")
}

fn digest_text(digest: &[u8; 32], output: &mut [u8; 64]) {
    hex::encode_to_slice(digest, output).expect("fixed Journal digest text");
}

pub struct CognitionJournalDigestMapWorkV1 {
    pub cells_remaining: u64,
    pub max_pending_node_bytes: usize,
}
impl CognitionJournalDigestMapWorkV1 {
    fn cell(&mut self) -> Result<(), ValueTreeError> {
        self.cells_remaining =
            self.cells_remaining
                .checked_sub(1)
                .ok_or(ValueTreeError::ResourceLimited(
                    "Cognition Journal digest-map cells",
                ))?;
        Ok(())
    }
}

struct DigestCut {
    head: [u8; 32],
    body: [u8; 32],
    roots: [u8; 32],
    locator: CognitionHistoryIndexRefV1,
    native: CognitionHistoryHeadV1,
    tail: Option<[u8; 32]>,
}

impl DigestCut {
    fn bind(
        parent: &ReservedValue<CognitionJournalAppendParentV2<'_>>,
        view: &ReservedValue<AcceptedCognitionHistoryViewV1>,
        memory: &MemoryBudget,
    ) -> Result<Self, ValueTreeError> {
        let occurrence = view.occurrence();
        let locator = view
            .manifest()
            .index_ref(CognitionHistoryFieldV1::JournalEvents);
        let native = &view.manifest().heads[0];
        if !parent.uses_budget(memory)
            || !view.uses_budget(memory)
            || occurrence.allocation_class() != MemoryClass::Ordinary
            || occurrence.head_record_id() != parent.head_record_id()
            || occurrence.head_body_id() != parent.head_body_id()
            || occurrence.roots_id() != parent.roots_id()
            || locator.records != parent.records()
            || native.sequence != parent.sequence()
            || native.digest != parent.head_digest()
        {
            return Err(invalid());
        }
        Ok(Self {
            head: parent.head_record_id(),
            body: parent.head_body_id(),
            roots: parent.roots_id(),
            locator: locator.clone(),
            native: native.clone(),
            tail: parent.last_event_digest(),
        })
    }

    fn matches_view(&self, view: &AcceptedCognitionHistoryViewV1) -> bool {
        let occurrence = view.occurrence();
        occurrence.head_record_id() == self.head
            && occurrence.head_body_id() == self.body
            && occurrence.roots_id() == self.roots
            && view
                .manifest()
                .index_ref(CognitionHistoryFieldV1::JournalEvents)
                == &self.locator
            && view.manifest().heads[0] == self.native
    }
}

/// Built only from the ordered native identities of one accepted Journal
/// index. Full original head replay remains the consuming owner's obligation.
pub struct CognitionJournalDigestMapV1 {
    cut: DigestCut,
    root: StateRootV1,
}

/// An unpublished physical map for the accepted Journal ordinal walk.
// dark: #8600
pub struct CognitionJournalDigestMapBuilderV1 {
    charge: MemoryReservation,
    map: CognitionJournalDigestMapV1,
    next: u64,
    tail: Option<[u8; 32]>,
    failed: bool,
}

impl CognitionJournalDigestMapBuilderV1 {
    pub fn new(
        parent: &ReservedValue<CognitionJournalAppendParentV2<'_>>,
        view: &ReservedValue<AcceptedCognitionHistoryViewV1>,
        memory: &MemoryBudget,
        work: &mut CognitionJournalDigestMapWorkV1,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Self, ValueTreeError> {
        work.cell()?;
        if cancelled() {
            return Err(ValueTreeError::Cancelled);
        }
        let charge = memory.reserve(OWNER_BYTES, MemoryClass::Ordinary)?;
        let cut = DigestCut::bind(parent, view, memory)?;
        let root = StateRootV1::empty(StateNamespaceV1::Artifacts).map_err(|_| invalid())?;
        Ok(Self {
            charge,
            map: CognitionJournalDigestMapV1 { cut, root },
            next: 0,
            tail: None,
            failed: false,
        })
    }

    /// Prepare the accepted successor while keeping the previous map intact.
    /// The caller must still prove the successor locator root is an append of
    /// the old one and verify the new native flat head before exposing reads.
    pub fn append_after_acceptance(
        map: &ReservedValue<CognitionJournalDigestMapV1>,
        request: CognitionJournalDigestMapSuccessorV1<'_>,
        memory: &MemoryBudget,
        work: &mut CognitionJournalDigestMapWorkV1,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Self, ValueTreeError> {
        work.cell()?;
        if cancelled() {
            return Err(ValueTreeError::Cancelled);
        }
        let charge = memory.reserve(OWNER_BYTES, MemoryClass::Ordinary)?;
        let cut = qualify_digest_map_successor(map, request, memory, &mut cancelled)?;
        let next = map.cut.locator.records;
        if cut.locator.records <= next {
            return Err(invalid());
        }
        let tail = map.cut.tail;
        let root = map.root.clone();
        Ok(Self {
            charge,
            map: CognitionJournalDigestMapV1 { cut, root },
            next,
            tail,
            failed: false,
        })
    }

    pub fn push<M, R, E, C, W, D>(
        &mut self,
        original: &ReservedValue<IndexedCognitionOriginalV1>,
        read: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
        write: &mut MemberRecordWriteContext<'_, W, D>,
        work: &mut CognitionJournalDigestMapWorkV1,
    ) -> Result<(), MemberRecordError>
    where
        M: MerkleNodeReader,
        R: ValueNodeReader,
        E: FnMut() -> Option<ValueTreeError>,
        C: FnMut() -> bool,
        W: StatePageWriter,
        D: FnMut() -> bool,
    {
        if self.failed {
            return Err(invalid().into());
        }
        self.failed = true;
        read.check()?;
        work.cell()?;
        let memory = read.values.memory;
        let semantic = original.schema().semantic();
        let digest = match semantic.identity_status() {
            CognitionOriginalIdentityStatusV1::DigestMatched(digest) => digest,
            _ => return Err(invalid().into()),
        };
        let cut = &self.map.cut;
        if !self.charge.uses_budget(memory)
            || read.values.class != MemoryClass::Ordinary
            || !write.memory.same_pool(memory)
            || !original.uses_budget(memory)
            || semantic.class() != MemoryClass::Ordinary
            || semantic.field() != CognitionHistoryFieldV1::JournalEvents
            || self.next >= cut.locator.records
            || original.ordinal() != self.next
            || semantic.sequence() != self.next.checked_add(1)
            || semantic.parent() != Some(self.tail)
            || original.head_record_id() != &cut.head
            || original.roots_id() != &cut.roots
            || original.head_body_id() != &cut.body
        {
            return Err(invalid().into());
        }

        let mut text = [0; 64];
        digest_text(&digest, &mut text);
        let key = std::str::from_utf8(&text).expect("hex Journal digest");
        let bytes = original.row().bytes();
        let row = write_member_record_v1(
            FIELD,
            WorldFieldRecordKindV1::Bytes,
            key,
            MemberPayloadRefV1::Bytes(&bytes),
            write,
        )?;
        let root = tree::edit(
            self.map.root.clone(),
            &row.field_key,
            (None, Some(row.value_root)),
            &mut read.values,
            write,
            &mut read.cancelled,
            tree::RecordTreeWritePolicyV1 {
                max_pending_node_bytes: work.max_pending_node_bytes,
                labels: LABELS,
            },
        )?;
        if root.leaf_count != self.next + 1 {
            return Err(invalid().into());
        }
        self.map.root = root;
        self.next += 1;
        self.tail = Some(digest);
        if (read.cancelled)() || (write.cancelled)() {
            return Err(ValueTreeError::Cancelled.into());
        }
        self.failed = false;
        Ok(())
    }

    pub fn finish(
        self,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<ReservedValue<CognitionJournalDigestMapV1>, ValueTreeError> {
        if self.failed
            || self.next != self.map.cut.locator.records
            || self.tail != self.map.cut.tail
        {
            return Err(invalid());
        }
        if cancelled() {
            return Err(ValueTreeError::Cancelled);
        }
        Ok(self.charge.retain(self.map))
    }
}

impl CognitionJournalDigestMapV1 {
    pub fn head_record_id(&self) -> [u8; 32] {
        self.cut.head
    }

    pub fn root_set_id(&self) -> [u8; 32] {
        self.cut.roots
    }

    pub fn head_body_id(&self) -> [u8; 32] {
        self.cut.body
    }

    /// This detached lookup qualifies only the local map leaf.
    pub fn read<M, R, E, C>(
        map: &ReservedValue<Self>,
        digest: &[u8; 32],
        read: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
        work: &mut CognitionJournalDigestMapWorkV1,
    ) -> Result<Option<CognitionHistoryIndexRowV1>, ValueTreeError>
    where
        M: MerkleNodeReader,
        R: ValueNodeReader,
        E: FnMut() -> Option<ValueTreeError>,
        C: FnMut() -> bool,
    {
        read.check()?;
        work.cell()?;
        if !map.uses_budget(read.values.memory) || read.values.class != MemoryClass::Ordinary {
            return Err(invalid());
        }
        let mut text = [0; 64];
        digest_text(digest, &mut text);
        let key = std::str::from_utf8(&text).expect("hex Journal digest");
        let mut records = read.records();
        let (key, semantic) = records.key(FIELD, WorldFieldRecordKindV1::Bytes, key)?;
        let Some(id) = tree::lookup(&map.root, &key, &mut records, LABELS)? else {
            return Ok(None);
        };
        let original = records.fixed::<{ super::index::ROW_BYTES }>(
            &id,
            &key,
            semantic,
            crate::incremental_field_member::MemberPayloadCodecV1::Bytes,
        )?;
        Ok(Some(CognitionHistoryIndexRowV1::decode(&original)))
    }
}

pub struct CognitionJournalDigestMapSuccessorV1<'a> {
    pub before: &'a ReservedValue<AcceptedCognitionHistoryViewV1>,
    pub after: &'a ReservedValue<AcceptedCognitionHistoryViewV1>,
    pub after_parent: &'a ReservedValue<CognitionJournalAppendParentV2<'a>>,
    pub extension: &'a ReservedValue<VerifiedFactHistoryExtensionV1>,
}

pub type CognitionUnchangedJournalDigestMapV1<'a> = CognitionJournalDigestMapSuccessorV1<'a>;

/// Create another retained owner only for the direct authenticated successor
/// whose accepted Journal locator/root and native head stayed exactly equal.
// dark: #8600
pub fn carry_unchanged_cognition_journal_digest_map_v1(
    map: &ReservedValue<CognitionJournalDigestMapV1>,
    request: CognitionUnchangedJournalDigestMapV1<'_>,
    memory: &MemoryBudget,
    work: &mut CognitionJournalDigestMapWorkV1,
    mut cancelled: impl FnMut() -> bool,
) -> Result<ReservedValue<CognitionJournalDigestMapV1>, ValueTreeError> {
    work.cell()?;
    if cancelled() {
        return Err(ValueTreeError::Cancelled);
    }
    let charge = memory.reserve(OWNER_BYTES, MemoryClass::Ordinary)?;
    let successor = qualify_digest_map_successor(map, request, memory, &mut cancelled)?;
    if map.cut.locator != successor.locator
        || map.cut.native != successor.native
        || map.cut.tail != successor.tail
    {
        return Err(invalid());
    }
    Ok(charge.retain(CognitionJournalDigestMapV1 {
        cut: successor,
        root: map.root.clone(),
    }))
}

fn qualify_digest_map_successor(
    map: &ReservedValue<CognitionJournalDigestMapV1>,
    request: CognitionJournalDigestMapSuccessorV1<'_>,
    memory: &MemoryBudget,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<DigestCut, ValueTreeError> {
    if cancelled() {
        return Err(ValueTreeError::Cancelled);
    }
    let before = request.before;
    let after = request.after;
    if !map.uses_budget(memory)
        || !before.uses_budget(memory)
        || !after.uses_budget(memory)
        || !map.cut.matches_view(before)
        || after.manifest().previous_view != Some(before.occurrence().location())
        || before.manifest().revision.checked_add(1) != Some(after.manifest().revision)
    {
        return Err(invalid());
    }
    let inherited = inherit_fact_occurrence_v1(
        before.occurrence(),
        request.extension,
        memory,
        &mut *cancelled,
    )
    .map_err(|error| match error {
        CoreError::Cancelled => ValueTreeError::Cancelled,
        CoreError::Execution(ExecutionError::Memory(error)) => ValueTreeError::Memory(error),
        _ => invalid(),
    })?;
    let successor = DigestCut::bind(request.after_parent, after, memory)?;
    if inherited.head_record_id() != successor.head
        || inherited.head_body_id() != successor.body
        || inherited.roots_id() != successor.roots
    {
        return Err(invalid());
    }
    if cancelled() {
        return Err(ValueTreeError::Cancelled);
    }
    Ok(successor)
}
