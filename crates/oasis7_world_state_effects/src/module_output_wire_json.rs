//! The pinned serde_json Value semantics, with paid graphs and scratch.
use super::*;
use serde::de::Error as _;

#[path = "module_output_wire_raw_validation.rs"]
mod raw_validation;

impl Wire for serde_json::Value {
    fn read<'de, D: de::Deserializer<'de>, C: FnMut() -> bool>(
        seed: Seed<'_, '_, '_, C, Self>,
        d: D,
    ) -> std::result::Result<Self, D::Error> {
        if seed.state.borrow().rule_json_diagnostics {
            d.deserialize_any(JsonVisitor::<_, true>(seed))
        } else {
            d.deserialize_any(JsonVisitor::<_, false>(seed))
        }
    }
}
struct JsonVisitor<'s, 'a, 'io, C, const RULE: bool>(Seed<'s, 'a, 'io, C, serde_json::Value>);
impl<'de, C: FnMut() -> bool, const RULE: bool> Visitor<'de> for JsonVisitor<'_, '_, '_, C, RULE> {
    type Value = serde_json::Value;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(if RULE {
            "any valid JSON value"
        } else {
            "JSON value"
        })
    }
    fn visit_unit<E: de::Error>(self) -> std::result::Result<Self::Value, E> {
        Ok(serde_json::Value::Null)
    }
    fn visit_bool<E: de::Error>(self, v: bool) -> std::result::Result<Self::Value, E> {
        Ok(v.into())
    }
    fn visit_u64<E: de::Error>(self, v: u64) -> std::result::Result<Self::Value, E> {
        Ok(v.into())
    }
    fn visit_i64<E: de::Error>(self, v: i64) -> std::result::Result<Self::Value, E> {
        Ok(v.into())
    }
    fn visit_i128<E: de::Error>(self, v: i128) -> std::result::Result<Self::Value, E> {
        if RULE {
            return serde_json::Number::deserialize(de::value::I128Deserializer::<E>::new(v))
                .map(serde_json::Value::Number);
        }
        i64::try_from(v)
            .map(serde_json::Value::from)
            .map_err(|_| shape())
    }
    fn visit_u128<E: de::Error>(self, v: u128) -> std::result::Result<Self::Value, E> {
        if RULE {
            serde_json::Number::deserialize(de::value::U128Deserializer::<E>::new(v))
                .map(serde_json::Value::Number)
        } else {
            let mut bytes = [0u8; 57];
            let mut output = std::io::Cursor::new(&mut bytes[..]);
            std::io::Write::write_fmt(&mut output, format_args!("integer `{v}` as u128")).unwrap();
            let length = output.position() as usize;
            Err(E::invalid_type(
                de::Unexpected::Other(std::str::from_utf8(&bytes[..length]).unwrap()),
                &self,
            ))
        }
    }
    fn visit_none<E: de::Error>(self) -> std::result::Result<Self::Value, E> {
        if RULE {
            Ok(serde_json::Value::Null)
        } else {
            Err(E::invalid_type(de::Unexpected::Option, &self))
        }
    }
    fn visit_some<D: de::Deserializer<'de>>(
        self,
        d: D,
    ) -> std::result::Result<Self::Value, D::Error> {
        if RULE {
            self.0.deserialize(d)
        } else {
            Err(D::Error::invalid_type(de::Unexpected::Option, &self))
        }
    }
    fn visit_f64<E: de::Error>(self, v: f64) -> std::result::Result<Self::Value, E> {
        Ok(serde_json::Number::from_f64(v)
            .map_or(serde_json::Value::Null, serde_json::Value::Number))
    }
    fn visit_str<E: de::Error>(self, v: &str) -> std::result::Result<Self::Value, E> {
        owned_text(self.0.state, self.0.depth, v).map(serde_json::Value::String)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> std::result::Result<Self::Value, A::Error> {
        let mut out = Vec::new();
        loop {
            self.0.work(1, 0)?;
            let Some(v) = a.next_element_seed(self.0.child::<serde_json::Value>())? else {
                break;
            };
            self.0.state.borrow_mut().grow(&mut out)?;
            out.push(v);
        }
        Ok(out.into())
    }
    fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> std::result::Result<Self::Value, A::Error> {
        let mut out = serde_json::Map::new();
        let mut nodes = 0;
        let mut first = true;
        loop {
            self.0.work(1, 0)?;
            let key = if first {
                first = false;
                match a.next_key_seed(FirstKeySeed(self.0))? {
                    None => break,
                    Some(FirstKey::Text(key)) => key,
                    Some(FirstKey::Raw) => {
                        return a
                            .next_value_seed(self.0.child::<RawJson>())
                            .map(|raw| raw.0);
                    }
                }
            } else {
                let Some(key) = a.next_key_seed(self.0.child::<String>())? else {
                    break;
                };
                key
            };
            let value = a.next_value_seed(self.0.child::<serde_json::Value>())?;
            let levels = usize::BITS - out.len().max(1).leading_zeros();
            self.0.work(
                u64::from(levels) * 12,
                key.len()
                    .checked_mul(levels as usize * 22)
                    .ok_or_else(shape)?,
            )?;
            let key_bytes = key.len();
            let next_len = out.len().checked_add(1).ok_or_else(shape)?;
            match out.entry(key) {
                serde_json::map::Entry::Vacant(entry) => {
                    let next = oasis7_proto::memory_budget::requested_btree_bytes::<
                        String,
                        serde_json::Value,
                    >(next_len)
                    .ok_or_else(shape)?;
                    self.0.pay(next - nodes)?;
                    nodes = next;
                    entry.insert(value);
                }
                serde_json::map::Entry::Occupied(mut entry) => {
                    let released = json_held_bytes(entry.get(), self.0)?
                        .checked_add(key_bytes)
                        .ok_or_else(shape)?;
                    // entry lookup has already dropped the duplicate incoming
                    // key. The replaced graph must die before its credit does.
                    drop(entry.insert(value));
                    let mut state = self.0.state.borrow_mut();
                    let credit = state.fee.split(released).map_err(|error| {
                        state.retain_failure::<A::Error>(ControlPageError::Invalid(error))
                    })?;
                    drop(credit);
                }
            }
        }
        Ok(out.into())
    }
}
// Reconcile only this decoder's concrete JSON graph allocations after an
// actual duplicate replacement; this is not a generic allocation certificate.
fn json_held_bytes<C: FnMut() -> bool, E: de::Error>(
    value: &serde_json::Value,
    seed: Seed<'_, '_, '_, C, serde_json::Value>,
) -> std::result::Result<usize, E> {
    seed.work(1, 0)?;
    let add = |a: usize, b: usize| a.checked_add(b).ok_or_else(shape::<E>);
    match value {
        serde_json::Value::String(value) => Ok(value.len()),
        serde_json::Value::Array(values) => {
            seed.work(values.len() as u64 + 1, 0)?;
            let mut bytes = values
                .capacity()
                .checked_mul(size_of::<serde_json::Value>())
                .ok_or_else(shape)?;
            for value in values {
                bytes = add(bytes, json_held_bytes(value, seed.child())?)?;
            }
            Ok(bytes)
        }
        serde_json::Value::Object(values) => {
            let height = usize::BITS - values.len().max(1).leading_zeros();
            seed.work(values.len() as u64 * 2 + u64::from(height) * 2 + 1, 0)?;
            let mut bytes = oasis7_proto::memory_budget::requested_btree_bytes::<
                String,
                serde_json::Value,
            >(values.len())
            .ok_or_else(shape)?;
            for (key, value) in values {
                bytes = add(bytes, key.len())?;
                bytes = add(bytes, json_held_bytes(value, seed.child())?)?;
            }
            Ok(bytes)
        }
        _ => Ok(0),
    }
}

