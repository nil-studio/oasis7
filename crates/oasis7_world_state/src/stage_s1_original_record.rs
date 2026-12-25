//! The closed Stage S1 O7 original wire. The decoded graph carries DATA for
//! replay; only the eventual Runtime consumer can authorize or apply it.
use super::*;
use crate::world_event::WorldEvent;
use oasis7_client_api::orthogonal_response::{AuthorityOperation, DecimalU64, IntentReceipt};
use oasis7_proto::{
    budgeted_cbor::{CborSpan, DecodeError, DecodeFrame, DecodeResult, decode_budgeted_cbor_root},
    memory_budget::PaidValue,
    orthogonal_intent::BlobRefList,
};
use serde::ser::SerializeSeq;
use std::{fmt, mem::size_of, ops::Range};

const ORIGINAL: &str = "oasis7.host.original.v1";
const SEALED: &str = "oasis7.host.sealed-original.v1";
const MAX_OPERATIONS: u64 = 128;

#[path = "stage_s1_original_authority.rs"]
mod authority_events;

/// The physical frame identity and expected previous ledger supplied by the
/// actual reader. These are checked against canonical original contents.
#[derive(Clone, Copy)]
pub struct StageS1OriginalExpectation {
    pub tick: u64,
    pub leader_epoch: u64,
    pub parent_ledger: [u8; 32],
}

#[derive(Clone, Copy)]
pub struct StageS1OriginalLimits {
    pub payload_bytes: usize,
    pub metadata_bytes: usize,
    pub event_bytes: usize,
}

/// Borrowed originals from a prepared Runtime batch. Encoding this wire
/// image grants no durable or installation authority.
pub struct StageS1OriginalWrite<'a> {
    pub identity: StageS1OriginalExpectation,
    pub deterministic_time_ms: u64,
    pub parent_roots: &'a [u8],
    pub next_roots: &'a [u8],
    pub state_root: &'a str,
    pub authorization_root: &'a str,
    pub receipts_root: &'a str,
    pub operations: &'a [StageS1OriginalOperation],
    pub events: &'a [WorldEvent],
    pub tail: Range<usize>,
    pub consumed: &'a BlobRefList,
}

pub struct StageS1OriginalImage {
    payload: ReservedValue<Vec<u8>>,
    ledger: [u8; 32],
}

impl StageS1OriginalImage {
    pub fn payload(&self) -> &[u8] {
        &self.payload
    }

    pub fn ledger(&self) -> [u8; 32] {
        self.ledger
    }
}

#[derive(Debug)]
pub enum StageS1OriginalReadError {
    Malformed,
    ForeignFrame,
    StaleParent,
    Control(ControlPageError),
}

impl From<ControlPageError> for StageS1OriginalReadError {
    fn from(error: ControlPageError) -> Self {
        Self::Control(error)
    }
}

impl fmt::Display for StageS1OriginalReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed => f.write_str("malformed Stage S1 original DATA"),
            Self::ForeignFrame => f.write_str("Stage S1 original frame identity mismatch"),
            Self::StaleParent => f.write_str("Stage S1 original ledger parent mismatch"),
            Self::Control(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for StageS1OriginalReadError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StageS1OriginalKind {
    Intent,
    Register,
    Revoke,
}

pub enum StageS1OriginalReceipt {
    Intent(IntentReceipt),
    Register(AuthorityOperation),
    Revoke(AuthorityOperation),
}

impl StageS1OriginalReceipt {
    fn tick(&self) -> u64 {
        match self {
            Self::Intent(receipt) => receipt.commit_tick.get(),
            Self::Register(receipt) | Self::Revoke(receipt) => receipt.commit_tick.get(),
        }
    }
}

pub struct StageS1OriginalOperation {
    pub kind: StageS1OriginalKind,
    pub original: Vec<u8>,
    pub actor: [u8; 32],
    pub epoch: u32,
    pub sequence: u64,
    pub receipt: StageS1OriginalReceipt,
    pub digest: [u8; 32],
    pub ordinal: u32,
    pub event_start: usize,
    pub event_end: usize,
    pub spend: u64,
}

pub struct StageS1OriginalMetadata<'a> {
    pub tick: u64,
    pub leader_epoch: u64,
    pub deterministic_time_ms: u64,
    pub parent_ledger: [u8; 32],
    pub ledger: [u8; 32],
    pub parent_roots: &'a [u8],
    pub next_roots: &'a [u8],
    pub state_root: &'a str,
    pub authorization_root: &'a str,
    pub receipts_root: &'a str,
    pub operations: &'a [StageS1OriginalOperation],
    pub tail: Range<usize>,
    pub consumed: &'a BlobRefList,
}

