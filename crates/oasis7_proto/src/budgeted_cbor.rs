//! Budgeted definite-CBOR construction primitives for reviewed owner roots.
//! The frame is not an allocator sandbox for arbitrary Rust callbacks.
/// Lossless canonical decimal `u128` wire wrapper compatible with definite CBOR
/// re-serialization verification (`decode_budgeted_cbor_root`) and JS `JSON.parse`.
// dark: #10865
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DecimalU128(pub u128);

impl From<u128> for DecimalU128 {
    fn from(value: u128) -> Self {
        Self(value)
    }
}

impl From<u64> for DecimalU128 {
    fn from(value: u64) -> Self {
        Self(u128::from(value))
    }
}

impl From<DecimalU128> for u128 {
    fn from(value: DecimalU128) -> Self {
        value.0
    }
}

impl std::fmt::Display for DecimalU128 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl serde::Serialize for DecimalU128 {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut digits = [0_u8; 39];
        let mut start = digits.len();
        let mut value = self.0;
        loop {
            start -= 1;
            digits[start] = b'0' + (value % 10) as u8;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        let s = std::str::from_utf8(&digits[start..]).expect("ASCII decimal digits");
        serializer.serialize_str(s)
    }
}

impl<'de> serde::Deserialize<'de> for DecimalU128 {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl serde::de::Visitor<'_> for Visitor {
            type Value = DecimalU128;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a canonical decimal u128 string")
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                parse_canonical_decimal_u128(v)
                    .map(DecimalU128)
                    .map_err(E::custom)
            }
        }
        deserializer.deserialize_str(Visitor)
    }
}

// dark: #10865
pub fn parse_canonical_decimal_u128(text: &str) -> Result<u128, &'static str> {
    let bytes = text.as_bytes();
    if bytes.is_empty() || bytes.len() > 39 {
        return Err("u128 decimal length");
    }
    if bytes.len() > 1 && bytes[0] == b'0' {
        return Err("u128 decimal leading zero");
    }
    let mut acc = 0_u128;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return Err("u128 decimal digit");
        }
        acc = acc
            .checked_mul(10)
            .and_then(|v| v.checked_add(u128::from(b - b'0')))
            .ok_or("u128 decimal overflow")?;
    }
    Ok(acc)
}
use crate::cbor_decode_preflight::{
    CBOR_DEPTH_CEILING, CborPreflightErrorV1, CborPreflightWorkV1, preflight_definite_cbor_v1,
};
use crate::memory_budget::{
    MemoryBudget, MemoryClass, MemoryLimitExceeded, MemoryReservation, PaidValue,
};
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
    /// Actual pool admission rejection, not the root's owned-byte ceiling.
    Pool(MemoryLimitExceeded),
    Work,
    Cancelled,
    Verify,
    CompareResource,
    UnsupportedLayout,
}
pub type DecodeResult<T> = Result<T, DecodeError>;

fn invalid() -> DecodeError {
    DecodeError::Invalid
}
fn allocation() -> DecodeError {
    DecodeError::Memory
}