const RAW_TOKEN: &str = "$serde_json::private::RawValue";
enum FirstKey {
    Text(String),
    Raw,
}
struct FirstKeySeed<'s, 'a, 'io, C>(Seed<'s, 'a, 'io, C, serde_json::Value>);
impl<'de, C: FnMut() -> bool> DeserializeSeed<'de> for FirstKeySeed<'_, '_, '_, C> {
    type Value = FirstKey;
    fn deserialize<D: de::Deserializer<'de>>(
        self,
        d: D,
    ) -> std::result::Result<FirstKey, D::Error> {
        self.0.state.borrow_mut().work(1, 0, self.0.depth + 1)?;
        d.deserialize_str(self)
    }
}
impl<'de, C: FnMut() -> bool> Visitor<'de> for FirstKeySeed<'_, '_, '_, C> {
    type Value = FirstKey;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(if self.0.state.borrow().rule_json_diagnostics {
            "a string key"
        } else {
            "a JSON string key"
        })
    }
    fn visit_u64<E: de::Error>(self, value: u64) -> std::result::Result<Self::Value, E> {
        if self.0.state.borrow().rule_json_diagnostics {
            Err(E::invalid_type(de::Unexpected::Unsigned(value), &self))
        } else {
            Err(shape())
        }
    }
    fn visit_i64<E: de::Error>(self, value: i64) -> std::result::Result<Self::Value, E> {
        if self.0.state.borrow().rule_json_diagnostics {
            Err(E::invalid_type(de::Unexpected::Signed(value), &self))
        } else {
            Err(shape())
        }
    }
    fn visit_i128<E: de::Error>(self, _: i128) -> std::result::Result<Self::Value, E> {
        Err(shape())
    }
    fn visit_u128<E: de::Error>(self, _: u128) -> std::result::Result<Self::Value, E> {
        Err(shape())
    }
    fn visit_f64<E: de::Error>(self, value: f64) -> std::result::Result<Self::Value, E> {
        if self.0.state.borrow().rule_json_diagnostics {
            Err(E::invalid_type(de::Unexpected::Float(value), &self))
        } else {
            Err(shape())
        }
    }
    fn visit_str<E: de::Error>(self, text: &str) -> std::result::Result<FirstKey, E> {
        self.0.work(1, text.len().min(RAW_TOKEN.len() + 1))?;
        if text == RAW_TOKEN && raw_value_enabled(self.0.state)? {
            if self.0.state.borrow().in_raw_json {
                return Err(shape());
            }
            return Ok(FirstKey::Raw);
        }
        owned_text(self.0.state, self.0.depth + 1, text).map(FirstKey::Text)
    }
}

