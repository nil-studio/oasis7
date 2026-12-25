//! Fixed-schema pending control pages. All results are DATA, never execution authority.
use oasis7_formal_protocol::{
    incremental_execution::ExecutionError,
    incremental_state::StateNamespaceV1,
    incremental_value::{ValueIoBudget, ValueTreeError},
};
use oasis7_proto::{
    cbor_decode_preflight::{
        CborPreflightErrorV1, CborPreflightWorkV1, preflight_definite_cbor_v1,
    },
    memory_budget::{
        MemoryBudget, MemoryClass, MemoryLimitExceeded, MemoryReservation, ReservedValue,
    },
};
use oasis7_wasm_abi::{
    CanonicalCborAllocator, CanonicalCborStreamContextV1, CanonicalCborStreamError,
    CanonicalCborWorkV1, compare_canonical_cbor_v1, stream_canonical_cbor_v1,
};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    io::{self, Write},
};

mod action_reader {
    use super::{ControlPageError, Result};
    use std::collections::BTreeMap;
    use std::mem::{align_of, size_of};

    pub(super) fn qualify_allocations() -> Result<()> {
        if env!("O7_ACTION_READER_JSON_QUALIFIED") != "true"
            || env!("O7_ACTION_READER_RUSTC") != "1.96.0"
            || env!("O7_ACTION_READER_RUSTC_COMMIT") != "ac68faa20c58cbccd01ee7208bf3b6e93a7d7f96"
            || !cfg!(target_pointer_width = "64")
            || size_of::<serde_json::Map<String, serde_json::Value>>()
                != size_of::<BTreeMap<String, serde_json::Value>>()
            || align_of::<serde_json::Map<String, serde_json::Value>>()
                != align_of::<BTreeMap<String, serde_json::Value>>()
            || size_of::<serde_json::Number>() != 16
        {
            return Err(ControlPageError::Invalid(
                "unsupported Action allocation contract",
            ));
        }
        Ok(())
    }

    pub(super) fn tree_charge<K, V>(n: usize) -> Result<usize> {
        oasis7_proto::memory_budget::requested_btree_bytes::<K, V>(n)
            .ok_or(ControlPageError::Invalid("Action original allocation"))
    }
}

pub const CONTROL_PAGE_RECORDS: usize = 32;
// 32 fixed rows (slot, offset, len, digest[32]) plus five closed header fields.
// This is a schema bound, unrelated to a CAS physical chunk or original length.
#[doc(hidden)]
pub const META_MAX: usize = 8192;
#[doc(hidden)]
pub const PHASE_BYTES: usize = 512 << 10;
const DOMAIN: &[u8] = b"oasis7.control-queue.v1\0";
#[path = "control_cognition_continuation.rs"]
mod cognition_continuation;
#[path = "control_collect_data_signature.rs"]
mod collect_data_signature;
#[path = "control_cbor_output.rs"]
mod paid_output;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlFamilyV1 {
    PendingActions,
    PendingEffects,
}
impl ControlFamilyV1 {
    #[doc(hidden)]
    pub fn tag(self) -> u8 {
        match self {
            Self::PendingActions => 1,
            Self::PendingEffects => 2,
        }
    }
    #[doc(hidden)]
    pub fn namespace(self) -> StateNamespaceV1 {
        match self {
            Self::PendingActions => StateNamespaceV1::Scheduler,
            Self::PendingEffects => StateNamespaceV1::Effects,
        }
    }
    #[doc(hidden)]
    pub fn key(self, page: Option<u64>) -> Vec<u8> {
        let mut key = DOMAIN.to_vec();
        key.push(self.tag());
        match page {
            None => key.push(0),
            Some(n) => {
                key.push(1);
                key.extend_from_slice(&n.to_be_bytes());
            }
        }
        key
    }
}
#[derive(Debug)]
pub enum ControlPageError {
    Invalid(&'static str),
    Execution(ExecutionError),
    Value(ValueTreeError),
    Canonical(CanonicalCborStreamError),
    Decode(serde_cbor::Error),
    State(String),
    Poisoned,
}
impl From<ExecutionError> for ControlPageError {
    fn from(e: ExecutionError) -> Self {
        Self::Execution(e)
    }
}
impl From<ValueTreeError> for ControlPageError {
    fn from(e: ValueTreeError) -> Self {
        Self::Value(e)
    }
}
impl From<MemoryLimitExceeded> for ControlPageError {
    fn from(e: MemoryLimitExceeded) -> Self {
        Self::Value(ValueTreeError::Memory(e))
    }
}
impl From<CanonicalCborStreamError> for ControlPageError {
    fn from(e: CanonicalCborStreamError) -> Self {
        Self::Canonical(e)
    }
}
impl From<serde_cbor::Error> for ControlPageError {
    fn from(e: serde_cbor::Error) -> Self {
        Self::Decode(e)
    }
}
impl std::fmt::Display for ControlPageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "control page: {self:?}")
    }
}
impl From<io::Error> for ControlPageError {
    fn from(error: io::Error) -> Self {
        Self::Value(ValueTreeError::Io(error))
    }
}
impl std::error::Error for ControlPageError {}
#[doc(hidden)]
pub type Result<T> = std::result::Result<T, ControlPageError>;

