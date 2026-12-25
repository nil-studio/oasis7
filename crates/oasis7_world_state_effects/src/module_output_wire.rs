//! Paid DATA decoding of the guest's original serde-CBOR wire, never authority.
use super::*;
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_cbor::de::{EitherLifetime, Read, SliceReadFixed};
use std::{cell::RefCell, fmt, marker::PhantomData, mem::size_of};
type CodecResult<T> = std::result::Result<T, serde_cbor::Error>;
// Every input-bearing string visitor is handled explicitly. Remaining Serde
// fallback diagnostics contain only fixed type descriptions, not guest data.
// 128 bytes bounds those messages; three complete buffers cover formatting
// growth and conversion overlap. JSON ErrorImpl is a tagged Box<str>/io::Error
// plus two usize positions (bounded here by fat-pointer + three usize).
const ERROR_TEXT_BOUND: usize = 128;
const ERROR_PHASE_BYTES: usize =
    3 * ERROR_TEXT_BOUND + 2 * (size_of::<Box<str>>() + 3 * size_of::<usize>());
fn shape<E: de::Error>() -> E {
    E::custom("ModuleOutput wire shape")
}
fn allocation() -> ControlPageError {
    ValueTreeError::ResourceLimited("ModuleOutput allocation").into()
}

/// Owns the actual decoded graph and its same-pool Ordinary reservation.
/// Borrowing this DATA does not establish any execution or source authority.
pub struct PaidModuleOutput {
    value: oasis7_wasm_abi::ModuleOutput,
    fee: MemoryReservation,
}
impl PaidModuleOutput {
    pub fn output(&self) -> &oasis7_wasm_abi::ModuleOutput {
        &self.value
    }
    pub fn reserved_owned_bytes(&self) -> usize {
        self.fee.bytes()
    }
    pub fn uses_budget(&self, budget: &oasis7_proto::memory_budget::MemoryBudget) -> bool {
        self.fee.uses_budget(budget)
    }
}
struct State<'a, 'io, C> {
    ctx: &'a mut ControlPageContext<'io, C>,
    fee: MemoryReservation,
    maximum: usize,
    failure: Option<ControlPageError>,
    raw_value_semantics: Option<bool>,
    rule_json_diagnostics: bool,
    in_raw_json: bool,
}
impl<C: FnMut() -> bool> State<'_, '_, C> {
    fn retain_failure<E: de::Error>(&mut self, error: ControlPageError) -> E {
        if self.failure.is_none() {
            self.failure = Some(error);
        }
        shape()
    }
    fn work<E: de::Error>(
        &mut self,
        visits: u64,
        bytes: usize,
        depth: usize,
    ) -> std::result::Result<(), E> {
        if self.failure.is_some() {
            return Err(shape());
        }
        match self.ctx.charge_work_at_depth(visits, bytes as u64, depth) {
            Ok(()) => Ok(()),
            Err(e) => Err(self.retain_failure(e)),
        }
    }
    fn pay<E: de::Error>(&mut self, n: usize) -> std::result::Result<(), E> {
        if self.failure.is_some() {
            return Err(shape());
        }
        if self
            .fee
            .bytes()
            .checked_add(n)
            .is_none_or(|v| v > self.maximum)
        {
            return Err(self.retain_failure(allocation()));
        }
        let result = self.ctx.memory.reserve(n, MemoryClass::Ordinary);
        let mut next = match result {
            Ok(v) => v,
            Err(e) => return Err(self.retain_failure(e.into())),
        };
        self.fee
            .merge(&mut next)
            .map_err(|e| self.retain_failure(ControlPageError::Invalid(e)))
    }
    fn grow<T, E: de::Error>(&mut self, out: &mut Vec<T>) -> std::result::Result<(), E> {
        if out.len() < out.capacity() {
            return Ok(());
        }
        let old = out
            .capacity()
            .checked_mul(size_of::<T>())
            .ok_or_else(shape)?;
        let new = out
            .len()
            .checked_add(1)
            .and_then(|v| v.checked_mul(size_of::<T>()))
            .ok_or_else(shape)?;
        self.pay(new)?;
        out.try_reserve_exact(1)
            .map_err(|_| self.retain_failure(allocation()))?;
        // Reallocation has released the old buffer. Its fee is no longer needed.
        drop(
            self.fee
                .split(old)
                .map_err(|error| self.retain_failure::<E>(ControlPageError::Invalid(error)))?,
        );
        Ok(())
    }
}
fn owned_text<C: FnMut() -> bool, E: de::Error>(
    state: &RefCell<State<'_, '_, C>>,
    depth: usize,
    text: &str,
) -> std::result::Result<String, E> {
    let mut state = state.borrow_mut();
    state.work(1, text.len(), depth)?;
    state.pay(text.len())?;
    let mut value = String::new();
    value
        .try_reserve_exact(text.len())
        .map_err(|_| state.retain_failure(allocation()))?;
    value.push_str(text);
    Ok(value)
}
struct Seed<'s, 'a, 'io, C, T> {
    state: &'s RefCell<State<'a, 'io, C>>,
    depth: usize,
    marker: PhantomData<T>,
}
impl<'s, 'a, 'io, C, T> Copy for Seed<'s, 'a, 'io, C, T> {}
impl<'s, 'a, 'io, C, T> Clone for Seed<'s, 'a, 'io, C, T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<'s, 'a, 'io, C: FnMut() -> bool, T> Seed<'s, 'a, 'io, C, T> {
    fn child<U>(&self) -> Seed<'s, 'a, 'io, C, U> {
        Seed {
            state: self.state,
            depth: self.depth + 1,
            marker: PhantomData,
        }
    }
    fn work<E: de::Error>(&self, v: u64, b: usize) -> std::result::Result<(), E> {
        self.state.borrow_mut().work(v, b, self.depth)
    }
    fn pay<E: de::Error>(&self, n: usize) -> std::result::Result<(), E> {
        self.state.borrow_mut().pay(n)
    }
}
trait Wire: Sized {
    fn read<'de, D: de::Deserializer<'de>, C: FnMut() -> bool>(
        seed: Seed<'_, '_, '_, C, Self>,
        d: D,
    ) -> std::result::Result<Self, D::Error>;
    fn missing<E: de::Error>() -> std::result::Result<Self, E> {
        Err(shape())
    }
}
impl<'de, C: FnMut() -> bool, T: Wire> DeserializeSeed<'de> for Seed<'_, '_, '_, C, T> {
    type Value = T;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> std::result::Result<T, D::Error> {
        self.work(1, 0)?;
        T::read(self, d)
    }
}
impl Wire for u64 {
    fn read<'de, D: de::Deserializer<'de>, C: FnMut() -> bool>(
        _: Seed<'_, '_, '_, C, Self>,
        d: D,
    ) -> std::result::Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = u64;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("unsigned integer")
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> std::result::Result<Self::Value, E> {
                Err(shape())
            }
            fn visit_i128<E: de::Error>(self, _: i128) -> std::result::Result<Self::Value, E> {
                Err(shape())
            }
            fn visit_u128<E: de::Error>(self, _: u128) -> std::result::Result<Self::Value, E> {
                Err(shape())
            }
            fn visit_str<E: de::Error>(self, _: &str) -> std::result::Result<u64, E> {
                Err(shape())
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> std::result::Result<u64, E> {
                Ok(v)
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> std::result::Result<u64, E> {
                u64::try_from(v).map_err(|_| shape())
            }
        }
        d.deserialize_u64(V)
    }
}
impl Wire for u8 {
    fn read<'de, D: de::Deserializer<'de>, C: FnMut() -> bool>(
        seed: Seed<'_, '_, '_, C, Self>,
        d: D,
    ) -> std::result::Result<Self, D::Error> {
        let v = u64::read(
            Seed {
                state: seed.state,
                depth: seed.depth,
                marker: PhantomData,
            },
            d,
        )?;
        u8::try_from(v).map_err(|_| shape())
    }
}
impl Wire for String {
    fn read<'de, D: de::Deserializer<'de>, C: FnMut() -> bool>(
        seed: Seed<'_, '_, '_, C, Self>,
        d: D,
    ) -> std::result::Result<Self, D::Error> {
        struct V<'s, 'a, 'io, C>(Seed<'s, 'a, 'io, C, String>);
        impl<'de, C: FnMut() -> bool> Visitor<'de> for V<'_, '_, '_, C> {
            type Value = String;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("text")
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> std::result::Result<Self::Value, E> {
                Err(shape())
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> std::result::Result<Self::Value, E> {
                Err(shape())
            }
            fn visit_i128<E: de::Error>(self, _: i128) -> std::result::Result<Self::Value, E> {
                Err(shape())
            }
            fn visit_u128<E: de::Error>(self, _: u128) -> std::result::Result<Self::Value, E> {
                Err(shape())
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> std::result::Result<Self::Value, E> {
                Err(shape())
            }
            fn visit_bytes<E: de::Error>(self, v: &[u8]) -> std::result::Result<String, E> {
                self.0.work(1, v.len())?;
                let text = std::str::from_utf8(v).map_err(|_| shape::<E>())?;
                self.visit_str(text)
            }
            fn visit_str<E: de::Error>(self, v: &str) -> std::result::Result<String, E> {
                owned_text(self.0.state, self.0.depth, v)
            }
        }
        d.deserialize_string(V(seed))
    }
}
impl<T: Wire> Wire for Option<T> {
    fn missing<E: de::Error>() -> std::result::Result<Self, E> {
        Ok(None)
    }
    fn read<'de, D: de::Deserializer<'de>, C: FnMut() -> bool>(
        seed: Seed<'_, '_, '_, C, Self>,
        d: D,
    ) -> std::result::Result<Self, D::Error> {
        struct V<'s, 'a, 'io, C, T>(Seed<'s, 'a, 'io, C, Option<T>>);
        impl<'de, C: FnMut() -> bool, T: Wire> Visitor<'de> for V<'_, '_, '_, C, T> {
            type Value = Option<T>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("optional value")
            }
            fn visit_none<E: de::Error>(self) -> std::result::Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_some<D: de::Deserializer<'de>>(
                self,
                d: D,
            ) -> std::result::Result<Self::Value, D::Error> {
                Seed::<C, T> {
                    state: self.0.state,
                    depth: self.0.depth,
                    marker: PhantomData,
                }
                .deserialize(d)
                .map(Some)
            }
        }
        d.deserialize_option(V(seed))
    }
}
impl<T: Wire> Wire for Vec<T> {
    fn read<'de, D: de::Deserializer<'de>, C: FnMut() -> bool>(
        seed: Seed<'_, '_, '_, C, Self>,
        d: D,
    ) -> std::result::Result<Self, D::Error> {
        struct V<'s, 'a, 'io, C, T>(Seed<'s, 'a, 'io, C, Vec<T>>);
        impl<'de, C: FnMut() -> bool, T: Wire> Visitor<'de> for V<'_, '_, '_, C, T> {
            type Value = Vec<T>;
            fn visit_u64<E: de::Error>(self, _: u64) -> std::result::Result<Self::Value, E> {
                Err(shape())
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> std::result::Result<Self::Value, E> {
                Err(shape())
            }
            fn visit_i128<E: de::Error>(self, _: i128) -> std::result::Result<Self::Value, E> {
                Err(shape())
            }
            fn visit_u128<E: de::Error>(self, _: u128) -> std::result::Result<Self::Value, E> {
                Err(shape())
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> std::result::Result<Self::Value, E> {
                Err(shape())
            }
            fn visit_str<E: de::Error>(self, _: &str) -> std::result::Result<Self::Value, E> {
                Err(shape())
            }
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("sequence")
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut a: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut out = Vec::new();
                loop {
                    self.0.work(1, 0)?;
                    let Some(value) = a.next_element_seed(self.0.child::<T>())? else {
                        break;
                    };
                    self.0.state.borrow_mut().grow(&mut out)?;
                    out.push(value);
                }
                Ok(out)
            }
        }
        d.deserialize_seq(V(seed))
    }
}