struct OriginalData {
    bytes: Vec<u8>,
    ledger: [u8; 32],
    parent_ledger: [u8; 32],
    tick: u64,
    epoch: u64,
    time: u64,
    parent_roots: Vec<u8>,
    next_roots: Vec<u8>,
    state: String,
    authorization: String,
    receipts: String,
    operations: Vec<StageS1OriginalOperation>,
    tail: (usize, usize),
    consumed: BlobRefList,
    event_spans: Vec<(usize, usize)>,
}

/// All original events and their funding remain live with this decoded record.
pub struct StageS1OriginalRecord {
    data: PaidValue<OriginalData>,
    events: ReservedValue<Vec<WorldEvent>>,
}

impl StageS1OriginalRecord {
    /// The decoded event graph and record metadata use the same pool.
    // dark: #8601
    pub fn uses_budget(&self, memory: &oasis7_proto::memory_budget::MemoryBudget) -> bool {
        self.events.uses_budget(memory)
    }

    pub fn metadata(&self) -> StageS1OriginalMetadata<'_> {
        let data = self.data.value();
        StageS1OriginalMetadata {
            tick: data.tick,
            leader_epoch: data.epoch,
            deterministic_time_ms: data.time,
            parent_ledger: data.parent_ledger,
            ledger: data.ledger,
            parent_roots: &data.parent_roots,
            next_roots: &data.next_roots,
            state_root: &data.state,
            authorization_root: &data.authorization,
            receipts_root: &data.receipts,
            operations: &data.operations,
            tail: data.tail.0..data.tail.1,
            consumed: &data.consumed,
        }
    }

    pub fn events(&self) -> &[WorldEvent] {
        &self.events
    }
}

fn invalid() -> DecodeError {
    DecodeError::Invalid
}

fn original_hash(
    frame: &mut DecodeFrame<'_, '_>,
    bytes: &[u8],
    depth: usize,
) -> DecodeResult<[u8; 32]> {
    frame.work(bytes.len(), depth)?;
    frame.comparisons(bytes.len().div_ceil(64) + bytes.len().div_ceil(1024), 0)?;
    Ok(*blake3::hash(bytes).as_bytes())
}

struct Bytes<'a>(&'a [u8]);
impl Serialize for Bytes<'_> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_bytes(self.0)
    }
}

impl Serialize for OriginalData {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        (SEALED, Bytes(&self.bytes), self.ledger).serialize(serializer)
    }
}

impl Serialize for StageS1OriginalWrite<'_> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        let mut consumed = [None; 8];
        for (slot, item) in consumed.iter_mut().zip(self.consumed.iter()) {
            *slot = Some((item.cid, item.byte_len, item.kind as u8));
        }
        (
            ORIGINAL,
            self.identity.tick,
            self.identity.leader_epoch,
            self.deterministic_time_ms,
            self.parent_roots,
            self.next_roots,
            self.state_root,
            self.authorization_root,
            self.receipts_root,
            self.identity.parent_ledger,
            self.events,
            Operations(self.operations),
            (self.tail.start, self.tail.end),
            consumed,
        )
            .serialize(serializer)
    }
}

fn span(_d: &mut DecodeFrame<'_, '_>, s: CborSpan, _depth: usize) -> DecodeResult<CborSpan> {
    Ok(s)
}
fn byte(d: &mut DecodeFrame<'_, '_>, s: CborSpan, depth: usize) -> DecodeResult<u8> {
    d.integer(s, depth)
}
fn unsigned(d: &mut DecodeFrame<'_, '_>, s: CborSpan, depth: usize) -> DecodeResult<usize> {
    d.integer(s, depth)
}