pub struct ControlPageContext<'a, C> {
    #[doc(hidden)]
    pub memory: &'a MemoryBudget,
    #[doc(hidden)]
    pub io: &'a mut ValueIoBudget,
    #[doc(hidden)]
    pub work: Option<CanonicalCborWorkV1>,
    #[doc(hidden)]
    pub state_data: Option<oasis7_formal_protocol::incremental_state::StateDataWorkspaceV1>,
    #[doc(hidden)]
    pub cancelled: RefCell<C>,
    #[doc(hidden)]
    pub operations: u64,
    #[doc(hidden)]
    pub poisoned: bool,
    _owner: MemoryReservation,
}
impl<'a, C: FnMut() -> bool> ControlPageContext<'a, C> {
    pub fn new(
        memory: &'a MemoryBudget,
        io: &'a mut ValueIoBudget,
        work: CanonicalCborWorkV1,
        operations: u64,
        cancelled: C,
    ) -> Result<Self> {
        let owner = memory.reserve(1024 + std::mem::size_of::<C>(), MemoryClass::Ordinary)?;
        Ok(Self {
            memory,
            io,
            work: Some(work),
            state_data: None,
            cancelled: RefCell::new(cancelled),
            operations,
            poisoned: false,
            _owner: owner,
        })
    }
    pub fn memory_budget(&self) -> &MemoryBudget {
        self.memory
    }
    pub fn is_poisoned(&self) -> bool {
        self.poisoned || self.work.is_none()
    }
    /// Debit this continuing work/cancellation context from a real Runtime
    /// consumer. This grants no layout, source, execution or commit authority.
    /// Bounded root-set codec only: this DATA digest grants no parent or seal.
    pub fn root_digest(
        &mut self,
        roots: &oasis7_formal_protocol::incremental_execution::RootSetV1,
    ) -> Result<[u8; 32]> {
        self.run(|ctx| {
            let memory = ctx.memory.clone();
            let mut original = None;
            let result = roots.digest_bounded_with_work(
                &memory,
                MemoryClass::Ordinary,
                &mut |visits, bytes| match ctx.charge_work(visits, bytes) {
                    Ok(()) => Ok(()),
                    Err(error) => {
                        original = Some(error);
                        Err(ExecutionError::Aborted)
                    }
                },
            );
            if let Some(error) = original {
                return Err(error);
            }
            result.map_err(ControlPageError::Execution)
        })
    }
    pub fn charge_work(&mut self, visits: u64, bytes: u64) -> Result<()> {
        self.charge_work_at_depth(visits, bytes, 0)
    }
    /// Check an actual nested value's depth against this same context before
    /// debiting its work. No new depth policy or counter is created.
    pub fn charge_work_at_depth(&mut self, visits: u64, bytes: u64, depth: usize) -> Result<()> {
        self.run(|ctx| {
            ctx.check()?;
            let work = ctx.work.as_mut().ok_or(ControlPageError::Poisoned)?;
            Self::debit_work(work, visits, bytes, depth)
        })
    }
    #[doc(hidden)]
    pub fn debit_work(
        work: &mut CanonicalCborWorkV1,
        visits: u64,
        bytes: u64,
        depth: usize,
    ) -> Result<()> {
        if depth > work.max_depth {
            return Err(ValueTreeError::ResourceLimited("control consumer depth").into());
        }
        work.visits_remaining = work
            .visits_remaining
            .checked_sub(visits)
            .ok_or(ValueTreeError::ResourceLimited("control consumer visits"))?;
        work.bytes_remaining = work
            .bytes_remaining
            .checked_sub(bytes)
            .ok_or(ValueTreeError::ResourceLimited("control consumer bytes"))?;
        Ok(())
    }
    /// Reuse the existing pinned owned-allocation qualification; never a new
    /// layout declaration, budget reset, DATA interpretation or permission.
    pub fn qualify_owned_control_allocations(&mut self) -> Result<()> {
        self.run(|_| action_reader::qualify_allocations())
    }
    /// Qualified requested node bytes only; callers must still reserve this
    /// amount and separately pay owned keys/values before cloning them.
    pub fn event_json_map_allocation_bytes(&mut self, entries: usize) -> Result<usize> {
        self.run(|_| {
            action_reader::qualify_allocations()?;
            action_reader::tree_charge::<String, serde_json::Value>(entries)
        })
    }
    /// Same pinned tree formula for the concrete event action-id set.
    pub fn event_action_set_allocation_bytes(&mut self, entries: usize) -> Result<usize> {
        self.run(|_| {
            action_reader::qualify_allocations()?;
            action_reader::tree_charge::<u64, ()>(entries)
        })
    }
    /// Same pinned tree formula for the concrete signer-id/signature map.
    pub fn event_signature_map_allocation_bytes(&mut self, entries: usize) -> Result<usize> {
        self.run(|_| {
            action_reader::qualify_allocations()?;
            action_reader::tree_charge::<String, String>(entries)
        })
    }
    /// Canonical SHA-256 DATA over a borrowed value. The caller retains all
    /// source children; both encoding passes share this context's continuous
    /// work and paid temporary allocator. This does not qualify external input
    /// construction, a source, or execution authority.
    pub fn canonical_sha256<T: Serialize + ?Sized>(
        &mut self,
        value: &T,
    ) -> Result<ReservedValue<String>> {
        self.run(|ctx| {
            use sha2::{Digest, Sha256};
            use std::fmt::Write as _;
            action_reader::qualify_allocations()?;
            let length = canonical(
                ctx.memory,
                &mut ctx.work,
                &ctx.cancelled,
                value,
                &mut io::sink(),
            )?;
            let blocks = length
                .checked_add(63)
                .ok_or(ControlPageError::Invalid("hash length"))?
                / 64;
            ctx.charge_work(
                blocks
                    .checked_add(1)
                    .ok_or(ControlPageError::Invalid("hash work"))?,
                length,
            )?;
            struct Hash(Sha256);
            impl Write for Hash {
                fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                    self.0.update(bytes);
                    Ok(bytes.len())
                }
                fn flush(&mut self) -> io::Result<()> {
                    Ok(())
                }
            }
            let mut hash = Hash(Sha256::new());
            let actual = canonical(ctx.memory, &mut ctx.work, &ctx.cancelled, value, &mut hash)?;
            if actual != length {
                return Err(ControlPageError::Invalid("canonical hash length changed"));
            }
            ctx.charge_work(32, 64)?;
            let fee = ctx
                .memory
                .reserve(std::mem::size_of::<String>() + 64, MemoryClass::Ordinary)?;
            let mut result = String::with_capacity(64);
            if result.capacity() > 64 {
                return Err(ControlPageError::Invalid("hash output capacity"));
            }
            for byte in hash.0.finalize() {
                write!(&mut result, "{byte:02x}").expect("String write");
            }
            Ok(fee.retain(result))
        })
    }

    /// Stream the original canonical CBOR DATA into BLAKE3 without retaining
    /// an encoded copy. Both passes and the hash use the continuing context.
    pub fn canonical_blake3<T: Serialize + ?Sized>(
        &mut self,
        value: &T,
        maximum: Option<usize>,
    ) -> Result<ReservedValue<String>> {
        self.run(|ctx| {
            action_reader::qualify_allocations()?;
            let length = canonical(
                ctx.memory,
                &mut ctx.work,
                &ctx.cancelled,
                value,
                &mut io::sink(),
            )?;
            if maximum.is_some_and(|maximum| length > maximum as u64) {
                return Err(ValueTreeError::ResourceLimited("canonical output bound").into());
            }
            // BLAKE3 processes 64-byte blocks and combines 1024-byte chunks.
            ctx.charge_work(length.div_ceil(64) + length.div_ceil(1024) + 1, length)?;
            let mut hash = blake3::Hasher::new();
            let actual = canonical(ctx.memory, &mut ctx.work, &ctx.cancelled, value, &mut hash)?;
            if actual != length {
                return Err(ControlPageError::Invalid("canonical hash length changed"));
            }
            const TEXT_LENGTH: usize = "blake3:".len() + 64;
            ctx.charge_work(32, TEXT_LENGTH as u64)?;
            let fee = ctx.memory.reserve(
                std::mem::size_of::<String>() + TEXT_LENGTH,
                MemoryClass::Ordinary,
            )?;
            let mut result = String::with_capacity(TEXT_LENGTH);
            if result.capacity() != TEXT_LENGTH {
                return Err(ControlPageError::Invalid("hash output capacity"));
            }
            result.push_str("blake3:");
            result.push_str(hash.finalize().to_hex().as_str());
            Ok(fee.retain(result))
        })
    }

    /// Explicit DATA output. The two passes debit the same work; the second
    /// pass may not grow the already-paid Vec even for a changing serializer.
    pub fn canonical_bytes<T: Serialize + ?Sized>(
        &mut self,
        value: &T,
        maximum: usize,
    ) -> Result<ReservedValue<Vec<u8>>> {
        self.canonical_bytes_prefixed(value, maximum, &[])
    }

    /// Self-described canonical CBOR DATA, preserving the original util wire.
    /// Admission covers this encoding's output and temporary allocator only.
    /// The caller retains its actual source owner; this does not qualify source
    /// construction, extra allocations inside Serialize, or execution authority.
    pub fn self_described_canonical_bytes<T: Serialize + ?Sized>(
        &mut self,
        value: &T,
        maximum: usize,
    ) -> Result<ReservedValue<Vec<u8>>> {
        self.canonical_bytes_prefixed(value, maximum, &[0xd9, 0xd9, 0xf7])
    }

    // Shared encoding kernel. Public callers select only the fixed wire forms;
    // arbitrary prefixes remain private and cannot change either codec.
    #[doc(hidden)]
    pub fn canonical_bytes_prefixed<T: Serialize + ?Sized>(
        &mut self,
        value: &T,
        maximum: usize,
        prefix: &[u8],
    ) -> Result<ReservedValue<Vec<u8>>> {
        self.run(|ctx| {
            action_reader::qualify_allocations()?;
            let length = canonical(
                ctx.memory,
                &mut ctx.work,
                &ctx.cancelled,
                value,
                &mut io::sink(),
            )?;
            let length = usize::try_from(length)
                .map_err(|_| ControlPageError::Invalid("canonical output length"))?;
            let total = length
                .checked_add(prefix.len())
                .ok_or(ControlPageError::Invalid("canonical output length"))?;
            if total > maximum {
                return Err(ValueTreeError::ResourceLimited("canonical output bound").into());
            }
            let mut output = paid_output::PaidBytes::new(ctx.memory, total)?;
            if !prefix.is_empty() {
                ctx.charge_work(1, prefix.len() as u64)?;
                output.append_prefix(prefix)?;
            }
            let actual = canonical(
                ctx.memory,
                &mut ctx.work,
                &ctx.cancelled,
                value,
                &mut output,
            )?;
            if actual != length as u64 || output.len() != total {
                return Err(ControlPageError::Invalid("canonical output changed"));
            }
            Ok(output.finish())
        })
    }

    #[doc(hidden)]
    pub fn check(&self) -> Result<()> {
        if self.is_poisoned() {
            return Err(ControlPageError::Poisoned);
        }
        Self::poll_cancelled(&mut self.cancelled.borrow_mut())
    }

    fn poll_cancelled(cancelled: &mut C) -> Result<()> {
        if cancelled() {
            return Err(ValueTreeError::Cancelled.into());
        }
        Ok(())
    }
    #[doc(hidden)]
    pub fn operation(&mut self) -> Result<()> {
        self.check()?;
        self.operations = self
            .operations
            .checked_sub(1)
            .ok_or(ValueTreeError::ResourceLimited("control operations"))?;
        Ok(())
    }
    /// Scan one definite CBOR value against the remaining visits, bytes and
    /// depth before typed decoding. This does not establish canonical form,
    /// a typed allocation bound or the origin of the bytes.
    pub fn preflight_definite_cbor(&mut self, bytes: &[u8]) -> Result<()> {
        self.run(|ctx| ctx.preflight(bytes))
    }

    /// Require the complete canonical encoding under this context's remaining
    /// work, scratch reservations and cancellation. A mismatch poisons the
    /// context. The caller still owns and bounds the source and original.
    pub fn require_canonical_cbor<T: Serialize>(
        &mut self,
        value: &T,
        original: &[u8],
    ) -> Result<()> {
        self.run(|ctx| compare(ctx, value, original))
    }

    /// One continuous operation boundary. Errors and panic latch this context;
    /// this does not mint an execution parent, reset work, or seal a transaction.
    pub fn contribute<T, E: From<ControlPageError>>(
        &mut self,
        f: impl FnOnce(&mut Self) -> std::result::Result<T, E>,
    ) -> std::result::Result<T, E> {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.check().map_err(E::from)?;
            let value = f(self)?;
            self.check().map_err(E::from)?;
            Ok(value)
        }));
        match result {
            Ok(result) => {
                if result.is_err() {
                    self.poisoned = true;
                }
                result
            }
            Err(panic) => {
                self.poisoned = true;
                std::panic::resume_unwind(panic)
            }
        }
    }
    #[doc(hidden)]
    pub fn run<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        self.contribute(f)
    }
    /// Scope a DATA operation's lazy State workspace. A caller-owned workspace
    /// survives all exits; only this operation's newly-created workspace retires.
    #[doc(hidden)]
    pub fn state_data_phase<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let existing = self.state_data.is_some();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.run(f)));
        if !existing {
            drop(self.state_data.take());
        }
        match result {
            Ok(result) => result,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }
    #[doc(hidden)]
    pub fn preflight(&mut self, bytes: &[u8]) -> Result<()> {
        let work = self.work.as_mut().ok_or(ControlPageError::Poisoned)?;
        let mut decode = CborPreflightWorkV1 {
            bytes_remaining: work.bytes_remaining,
            values_remaining: work.visits_remaining,
            max_depth: work.max_depth,
        };
        let result =
            preflight_definite_cbor_v1(bytes, &mut decode, || (self.cancelled.borrow_mut())());
        work.bytes_remaining = decode.bytes_remaining;
        work.visits_remaining = decode.values_remaining;
        result.map(|_| ()).map_err(|e| match e {
            CborPreflightErrorV1::Cancelled => ValueTreeError::Cancelled.into(),
            CborPreflightErrorV1::ResourceLimited => {
                ValueTreeError::ResourceLimited("control CBOR preflight").into()
            }
            CborPreflightErrorV1::Invalid => ControlPageError::Invalid("control CBOR"),
        })
    }
}
#[doc(hidden)]
pub struct Allocator<'a>(pub &'a MemoryBudget);
impl CanonicalCborAllocator for Allocator<'_> {
    type Charge = MemoryReservation;
    fn reserve(&self, n: usize) -> std::result::Result<Self::Charge, CanonicalCborStreamError> {
        self.0
            .reserve(n, MemoryClass::Ordinary)
            .map_err(|_| CanonicalCborStreamError::ResourceLimited("control canonical memory"))
    }
}
#[doc(hidden)]
pub fn canonical<T: Serialize + ?Sized, C: FnMut() -> bool>(
    memory: &MemoryBudget,
    work: &mut Option<CanonicalCborWorkV1>,
    cancelled: &RefCell<C>,
    value: &T,
    out: &mut dyn Write,
) -> Result<u64> {
    let allocator = Allocator(memory);
    let mut cancellation = || (cancelled.borrow_mut())();
    let mut ctx = CanonicalCborStreamContextV1::new(
        &allocator,
        work.take().ok_or(ControlPageError::Poisoned)?,
        &mut cancellation as &mut dyn FnMut() -> bool,
    );
    let result = stream_canonical_cbor_v1(value, &mut ctx, out);
    *work = Some(ctx.work);
    Ok(result?.encoded_bytes)
}
#[doc(hidden)]
pub fn compare<T: Serialize, C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    value: &T,
    bytes: &[u8],
) -> Result<()> {
    let allocator = Allocator(ctx.memory);
    let cancelled = &ctx.cancelled;
    let mut cancellation = || (cancelled.borrow_mut())();
    let mut cbor = CanonicalCborStreamContextV1::new(
        &allocator,
        ctx.work.take().ok_or(ControlPageError::Poisoned)?,
        &mut cancellation as &mut dyn FnMut() -> bool,
    );
    let result = compare_canonical_cbor_v1(value, bytes, &mut cbor);
    ctx.work = Some(cbor.work);
    if !result? {
        return Err(ControlPageError::Invalid("noncanonical control bytes"));
    }
    Ok(())
}
#[doc(hidden)]
pub struct Hashing<'a> {
    pub out: Option<&'a mut dyn Write>,
    pub hash: blake3::Hasher,
    pub bytes: u64,
}
impl Hashing<'_> {
    pub fn new(out: Option<&mut dyn Write>) -> Hashing<'_> {
        Hashing {
            out,
            hash: blake3::Hasher::new(),
            bytes: 0,
        }
    }
}
impl Write for Hashing<'_> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let n = match &mut self.out {
            Some(out) => out.write(b)?,
            None => b.len(),
        };
        if n > b.len() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.bytes = self
            .bytes
            .checked_add(n as u64)
            .ok_or(io::ErrorKind::InvalidData)?;
        self.hash.update(&b[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        match &mut self.out {
            Some(out) => out.flush(),
            None => Ok(()),
        }
    }
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[doc(hidden)]
pub struct Row {
    pub slot: u8,
    pub offset: u64,
    pub len: u64,
    pub hash: [u8; 32],
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[doc(hidden)]
pub struct Metadata {
    pub version: u8,
    pub family: u8,
    pub page: u64,
    pub payload_len: u64,
    #[serde(deserialize_with = "rows")]
    pub rows: Vec<Row>,
}
fn rows<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Vec<Row>, D::Error> {
    struct Rows;
    impl<'de> serde::de::Visitor<'de> for Rows {
        type Value = Vec<Row>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("at most 32 control rows")
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut seq: A,
        ) -> std::result::Result<Self::Value, A::Error> {
            if seq.size_hint().is_some_and(|n| n > CONTROL_PAGE_RECORDS) {
                return Err(serde::de::Error::custom("control row bound"));
            }
            let mut rows = Vec::with_capacity(CONTROL_PAGE_RECORDS);
            while let Some(row) = seq.next_element()? {
                if rows.len() == CONTROL_PAGE_RECORDS {
                    return Err(serde::de::Error::custom("control row bound"));
                }
                rows.push(row);
            }
            Ok(rows)
        }
    }
    d.deserialize_seq(Rows)
}
#[derive(Serialize, Deserialize, Debug)]
#[doc(hidden)]
pub struct Head(pub u8, pub u8, pub u64, pub u64);
impl Head {
    pub fn validate(&self, family: ControlFamilyV1) -> Result<()> {
        if self.0 != 1
            || self.1 != family.tag()
            || self.3 != self.2 / 32 + u64::from(!self.2.is_multiple_of(32))
        {
            return Err(ControlPageError::Invalid("control head"));
        }
        Ok(())
    }
}
#[doc(hidden)]
pub fn argument(major: u8, n: u64) -> Vec<u8> {
    let mut b = Vec::with_capacity(9);
    match n {
        0..=23 => b.push(major << 5 | n as u8),
        24..=255 => {
            b.push(major << 5 | 24);
            b.push(n as u8)
        }
        256..=65535 => {
            b.push(major << 5 | 25);
            b.extend_from_slice(&(n as u16).to_be_bytes())
        }
        65536..=0xffff_ffff => {
            b.push(major << 5 | 26);
            b.extend_from_slice(&(n as u32).to_be_bytes())
        }
        _ => {
            b.push(major << 5 | 27);
            b.extend_from_slice(&n.to_be_bytes())
        }
    }
    b
}
#[doc(hidden)]
pub fn parse_argument(b: &[u8], major: u8) -> Result<(u64, usize)> {
    let first = *b
        .first()
        .ok_or(ControlPageError::Invalid("control argument"))?;
    if first >> 5 != major {
        return Err(ControlPageError::Invalid("control argument type"));
    }
    let (n, len) = match first & 31 {
        n @ 0..=23 => (u64::from(n), 1),
        24 => (
            u64::from(
                *b.get(1)
                    .ok_or(ControlPageError::Invalid("short argument"))?,
            ),
            2,
        ),
        25 => (
            u64::from(u16::from_be_bytes(
                b.get(1..3)
                    .ok_or(ControlPageError::Invalid("short argument"))?
                    .try_into()
                    .unwrap(),
            )),
            3,
        ),
        26 => (
            u64::from(u32::from_be_bytes(
                b.get(1..5)
                    .ok_or(ControlPageError::Invalid("short argument"))?
                    .try_into()
                    .unwrap(),
            )),
            5,
        ),
        27 => (
            u64::from_be_bytes(
                b.get(1..9)
                    .ok_or(ControlPageError::Invalid("short argument"))?
                    .try_into()
                    .unwrap(),
            ),
            9,
        ),
        _ => return Err(ControlPageError::Invalid("indefinite argument")),
    };
    if argument(major, n).len() != len {
        return Err(ControlPageError::Invalid("nonminimal argument"));
    }
    Ok((n, len))
}

#[path = "control_page_protected.rs"]
mod protected;
pub use protected::{ControlBudgetFloor, RestrictedControlWork};

#[cfg(test)]
#[path = "control_page_canonical_tests.rs"]
mod canonical_tests;