// The real codec owns all wire parsing; this wrapper only meters its calls.
struct MeteredRead<'s, 'b, 'scratch, 'a, 'io, C> {
    inner: SliceReadFixed<'b, 'scratch>,
    input_len: usize,
    state: &'s RefCell<State<'a, 'io, C>>,
}
impl<C: FnMut() -> bool> MeteredRead<'_, '_, '_, '_, '_, C> {
    fn charge(&self, n: usize) -> CodecResult<()> {
        self.state.borrow_mut().work(1, n, 0)
    }
    fn charge_payload(&self, n: usize, passes: usize) -> CodecResult<()> {
        // SliceReadFixed rejects EOF before touching or copying the payload.
        let remaining = self.input_len.saturating_sub(self.inner.offset() as usize);
        let bytes = if n <= remaining {
            n.checked_mul(passes)
                .ok_or_else(shape::<serde_cbor::Error>)?
        } else {
            0
        };
        self.charge(bytes)
    }
}
impl<'de, C: FnMut() -> bool> Read<'de> for MeteredRead<'_, 'de, '_, '_, '_, C> {
    fn next(&mut self) -> CodecResult<Option<u8>> {
        self.charge(1)?;
        self.inner.next()
    }
    fn peek(&mut self) -> CodecResult<Option<u8>> {
        self.charge(0)?;
        self.inner.peek()
    }
    fn clear_buffer(&mut self) {
        self.inner.clear_buffer()
    }
    fn read_to_buffer(&mut self, n: usize) -> CodecResult<()> {
        self.charge_payload(n, 2)?;
        self.inner.read_to_buffer(n)
    }
    fn read<'b>(&'b mut self, n: usize) -> CodecResult<EitherLifetime<'b, 'de>> {
        self.charge_payload(n, 1)?;
        self.inner.read(n)
    }
    fn take_buffer<'b>(&'b mut self) -> EitherLifetime<'b, 'de> {
        self.inner.take_buffer()
    }
    fn read_into(&mut self, b: &mut [u8]) -> CodecResult<()> {
        self.charge_payload(b.len(), 1)?;
        self.inner.read_into(b)
    }
    fn discard(&mut self) {
        self.inner.discard()
    }
    fn offset(&self) -> u64 {
        self.inner.offset()
    }
}
#[derive(Clone, Copy)]
enum Key {
    Field(&'static str),
    Tag,
    Unknown,
    InvalidIdentifier,
}
struct KeySeed<'s, 'a, 'io, C> {
    state: &'s RefCell<State<'a, 'io, C>>,
    depth: usize,
    names: &'static [&'static str],
    tag: Option<&'static str>,
    tolerant: bool,
}
impl<'de, C: FnMut() -> bool> DeserializeSeed<'de> for KeySeed<'_, '_, '_, C> {
    type Value = Key;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> std::result::Result<Key, D::Error> {
        self.state.borrow_mut().work(1, 0, self.depth)?;
        d.deserialize_identifier(self)
    }
}
impl<'de, C: FnMut() -> bool> Visitor<'de> for KeySeed<'_, '_, '_, C> {
    type Value = Key;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("field identifier")
    }
    fn visit_str<E: de::Error>(self, v: &str) -> std::result::Result<Key, E> {
        self.visit_bytes(v.as_bytes())
    }
    fn visit_bytes<E: de::Error>(self, v: &[u8]) -> std::result::Result<Key, E> {
        let count = self.names.len() + usize::from(self.tag.is_some());
        self.state.borrow_mut().work(
            count as u64,
            v.len().checked_mul(count).ok_or_else(shape)?,
            self.depth,
        )?;
        if self.tag.is_some_and(|t| t.as_bytes() == v) {
            return Ok(Key::Tag);
        }
        Ok(self
            .names
            .iter()
            .find(|n| n.as_bytes() == v)
            .map_or(Key::Unknown, |n| Key::Field(n)))
    }
    fn visit_u64<E: de::Error>(self, v: u64) -> std::result::Result<Key, E> {
        Ok(usize::try_from(v)
            .ok()
            .and_then(|i| self.names.get(i))
            .map_or(Key::Unknown, |n| Key::Field(n)))
    }
    fn visit_bool<E: de::Error>(self, _: bool) -> std::result::Result<Key, E> {
        if self.tolerant {
            Ok(Key::InvalidIdentifier)
        } else {
            Err(shape())
        }
    }
    fn visit_unit<E: de::Error>(self) -> std::result::Result<Key, E> {
        if self.tolerant {
            Ok(Key::InvalidIdentifier)
        } else {
            Err(shape())
        }
    }
    fn visit_i64<E: de::Error>(self, _: i64) -> std::result::Result<Key, E> {
        if self.tolerant {
            Ok(Key::InvalidIdentifier)
        } else {
            Err(shape())
        }
    }
    fn visit_i128<E: de::Error>(self, _: i128) -> std::result::Result<Key, E> {
        Err(shape())
    }
    fn visit_f64<E: de::Error>(self, _: f64) -> std::result::Result<Key, E> {
        if self.tolerant {
            Ok(Key::InvalidIdentifier)
        } else {
            Err(shape())
        }
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> std::result::Result<Key, A::Error> {
        if !self.tolerant {
            return Err(shape());
        }
        while a
            .next_element_seed(Seed::<C, Ignored<true>> {
                state: self.state,
                depth: self.depth + 1,
                marker: PhantomData,
            })?
            .is_some()
        {}
        Ok(Key::InvalidIdentifier)
    }
    fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> std::result::Result<Key, A::Error> {
        if !self.tolerant {
            return Err(shape());
        }
        while a
            .next_key_seed(Seed::<C, Ignored<true>> {
                state: self.state,
                depth: self.depth + 1,
                marker: PhantomData,
            })?
            .is_some()
        {
            a.next_value_seed(Seed::<C, Ignored<true>> {
                state: self.state,
                depth: self.depth + 1,
                marker: PhantomData,
            })?;
        }
        Ok(Key::InvalidIdentifier)
    }
}
struct Ignored<const CONTENT: bool = false>;
impl<const CONTENT: bool> Wire for Ignored<CONTENT> {
    fn read<'de, D: de::Deserializer<'de>, C: FnMut() -> bool>(
        seed: Seed<'_, '_, '_, C, Self>,
        d: D,
    ) -> std::result::Result<Self, D::Error> {
        d.deserialize_any(IgnoreVisitor(seed))
    }
}
struct IgnoreVisitor<'s, 'a, 'io, C, const CONTENT: bool>(Seed<'s, 'a, 'io, C, Ignored<CONTENT>>);
impl<'de, C: FnMut() -> bool, const CONTENT: bool> Visitor<'de>
    for IgnoreVisitor<'_, '_, '_, C, CONTENT>
{
    type Value = Ignored<CONTENT>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("ignored CBOR value")
    }
    fn visit_unit<E: de::Error>(self) -> std::result::Result<Ignored<CONTENT>, E> {
        Ok(Ignored)
    }
    fn visit_bool<E: de::Error>(self, _: bool) -> std::result::Result<Ignored<CONTENT>, E> {
        Ok(Ignored)
    }
    fn visit_u64<E: de::Error>(self, _: u64) -> std::result::Result<Ignored<CONTENT>, E> {
        Ok(Ignored)
    }
    fn visit_i64<E: de::Error>(self, _: i64) -> std::result::Result<Ignored<CONTENT>, E> {
        Ok(Ignored)
    }
    fn visit_i128<E: de::Error>(self, _: i128) -> std::result::Result<Ignored<CONTENT>, E> {
        if CONTENT { Err(shape()) } else { Ok(Ignored) }
    }
    fn visit_f64<E: de::Error>(self, _: f64) -> std::result::Result<Ignored<CONTENT>, E> {
        Ok(Ignored)
    }
    fn visit_str<E: de::Error>(self, v: &str) -> std::result::Result<Ignored<CONTENT>, E> {
        self.0.work(1, v.len())?;
        Ok(Ignored)
    }
    fn visit_bytes<E: de::Error>(self, v: &[u8]) -> std::result::Result<Ignored<CONTENT>, E> {
        self.0.work(1, v.len())?;
        Ok(Ignored)
    }
    fn visit_seq<A: SeqAccess<'de>>(
        self,
        mut a: A,
    ) -> std::result::Result<Ignored<CONTENT>, A::Error> {
        loop {
            self.0.work(1, 0)?;
            if a.next_element_seed(self.0.child::<Ignored<CONTENT>>())?
                .is_none()
            {
                break;
            }
        }
        Ok(Ignored)
    }
    fn visit_map<A: MapAccess<'de>>(
        self,
        mut a: A,
    ) -> std::result::Result<Ignored<CONTENT>, A::Error> {
        loop {
            self.0.work(1, 0)?;
            if a.next_key_seed(self.0.child::<Ignored<CONTENT>>())?
                .is_none()
            {
                break;
            }
            a.next_value_seed(self.0.child::<Ignored<CONTENT>>())?;
        }
        Ok(Ignored)
    }
}
#[path = "module_output_wire_json.rs"]
mod json;