fn array(d: &mut DecodeFrame<'_, '_>, s: CborSpan, depth: usize) -> DecodeResult<[u8; 32]> {
    d.fixed_array(s, depth, byte)
}
fn decimal(d: &mut DecodeFrame<'_, '_>, s: CborSpan, depth: usize) -> DecodeResult<DecimalU64> {
    let value = d.text(s, depth)?;
    if value.is_empty()
        || value.len() > 20
        || value.len() > 1 && value.starts_with('0')
        || !value.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(invalid());
    }
    value
        .parse::<u64>()
        .map(DecimalU64::from)
        .map_err(|_| invalid())
}
fn required<const N: usize>(fields: [Option<CborSpan>; N]) -> DecodeResult<[CborSpan; N]> {
    if fields.iter().any(Option::is_none) {
        return Err(invalid());
    }
    Ok(fields.map(Option::unwrap))
}
fn authority(
    d: &mut DecodeFrame<'_, '_>,
    s: CborSpan,
    depth: usize,
) -> DecodeResult<AuthorityOperation> {
    let f = required(d.fields(
        s,
        [
            "actor_pubkey",
            "session_epoch",
            "commit_tick",
            "receipt_hash",
            "repeated",
        ],
        None,
        depth,
    )?)?;
    Ok(AuthorityOperation {
        actor_pubkey: array(d, f[0], depth + 1)?,
        session_epoch: d.integer(f[1], depth + 1)?,
        commit_tick: decimal(d, f[2], depth + 1)?,
        receipt_hash: array(d, f[3], depth + 1)?,
        repeated: d.boolean(f[4], depth + 1)?,
    })
}
fn intent(d: &mut DecodeFrame<'_, '_>, s: CborSpan, depth: usize) -> DecodeResult<IntentReceipt> {
    let f = required(d.fields(
        s,
        [
            "actor_pubkey",
            "session_epoch",
            "client_seq",
            "commit_tick",
            "original_intent_digest",
            "receipt_hash",
            "outcome_code",
        ],
        None,
        depth,
    )?)?;
    Ok(IntentReceipt {
        actor_pubkey: array(d, f[0], depth + 1)?,
        session_epoch: d.integer(f[1], depth + 1)?,
        client_seq: decimal(d, f[2], depth + 1)?,
        commit_tick: decimal(d, f[3], depth + 1)?,
        original_intent_digest: array(d, f[4], depth + 1)?,
        receipt_hash: array(d, f[5], depth + 1)?,
        outcome_code: d.integer(f[6], depth + 1)?,
    })
}
fn operation(
    d: &mut DecodeFrame<'_, '_>,
    s: CborSpan,
    depth: usize,
) -> DecodeResult<StageS1OriginalOperation> {
    let f = d.fixed_array::<CborSpan, 11>(s, depth, span)?;
    let kind = match d.integer::<u8>(f[0], depth + 1)? {
        1 => StageS1OriginalKind::Intent,
        2 => StageS1OriginalKind::Register,
        3 => StageS1OriginalKind::Revoke,
        _ => return Err(invalid()),
    };
    let original = d.sequence(f[1], depth + 1, byte)?;
    let digest = array(d, f[2], depth + 1)?;
    if original.is_empty() || original_hash(d, &original, depth + 1)? != digest {
        return Err(invalid());
    }
    let actor = array(d, f[4], depth + 1)?;
    let epoch: u32 = d.integer(f[5], depth + 1)?;
    let sequence = d.integer(f[6], depth + 1)?;
    let receipt = match kind {
        StageS1OriginalKind::Intent => {
            let r = intent(d, f[10], depth + 1)?;
            if r.actor_pubkey != actor
                || r.session_epoch != epoch
                || r.client_seq.get() != sequence
                || r.original_intent_digest != digest
            {
                return Err(invalid());
            }
            StageS1OriginalReceipt::Intent(r)
        }
        StageS1OriginalKind::Register | StageS1OriginalKind::Revoke => {
            let r = authority(d, f[10], depth + 1)?;
            let expected_epoch = if kind == StageS1OriginalKind::Revoke {
                epoch.checked_add(1)
            } else {
                Some(epoch)
            };
            if r.actor_pubkey != actor || Some(r.session_epoch) != expected_epoch || r.repeated {
                return Err(invalid());
            }
            if kind == StageS1OriginalKind::Register {
                StageS1OriginalReceipt::Register(r)
            } else {
                StageS1OriginalReceipt::Revoke(r)
            }
        }
    };
    Ok(StageS1OriginalOperation {
        kind,
        original,
        actor,
        epoch,
        sequence,
        receipt,
        digest,
        ordinal: d.integer(f[3], depth + 1)?,
        event_start: d.integer(f[7], depth + 1)?,
        event_end: d.integer(f[8], depth + 1)?,
        spend: d.integer(f[9], depth + 1)?,
    })
}

