//! The original JSON-first/CBOR-fallback scope input, measured as Value.
//! This is a target-DOM admission pass, not a generic typed-layout probe.
use crate::world::effect_event_stage::StageError;
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue, requested_btree_bytes};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use serde::Deserialize;
use serde::de::Error as _;
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::Value;
use std::{fmt, mem::size_of};

type Result<T> = std::result::Result<T, StageError>;
const ABORT: &str = "bounded scope payload";
fn allocation() -> StageError {
    StageError::Control(
        oasis7_formal_protocol::incremental_value::ValueTreeError::ResourceLimited(
            "scope payload allocation",
        )
        .into(),
    )
}
fn add(a: usize, b: usize) -> Result<usize> {
    a.checked_add(b).ok_or_else(allocation)
}
fn mul(a: usize, b: usize) -> Result<usize> {
    a.checked_mul(b).ok_or_else(allocation)
}

struct Measure<'a, 'ctx, C> {
    ctx: &'a mut ControlPageContext<'ctx, C>,
    heap: usize,
    temporary: usize,
    failure: Option<StageError>,
    raw: bool,
    in_raw: bool,
    visits: u64,
    bytes: u64,
}
impl<C: FnMut() -> bool> Measure<'_, '_, C> {
    fn checked<T, E: de::Error>(&mut self, result: Result<T>) -> std::result::Result<T, E> {
        result.map_err(|error| {
            self.failure = Some(error);
            E::custom(ABORT)
        })
    }
    fn work<E: de::Error>(&mut self, v: u64, b: usize, d: usize) -> std::result::Result<(), E> {
        self.visits = self.checked(self.visits.checked_add(v).ok_or_else(allocation))?;
        self.bytes = self.checked(self.bytes.checked_add(b as u64).ok_or_else(allocation))?;
        self.ctx.charge_work_at_depth(v, b as u64, d).map_err(|e| {
            self.failure = Some(e.into());
            E::custom(ABORT)
        })
    }
    fn pay<E: de::Error>(&mut self, b: usize) -> std::result::Result<(), E> {
        match add(self.heap, b) {
            Ok(n) => {
                self.heap = n;
                Ok(())
            }
            Err(e) => {
                self.failure = Some(e);
                Err(E::custom(ABORT))
            }
        }
    }
}
struct Node<'a, 'b, 'ctx, C> {
    m: &'a mut Measure<'b, 'ctx, C>,
    depth: usize,
}
impl<'de, C: FnMut() -> bool> DeserializeSeed<'de> for Node<'_, '_, '_, C> {
    type Value = ();
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> std::result::Result<(), D::Error> {
        self.m.work::<D::Error>(1, 0, self.depth)?;
        d.deserialize_any(self)
    }
}
impl<'de, C: FnMut() -> bool> Visitor<'de> for Node<'_, '_, '_, C> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("JSON value")
    }
    fn visit_unit<E: de::Error>(self) -> std::result::Result<(), E> {
        Ok(())
    }
    fn visit_some<D: de::Deserializer<'de>>(self, d: D) -> std::result::Result<(), D::Error> {
        self.deserialize(d)
    }
    fn visit_none<E: de::Error>(self) -> std::result::Result<(), E> {
        Ok(())
    }
    fn visit_bool<E: de::Error>(self, _: bool) -> std::result::Result<(), E> {
        Ok(())
    }
    fn visit_i64<E: de::Error>(self, _: i64) -> std::result::Result<(), E> {
        Ok(())
    }
    fn visit_u64<E: de::Error>(self, _: u64) -> std::result::Result<(), E> {
        Ok(())
    }
    fn visit_f64<E: de::Error>(self, _: f64) -> std::result::Result<(), E> {
        Ok(())
    }
    fn visit_i128<E: de::Error>(self, n: i128) -> std::result::Result<(), E> {
        if i64::try_from(n).is_ok() || u64::try_from(n).is_ok() {
            Ok(())
        } else {
            Err(E::custom(ABORT))
        }
    }
    fn visit_u128<E: de::Error>(self, n: u128) -> std::result::Result<(), E> {
        if u64::try_from(n).is_ok() {
            Ok(())
        } else {
            Err(E::custom(ABORT))
        }
    }
    fn visit_str<E: de::Error>(self, s: &str) -> std::result::Result<(), E> {
        self.m.work::<E>(1, s.len(), self.depth)?;
        self.m.pay::<E>(s.len())
    }
    fn visit_string<E: de::Error>(self, _: String) -> std::result::Result<(), E> {
        Err(E::custom(ABORT))
    }
    fn visit_bytes<E: de::Error>(self, _: &[u8]) -> std::result::Result<(), E> {
        Err(E::custom(ABORT))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> std::result::Result<(), A::Error> {
        let mut n = 0usize;
        loop {
            self.m.work::<A::Error>(1, 0, self.depth)?;
            if a.next_element_seed(Node {
                m: self.m,
                depth: self.depth + 1,
            })?
            .is_none()
            {
                break;
            }
            n = self.m.checked(n.checked_add(1).ok_or_else(allocation))?;
        }
        // Pinned ValueVisitor starts Vec::new and pushes (ignores size_hint).
        // RawVec minimum is four Value slots, growth doubles. During growth
        // old+new capacities are <4*n; include the four-slot first allocation.
        let slots = if n == 0 {
            0
        } else {
            n.saturating_mul(4).max(4)
        };
        let bytes = mul(slots, size_of::<Value>()).map_err(|e| {
            self.m.failure = Some(e);
            A::Error::custom(ABORT)
        })?;
        // Include bounded inline Value moves during geometric growth.
        self.m.work::<A::Error>(slots as u64, bytes, self.depth)?;
        self.m.pay::<A::Error>(bytes)
    }
    fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> std::result::Result<(), A::Error> {
        let mut n = 0usize;
        let mut longest = 0usize;
        loop {
            self.m.work::<A::Error>(1, 0, self.depth)?;
            let Some((magic, key_len)) = a.next_key_seed(Key {
                m: self.m,
                depth: self.depth + 1,
                first: n == 0,
            })?
            else {
                break;
            };
            longest = longest.max(key_len);
            if n == 0 && magic && self.m.raw {
                if self.m.in_raw {
                    return Err(A::Error::custom(ABORT));
                }
                return a.next_value_seed(Raw {
                    m: self.m,
                    depth: self.depth + 1,
                });
            }
            self.m.pay::<A::Error>(key_len)?;
            n = self.m.checked(n.checked_add(1).ok_or_else(allocation))?;
            a.next_value_seed(Node {
                m: self.m,
                depth: self.depth + 1,
            })?;
        }
        // Count every occurrence, including duplicates: the previous value
        // remains live while its replacement is decoded. This admits both.
        // Pinned BTree search is one path, <=11 keys plus one node visit per level; a valid
        // non-leaf has >=2 children. Reserve every possible String::Ord scan
        // before the stock ValueVisitor can insert its first owned entry.
        let height = usize::BITS - n.max(1).leading_zeros();
        let comparisons = self
            .m
            .checked(mul(n, 12).and_then(|v| mul(v, height as usize)))?;
        let compare_bytes = self
            .m
            .checked(mul(longest, 2).and_then(|v| mul(v, comparisons)))?;
        self.m
            .work::<A::Error>(comparisons as u64, compare_bytes, self.depth)?;
        let bytes = self
            .m
            .checked(requested_btree_bytes::<String, Value>(n).ok_or_else(allocation))?;
        self.m.pay::<A::Error>(bytes)
    }
}
struct Key<'a, 'b, 'ctx, C> {
    m: &'a mut Measure<'b, 'ctx, C>,
    depth: usize,
    first: bool,
}
impl<'de, C: FnMut() -> bool> DeserializeSeed<'de> for Key<'_, '_, '_, C> {
    type Value = (bool, usize);
    fn deserialize<D: de::Deserializer<'de>>(
        self,
        d: D,
    ) -> std::result::Result<(bool, usize), D::Error> {
        // The first Value key uses KeyClassifier.deserialize_str; subsequent
        // keys use String::deserialize. Both accept str for slice inputs.
        let first = self.first;
        if first {
            d.deserialize_str(self)
        } else {
            d.deserialize_string(self)
        }
    }
}
impl<'de, C: FnMut() -> bool> Visitor<'de> for Key<'_, '_, '_, C> {
    type Value = (bool, usize);
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("map text key")
    }
    fn visit_str<E: de::Error>(self, s: &str) -> std::result::Result<(bool, usize), E> {
        self.m.work::<E>(1, s.len(), self.depth)?;
        if self.first && self.m.raw {
            self.m.work::<E>(1, s.len(), self.depth)?;
        }
        Ok((s == RAW_TOKEN, s.len()))
    }
    fn visit_bytes<E: de::Error>(self, b: &[u8]) -> std::result::Result<(bool, usize), E> {
        if self.first {
            return Err(E::custom(ABORT));
        }
        self.m.work::<E>(1, b.len(), self.depth)?;
        let s = std::str::from_utf8(b).map_err(|_| E::custom(ABORT))?;
        Ok((false, s.len()))
    }
}