/// This is a requested-allocation contract for the pinned Global/RawVec and
/// BTree implementation, not allocator metadata, stack or process-RSS metering.
pub fn qualify_allocations() -> DecodeResult<()> {
    // serde_json's pinned source has two possible Map backends and two Number
    // representations. These layouts distinguish the actual unified features,
    // including features enabled through a different workspace consumer.
    if env!("O7_PROTO_FRAME_JSON_QUALIFIED") != "true"
        || env!("O7_PROTO_FRAME_RUSTC") != "1.96.0"
        || env!("O7_PROTO_FRAME_RUSTC_COMMIT") != "ac68faa20c58cbccd01ee7208bf3b6e93a7d7f96"
        || !cfg!(target_pointer_width = "64")
        || size_of::<serde_json::Map<String, serde_json::Value>>()
            != size_of::<std::collections::BTreeMap<String, serde_json::Value>>()
        || std::mem::align_of::<serde_json::Map<String, serde_json::Value>>()
            != std::mem::align_of::<std::collections::BTreeMap<String, serde_json::Value>>()
        || size_of::<serde_json::Number>() != 16
    {
        return Err(DecodeError::UnsupportedLayout);
    }
    Ok(())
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
// Shared seed and consumer integration: #8335, #8336.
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
        if self
            .fee
            .bytes()
            .checked_add(n)
            .is_none_or(|v| v > self.maximum)
        {
            return Err(allocation());
        }
        let mut next = self
            .memory
            .reserve(n, MemoryClass::Ordinary)
            .map_err(DecodeError::Pool)?;
        self.fee.merge(&mut next).map_err(|_| allocation())
    }

    pub fn work(&mut self, n: usize, depth: usize) -> DecodeResult<()> {
        self.check()?;
        if depth > self.work.max_depth.min(CBOR_DEPTH_CEILING) {
            return Err(DecodeError::Work);
        }
        self.work.bytes_remaining = self
            .work
            .bytes_remaining
            .checked_sub(n as u64)
            .ok_or(DecodeError::Work)?;
        self.work.visits_remaining = self
            .work
            .visits_remaining
            .checked_sub(1)
            .ok_or(DecodeError::Work)?;
        Ok(())
    }

    /// Observe the remaining allowance before canonical verification without
    /// exposing a mutable counter or a way to replenish work (#8499).
    pub fn remaining_visits(&self) -> u64 {
        self.work.visits_remaining
    }

    pub fn comparisons(&mut self, count: usize, bytes_each: usize) -> DecodeResult<()> {
        self.check()?;
        let bytes = count.checked_mul(bytes_each).ok_or(DecodeError::Work)?;
        self.work.bytes_remaining = self
            .work
            .bytes_remaining
            .checked_sub(bytes as u64)
            .ok_or(DecodeError::Work)?;
        self.work.visits_remaining = self
            .work
            .visits_remaining
            .checked_sub(count as u64)
            .ok_or(DecodeError::Work)?;
        Ok(())
    }

    pub fn span(&self, start: usize, end: usize) -> DecodeResult<CborSpan> {
        self.bytes.get(start..end).ok_or_else(invalid)?;
        Ok(CborSpan { start, end })
    }

    pub fn bytes(&self, span: CborSpan) -> DecodeResult<&'b [u8]> {
        self.bytes.get(span.start..span.end).ok_or_else(invalid)
    }

    /// Borrowed definite text with a separately admitted exact owned copy.
    pub fn string(&mut self, span: CborSpan, depth: usize) -> DecodeResult<String> {
        let (major, n, start) = self.head(span.start, depth)?;
        let n = usize::try_from(n).map_err(|_| invalid())?;
        if major != 3 || start.checked_add(n) != Some(span.end) {
            return Err(invalid());
        }
        self.comparisons(2, n)?;
        let text = std::str::from_utf8(self.bytes.get(start..span.end).ok_or_else(invalid)?)
            .map_err(|_| invalid())?;
        self.pay(n)?;
        let mut value = String::new();
        value.try_reserve_exact(n).map_err(|_| allocation())?;
        if value.capacity() != n {
            return Err(allocation());
        }
        value.push_str(text);
        Ok(value)
    }

    pub fn integer<T: TryFrom<i128>>(&mut self, span: CborSpan, depth: usize) -> DecodeResult<T> {
        let (major, n) = self.scalar(span, depth)?;
        let value = match major {
            0 => i128::from(n),
            1 => -1 - i128::from(n),
            _ => return Err(invalid()),
        };
        T::try_from(value).map_err(|_| invalid())
    }

    pub fn boolean(&mut self, span: CborSpan, depth: usize) -> DecodeResult<bool> {
        match self.scalar(span, depth)? {
            (7, 20) => Ok(false),
            (7, 21) => Ok(true),
            _ => Err(invalid()),
        }
    }
    // dark: #10865
    pub fn decimal_u128(&mut self, s: CborSpan, depth: usize) -> DecodeResult<u128> {
        let raw = self.text(s, depth)?;
        parse_canonical_decimal_u128(raw).map_err(|_| invalid())
    }

    pub fn null(&mut self, span: CborSpan, depth: usize) -> DecodeResult<bool> {
        if self.bytes(span)? == [0xf6] {
            self.work(1, depth)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Admit the backing before allocation. The seed is an audited, concrete
    /// owner function; this does not qualify arbitrary element implementations.
    pub fn sequence<T>(
        &mut self,
        span: CborSpan,
        depth: usize,
        read: fn(&mut Self, CborSpan, usize) -> DecodeResult<T>,
    ) -> DecodeResult<Vec<T>> {
        let (major, n, mut at) = self.head(span.start, depth)?;
        if major != 4 {
            return Err(invalid());
        }
        let n = usize::try_from(n).map_err(|_| invalid())?;
        self.pay(n.checked_mul(size_of::<T>()).ok_or_else(allocation)?)?;
        let mut out = Vec::new();
        out.try_reserve_exact(n).map_err(|_| allocation())?;
        if size_of::<T>() != 0 && out.capacity() != n {
            return Err(allocation());
        }
        for _ in 0..n {
            let end = self.skip(at, depth + 1)?;
            if end > span.end {
                return Err(invalid());
            }
            let item = self.span(at, end)?;
            out.push(read(self, item, depth + 1)?);
            at = end;
        }
        if at != span.end {
            return Err(invalid());
        }
        Ok(out)
    }

    pub fn floating(&mut self, span: CborSpan, depth: usize) -> DecodeResult<f64> {
        let (major, n) = self.scalar(span, depth)?;
        let initial = *self.bytes(span)?.first().ok_or_else(invalid)?;
        match (major, initial & 31) {
            (0, _) => Ok(n as f64),
            (1, _) => Ok((-1i128 - i128::from(n)) as f64),
            (7, 25) => Ok(half(n as u16)),
            (7, 26) => Ok(f64::from(f32::from_bits(n as u32))),
            (7, 27) => Ok(f64::from_bits(n)),
            _ => Err(invalid()),
        }
    }

    pub fn boxed<T>(
        &mut self,
        span: CborSpan,
        depth: usize,
        read: fn(&mut Self, CborSpan, usize) -> DecodeResult<T>,
    ) -> DecodeResult<Box<T>> {
        self.pay(size_of::<T>())?;
        read(self, span, depth).map(Box::new)
    }

    pub fn fixed_array<T, const N: usize>(
        &mut self,
        span: CborSpan,
        depth: usize,
        read: fn(&mut Self, CborSpan, usize) -> DecodeResult<T>,
    ) -> DecodeResult<[T; N]> {
        let (major, n, mut at) = self.head(span.start, depth)?;
        if major != 4 || n != N as u64 {
            return Err(invalid());
        }
        let mut out: [Option<T>; N] = std::array::from_fn(|_| None);
        for item in &mut out {
            let end = self.skip(at, depth + 1)?;
            if end > span.end {
                return Err(invalid());
            }
            let child = self.span(at, end)?;
            *item = Some(read(self, child, depth + 1)?);
            at = end;
        }
        if at != span.end {
            return Err(invalid());
        }
        Ok(out.map(|v| v.expect("all array slots decoded")))
    }

    /// A qualified caller must establish the pinned BTree allocation layout
    /// and bounded Ord semantics before entering this decoder.
    pub fn ordered_map<K: Ord, V>(
        &mut self,
        span: CborSpan,
        depth: usize,
        key: fn(&mut Self, CborSpan, usize) -> DecodeResult<K>,
        value: fn(&mut Self, CborSpan, usize) -> DecodeResult<V>,
    ) -> DecodeResult<std::collections::BTreeMap<K, V>> {
        let (major, n, mut at) = self.head(span.start, depth)?;
        if major != 5 {
            return Err(invalid());
        }
        let n = usize::try_from(n).map_err(|_| invalid())?;
        self.pay(crate::memory_budget::requested_btree_bytes::<K, V>(n).ok_or_else(allocation)?)?;
        let mut out = std::collections::BTreeMap::new();
        for _ in 0..n {
            let end = self.skip(at, depth + 1)?;
            if end > span.end {
                return Err(invalid());
            }
            let key_bytes = end - at;
            let child = self.span(at, end)?;
            let k = key(self, child, depth + 1)?;
            at = end;
            let end = self.skip(at, depth + 1)?;
            if end > span.end {
                return Err(invalid());
            }
            let child = self.span(at, end)?;
            let v = value(self, child, depth + 1)?;
            at = end;
            self.tree_comparisons::<K>(n, key_bytes)?;
            if out.insert(k, v).is_some() {
                return Err(invalid());
            }
        }
        if at != span.end {
            return Err(invalid());
        }
        Ok(out)
    }

    /// Same qualification requirement as ordered_map.
    pub fn ordered_set<T: Ord>(
        &mut self,
        span: CborSpan,
        depth: usize,
        read: fn(&mut Self, CborSpan, usize) -> DecodeResult<T>,
    ) -> DecodeResult<std::collections::BTreeSet<T>> {
        let (major, n, mut at) = self.head(span.start, depth)?;
        if major != 4 {
            return Err(invalid());
        }
        let n = usize::try_from(n).map_err(|_| invalid())?;
        self.pay(crate::memory_budget::requested_btree_bytes::<T, ()>(n).ok_or_else(allocation)?)?;
        let mut out = std::collections::BTreeSet::new();
        for _ in 0..n {
            let end = self.skip(at, depth + 1)?;
            if end > span.end {
                return Err(invalid());
            }
            let key_bytes = end - at;
            let child = self.span(at, end)?;
            let value = read(self, child, depth + 1)?;
            self.tree_comparisons::<T>(n, key_bytes)?;
            if !out.insert(value) {
                return Err(invalid());
            }
            at = end;
        }
        if at != span.end {
            return Err(invalid());
        }
        Ok(out)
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
            6 if n == 2 => {
                let inner_b = *self.bytes.get(at).ok_or_else(invalid)?;
                if (inner_b >> 5) != 2 {
                    return Err(invalid());
                }
                let len = (inner_b & 31) as usize;
                if !(9..=16).contains(&len) {
                    return Err(invalid());
                }
                let start = at.checked_add(1).ok_or_else(invalid)?;
                at = start.checked_add(len).ok_or_else(invalid)?;
                let payload = self.bytes.get(start..at).ok_or_else(invalid)?;
                if payload.first().copied().unwrap_or(0) == 0 {
                    return Err(invalid());
                }
                self.work(1 + len, depth + 1)?;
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
    // dark: #10865
    pub fn u128_scalar(&mut self, s: CborSpan, depth: usize) -> DecodeResult<u128> {
        let (m, n, at) = self.head(s.start, depth)?;
        match m {
            0 => {
                if at != s.end {
                    return Err(invalid());
                }
                Ok(u128::from(n))
            }
            6 if n == 2 => {
                let inner_b = *self.bytes.get(at).ok_or_else(invalid)?;
                if (inner_b >> 5) != 2 {
                    return Err(invalid());
                }
                let len = (inner_b & 31) as usize;
                if !(9..=16).contains(&len) {
                    return Err(invalid());
                }
                let start = at.checked_add(1).ok_or_else(invalid)?;
                if start.checked_add(len) != Some(s.end) {
                    return Err(invalid());
                }
                let payload = self.bytes.get(start..s.end).ok_or_else(invalid)?;
                if payload.first().copied().unwrap_or(0) == 0 {
                    return Err(invalid());
                }
                self.work(1 + len, depth + 1)?;
                Ok(payload
                    .iter()
                    .fold(0_u128, |acc, byte| (acc << 8) | u128::from(*byte)))
            }
            _ => Err(invalid()),
        }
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
            let data = self.span(end, s.end)?;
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

fn half(v: u16) -> f64 {
    let sign = if v & 0x8000 == 0 { 1.0 } else { -1.0 };
    let e = (v >> 10) & 31;
    let m = v & 1023;
    match e {
        0 => sign * f64::from(m) * 2f64.powi(-24),
        31 if m == 0 => sign * f64::INFINITY,
        31 => f64::NAN,
        _ => sign * (1.0 + f64::from(m) / 1024.0) * 2f64.powi(i32::from(e) - 15),
    }
}

struct Allocator<'a>(&'a MemoryBudget);
impl CanonicalCborAllocator for Allocator<'_> {
    type Charge = MemoryReservation;
    fn reserve(&self, bytes: usize) -> Result<Self::Charge, CanonicalCborStreamError> {
        self.0
            .reserve(bytes, MemoryClass::Ordinary)
            .map_err(|_| CanonicalCborStreamError::ResourceLimited("paid compare memory"))
    }
}

/// Strict stored-original root. Raw backing and IO remain the caller's
/// responsibility; the borrowed input must already be admitted. This is a
/// trusted repository composition seam, NOT an arbitrary callback extension.
/// The caller must latch failures (including unwind) in its operation context.
/// A no-capture function pointer does not prevent globals or mem::forget.
///
/// The public path is a repository composition seam, not a general-purpose
/// allocation authority. A minimal positive linkage and real paid result:
///
/// ```
/// use oasis7_proto::budgeted_cbor::{CborSpan, DecodeFrame, DecodeResult, decode_budgeted_cbor_root};
/// use oasis7_proto::memory_budget::MemoryBudget;
/// use oasis7_wasm_abi::CanonicalCborWorkV1;
/// fn root(frame: &mut DecodeFrame<'_, '_>, span: CborSpan) -> DecodeResult<u64> {
///     frame.integer(span, 0)
/// }
/// let pool = MemoryBudget::new(1024, 0).unwrap();
/// let mut work = CanonicalCborWorkV1 {
///     bytes_remaining: 1024, visits_remaining: 1024,
///     max_depth: 8, max_map_keys: 8, max_key_bytes: 64,
/// };
/// let paid = decode_budgeted_cbor_root(&[1], &pool, &mut work, &mut || false, 8, root).unwrap();
/// assert_eq!(*paid.value(), 1);
/// ```
///
/// ```compile_fail
/// use oasis7_proto::budgeted_cbor::{CborSpan, DecodeFrame, DecodeResult};
/// let captured = 1u64;
/// let _: fn(&mut DecodeFrame<'_, '_>, CborSpan) -> DecodeResult<u64> =
///     |_, _| Ok(captured);
/// ```
///
/// ```compile_fail
/// use oasis7_proto::budgeted_cbor::DecodeFrame;
/// fn escape(frame: DecodeFrame<'_, '_>) { drop(frame.fee); }
/// ```
///
/// ```compile_fail
/// use oasis7_proto::budgeted_cbor::DecodeFrame;
/// fn extract(frame: DecodeFrame<'_, '_>) { let _ = frame.into_inner(); }
/// ```
///
/// ```compile_fail
/// use oasis7_proto::memory_budget::PaidValue;
/// fn extract(value: PaidValue<String>) { let _ = value.into_inner(); }
/// ```
// Consumer migration and trusted root graph: #8335, #8336.
pub fn decode_budgeted_cbor_root<R: Serialize>(
    bytes: &[u8],
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum: usize,
    build: fn(&mut DecodeFrame<'_, '_>, CborSpan) -> DecodeResult<R>,
) -> DecodeResult<PaidValue<R>> {
    qualify_allocations()?;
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
    let fee = memory
        .reserve(size_of::<R>(), MemoryClass::Ordinary)
        .map_err(DecodeError::Pool)?;
    let mut frame = DecodeFrame {
        bytes,
        memory,
        fee,
        work,
        cancelled,
        maximum,
    };
    let value = build(
        &mut frame,
        CborSpan {
            start: 0,
            end: bytes.len(),
        },
    )?;
    frame.check()?;
    let allocator = Allocator(frame.memory);
    // Preflight and DecodeFrame enforce the caller's inclusive wire depth.
    // The verifier counts Serde frames, including wire-transparent wrappers.
    let mut compare = CanonicalCborStreamContextV1::new(
        &allocator,
        CanonicalCborWorkV1 {
            max_depth: CBOR_DEPTH_CEILING,
            ..*frame.work
        },
        &mut *frame.cancelled,
    );
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        compare_canonical_cbor_v1(&value, bytes, &mut compare)
    }));
    frame.work.bytes_remaining = compare.work.bytes_remaining;
    frame.work.visits_remaining = compare.work.visits_remaining;
    let equal = match result {
        Ok(result) => result.map_err(|error| match error {
            CanonicalCborStreamError::Cancelled => DecodeError::Cancelled,
            CanonicalCborStreamError::ResourceLimited("paid compare memory") => {
                DecodeError::CompareResource
            }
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

#[cfg(test)]
#[path = "budgeted_cbor_tests.rs"]
mod tests;