// Use the pinned Value implementation itself to observe the unified raw_value
// semantics. No private type name or caller-supplied feature flag is trusted.
// The normal branch clones exactly the fixed key, then the value probe fails
// before Map::insert. The raw branch fails before constructing any Box<RawValue>.
#[derive(Debug)]
struct ProbeError;
impl fmt::Display for ProbeError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("wire feature probe")
    }
}
impl std::error::Error for ProbeError {}
impl de::Error for ProbeError {
    fn custom<T: fmt::Display>(_: T) -> Self {
        Self
    }
}
struct FeatureValue<'a>(&'a std::cell::Cell<bool>);
impl<'de> de::Deserializer<'de> for FeatureValue<'_> {
    type Error = ProbeError;
    fn deserialize_any<V: Visitor<'de>>(self, _: V) -> std::result::Result<V::Value, ProbeError> {
        self.0.set(false);
        Err(ProbeError)
    }
    fn deserialize_str<V: Visitor<'de>>(self, _: V) -> std::result::Result<V::Value, ProbeError> {
        self.0.set(true);
        Err(ProbeError)
    }
    fn deserialize_bool<V: Visitor<'de>>(
        self,
        visitor: V,
    ) -> std::result::Result<V::Value, ProbeError> {
        self.deserialize_any(visitor)
    }
    fn deserialize_i8<V: Visitor<'de>>(
        self,
        visitor: V,
    ) -> std::result::Result<V::Value, ProbeError> {
        self.deserialize_any(visitor)
    }
    fn deserialize_i16<V: Visitor<'de>>(
        self,
        visitor: V,
    ) -> std::result::Result<V::Value, ProbeError> {
        self.deserialize_any(visitor)
    }
    fn deserialize_i32<V: Visitor<'de>>(
        self,
        visitor: V,
    ) -> std::result::Result<V::Value, ProbeError> {
        self.deserialize_any(visitor)
    }
    fn deserialize_i64<V: Visitor<'de>>(
        self,
        visitor: V,
    ) -> std::result::Result<V::Value, ProbeError> {
        self.deserialize_any(visitor)
    }
    fn deserialize_i128<V: Visitor<'de>>(
        self,
        visitor: V,
    ) -> std::result::Result<V::Value, ProbeError> {
        self.deserialize_any(visitor)
    }
    fn deserialize_u8<V: Visitor<'de>>(
        self,
        visitor: V,
    ) -> std::result::Result<V::Value, ProbeError> {
        self.deserialize_any(visitor)
    }
    fn deserialize_u16<V: Visitor<'de>>(
        self,
        visitor: V,
    ) -> std::result::Result<V::Value, ProbeError> {
        self.deserialize_any(visitor)
    }
    fn deserialize_u32<V: Visitor<'de>>(
        self,
        visitor: V,
    ) -> std::result::Result<V::Value, ProbeError> {
        self.deserialize_any(visitor)
    }
    fn deserialize_u64<V: Visitor<'de>>(
        self,
        visitor: V,
    ) -> std::result::Result<V::Value, ProbeError> {
        self.deserialize_any(visitor)
    }
    fn deserialize_u128<V: Visitor<'de>>(
        self,
        visitor: V,
    ) -> std::result::Result<V::Value, ProbeError> {
        self.deserialize_any(visitor)
    }
    fn deserialize_f32<V: Visitor<'de>>(
        self,
        visitor: V,
    ) -> std::result::Result<V::Value, ProbeError> {
        self.deserialize_any(visitor)
    }
    fn deserialize_f64<V: Visitor<'de>>(
        self,
        visitor: V,
    ) -> std::result::Result<V::Value, ProbeError> {
        self.deserialize_any(visitor)
    }
    fn deserialize_char<V: Visitor<'de>>(
        self,
        visitor: V,
    ) -> std::result::Result<V::Value, ProbeError> {
        self.deserialize_any(visitor)
    }
    fn deserialize_string<V: Visitor<'de>>(
        self,
        visitor: V,
    ) -> std::result::Result<V::Value, ProbeError> {
        self.deserialize_any(visitor)
    }
    fn deserialize_bytes<V: Visitor<'de>>(
        self,
        visitor: V,
    ) -> std::result::Result<V::Value, ProbeError> {
        self.deserialize_any(visitor)
    }
    fn deserialize_byte_buf<V: Visitor<'de>>(
        self,
        visitor: V,
    ) -> std::result::Result<V::Value, ProbeError> {
        self.deserialize_any(visitor)
    }
    fn deserialize_option<V: Visitor<'de>>(
        self,
        visitor: V,
    ) -> std::result::Result<V::Value, ProbeError> {
        self.deserialize_any(visitor)
    }
    fn deserialize_unit<V: Visitor<'de>>(
        self,
        visitor: V,
    ) -> std::result::Result<V::Value, ProbeError> {
        self.deserialize_any(visitor)
    }
    fn deserialize_seq<V: Visitor<'de>>(
        self,
        visitor: V,
    ) -> std::result::Result<V::Value, ProbeError> {
        self.deserialize_any(visitor)
    }
    fn deserialize_map<V: Visitor<'de>>(
        self,
        visitor: V,
    ) -> std::result::Result<V::Value, ProbeError> {
        self.deserialize_any(visitor)
    }
    fn deserialize_identifier<V: Visitor<'de>>(
        self,
        visitor: V,
    ) -> std::result::Result<V::Value, ProbeError> {
        self.deserialize_any(visitor)
    }
    fn deserialize_ignored_any<V: Visitor<'de>>(
        self,
        visitor: V,
    ) -> std::result::Result<V::Value, ProbeError> {
        self.deserialize_any(visitor)
    }
    fn deserialize_unit_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> std::result::Result<V::Value, ProbeError> {
        self.deserialize_any(visitor)
    }
    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> std::result::Result<V::Value, ProbeError> {
        self.deserialize_any(visitor)
    }
    fn deserialize_tuple<V: Visitor<'de>>(
        self,
        _len: usize,
        visitor: V,
    ) -> std::result::Result<V::Value, ProbeError> {
        self.deserialize_any(visitor)
    }
    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _len: usize,
        visitor: V,
    ) -> std::result::Result<V::Value, ProbeError> {
        self.deserialize_any(visitor)
    }
    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> std::result::Result<V::Value, ProbeError> {
        self.deserialize_any(visitor)
    }
    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> std::result::Result<V::Value, ProbeError> {
        self.deserialize_any(visitor)
    }
}
struct FeatureMap<'a> {
    sent: bool,
    raw: &'a std::cell::Cell<bool>,
}
impl<'de> MapAccess<'de> for FeatureMap<'_> {
    type Error = ProbeError;
    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> std::result::Result<Option<K::Value>, ProbeError> {
        if self.sent {
            return Ok(None);
        }
        self.sent = true;
        seed.deserialize(de::value::BorrowedStrDeserializer::<ProbeError>::new(
            RAW_TOKEN,
        ))
        .map(Some)
    }
    fn next_value_seed<V: DeserializeSeed<'de>>(
        &mut self,
        seed: V,
    ) -> std::result::Result<V::Value, ProbeError> {
        seed.deserialize(FeatureValue(self.raw))
    }
}
fn raw_value_enabled<C: FnMut() -> bool, E: de::Error>(
    state: &RefCell<State<'_, '_, C>>,
) -> std::result::Result<bool, E> {
    if let Some(value) = state.borrow().raw_value_semantics {
        return Ok(value);
    }
    let phase = {
        let mut state = state.borrow_mut();
        state.work::<E>(32, RAW_TOKEN.len(), 0)?;
        match state
            .ctx
            .memory
            .reserve(RAW_TOKEN.len(), MemoryClass::Ordinary)
        {
            Ok(fee) => fee,
            Err(e) => return Err(state.retain_failure(e.into())),
        }
    };
    let raw = std::cell::Cell::new(false);
    let result = <serde_json::Value as serde::Deserialize>::deserialize(
        de::value::MapAccessDeserializer::new(FeatureMap {
            sent: false,
            raw: &raw,
        }),
    );
    if result.is_ok() {
        drop(result);
        return Err(state
            .borrow_mut()
            .retain_failure(ControlPageError::Invalid("ModuleOutput JSON feature probe")));
    }
    drop(result);
    drop(phase);
    let value = raw.get();
    if value {
        qualify_raw_numeric(state)?;
    }
    state.borrow_mut().raw_value_semantics = Some(value);
    Ok(value)
}