const RAW_TOKEN: &str = "$serde_json::private::RawValue";
#[derive(Debug)]
struct ProbeError;
impl fmt::Display for ProbeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(ABORT)
    }
}
impl std::error::Error for ProbeError {}
impl de::Error for ProbeError {
    fn custom<T: fmt::Display>(_: T) -> Self {
        Self
    }
}
struct Probe<'a>(&'a std::cell::Cell<u8>);
impl<'de> de::Deserializer<'de> for Probe<'_> {
    type Error = ProbeError;
    fn deserialize_any<V: Visitor<'de>>(self, _: V) -> std::result::Result<V::Value, ProbeError> {
        self.0.set(1);
        Err(ProbeError)
    }
    fn deserialize_str<V: Visitor<'de>>(self, _: V) -> std::result::Result<V::Value, ProbeError> {
        self.0.set(2);
        Err(ProbeError)
    }
    serde::forward_to_deserialize_any! {bool i8 i16 i32 i64 u8 u16 u32 u64 f32 f64 char string bytes byte_buf option unit unit_struct newtype_struct seq tuple tuple_struct map struct enum identifier ignored_any}
}
struct ProbeMap<'a> {
    mode: &'a std::cell::Cell<u8>,
    first: bool,
}
impl<'de> MapAccess<'de> for ProbeMap<'_> {
    type Error = ProbeError;
    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        k: K,
    ) -> std::result::Result<Option<K::Value>, ProbeError> {
        if !self.first {
            return Ok(None);
        }
        self.first = false;
        k.deserialize(de::value::BorrowedStrDeserializer::new(RAW_TOKEN))
            .map(Some)
    }
    fn next_value_seed<V: DeserializeSeed<'de>>(
        &mut self,
        v: V,
    ) -> std::result::Result<V::Value, ProbeError> {
        v.deserialize(Probe(self.mode))
    }
}
fn raw_feature<C: FnMut() -> bool>(ctx: &mut ControlPageContext<'_, C>) -> Result<bool> {
    ctx.charge_work(2, RAW_TOKEN.len() as u64)?;
    // Feature-off KeyClassifier owns this known key before the failing value.
    let _fee = ctx
        .memory_budget()
        .reserve(RAW_TOKEN.len(), MemoryClass::Ordinary)?;
    let mode = std::cell::Cell::new(0);
    let result = Value::deserialize(de::value::MapAccessDeserializer::new(ProbeMap {
        mode: &mode,
        first: true,
    }));
    drop(result);
    match mode.get() {
        1 => Ok(false),
        2 => Ok(true),
        _ => Err(StageError::Invalid("scope Value feature contract")),
    }
}
fn parser_scratch(len: usize) -> Result<usize> {
    // Pinned RawVec<u8>: minimum 8, doubling growth; old+new <4*len.
    add(mul(len, 4)?, 8)
}
fn error_scratch() -> usize {
    // Pinned JSON and CBOR ErrorImpl: tagged code (at most String/IoError),
    // two machine-word positions, plus the one fixed custom abort message.
    // Four byte-growth slots include realloc overlap of that static message.
    // Serde's other count-pass errors format only a fixed expectation and
    // an Unexpected scalar (at most 40 decimal digits); text/bytes visitors
    // below never pass input text into Error::custom. Lexical parser errors
    // use unit codes. Include doubling/old-buffer overlap for this message.
    let text = "invalid type: 128-bit unsigned integer ``, expected raw JSON text".len() + 40;
    size_of::<[usize; 8]>() + 4 * text
}
struct Raw<'a, 'b, 'ctx, C> {
    m: &'a mut Measure<'b, 'ctx, C>,
    depth: usize,
}
impl<'de, C: FnMut() -> bool> DeserializeSeed<'de> for Raw<'_, '_, '_, C> {
    type Value = ();
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> std::result::Result<(), D::Error> {
        d.deserialize_str(self)
    }
}
impl<'de, C: FnMut() -> bool> Visitor<'de> for Raw<'_, '_, '_, C> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("raw JSON text")
    }
    fn visit_str<E: de::Error>(self, s: &str) -> std::result::Result<(), E> {
        const RAW_WHITESPACE: [char; 4] = [' ', '\n', '\t', '\r'];
        if s.starts_with(RAW_WHITESPACE) || s.ends_with(RAW_WHITESPACE) {
            return Err(E::custom(ABORT));
        }
        let doubled = self.m.checked(mul(s.len(), 2))?;
        self.m.work::<E>(1, doubled, self.depth)?;
        let scratch = self.m.checked(parser_scratch(s.len()))?;
        let temporary = self.m.checked(add(scratch, doubled))?;
        self.m.temporary = self.m.checked(add(self.m.temporary, temporary))?;
        let phase_bytes = self.m.checked(add(scratch, error_scratch()))?;
        let phase = self
            .m
            .ctx
            .memory_budget()
            .reserve(phase_bytes, MemoryClass::Ordinary)
            .map_err(|error| {
                self.m.failure = Some(error.into());
                E::custom(ABORT)
            })?;
        self.m.in_raw = true;
        let mut d = serde_json::Deserializer::from_str(s);
        let result = Node {
            m: self.m,
            depth: self.depth + 1,
        }
        .deserialize(&mut d)
        .and_then(|()| d.end());
        self.m.in_raw = false;
        let valid = result.is_ok();
        drop(result);
        drop(d);
        drop(phase);
        if valid { Ok(()) } else { Err(E::custom(ABORT)) }
    }
}