fn consumed(
    d: &mut DecodeFrame<'_, '_>,
    s: CborSpan,
    depth: usize,
) -> DecodeResult<Option<oasis7_proto::orthogonal_intent::BlobRef>> {
    use oasis7_proto::orthogonal_intent::{BlobKind, BlobRef};
    if d.null(s, depth)? {
        return Ok(None);
    }
    let f = d.fixed_array::<CborSpan, 3>(s, depth, span)?;
    let kind = match d.integer::<u8>(f[2], depth + 1)? {
        1 => BlobKind::WasmModule,
        2 => BlobKind::Blueprint,
        3 => BlobKind::AgentArchive,
        _ => return Err(invalid()),
    };
    Ok(Some(BlobRef {
        cid: array(d, f[0], depth + 1)?,
        byte_len: d.integer(f[1], depth + 1)?,
        kind,
    }))
}

fn event_span(
    d: &mut DecodeFrame<'_, '_>,
    s: CborSpan,
    depth: usize,
) -> DecodeResult<(usize, usize)> {
    d.work(2 * size_of::<(usize, usize)>(), depth)?;
    Ok((s.start(), s.end()))
}

fn build(d: &mut DecodeFrame<'_, '_>, s: CborSpan) -> DecodeResult<OriginalData> {
    let outer = d.fixed_array::<CborSpan, 3>(s, 0, span)?;
    if d.text(outer[0], 1)? != SEALED {
        return Err(invalid());
    }
    let (major, length, start) = d.head(outer[1].start(), 1)?;
    let length = usize::try_from(length).map_err(|_| invalid())?;
    if major != 2 || start.checked_add(length) != Some(outer[1].end()) {
        return Err(invalid());
    }
    let inner = d.span(start, outer[1].end())?;
    let original = d.bytes(inner)?;
    let ledger = array(d, outer[2], 1)?;
    if original_hash(d, original, 1)? != ledger {
        return Err(invalid());
    }

    let fields = d.fixed_array::<CborSpan, 14>(inner, 0, span)?;
    if d.text(fields[0], 1)? != ORIGINAL {
        return Err(invalid());
    }
    let tick = d.integer(fields[1], 1)?;
    let epoch = d.integer(fields[2], 1)?;
    let time = d.integer(fields[3], 1)?;
    let parent_roots = d.sequence(fields[4], 1, byte)?;
    let next_roots = d.sequence(fields[5], 1, byte)?;
    let state = d.string(fields[6], 1)?;
    let authorization = d.string(fields[7], 1)?;
    let receipts = d.string(fields[8], 1)?;
    let parent_ledger = array(d, fields[9], 1)?;
    let mut event_spans = d.sequence(fields[10], 1, event_span)?;
    let (major, count, _) = d.head(fields[11].start(), 1)?;
    if major != 4 || count > MAX_OPERATIONS {
        return Err(invalid());
    }
    let operations = d.sequence(fields[11], 1, operation)?;
    let [tail_start, tail_end] = d.fixed_array::<usize, 2>(fields[12], 1, unsigned)?;
    if tick == 0
        || tail_start > tail_end
        || tail_end != event_spans.len()
        || operations.is_empty() && tail_start == tail_end
    {
        return Err(invalid());
    }
    for (first, last) in &mut event_spans {
        d.work(2 * size_of::<(usize, usize)>(), 2)?;
        *first = first.checked_sub(start).ok_or_else(invalid)?;
        *last = last.checked_sub(start).ok_or_else(invalid)?;
    }
    let mut end = 0;
    for (ordinal, op) in operations.iter().enumerate() {
        d.work(2 * size_of::<StageS1OriginalOperation>(), 2)?;
        if op.ordinal as usize != ordinal
            || op.event_start != end
            || op.event_end < end
            || op.event_end > tail_start
            || op.receipt.tick() != tick
        {
            return Err(invalid());
        }
        end = op.event_end;
    }
    if end != tail_start {
        return Err(invalid());
    }

    let slots = d.fixed_array::<Option<oasis7_proto::orthogonal_intent::BlobRef>, 8>(
        fields[13], 1, consumed,
    )?;
    let mut consumed = BlobRefList::default();
    let mut empty = false;
    for slot in slots {
        match slot {
            None => empty = true,
            Some(item) => {
                if empty {
                    return Err(invalid());
                }
                consumed.push(item).map_err(|_| invalid())?;
            }
        }
    }
    d.work(length, 1)?;
    d.pay(length)?;
    let mut bytes = Vec::with_capacity(length);
    if bytes.capacity() != length {
        return Err(DecodeError::Memory);
    }
    bytes.extend_from_slice(original);
    Ok(OriginalData {
        bytes,
        ledger,
        parent_ledger,
        tick,
        epoch,
        time,
        parent_roots,
        next_roots,
        state,
        authorization,
        receipts,
        operations,
        tail: (tail_start, tail_end),
        consumed,
        event_spans,
    })
}