// Pinned serde_json's normal f32 path parses f64 then casts this fixed number
// to +Inf; float_roundtrip's single-precision path rejects it before bhcomp.
// Actual on/off Cargo oracles verify the exact pair and a sole 40-byte Error
// allocation. It is covered by the already-live error phase, not an unmetered
// feature probe. Nothing here parses guest input or claims numeric Bigint fees.
fn qualify_raw_numeric<C: FnMut() -> bool, E: de::Error>(
    state: &RefCell<State<'_, '_, C>>,
) -> std::result::Result<(), E> {
    state.borrow_mut().work::<E>(128, ERROR_TEXT_BOUND + 4, 0)?;
    let result = serde_json::from_str::<f32>("1e39");
    let cause = match &result {
        Ok(value) if value.to_bits() == f32::INFINITY.to_bits() => None,
        Err(error)
            if error.classify() == serde_json::error::Category::Syntax
                && error.line() == 1
                && error.column() == 4
                && error.to_string() == "number out of range at line 1 column 4" =>
        {
            Some("unsupported ModuleOutput raw JSON float_roundtrip")
        }
        _ => Some("unsupported ModuleOutput raw JSON numeric contract"),
    };
    // Both the Error and the fixed diagnostic temporary die under the phase.
    drop(result);
    match cause {
        None => Ok(()),
        Some(label) => Err(state
            .borrow_mut()
            .retain_failure(ControlPageError::Invalid(label))),
    }
}

