//! Budgeted definite-CBOR construction primitives for reviewed owner roots.
//! The frame is not an allocator sandbox for arbitrary Rust callbacks.
use crate::cbor_decode_preflight::{
    CborPreflightErrorV1, CborPreflightWorkV1, preflight_definite_cbor_v1,
};
use crate::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, PaidValue};
use oasis7_wasm_abi::{
    CanonicalCborAllocator, CanonicalCborStreamContextV1, CanonicalCborStreamError,
    CanonicalCborWorkV1, compare_canonical_cbor_v1,
};
use serde::Serialize;
use std::mem::size_of;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    Invalid,
    Memory,
    Work,
    Cancelled,
    Verify,
}
pub type DecodeResult<T> = Result<T, DecodeError>;

fn invalid() -> DecodeError {
    DecodeError::Invalid
}
fn allocation() -> DecodeError {
    DecodeError::Memory
}

#[derive(Debug, Clone, Copy)]
pub struct CborSpan {
    start: usize,
    end: usize,
}

impl CborSpan {
    pub fn start(self) -> usize {
        self.start
    }

    pub fn end(self) -> usize {
        self.end
    }
}

pub struct CborTag<'b>(pub &'b str);

/// Private construction and fee ownership. Only repository-audited root
/// functions may compose typed values inside this frame.
pub struct DecodeFrame<'b, 'ctx> {
    bytes: &'b [u8],
    memory: &'ctx MemoryBudget,
    fee: MemoryReservation,
    work: &'ctx mut CanonicalCborWorkV1,
    cancelled: &'ctx mut dyn FnMut() -> bool,
    maximum: usize,
}

