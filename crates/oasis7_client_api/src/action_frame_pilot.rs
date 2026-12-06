//! A2 native development-only experiment, not a production decode API.
//! The caller must qualify the allocation contract. The concrete child seed
//! is deliberately narrow; the root callback is trusted, not a sandbox.
//! Delete or replace this seam when B1 installs the reviewed shared frame.
use oasis7_agent_api::world_action::{Action, GeoPos};
use oasis7_proto::{
    cbor_decode_preflight::{
        CborPreflightErrorV1, CborPreflightWorkV1, preflight_definite_cbor_v1,
    },
    memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, ReservedValue},
};
use oasis7_wasm_abi::{
    CanonicalCborAllocator, CanonicalCborStreamContextV1, CanonicalCborStreamError,
    CanonicalCborWorkV1, compare_canonical_cbor_v1,
};
use serde::Serialize;
use std::mem::size_of;

#[derive(Debug, PartialEq, Eq)]
pub enum PilotError {
    Invalid,
    Memory,
    Work,
    CompareResource,
    Cancelled,
    ForeignPool,
    Verify,
}

/// Private construction and accounting. No reservation/inner extraction.
/// Only the development-only trusted WorldState root constructor calls
/// these methods; arbitrary safe Rust callbacks can still escape via globals.
pub struct DecodeFrame<'bytes, 'ctx> {
    bytes: &'bytes [u8],
    cursor: usize,
    memory: &'ctx MemoryBudget,
    fee: MemoryReservation,
    work: &'ctx mut CanonicalCborWorkV1,
    cancelled: &'ctx mut dyn FnMut() -> bool,
}

impl<'bytes> DecodeFrame<'bytes, '_> {
    fn check(&mut self) -> Result<(), PilotError> {
        if (self.cancelled)() {
            return Err(PilotError::Cancelled);
        }
        Ok(())
    }

    fn pay(&mut self, bytes: usize) -> Result<(), PilotError> {
        self.check()?;
        let mut charge = self
            .memory
            .reserve(bytes, MemoryClass::Ordinary)
            .map_err(|_| PilotError::Memory)?;
        self.fee
            .merge(&mut charge)
            .map_err(|_| PilotError::ForeignPool)
    }

    fn take(&mut self, count: usize) -> Result<&'bytes [u8], PilotError> {
        self.check()?;
        self.work.bytes_remaining = self
            .work
            .bytes_remaining
            .checked_sub(count as u64)
            .ok_or(PilotError::Work)?;
        self.work.visits_remaining = self
            .work
            .visits_remaining
            .checked_sub(1)
            .ok_or(PilotError::Work)?;
        let end = self.cursor.checked_add(count).ok_or(PilotError::Invalid)?;
        let span = self
            .bytes
            .get(self.cursor..end)
            .ok_or(PilotError::Invalid)?;
        self.cursor = end;
        Ok(span)
    }

    fn head(&mut self) -> Result<(u8, u64), PilotError> {
        let first = self.take(1)?[0];
        let major = first >> 5;
        let arg = first & 31;
        let value = match arg {
            0..=23 => u64::from(arg),
            24 => u64::from(self.take(1)?[0]),
            25 => u64::from(u16::from_be_bytes(
                self.take(2)?.try_into().map_err(|_| PilotError::Invalid)?,
            )),
            26 => u64::from(u32::from_be_bytes(
                self.take(4)?.try_into().map_err(|_| PilotError::Invalid)?,
            )),
            27 => u64::from_be_bytes(self.take(8)?.try_into().map_err(|_| PilotError::Invalid)?),
            _ => return Err(PilotError::Invalid),
        };
        Ok((major, value))
    }

    pub fn map(&mut self, expected: u64) -> Result<(), PilotError> {
        if self.head()? != (5, expected) {
            return Err(PilotError::Invalid);
        }
        Ok(())
    }

    fn text(&mut self) -> Result<&'bytes str, PilotError> {
        let (major, len) = self.head()?;
        if major != 3 {
            return Err(PilotError::Invalid);
        }
        let len = usize::try_from(len).map_err(|_| PilotError::Invalid)?;
        std::str::from_utf8(self.take(len)?).map_err(|_| PilotError::Invalid)
    }

    pub fn key(&mut self, expected: &str) -> Result<(), PilotError> {
        if self.text()? != expected {
            return Err(PilotError::Invalid);
        }
        Ok(())
    }

    pub fn u64(&mut self) -> Result<u64, PilotError> {
        let (major, n) = self.head()?;
        if major != 0 {
            return Err(PilotError::Invalid);
        }
        Ok(n)
    }

    fn i64(&mut self) -> Result<i64, PilotError> {
        let (major, n) = self.head()?;
        let value = match major {
            0 => i128::from(n),
            1 => -1 - i128::from(n),
            _ => return Err(PilotError::Invalid),
        };
        i64::try_from(value).map_err(|_| PilotError::Invalid)
    }

    /// Actual typed shared child, restricted to one canonical MoveAgent
    /// sample. The caller's root contains the inline Action storage.
    /// Production code must not expose this naked child to ordinary callers.
    pub fn read_move_agent(&mut self) -> Result<Action, PilotError> {
        self.map(2)?;
        // Canonical data-first input; do not build a Value tree.
        self.key("data")?;
        self.map(2)?;
        self.key("to")?;
        self.map(3)?;
        self.key("x_cm")?;
        let x = self.i64()?;
        self.key("y_cm")?;
        let y = self.i64()?;
        self.key("z_cm")?;
        let z = self.i64()?;
        self.key("agent_id")?;
        let agent = self.text()?;
        self.key("type")?;
        self.key("MoveAgent")?;

        self.pay(agent.len())?;
        let mut agent_id = String::new();
        agent_id
            .try_reserve_exact(agent.len())
            .map_err(|_| PilotError::Memory)?;
        // This prototype is only run under the existing WorldState
        // qualification contract. Reject unexpected representation.
        if agent_id.capacity() != agent.len() {
            return Err(PilotError::Memory);
        }
        agent_id.push_str(agent);
        Ok(Action::MoveAgent {
            agent_id,
            to: GeoPos::new(x, y, z),
        })
    }
}