struct RawJson(serde_json::Value);
impl Wire for RawJson {
    fn read<'de, D: de::Deserializer<'de>, C: FnMut() -> bool>(
        seed: Seed<'_, '_, '_, C, Self>,
        d: D,
    ) -> std::result::Result<Self, D::Error> {
        struct V<'s, 'a, 'io, C>(Seed<'s, 'a, 'io, C, RawJson>);
        impl<'de, C: FnMut() -> bool> Visitor<'de> for V<'_, '_, '_, C> {
            type Value = RawJson;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str(if self.0.state.borrow().rule_json_diagnostics {
                    "raw value"
                } else {
                    "raw JSON text"
                })
            }
            fn visit_u64<E: de::Error>(self, value: u64) -> std::result::Result<Self::Value, E> {
                if self.0.state.borrow().rule_json_diagnostics {
                    Err(E::invalid_type(de::Unexpected::Unsigned(value), &self))
                } else {
                    Err(shape())
                }
            }
            fn visit_i64<E: de::Error>(self, value: i64) -> std::result::Result<Self::Value, E> {
                if self.0.state.borrow().rule_json_diagnostics {
                    Err(E::invalid_type(de::Unexpected::Signed(value), &self))
                } else {
                    Err(shape())
                }
            }
            fn visit_i128<E: de::Error>(self, _: i128) -> std::result::Result<Self::Value, E> {
                Err(shape())
            }
            fn visit_u128<E: de::Error>(self, _: u128) -> std::result::Result<Self::Value, E> {
                Err(shape())
            }
            fn visit_f64<E: de::Error>(self, value: f64) -> std::result::Result<Self::Value, E> {
                if self.0.state.borrow().rule_json_diagnostics {
                    Err(E::invalid_type(de::Unexpected::Float(value), &self))
                } else {
                    Err(shape())
                }
            }
            fn visit_str<E: de::Error>(self, text: &str) -> std::result::Result<RawJson, E> {
                parse_raw_json(self.0.state, self.0.depth, text).map(RawJson)
            }
        }
        d.deserialize_str(V(seed))
    }
}