impl<'b> DecodeFrame<'b, '_> {
    pub fn check(&mut self) -> DecodeResult<()> {
        if (self.cancelled)() {
            return Err(DecodeError::Cancelled);
        }
        Ok(())
    }

    pub fn pay(&mut self, n: usize) -> DecodeResult<()> {
        self.check()?;
        if self.fee.bytes().checked_add(n).is_none_or(|v| v > self.maximum) {
            return Err(allocation());
        }
        let mut next = self.memory.reserve(n, MemoryClass::Ordinary)
            .map_err(|_| allocation())?;
        self.fee.merge(&mut next).map_err(|_| allocation())
    }

    pub fn work(&mut self, n: usize, depth: usize) -> DecodeResult<()> {
        self.check()?;
        if depth > self.work.max_depth.min(64) {
            return Err(DecodeError::Work);
        }
        self.work.bytes_remaining = self.work.bytes_remaining
            .checked_sub(n as u64).ok_or(DecodeError::Work)?;
        self.work.visits_remaining = self.work.visits_remaining
            .checked_sub(1).ok_or(DecodeError::Work)?;
        Ok(())
    }

    pub fn comparisons(&mut self, count: usize, bytes_each: usize) -> DecodeResult<()> {
        self.check()?;
        let bytes = count.checked_mul(bytes_each).ok_or(DecodeError::Work)?;
        self.work.bytes_remaining = self.work.bytes_remaining
            .checked_sub(bytes as u64).ok_or(DecodeError::Work)?;
        self.work.visits_remaining = self.work.visits_remaining
            .checked_sub(count as u64).ok_or(DecodeError::Work)?;
        Ok(())
    }

    pub fn span(&self, start: usize, end: usize) -> DecodeResult<CborSpan> {
        self.bytes.get(start..end).ok_or_else(invalid)?;
        Ok(CborSpan { start, end })
    }

    pub fn bytes(&self, span: CborSpan) -> DecodeResult<&'b [u8]> {
        self.bytes.get(span.start..span.end).ok_or_else(invalid)
    }

    pub fn tree_comparisons<K>(&mut self, n: usize, encoded_key: usize) -> DecodeResult<()> {
        // The qualified BTree uses at most eleven comparisons per level.
        // Its height is bounded by bit_length(n); add one node visit per level.
        // Charging n here for every
        // insertion would reject legitimate large maps with quadratic work.
        let count = (usize::BITS - n.leading_zeros()) as usize;
        let count = count
            .checked_mul(12)
            .and_then(|v| v.checked_add(1))
            .ok_or_else(allocation)?;
        let each = encoded_key
            .checked_mul(2)
            .and_then(|v| v.checked_add(size_of::<K>().max(1)))
            .ok_or_else(allocation)?;
        self.comparisons(count, each)
    }
    pub fn head(&mut self, p: usize, depth: usize) -> DecodeResult<(u8, u64, usize)> {
        let b = *self.bytes.get(p).ok_or_else(invalid)?;
        let ai = b & 31;
        let len = match ai {
            0..=23 => 0,
            24 => 1,
            25 => 2,
            26 => 4,
            27 => 8,
            _ => return Err(invalid()),
        };
        let end = p.checked_add(1 + len).ok_or_else(invalid)?;
        let payload = self.bytes.get(p + 1..end).ok_or_else(invalid)?;
        let value = if len == 0 {
            ai as u64
        } else {
            payload.iter().fold(0u64, |a, b| (a << 8) | u64::from(*b))
        };
        self.work(1 + len, depth)?;
        Ok((b >> 5, value, end))
    }
    pub fn skip(&mut self, p: usize, depth: usize) -> DecodeResult<usize> {
        let (major, n, mut at) = self.head(p, depth)?;
        match major {
            0 | 1 | 7 => {}
            2 | 3 => {
                let n = usize::try_from(n).map_err(|_| invalid())?;
                at = at.checked_add(n).ok_or_else(invalid)?;
                if at > self.bytes.len() {
                    return Err(invalid());
                }
                self.work(n, depth)?;
            }
            4 | 5 => {
                let count = n
                    .checked_mul(if major == 5 { 2 } else { 1 })
                    .ok_or_else(invalid)?;
                for _ in 0..count {
                    at = self.skip(at, depth + 1)?;
                }
            }
            _ => return Err(invalid()),
        }
        Ok(at)
    }
    pub fn scalar(&mut self, s: CborSpan, depth: usize) -> DecodeResult<(u8, u64)> {
        let (m, n, end) = self.head(s.start, depth)?;
        if end != s.end {
            return Err(invalid());
        }
        Ok((m, n))
    }
    pub fn text(&mut self, s: CborSpan, depth: usize) -> DecodeResult<&'b str> {
        let (m, n, start) = self.head(s.start, depth)?;
        if m != 3 || start.checked_add(usize::try_from(n).map_err(|_| invalid())?) != Some(s.end) {
            return Err(invalid());
        }
        self.work(s.end - start, depth)?;
        {
            let bytes = self.bytes;
            std::str::from_utf8(bytes.get(start..s.end).ok_or_else(invalid)?).map_err(|_| invalid())
        }
    }
    fn named<const N: usize>(
        &mut self,
        s: CborSpan,
        names: [&str; N],
        ignore: Option<&str>,
        depth: usize,
    ) -> DecodeResult<[Option<CborSpan>; N]> {
        let (m, n, mut at) = self.head(s.start, depth)?;
        if m != 5 {
            return Err(invalid());
        }
        let mut out = [None; N];
        let mut ignored = false;
        for _ in 0..n {
            let end = self.skip(at, depth + 1)?;
            let key = self.text(CborSpan { start: at, end }, depth + 1)?;
            let key_len = key.len();
            self.comparisons(N + usize::from(ignore.is_some()), key_len)?;
            let key = self.text(CborSpan { start: at, end }, depth + 1)?;
            let index = names.iter().position(|name| *name == key);
            let is_ignore = ignore == Some(key);
            if index.is_none() && !is_ignore {
                return Err(invalid());
            }
            at = end;
            let end = self.skip(at, depth + 1)?;
            if let Some(i) = index {
                if out[i].is_some() {
                    return Err(invalid());
                }
                out[i] = Some(CborSpan { start: at, end });
            } else {
                if ignored {
                    return Err(invalid());
                }
                ignored = true;
            }
            at = end;
        }
        if at != s.end {
            return Err(invalid());
        }
        Ok(out)
    }
    pub fn fields<const N: usize>(
        &mut self,
        s: CborSpan,
        names: [&str; N],
        ignore: Option<&str>,
        depth: usize,
    ) -> DecodeResult<[Option<CborSpan>; N]> {
        self.named(s, names, ignore, depth)
    }
    pub fn tag(
        &mut self,
        s: CborSpan,
        kind: &str,
        tag: &str,
        content: &str,
        depth: usize,
        ignore: Option<&str>,
    ) -> DecodeResult<(CborTag<'b>, Option<CborSpan>, usize)> {
        let (m, _, _) = self.head(s.start, depth)?;
        if kind == "external" {
            if m == 3 {
                let value = self.text(s, depth)?;
                return Ok((CborTag(value), None, depth));
            }
            let (m, n, at) = self.head(s.start, depth)?;
            if m != 5 || n != 1 {
                return Err(invalid());
            }
            let end = self.skip(at, depth + 1)?;
            let data = CborSpan {
                start: end,
                end: s.end,
            };
            let value = self.text(CborSpan { start: at, end }, depth + 1)?;
            return Ok((CborTag(value), Some(data), depth + 1));
        }
        // The tag is copied only into a fixed stack identifier by enum macros.
        // This scan borrows ranges even when canonical data precedes the tag.
        if kind == "adjacent" {
            let [t, p] = self.named(s, [tag, content], ignore, depth)?;
            let value = self.text(t.ok_or_else(invalid)?, depth + 1)?;
            Ok((CborTag(value), p, depth + 1))
        } else if kind == "internal" {
            let (m, n, mut at) = self.head(s.start, depth)?;
            if m != 5 {
                return Err(invalid());
            }
            let mut found = None;
            for _ in 0..n {
                let ke = self.skip(at, depth + 1)?;
                let key = self.text(CborSpan { start: at, end: ke }, depth + 1)?;
                self.comparisons(1, key.len())?;
                let is_tag = key == tag;
                at = ke;
                let end = self.skip(at, depth + 1)?;
                if is_tag {
                    if found.is_some() {
                        return Err(invalid());
                    }
                    found = Some(CborSpan { start: at, end });
                }
                at = end;
            }
            if at != s.end {
                return Err(invalid());
            }
            let value = self.text(found.ok_or_else(invalid)?, depth + 1)?;
            Ok((CborTag(value), Some(s), depth))
        } else {
            Err(invalid())
        }
    }
}