#[derive(Clone, Copy)]
enum Scalar {
    Unsigned(u64),
    Other,
}
struct Deferred {
    value: Option<Scalar>,
    duplicate: bool,
}
impl Deferred {
    fn new() -> Self {
        Self {
            value: None,
            duplicate: false,
        }
    }
    fn set(&mut self, value: Scalar) {
        if self.value.is_some() {
            self.duplicate = true;
        } else {
            self.value = Some(value);
        }
    }
    fn take<T: de::DeserializeOwned, E: de::Error>(&self) -> std::result::Result<T, E> {
        if self.duplicate {
            return Err(shape());
        }
        match self.value {
            Some(Scalar::Unsigned(v)) => T::deserialize(de::value::U64Deserializer::<E>::new(v)),
            _ => Err(shape()),
        }
    }
}
impl Wire for Scalar {
    fn read<'de, D: de::Deserializer<'de>, C: FnMut() -> bool>(
        seed: Seed<'_, '_, '_, C, Self>,
        d: D,
    ) -> std::result::Result<Self, D::Error> {
        struct V<'s, 'a, 'io, C>(Seed<'s, 'a, 'io, C, Scalar>);
        impl<'de, C: FnMut() -> bool> Visitor<'de> for V<'_, '_, '_, C> {
            type Value = Scalar;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("deferred scalar")
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> std::result::Result<Scalar, E> {
                Ok(Scalar::Unsigned(v))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> std::result::Result<Scalar, E> {
                Ok(u64::try_from(v).map_or(Scalar::Other, Scalar::Unsigned))
            }
            fn visit_i128<E: de::Error>(self, _: i128) -> std::result::Result<Scalar, E> {
                Err(shape())
            }
            fn visit_bool<E: de::Error>(self, _: bool) -> std::result::Result<Scalar, E> {
                Ok(Scalar::Other)
            }
            fn visit_unit<E: de::Error>(self) -> std::result::Result<Scalar, E> {
                Ok(Scalar::Other)
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> std::result::Result<Scalar, E> {
                Ok(Scalar::Other)
            }
            fn visit_str<E: de::Error>(self, v: &str) -> std::result::Result<Scalar, E> {
                self.0.work(1, v.len())?;
                Ok(Scalar::Other)
            }
            fn visit_bytes<E: de::Error>(self, v: &[u8]) -> std::result::Result<Scalar, E> {
                self.0.work(1, v.len())?;
                Ok(Scalar::Other)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, a: A) -> std::result::Result<Scalar, A::Error> {
                IgnoreVisitor(Seed::<C, Ignored<true>> {
                    state: self.0.state,
                    depth: self.0.depth,
                    marker: PhantomData,
                })
                .visit_seq(a)
                .map(|_| Scalar::Other)
            }
            fn visit_map<A: MapAccess<'de>>(self, a: A) -> std::result::Result<Scalar, A::Error> {
                IgnoreVisitor(Seed::<C, Ignored<true>> {
                    state: self.0.state,
                    depth: self.0.depth,
                    marker: PhantomData,
                })
                .visit_map(a)
                .map(|_| Scalar::Other)
            }
        }
        d.deserialize_any(V(seed))
    }
}
macro_rules! wire_missing_map {
    ($value:ident,$ty:ty,default) => {
        Ok::<$ty, E>($value.unwrap_or_default())
    };
    ($value:ident,$ty:ty,required) => {
        match $value {
            Some(v) => Ok(v),
            None => <$ty as Wire>::missing::<E>(),
        }
    };
}
macro_rules! wire_missing_seq {
    ($value:ident,$ty:ty,default) => {
        $value.unwrap_or_default()
    };
    ($value:ident,$ty:ty,required) => {
        $value.ok_or_else(shape)?
    };
}
trait FieldsWire: Wire {
    const NAMES: &'static [&'static str];
    const TAGGED: bool;
    fn seq<'de, A: SeqAccess<'de>, C: FnMut() -> bool>(
        seed: Seed<'_, '_, '_, C, Self>,
        a: A,
    ) -> std::result::Result<Self, A::Error>;
    fn map<'de, A: MapAccess<'de>, C: FnMut() -> bool>(
        seed: Seed<'_, '_, '_, C, Self>,
        a: A,
    ) -> std::result::Result<Self, A::Error>;
}
struct FieldsVisitor<'s, 'a, 'io, C, T>(Seed<'s, 'a, 'io, C, T>);
impl<'de, C: FnMut() -> bool, T: FieldsWire> Visitor<'de> for FieldsVisitor<'_, '_, '_, C, T> {
    type Value = T;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("source-derived fields")
    }
    fn visit_u64<E: de::Error>(self, _: u64) -> std::result::Result<Self::Value, E> {
        Err(shape())
    }
    fn visit_i64<E: de::Error>(self, _: i64) -> std::result::Result<Self::Value, E> {
        Err(shape())
    }
    fn visit_i128<E: de::Error>(self, _: i128) -> std::result::Result<Self::Value, E> {
        Err(shape())
    }
    fn visit_u128<E: de::Error>(self, _: u128) -> std::result::Result<Self::Value, E> {
        Err(shape())
    }
    fn visit_f64<E: de::Error>(self, _: f64) -> std::result::Result<Self::Value, E> {
        Err(shape())
    }
    fn visit_str<E: de::Error>(self, _: &str) -> std::result::Result<T, E> {
        Err(shape())
    }
    fn visit_seq<A: SeqAccess<'de>>(self, a: A) -> std::result::Result<T, A::Error> {
        T::seq(self.0, a)
    }
    fn visit_map<A: MapAccess<'de>>(self, a: A) -> std::result::Result<T, A::Error> {
        T::map(self.0, a)
    }
}
fn read_fields<'de, T: FieldsWire, D: de::Deserializer<'de>, C: FnMut() -> bool>(
    seed: Seed<'_, '_, '_, C, T>,
    d: D,
) -> std::result::Result<T, D::Error> {
    if T::TAGGED {
        d.deserialize_any(FieldsVisitor(seed))
    } else {
        d.deserialize_struct("ModuleOutput wire", T::NAMES, FieldsVisitor(seed))
    }
}
macro_rules! wire_struct {
    ($ty:path,$roundtrip:ident{$($field:ident:($wire:literal,$ft:ty,$mode:ident)),*$(,)?}) => {
        impl Wire for $ty {
            fn read<'de, D: de::Deserializer<'de>, C: FnMut() -> bool>(
                seed: Seed<'_, '_, '_, C, Self>, d: D,
            ) -> std::result::Result<Self, D::Error> {
                read_fields(seed, d)
            }
        }
        impl FieldsWire for $ty {
            const NAMES: &'static [&'static str] = &[$($wire),*];
            const TAGGED: bool = false;
            fn seq<'de, A: SeqAccess<'de>, C: FnMut() -> bool>(
                seed: Seed<'_, '_, '_, C, Self>, mut a: A,
            ) -> std::result::Result<Self, A::Error> {
                type Original = $ty;
                $(
                    let $field = a.next_element_seed(seed.child::<$ft>())?;
                    let $field = wire_missing_seq!($field, $ft, $mode);
                )*
                seed.work(1, 0)?;
                if a.next_element_seed(seed.child::<Ignored>())?.is_some() {
                    return Err(shape());
                }
                Ok(Original {$($field),*})
            }
            fn map<'de, A: MapAccess<'de>, C: FnMut() -> bool>(
                seed: Seed<'_, '_, '_, C, Self>, mut a: A,
            ) -> std::result::Result<Self, A::Error> {
                type Original = $ty;
                $(let mut $field: Option<$ft> = None;)*
                loop {
                    seed.work(1, 0)?;
                    let Some(key) = a.next_key_seed(KeySeed {
                        state: seed.state, depth: seed.depth + 1,
                        names: &[$($wire),*], tag: None, tolerant: false,
                    })? else { break };
                    match key {
                        $(Key::Field($wire) => {
                            if $field.is_some() { return Err(shape()); }
                            $field = Some(a.next_value_seed(seed.child::<$ft>())?);
                        })*
                        _ => { a.next_value_seed(seed.child::<Ignored>())?; }
                    }
                }
                fn finish<E: de::Error>($($field: Option<$ft>),*) -> std::result::Result<$ty, E> {
                    Ok(Original {$($field: wire_missing_map!($field, $ft, $mode)?),*})
                }
                finish($($field),*)
            }
        }
    }
}
macro_rules! wire_key_check {
    ($invalid:ident;) => {};
    ($invalid:ident; {$($field:ident),*}) => {
        if $invalid {
            return Err(shape());
        }
    };
}
macro_rules! wire_enum {
    ($ty:path,$roundtrip:ident,internal,$tag:literal,$content:literal,{$($wire:literal=>$variant:ident $( { $($field:ident:($fw:literal,$ft:ty,$mode:ident)),*$(,)? } )? ),*$(,)?}) => {
        impl Wire for $ty {
            fn read<'de, D: de::Deserializer<'de>, C: FnMut() -> bool>(
                seed: Seed<'_, '_, '_, C, Self>, d: D,
            ) -> std::result::Result<Self, D::Error> {
                read_fields(seed, d)
            }
        }
        impl FieldsWire for $ty {
            const NAMES: &'static [&'static str] = &[];
            const TAGGED: bool = true;
            fn map<'de, A: MapAccess<'de>, C: FnMut() -> bool>(
                seed: Seed<'_, '_, '_, C, Self>, mut a: A,
            ) -> std::result::Result<Self, A::Error> {
                type Original = $ty;
                let mut tag = None;
                let mut invalid_keys = false;
                $($($(let mut $field = Deferred::new();)*)?)*
                loop {
                    seed.work(1, 0)?;
                    let Some(key) = a.next_key_seed(KeySeed {
                        state: seed.state, depth: seed.depth + 1,
                        names: &[$($($($fw),*)?),*], tag: Some($tag), tolerant: true,
                    })? else { break };
                    match key {
                        Key::InvalidIdentifier => {
                            invalid_keys = true;
                            a.next_value_seed(seed.child::<Ignored<true>>())?;
                        }
                        Key::Tag => {
                            if tag.is_some() { return Err(shape()); }
                            tag = Some(a.next_value_seed(KeySeed {
                                state: seed.state, depth: seed.depth + 1,
                                names: &[$($wire),*], tag: None, tolerant: false,
                            })?);
                        }
                        $($($(Key::Field($fw) => {
                            $field.set(a.next_value_seed(seed.child::<Scalar>())?);
                        },)*)?)*
                        _ => { a.next_value_seed(seed.child::<Ignored<true>>())?; }
                    }
                }
                match tag {
                    $(Some(Key::Field($wire)) => {
                        wire_key_check!(invalid_keys; $({$($field),*})?);
                        Ok(Original::$variant $({$($field: $field.take::<$ft, A::Error>()?),*})?)
                    },)*
                    _ => Err(shape()),
                }
            }
            fn seq<'de, A: SeqAccess<'de>, C: FnMut() -> bool>(
                seed: Seed<'_, '_, '_, C, Self>, mut a: A,
            ) -> std::result::Result<Self, A::Error> {
                type Original = $ty;
                let tag = a.next_element_seed(KeySeed {
                    state: seed.state, depth: seed.depth + 1,
                    names: &[$($wire),*], tag: None, tolerant: false,
                })?.ok_or_else(shape)?;
                match tag {
                    $(Key::Field($wire) => {
                        $($(let $field = a.next_element_seed(seed.child::<$ft>())?.ok_or_else(shape)?;)*)?
                        if a.next_element_seed(seed.child::<Ignored<true>>())?.is_some() {
                            return Err(shape());
                        }
                        Ok(Original::$variant $({$($field),*})?)
                    },)*
                    _ => Err(shape()),
                }
            }
        }
    }
}
#[path = "module_output_wire_generated.rs"]
mod generated;
impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Decode guest DATA with the original serde-CBOR grammar. None denotes a
    /// malformed guest result, not successful output. Fatal control causes poison.
    pub fn try_decode_module_output_wire(
        &mut self,
        raw: &[u8],
        maximum_owned_bytes: usize,
    ) -> Result<Option<PaidModuleOutput>> {
        self.run(|ctx| {
            action_reader::qualify_allocations()?;
            oasis7_formal_protocol::controlled_authority::formal::bounded_cbor_data::probe_cbor_data_prefix_with_work_v1(
                raw, &mut |visits, bytes, depth| ctx.charge_work_at_depth(visits, bytes, depth),
            )?;
            let scratch_bytes = raw.len().checked_add(ERROR_PHASE_BYTES).ok_or_else(allocation)?;
            let _scratch_fee = ctx.memory.reserve(scratch_bytes, MemoryClass::Ordinary)?;
            ctx.charge_work(64, (raw.len() + 3 * ERROR_TEXT_BOUND) as u64)?;
            let mut scratch = Vec::new();
            scratch.try_reserve_exact(raw.len()).map_err(|_| allocation())?;
            scratch.resize(raw.len(), 0);
            let fee = ctx.memory.reserve(size_of::<PaidModuleOutput>(), MemoryClass::Ordinary)?;
            if fee.bytes() > maximum_owned_bytes { return Err(allocation()); }
            let state = RefCell::new(State {
                ctx, fee, maximum: maximum_owned_bytes, failure: None, raw_value_semantics: None,
                rule_json_diagnostics: false, in_raw_json: false,
            });
            let decoded = {
                let input = MeteredRead { inner: SliceReadFixed::new(raw, &mut scratch), input_len: raw.len(), state: &state };
                let mut parser = serde_cbor::Deserializer::new(input);
                let result = Seed::<C, oasis7_wasm_abi::ModuleOutput> {
                    state: &state, depth: 0, marker: PhantomData,
                }.deserialize(&mut parser);
                match result { Ok(value) => parser.end().map(|_| value), Err(error) => Err(error) }
            };
            let State { ctx, fee, failure, .. } = state.into_inner();
            if let Some(error) = failure { return Err(error); }
            match decoded {
                Ok(mut value) => {
                    value.output_bytes = raw.len() as u64;
                    ctx.check()?;
                    Ok(Some(PaidModuleOutput { value, fee }))
                }
                Err(_) => Ok(None),
            }
        })
    }
}