struct Operations<'a>(&'a [StageS1OriginalOperation]);
impl Serialize for Operations<'_> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        let mut sequence = serializer.serialize_seq(Some(self.0.len()))?;
        for op in self.0 {
            let kind = match op.kind {
                StageS1OriginalKind::Intent => 1u8,
                StageS1OriginalKind::Register => 2,
                StageS1OriginalKind::Revoke => 3,
            };
            match &op.receipt {
                StageS1OriginalReceipt::Intent(receipt) => {
                    serialize_operation(&mut sequence, kind, op, receipt)?
                }
                StageS1OriginalReceipt::Register(receipt)
                | StageS1OriginalReceipt::Revoke(receipt) => {
                    serialize_operation(&mut sequence, kind, op, receipt)?
                }
            }
        }
        sequence.end()
    }
}

fn serialize_operation<S: SerializeSeq, R: Serialize>(
    sequence: &mut S,
    kind: u8,
    op: &StageS1OriginalOperation,
    receipt: &R,
) -> std::result::Result<(), S::Error> {
    sequence.serialize_element(&(
        kind,
        op.original.as_slice(),
        op.digest,
        op.ordinal,
        op.actor,
        op.epoch,
        op.sequence,
        op.event_start,
        op.event_end,
        op.spend,
        receipt,
    ))
}

fn compare_inner<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    data: &OriginalData,
    events: &[WorldEvent],
) -> std::result::Result<(), StageS1OriginalReadError> {
    let original = StageS1OriginalWrite {
        identity: StageS1OriginalExpectation {
            tick: data.tick,
            leader_epoch: data.epoch,
            parent_ledger: data.parent_ledger,
        },
        deterministic_time_ms: data.time,
        parent_roots: &data.parent_roots,
        next_roots: &data.next_roots,
        state_root: &data.state,
        authorization_root: &data.authorization,
        receipts_root: &data.receipts,
        operations: &data.operations,
        events,
        tail: data.tail.0..data.tail.1,
        consumed: &data.consumed,
    };

    // The actual wire depth has already been charged by DecodeFrame, including
    // event nodes. This comparison counts Serde frames, not wire depth.
    let caller = ctx.0.work.as_mut().ok_or(ControlPageError::Poisoned)?;
    let allocator = Allocator(ctx.0.memory);
    let mut cancelled = || (ctx.0.cancelled.borrow_mut())();
    let mut compare = CanonicalCborStreamContextV1::new(
        &allocator,
        CanonicalCborWorkV1 {
            max_depth: 64,
            ..*caller
        },
        &mut cancelled,
    );
    let result = compare_canonical_cbor_v1(&original, &data.bytes, &mut compare);
    caller.bytes_remaining = compare.work.bytes_remaining;
    caller.visits_remaining = compare.work.visits_remaining;
    if !result.map_err(ControlPageError::from)? {
        return Err(StageS1OriginalReadError::Malformed);
    }
    Ok(())
}