struct Allocator<'a>(&'a MemoryBudget);
impl CanonicalCborAllocator for Allocator<'_> {
    type Charge = MemoryReservation;
    fn reserve(&self, bytes: usize) -> Result<Self::Charge, CanonicalCborStreamError> {
        self.0.reserve(bytes, MemoryClass::Ordinary)
            .map_err(|_| CanonicalCborStreamError::ResourceLimited("paid compare"))
    }
}

/// Strict stored-original root. Raw backing and IO remain the caller's
/// responsibility; the borrowed input must already be admitted. This is a
/// trusted repository composition seam, NOT an arbitrary callback extension.
/// The caller must latch failures (including unwind) in its operation context.
/// A no-capture function pointer does not prevent globals or mem::forget.
pub fn decode_budgeted_cbor_root<R: Serialize>(
    bytes: &[u8],
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum: usize,
    build: fn(&mut DecodeFrame<'_, '_>, CborSpan) -> DecodeResult<R>,
) -> DecodeResult<PaidValue<R>> {
    let mut preflight = CborPreflightWorkV1 {
        bytes_remaining: work.bytes_remaining,
        values_remaining: work.visits_remaining,
        max_depth: work.max_depth,
    };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        preflight_definite_cbor_v1(bytes, &mut preflight, &mut *cancelled)
    }));
    work.bytes_remaining = preflight.bytes_remaining;
    work.visits_remaining = preflight.values_remaining;
    match result {
        Ok(result) => result.map_err(|error| match error {
            CborPreflightErrorV1::Invalid => DecodeError::Invalid,
            CborPreflightErrorV1::ResourceLimited => DecodeError::Work,
            CborPreflightErrorV1::Cancelled => DecodeError::Cancelled,
        })?,
        Err(panic) => std::panic::resume_unwind(panic),
    };
    if size_of::<R>() > maximum {
        return Err(allocation());
    }
    let fee = memory.reserve(size_of::<R>(), MemoryClass::Ordinary)
        .map_err(|_| allocation())?;
    let mut frame = DecodeFrame {
        bytes,
        memory,
        fee,
        work,
        cancelled,
        maximum,
    };
    let value = build(&mut frame, CborSpan { start: 0, end: bytes.len() })?;
    frame.check()?;
    let allocator = Allocator(frame.memory);
    let mut compare = CanonicalCborStreamContextV1::new(
        &allocator,
        std::mem::replace(frame.work, CanonicalCborWorkV1 {
            bytes_remaining: 0,
            visits_remaining: 0,
            max_depth: 0,
            max_map_keys: 0,
            max_key_bytes: 0,
        }),
        &mut *frame.cancelled,
    );
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        compare_canonical_cbor_v1(&value, bytes, &mut compare)
    }));
    *frame.work = compare.work;
    let equal = match result {
        Ok(result) => result.map_err(|error| match error {
            CanonicalCborStreamError::Cancelled => DecodeError::Cancelled,
            CanonicalCborStreamError::ResourceLimited(_) => DecodeError::Work,
            _ => DecodeError::Verify,
        })?,
        Err(panic) => std::panic::resume_unwind(panic),
    };
    if !equal {
        return Err(DecodeError::Verify);
    }
    frame.check()?;
    Ok(PaidValue::new(value, frame.fee))
}