// This port has one concrete caller: the Rule reader supplies both the original
// deserializer and its borrowed source. It is not a generic allocation witness.
#[doc(hidden)]
pub struct RuleJsonValue {
    value: serde_json::Value,
    fee: MemoryReservation,
}
impl RuleJsonValue {
    #[doc(hidden)]
    pub fn append_to(
        mut self,
        target: &mut MemoryReservation,
    ) -> std::result::Result<serde_json::Value, RuleJsonValueFailure> {
        target
            .merge(&mut self.fee)
            .map_err(|error| RuleJsonValueFailure::Control(ControlPageError::Invalid(error)))?;
        Ok(self.value)
    }
}
#[doc(hidden)]
pub enum RuleJsonValueFailure {
    Invalid {
        error: serde_json::Error,
        fee: MemoryReservation,
    },
    Control(ControlPageError),
}
#[doc(hidden)]
pub fn read_rule_json_value<'de, D, C>(
    ctx: &mut ControlPageContext<'_, C>,
    input: D,
    diagnostic_source: &serde_json::Value,
    depth: usize,
    maximum_owned: usize,
) -> std::result::Result<RuleJsonValue, RuleJsonValueFailure>
where
    D: de::Deserializer<'de, Error = serde_json::Error>,
    C: FnMut() -> bool,
{
    let diagnostic = crate::rule_json_diagnostics::prepare_at_depth(diagnostic_source, ctx, depth)
        .map_err(RuleJsonValueFailure::Control)?;
    let fee = ctx
        .memory
        .reserve(0, MemoryClass::Ordinary)
        .map_err(|error| RuleJsonValueFailure::Control(error.into()))?;
    let state = RefCell::new(State {
        ctx,
        fee,
        maximum: maximum_owned,
        failure: None,
        raw_value_semantics: None,
        rule_json_diagnostics: true,
        in_raw_json: false,
    });
    let result = Seed::<C, serde_json::Value> {
        state: &state,
        depth,
        marker: PhantomData,
    }
    .deserialize(input);
    let State { fee, failure, .. } = state.into_inner();
    if let Some(error) = failure {
        drop(result);
        drop(fee);
        drop(diagnostic);
        return Err(RuleJsonValueFailure::Control(error));
    }
    match result {
        Ok(value) => {
            let result = RuleJsonValue { value, fee };
            drop(diagnostic);
            Ok(result)
        }
        Err(error) => {
            drop(fee);
            Err(RuleJsonValueFailure::Invalid {
                error,
                fee: diagnostic,
            })
        }
    }
}