fn data_error(error: ControlPageError) -> StageS1OriginalReadError {
    match error {
        ControlPageError::Invalid("Action original encoding" | "noncanonical control bytes") => {
            StageS1OriginalReadError::Malformed
        }
        error => error.into(),
    }
}

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Prepare canonical owned WAL DATA while all source allocations remain
    /// with the caller's batch. Reuse the actual reader's full shape checks
    /// before any original image can leave this method.
    // dark: #8601
    pub fn encode_stage_s1_original_record(
        &mut self,
        original: &StageS1OriginalWrite<'_>,
        limits: StageS1OriginalLimits,
    ) -> std::result::Result<StageS1OriginalImage, StageS1OriginalReadError> {
        self.contribute(|ctx| {
            ctx.charge_work(4, 0)?;
            if original.identity.tick == 0
                || original.operations.len() as u64 > MAX_OPERATIONS
                || original.tail.start > original.tail.end
                || original.tail.end != original.events.len()
                || original.operations.is_empty() && original.tail.is_empty()
            {
                return Err(StageS1OriginalReadError::Malformed);
            }
            let canonical = ctx.canonical_bytes(original, limits.payload_bytes)?;
            let length = canonical.len();
            let compressions = length.div_ceil(64) + length.div_ceil(1024);
            ctx.charge_work(1 + compressions as u64, length as u64)?;
            let ledger = *blake3::hash(&canonical).as_bytes();
            let payload =
                ctx.canonical_bytes(&(SEALED, Bytes(&canonical), ledger), limits.payload_bytes)?;
            drop(canonical);
            let verified =
                ctx.decode_stage_s1_original_record(&payload, original.identity, limits)?;
            drop(verified);
            Ok(StageS1OriginalImage { payload, ledger })
        })
    }

    /// Decode actual O7 replay DATA while preserving the caller's work and pool.
    /// Both canonical comparisons stream directly without allocating a second record.
    pub fn decode_stage_s1_original_record(
        &mut self,
        payload: &[u8],
        expected: StageS1OriginalExpectation,
        limits: StageS1OriginalLimits,
    ) -> std::result::Result<StageS1OriginalRecord, StageS1OriginalReadError> {
        self.contribute(|ctx| {
            if payload.len() > limits.payload_bytes {
                return Err(ControlPageError::from(ValueTreeError::ResourceLimited(
                    "Stage S1 original payload bound",
                ))
                .into());
            }
            action_reader::qualify_allocations()?;
            let data = decode_budgeted_cbor_root(
                payload,
                ctx.0.memory,
                ctx.0.work.as_mut().ok_or(ControlPageError::Poisoned)?,
                &mut || (ctx.0.cancelled.borrow_mut())(),
                limits.metadata_bytes,
                build,
            )
            .map_err(|error| data_error(action_reader::frame_error(error)))?;

            let original = data.value();
            let count = original.event_spans.len();
            let backing = count
                .checked_mul(size_of::<WorldEvent>())
                .ok_or(ControlPageError::Invalid("Stage S1 event vector extent"))?;
            let mut fee = ctx
                .memory_budget()
                .reserve(backing, MemoryClass::Ordinary)
                .map_err(ControlPageError::from)?;
            let mut events = Vec::with_capacity(count);
            if events.capacity() != count {
                return Err(ControlPageError::Invalid("Stage S1 event vector capacity").into());
            }
            for &(first, last) in &original.event_spans {
                let bytes = original
                    .bytes
                    .get(first..last)
                    .ok_or(StageS1OriginalReadError::Malformed)?;
                ctx.decode_world_event_original_at_depth(bytes, limits.event_bytes, 2)
                    .map_err(data_error)?
                    .append_into(&mut events, &mut fee)?;
            }
            compare_inner(ctx, original, &events)?;
            if (original.tick, original.epoch) != (expected.tick, expected.leader_epoch) {
                return Err(StageS1OriginalReadError::ForeignFrame);
            }
            if original.parent_ledger != expected.parent_ledger {
                return Err(StageS1OriginalReadError::StaleParent);
            }
            Ok(StageS1OriginalRecord {
                data,
                events: fee.retain(events),
            })
        })
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "stage_s1_original_record_tests.rs"]
mod tests;