struct Allocator<'a>(&'a MemoryBudget);

impl CanonicalCborAllocator for Allocator<'_> {
    type Charge = MemoryReservation;

    fn reserve(&self, bytes: usize) -> Result<Self::Charge, CanonicalCborStreamError> {
        self.0
            .reserve(bytes, MemoryClass::Ordinary)
            .map_err(|_| CanonicalCborStreamError::ResourceLimited("pilot canonical memory"))
    }
}

fn empty_work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        bytes_remaining: 0,
        visits_remaining: 0,
        max_depth: 0,
        max_map_keys: 0,
        max_key_bytes: 0,
    }
}

/// Development-only cross-crate composition seam. This deliberately accepts
/// only an already charged raw owner, no arbitrary captured root closure.
///
/// Positive linkage control: the compile-fail examples below must not pass
/// merely because the experimental module was absent from the build.
///
/// ```
/// use oasis7_client_api::action_frame_pilot::{DecodeFrame, PilotError};
/// fn root(frame: &mut DecodeFrame<'_, '_>) -> Result<u64, PilotError> {
///     frame.u64()
/// }
/// let _: fn(&mut DecodeFrame<'_, '_>) -> Result<u64, PilotError> = root;
/// ```
///
/// ```compile_fail
/// use oasis7_client_api::action_frame_pilot::{DecodeFrame, PilotError};
/// let captured = 1u64;
/// let _: fn(&mut DecodeFrame<'_, '_>) -> Result<u64, PilotError> =
///     |_| Ok(captured);
/// ```
///
/// ```compile_fail
/// use oasis7_client_api::action_frame_pilot::DecodeFrame;
/// fn escape(frame: DecodeFrame<'_, '_>) { drop(frame.fee); }
/// ```
///
/// ```compile_fail
/// use oasis7_client_api::action_frame_pilot::DecodeFrame;
/// fn extract(frame: DecodeFrame<'_, '_>) { let _ = frame.into_inner(); }
/// ```
pub fn decode_root<R: Serialize>(
    raw: &ReservedValue<Vec<u8>>,
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    build: fn(&mut DecodeFrame<'_, '_>) -> Result<R, PilotError>,
) -> Result<ReservedValue<R>, PilotError> {
    if !raw.uses_budget(memory) || raw.reserved_bytes() < raw.capacity() {
        return Err(PilotError::ForeignPool);
    }
    let mut preflight = CborPreflightWorkV1 {
        bytes_remaining: work.bytes_remaining,
        values_remaining: work.visits_remaining,
        max_depth: work.max_depth,
    };
    let result = preflight_definite_cbor_v1(raw, &mut preflight, &mut *cancelled);
    work.bytes_remaining = preflight.bytes_remaining;
    work.visits_remaining = preflight.values_remaining;
    result.map_err(|error| match error {
        CborPreflightErrorV1::Invalid => PilotError::Invalid,
        CborPreflightErrorV1::ResourceLimited => PilotError::Work,
        CborPreflightErrorV1::Cancelled => PilotError::Cancelled,
    })?;
    let fee = memory
        .reserve(size_of::<R>(), MemoryClass::Ordinary)
        .map_err(|_| PilotError::Memory)?;
    let mut frame = DecodeFrame {
        bytes: raw,
        cursor: 0,
        memory,
        fee,
        work,
        cancelled,
    };

    // Value is declared after the fee-owning frame. On error or unwind
    // partially/fully constructed values are dropped before refunding charge.
    let value = build(&mut frame)?;
    if frame.cursor != frame.bytes.len() {
        return Err(PilotError::Invalid);
    }
    frame.check()?;
    let allocator = Allocator(frame.memory);
    let mut compare = CanonicalCborStreamContextV1::new(
        &allocator,
        std::mem::replace(frame.work, empty_work()),
        &mut *frame.cancelled,
    );
    let result = compare_canonical_cbor_v1(&value, raw, &mut compare);
    *frame.work = compare.work;
    if !result.map_err(|error| match error {
        CanonicalCborStreamError::Cancelled => PilotError::Cancelled,
        CanonicalCborStreamError::ResourceLimited(_) => PilotError::CompareResource,
        _ => PilotError::Verify,
    })? {
        return Err(PilotError::Verify);
    }
    frame.check()?;
    Ok(frame.fee.retain(value))
}

// Alternative A2 diagnostic: export a declaration only, not a decoder or a
// frame capability. The receiving owner's private visitor supplies all work
// and memory admission. Never enable this pilot as a production API.
#[doc(hidden)]
#[macro_export]
macro_rules! action_frame_pilot_move_agent_schema {
    ($emit:ident) => {
        $emit!("MoveAgent", MoveAgent, {
            agent_id: ("agent_id", String, required),
            to: ("to", oasis7_agent_api::world_action::GeoPos, required),
        });
    };
}