/// The result owns its real target graph charge. A syntax failure of the JSON
/// attempt is the only reason to try CBOR; resource/cancel failures never do.
pub(super) fn read<C: FnMut() -> bool>(
    bytes: &[u8],
    ctx: &mut ControlPageContext<'_, C>,
    maximum_owned: usize,
) -> Result<ReservedValue<Value>> {
    ctx.contribute(|ctx| read_inner(bytes, ctx, maximum_owned))
}
fn read_inner<C: FnMut() -> bool>(
    bytes: &[u8],
    ctx: &mut ControlPageContext<'_, C>,
    maximum_owned: usize,
) -> Result<ReservedValue<Value>> {
    ctx.qualify_owned_control_allocations()?;
    if env!("O7_SCOPE_CBOR_QUALIFIED") != "true" {
        return Err(StageError::Invalid("unsupported scope parser contract"));
    }
    let raw = raw_feature(ctx)?;
    if let Some(value) = attempt(bytes, ctx, raw, true, maximum_owned)? {
        return Ok(value);
    }
    attempt(bytes, ctx, raw, false, maximum_owned)?
        .ok_or(StageError::Invalid("scope payload shape"))
}
fn attempt<C: FnMut() -> bool>(
    bytes: &[u8],
    ctx: &mut ControlPageContext<'_, C>,
    raw: bool,
    json: bool,
    maximum_owned: usize,
) -> Result<Option<ReservedValue<Value>>> {
    ctx.charge_work(1, bytes.len() as u64)?;
    let scratch_bytes = if json {
        parser_scratch(bytes.len())?
    } else {
        bytes.len()
    };
    let phase = ctx
        .memory_budget()
        .reserve(add(scratch_bytes, error_scratch())?, MemoryClass::Ordinary)?;
    let mut scratch = Vec::new();
    if !json {
        scratch
            .try_reserve_exact(bytes.len())
            .map_err(|_| StageError::Invalid("scope CBOR scratch"))?;
        scratch.resize(bytes.len(), 0)
    }
    let mut m = Measure {
        ctx,
        heap: size_of::<Value>(),
        temporary: 0,
        failure: None,
        raw,
        in_raw: false,
        visits: 0,
        bytes: 0,
    };
    let valid = if json {
        let mut d = serde_json::Deserializer::from_slice(bytes);
        let r = Node {
            m: &mut m,
            depth: 0,
        }
        .deserialize(&mut d)
        .and_then(|()| d.end());
        let ok = r.is_ok();
        drop(r);
        ok
    } else {
        let mut d = serde_cbor::Deserializer::from_slice_with_scratch(bytes, &mut scratch);
        let r = Node {
            m: &mut m,
            depth: 0,
        }
        .deserialize(&mut d)
        .and_then(|()| d.end());
        let ok = r.is_ok();
        drop(r);
        ok
    };
    if let Some(error) = m.failure.take() {
        return Err(error);
    }
    if !valid {
        return Ok(None);
    }
    let heap = m.heap;
    let temporary = m.temporary;
    let visits = m.visits;
    let measured_bytes = m.bytes;
    drop(m);
    if heap > maximum_owned {
        return Err(StageError::Control(
            oasis7_formal_protocol::incremental_value::ValueTreeError::ResourceLimited(
                "scope payload allocation",
            )
            .into(),
        ));
    }
    let temporary_fee = ctx
        .memory_budget()
        .reserve(temporary, MemoryClass::Ordinary)?;
    let fee = ctx.memory_budget().reserve(heap, MemoryClass::Ordinary)?;
    // Both passes share the work counter. The first pass charged its walk;
    // the second must pay its entire token/string walk before construction.
    ctx.charge_work(
        visits,
        measured_bytes
            .checked_add(bytes.len() as u64)
            .ok_or_else(allocation)?,
    )?;
    let value = if json {
        serde_json::from_slice(bytes).ok()
    } else {
        serde_cbor::de::from_slice_with_scratch(bytes, &mut scratch).ok()
    };
    drop(scratch);
    drop(temporary_fee);
    drop(phase);
    match value {
        Some(value) => {
            ctx.charge_work(0, 0)?;
            Ok(Some(fee.retain(value)))
        }
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::paged_actions::tests::{quota, work};
    use oasis7_proto::memory_budget::MemoryBudget;
    fn check(bytes: &[u8]) {
        let expected: Value = serde_json::from_slice(bytes)
            .or_else(|_| serde_cbor::from_slice(bytes))
            .unwrap();
        let memory = MemoryBudget::new(32 << 20, 0).unwrap();
        let mut q = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
        let baseline = memory.used();
        let actual = read(bytes, &mut ctx, 16 << 20).unwrap();
        assert_eq!(&*actual, &expected);
        assert!(memory.used() > baseline);
        drop(actual);
        assert_eq!(memory.used(), baseline);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
    #[test]
    fn original_json_then_cbor_payload_values_and_duplicates() {
        for bytes in [
            b"null".as_slice(),
            b"[true,false,1,-2,3.25,null,\"escaped\\u754c\"]",
            b"{\"entity_id\":\"a\",\"entity_id\":\"b\",\"nested\":[{\"resource_id\":\"r\"}]}",
        ] {
            check(bytes)
        }
        let value = serde_json::json!({"entity_id":"界🦀".repeat(4096),"nested":[1.25,{"resource_id":"r"}]});
        check(&serde_json::to_vec(&value).unwrap());
        check(&serde_cbor::to_vec(&value).unwrap());
        // Indefinite CBOR string and array are accepted by the original path.
        check(&[0x9f, 0x7f, 0x61, b'a', 0x61, b'b', 0xff, 0xff]);
        check(br#"{"$serde_json::private::RawValue":"{\"entity_id\":\"inner\"}"}"#);
    }
    #[test]
    fn qualified_cbor_retained_charge_is_exact_and_releases_on_refusal() {
        use oasis7_formal_protocol::incremental_value::ValueTreeError;
        use oasis7_world_state::control_page_cbor::ControlPageError;

        // Indefinite CBOR text exercises the real scratch path rather than a
        // JSON-compatible scalar. The retained result is one Value and its text.
        let bytes = [0x7f, 0x61, b'a', 0x62, b'b', b'c', 0xff];
        assert!(serde_json::from_slice::<Value>(&bytes).is_err());
        let expected: Value = serde_cbor::from_slice(&bytes).unwrap();
        assert_eq!(expected, Value::String("abc".into()));
        let cap = size_of::<Value>() + 3;
        let memory = MemoryBudget::new(32 << 20, 0).unwrap();
        for limit in [cap - 1, cap] {
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
            let baseline = memory.used();
            if limit == cap {
                let owner = read(&bytes, &mut ctx, limit).unwrap();
                assert_eq!(&*owner, &expected);
                assert_eq!(memory.used(), baseline + cap);
                drop(owner);
            } else {
                assert!(matches!(
                    read(&bytes, &mut ctx, limit),
                    Err(StageError::Control(ControlPageError::Value(
                        ValueTreeError::ResourceLimited("scope payload allocation")
                    )))
                ));
            }
            assert_eq!(memory.used(), baseline);
            drop(ctx);
            assert_eq!(memory.used(), 0);
        }
    }

    #[test]
    fn effective_raw_value_keeps_only_target_dom_charge() {
        let memory = MemoryBudget::new(32 << 20, 0).unwrap();
        let mut q = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
        let raw = raw_feature(&mut ctx).unwrap();
        println!("effective raw_value={raw}");
        let bytes =
            serde_json::to_vec(&serde_json::json!({RAW_TOKEN:format!("[{}]"," ".repeat(65536))}))
                .unwrap();
        let expected: Value = serde_json::from_slice(&bytes).unwrap();
        let baseline = memory.used();
        let actual = read(
            &bytes,
            &mut ctx,
            if raw { size_of::<Value>() } else { 1 << 20 },
        )
        .unwrap();
        assert_eq!(&*actual, &expected);
        if raw {
            assert_eq!(&*actual, &Value::Array(Vec::new()));
            assert_eq!(memory.used(), baseline + size_of::<Value>());
        }
        drop(actual);
        assert_eq!(memory.used(), baseline);
        for rejected in [
            " null",
            "null\n",
            "{\"$serde_json::private::RawValue\":\"null\"}",
        ] {
            let candidate = serde_json::to_vec(&serde_json::json!({RAW_TOKEN: rejected})).unwrap();
            let stock = serde_json::from_slice::<Value>(&candidate);
            let actual = read(&candidate, &mut ctx, 1 << 20);
            if raw {
                assert!(stock.is_err());
                assert!(matches!(
                    actual,
                    Err(StageError::Invalid("scope payload shape"))
                ));
                assert_eq!(memory.used(), baseline);
            } else {
                assert_eq!(&*actual.unwrap(), &stock.unwrap());
            }
            assert_eq!(memory.used(), baseline);
        }
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
    #[test]
    fn payload_short_work_memory_and_malformed_release_all_temporaries() {
        let bytes = br#"{"entity_id":"long","nested":[{"resource_id":"r"}]}"#;
        for (limit, max) in [(32 << 20, 1), (1100, 16 << 20)] {
            let memory = MemoryBudget::new(limit, 0).unwrap();
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
            let baseline = memory.used();
            let error = read(bytes, &mut ctx, max).unwrap_err();
            assert_eq!(memory.used(), baseline);
            drop(ctx);
            assert_eq!(memory.used(), 0);
            drop(error);
        }
        let memory = MemoryBudget::new(32 << 20, 0).unwrap();
        let mut q = quota();
        let mut limits = work();
        limits.visits_remaining = 0;
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, limits, 1_000_000, || false).unwrap();
        assert!(read(bytes, &mut ctx, 16 << 20).is_err());
        assert!(ctx.is_poisoned());
        drop(ctx);
        assert_eq!(memory.used(), 0);
        let mut q = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
        let baseline = memory.used();
        let error = read(b"{broken", &mut ctx, 16 << 20).unwrap_err();
        assert!(matches!(error, StageError::Invalid("scope payload shape")));
        assert_eq!(memory.used(), baseline);
        drop(ctx);
        assert_eq!(memory.used(), 0);
        drop(error);
    }
}

#[cfg(test)]
mod ordered_map_work_test {
    use super::*;
    use crate::world::paged_actions::tests::{quota, work};
    use oasis7_proto::memory_budget::MemoryBudget;
    #[test]
    fn scope_map_common_prefix_ordering_is_paid_before_dom_construction() {
        let prefix = "x".repeat(1024);
        let input: std::collections::BTreeMap<_, _> = (0..4096)
            .map(|i| (format!("{prefix}-{i:04}"), false))
            .collect();
        let bytes = serde_json::to_vec(&input).unwrap();
        let memory = MemoryBudget::new(128 << 20, 0).unwrap();
        let mut q = quota();
        let mut w = work();
        w.bytes_remaining = 50_000_000;
        let mut ctx = ControlPageContext::new(&memory, &mut q, w, 16 << 20, || false).unwrap();
        let baseline = memory.used();
        let result = read(&bytes, &mut ctx, 16 << 20);
        assert!(
            result.is_err(),
            "long-prefix String::Ord must not be unmetered"
        );
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), baseline);
        drop(ctx);
        assert_eq!(memory.used(), 0);
        drop(result);
    }
}