struct JsonRead<'s, 'text, 'a, 'io, C> {
    text: &'text [u8],
    at: usize,
    state: &'s RefCell<State<'a, 'io, C>>,
}
impl<C: FnMut() -> bool> std::io::Read for JsonRead<'_, '_, '_, '_, C> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        let n = out.len().min(self.text.len() - self.at);
        let Some((visits, bytes)) = n
            .checked_mul(4)
            .and_then(|v| v.checked_add(1))
            .zip(n.checked_mul(3))
        else {
            self.state
                .borrow_mut()
                .retain_failure::<ProbeError>(allocation());
            return Err(std::io::ErrorKind::Other.into());
        };
        self.state
            .borrow_mut()
            .work::<ProbeError>(visits as u64, bytes, 0)
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::Other))?;
        out[..n].copy_from_slice(&self.text[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}
fn parse_raw_json<C: FnMut() -> bool, E: de::Error>(
    state: &RefCell<State<'_, '_, C>>,
    depth: usize,
    text: &str,
) -> std::result::Result<serde_json::Value, E> {
    const RAW_WHITESPACE: [char; 4] = [' ', '\n', '\t', '\r'];
    if state.borrow().rule_json_diagnostics {
        // The original RawValue seed validates this before it parses a Value.
        // Keep that error and precedence in Rule mode; the typed wire path
        // still uses its closed shape error for the same text.
        raw_validation::validate_raw_value::<C, E>(state, text, depth)?;
    } else if text.starts_with(RAW_WHITESPACE) || text.ends_with(RAW_WHITESPACE) {
        return Err(shape());
    }
    // Pinned serde_json IoRead owns one reusable Vec<u8> scratch. It appends
    // bytes/at most four UTF8 bytes at a time. Pinned RawVec starts at eight,
    // doubles on growth, and never needs more than next_power_of_two(input).
    // Two complete maximum buffers cover its old+new reallocation peak; this
    // reservation is scratch only, never an encoded-length typed-graph model.
    let capacity = text
        .len()
        .max(8)
        .checked_next_power_of_two()
        .ok_or_else(|| {
            let mut state = state.borrow_mut();
            if state.rule_json_diagnostics {
                state.retain_failure::<E>(allocation())
            } else {
                shape::<E>()
            }
        })?;
    let scratch = capacity
        .checked_mul(2)
        .and_then(|v| v.checked_add(ERROR_PHASE_BYTES))
        .ok_or_else(|| {
            let mut state = state.borrow_mut();
            if state.rule_json_diagnostics {
                state.retain_failure::<E>(allocation())
            } else {
                shape::<E>()
            }
        })?;
    let phase = {
        let mut state = state.borrow_mut();
        state.work::<E>(64, 3 * ERROR_TEXT_BOUND, depth)?;
        match state.ctx.memory.reserve(scratch, MemoryClass::Ordinary) {
            Ok(fee) => fee,
            Err(error) => return Err(state.retain_failure(error.into())),
        }
    };
    state.borrow_mut().in_raw_json = true;
    // The caller's visit_str borrow stays valid throughout this nested parse:
    // its provider raw buffer/outer SliceReadFixed scratch retains its own fee.
    let result = {
        let input = JsonRead {
            text: text.as_bytes(),
            at: 0,
            state,
        };
        let mut parser = serde_json::Deserializer::from_reader(input);
        let result = Seed::<C, serde_json::Value> {
            state,
            depth,
            marker: PhantomData,
        }
        .deserialize(&mut parser);
        match result {
            Ok(value) => parser.end().map(|_| value),
            Err(error) => Err(error),
        }
    };
    state.borrow_mut().in_raw_json = false;
    let result = match result {
        Ok(value) => Ok(value),
        Err(error) => {
            if state.borrow().rule_json_diagnostics {
                Err(E::custom(error))
            } else {
                Err(shape())
            }
        }
    };
    drop(phase);
    result
}
