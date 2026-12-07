//! Metering-only visitor for serde_json's private RawValue Value branch.
//!
//! This visitor never builds the hidden Value graph and never decides a filter
//! result. It uses the pinned serde_json parser only to discover the tree,
//! depth, and allocation shape that the original Value visitor will build.
//! Syntax errors are discarded here; `SubscriptionFilters::deserialize` stays
//! the sole grammar and error oracle.

use super::generated::{ProfileError, VecMode, VecProfile, vec_profile};
use serde::Deserialize;
use serde::de::{self, DeserializeSeed, Error as _, MapAccess, SeqAccess, Visitor};
use serde_json::Value as JsonValue;
use std::cell::{Cell, RefCell};
use std::fmt;
use std::mem::size_of;

pub(super) const RAW_VALUE_TOKEN: &str = "$serde_json::private::RawValue";
const NUMBER_TOKEN: &str = "$serde_json::private::Number";
const ERROR_TEXT_BOUND: usize = 128;
const ERROR_PHASE_BYTES: usize =
    3 * ERROR_TEXT_BOUND + 2 * (size_of::<Box<str>>() + 3 * size_of::<usize>());

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct RawValueFeatures {
    pub(super) raw_value: bool,
    pub(super) arbitrary_precision: bool,
    pub(super) float_roundtrip: bool,
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct RawValueMetrics {
    /// Hidden parsed Value allocations, including RawValue's owned text copies.
    pub(super) parse_heap: usize,
    /// Value::clone allocations retained by prepared Eq/Ne operands.
    pub(super) clone_heap: usize,
    /// Maximum sum of live serde_json parser scratch across nested raw parses.
    pub(super) raw_scratch_peak: usize,
    /// Work to repeat the hidden parse and then clone its Value tree.
    pub(super) future_work_visits: u64,
    pub(super) future_work_bytes: u64,
}

impl RawValueMetrics {
    pub(super) fn append<E>(&mut self, other: Self) -> Result<(), ProfileError<E>> {
        self.parse_heap = add(self.parse_heap, other.parse_heap)?;
        self.clone_heap = add(self.clone_heap, other.clone_heap)?;
        self.raw_scratch_peak = self.raw_scratch_peak.max(other.raw_scratch_peak);
        self.future_work_visits = self
            .future_work_visits
            .checked_add(other.future_work_visits)
            .ok_or(ProfileError::Overflow)?;
        self.future_work_bytes = self
            .future_work_bytes
            .checked_add(other.future_work_bytes)
            .ok_or(ProfileError::Overflow)?;
        Ok(())
    }
}

fn add<E>(a: usize, b: usize) -> Result<usize, ProfileError<E>> {
    a.checked_add(b).ok_or(ProfileError::Overflow)
}
fn mul<E>(a: usize, b: usize) -> Result<usize, ProfileError<E>> {
    a.checked_mul(b).ok_or(ProfileError::Overflow)
}
fn as_u64<E>(n: usize) -> Result<u64, ProfileError<E>> {
    u64::try_from(n).map_err(|_| ProfileError::Overflow)
}

/// The pinned from_str Deserializer reuses one Vec<u8> scratch for escaped
/// strings. Let K be the longest escaped string's raw interior length. At each
/// RawVec growth, old capacity is below the required length (at most K), and
/// Rust 1.96 chooses max(2 * old_capacity, required, 8). The old and new
/// buffers can overlap, so max(8, 3 * K) covers the peak; when K < 8 the first
/// allocation is 8 bytes and no second growth can occur. This includes
/// SliceRead's bulk-prefix extend followed by escape pushes. ERROR_PHASE_BYTES
/// covers the overlapping JSON error phase.
fn parser_scratch_bytes<E>(
    scratch_source: ScratchSource,
    arbitrary_precision: bool,
) -> Result<usize, ProfileError<E>> {
    let scratch = if scratch_source.escaped_string_bytes == 0 {
        0
    } else {
        mul::<E>(scratch_source.escaped_string_bytes, 3)?.max(8)
    };
    let numeric = if arbitrary_precision && scratch_source.number_token_bytes != 0 {
        // serde_json 1.0.157 starts parse_any_number with capacity 16 and pushes
        // one ASCII byte at a time. For n > 16, the last growth has old capacity
        // equal to the largest power of two strictly below n, and new capacity
        // is twice that. Include both live buffers; n <= 16 only retains the
        // initial allocation.
        let len = scratch_source.number_token_bytes;
        if len <= 16 {
            16
        } else {
            let next = len
                .checked_next_power_of_two()
                .ok_or(ProfileError::Overflow)?;
            let old = (next / 2).max(16);
            old.checked_add(old.checked_mul(2).ok_or(ProfileError::Overflow)?)
                .ok_or(ProfileError::Overflow)?
        }
    } else {
        0
    };
    add(add(scratch, numeric)?, ERROR_PHASE_BYTES)
}

#[derive(Default)]
struct ScratchSource {
    escaped_string_bytes: usize,
    number_token_bytes: usize,
}

/// Scan only string boundaries and escapes to bound SliceRead's reusable
/// decoded-string scratch. This is not a JSON validator; the pinned parser
/// remains the only syntax and error oracle.
fn profile_scratch_source<E, F>(
    text: &str,
    depth: usize,
    charge: &mut F,
) -> Result<ScratchSource, ProfileError<E>>
where
    F: FnMut(u64, u64, usize) -> Result<(), E>,
{
    let len = u64::try_from(text.len()).map_err(|_| ProfileError::Overflow)?;
    charge(len, len, depth).map_err(ProfileError::Control)?;
    let mut in_string = false;
    let mut escaped = false;
    let mut has_escape = false;
    let mut string_bytes = 0usize;
    let mut maximum = 0usize;
    let mut number_run = 0usize;
    let mut maximum_number = 0usize;
    for byte in text.bytes() {
        if !in_string {
            if byte == b'"' {
                in_string = true;
                escaped = false;
                has_escape = false;
                string_bytes = 0;
                if number_run != 0 {
                    maximum_number = maximum_number.max(number_run);
                    number_run = 0;
                }
            } else if matches!(byte, b'0'..=b'9' | b'+' | b'-' | b'.' | b'e' | b'E') {
                number_run = add(number_run, 1)?;
            } else if number_run != 0 {
                maximum_number = maximum_number.max(number_run);
                number_run = 0;
            }
            continue;
        }
        if escaped {
            string_bytes = add(string_bytes, 1)?;
            escaped = false;
        } else {
            match byte {
                b'\\' => {
                    has_escape = true;
                    string_bytes = add(string_bytes, 1)?;
                    escaped = true;
                }
                b'"' => {
                    if has_escape {
                        maximum = maximum.max(string_bytes);
                    }
                    in_string = false;
                }
                _ => string_bytes = add(string_bytes, 1)?,
            }
        }
    }
    if in_string && has_escape {
        maximum = maximum.max(string_bytes);
    }
    maximum_number = maximum_number.max(number_run);
    Ok(ScratchSource {
        escaped_string_bytes: maximum,
        number_token_bytes: maximum_number,
    })
}

pub(super) fn probe_features<E, F, S, G>(
    charge: &mut F,
    reserve_scratch: &mut S,
) -> Result<RawValueFeatures, ProfileError<E>>
where
    F: FnMut(u64, u64, usize) -> Result<(), E>,
    S: FnMut(usize) -> Result<G, E>,
{
    let raw_value = probe_private_token::<E, F, S, G>(RAW_VALUE_TOKEN, charge, reserve_scratch)?;
    if !raw_value {
        return Ok(RawValueFeatures {
            raw_value,
            ..RawValueFeatures::default()
        });
    }
    let arbitrary_precision =
        probe_private_token::<E, F, S, G>(NUMBER_TOKEN, charge, reserve_scratch)?;
    let float_roundtrip = probe_float_roundtrip::<E, F, S, G>(charge, reserve_scratch)?;
    Ok(RawValueFeatures {
        raw_value,
        arbitrary_precision,
        float_roundtrip,
    })
}

#[derive(Debug)]
struct FeatureProbeError;
impl fmt::Display for FeatureProbeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("serde_json feature probe")
    }
}
impl std::error::Error for FeatureProbeError {}
impl de::Error for FeatureProbeError {
    fn custom<T: fmt::Display>(_: T) -> Self {
        Self
    }
}

fn probe_private_token<E, F, S, G>(
    token: &'static str,
    charge: &mut F,
    reserve_scratch: &mut S,
) -> Result<bool, ProfileError<E>>
where
    F: FnMut(u64, u64, usize) -> Result<(), E>,
    S: FnMut(usize) -> Result<G, E>,
{
    charge(32, as_u64::<E>(token.len())?, 0).map_err(ProfileError::Control)?;
    // In the feature-off branch KeyClassifier clones exactly this key before
    // the deliberately failing value deserializer. Feature-on stops before it.
    let _guard = reserve_scratch(token.len()).map_err(ProfileError::Control)?;
    let activated = Cell::new(None);
    let result = JsonValue::deserialize(de::value::MapAccessDeserializer::new(FeatureMap {
        token,
        sent: false,
        activated: &activated,
    }));
    drop(result);
    match activated.get() {
        Some(value) => Ok(value),
        None => Err(ProfileError::RawFeatureProbe),
    }
}

struct FeatureMap<'a> {
    token: &'static str,
    sent: bool,
    activated: &'a Cell<Option<bool>>,
}
impl<'de> MapAccess<'de> for FeatureMap<'_> {
    type Error = FeatureProbeError;

    fn next_key_seed<K>(&mut self, seed: K) -> Result<Option<K::Value>, Self::Error>
    where
        K: DeserializeSeed<'de>,
    {
        if self.sent {
            return Ok(None);
        }
        self.sent = true;
        seed.deserialize(de::value::BorrowedStrDeserializer::<FeatureProbeError>::new(self.token))
            .map(Some)
    }

    fn next_value_seed<V>(&mut self, seed: V) -> Result<V::Value, Self::Error>
    where
        V: DeserializeSeed<'de>,
    {
        seed.deserialize(FeatureValue(self.activated))
    }
}

struct FeatureValue<'a>(&'a Cell<Option<bool>>);
impl<'de> de::Deserializer<'de> for FeatureValue<'_> {
    type Error = FeatureProbeError;

    fn deserialize_any<V>(self, _: V) -> Result<V::Value, Self::Error>
    where
        V: Visitor<'de>,
    {
        self.0.set(Some(false));
        Err(FeatureProbeError)
    }

    fn deserialize_str<V>(self, _: V) -> Result<V::Value, Self::Error>
    where
        V: Visitor<'de>,
    {
        self.0.set(Some(true));
        Err(FeatureProbeError)
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char string bytes
        byte_buf option unit unit_struct newtype_struct seq tuple tuple_struct map
        struct enum identifier ignored_any
    }
}

fn probe_float_roundtrip<E, F, S, G>(
    charge: &mut F,
    reserve_scratch: &mut S,
) -> Result<bool, ProfileError<E>>
where
    F: FnMut(u64, u64, usize) -> Result<(), E>,
    S: FnMut(usize) -> Result<G, E>,
{
    charge(128, 132, 0).map_err(ProfileError::Control)?;
    let _guard = reserve_scratch(ERROR_PHASE_BYTES).map_err(ProfileError::Control)?;
    let result = serde_json::from_str::<f32>("1e39");
    let enabled = match &result {
        Ok(value) if value.to_bits() == f32::INFINITY.to_bits() => false,
        Err(error)
            if error.classify() == serde_json::error::Category::Syntax
                && error.line() == 1
                && error.column() == 4
                && error.to_string() == "number out of range at line 1 column 4" =>
        {
            true
        }
        _ => {
            drop(result);
            return Err(ProfileError::RawFeatureProbe);
        }
    };
    drop(result);
    Ok(enabled)
}

#[derive(Default)]
struct Shape {
    parse_heap: usize,
    clone_heap: usize,
    value_nodes: usize,
    clone_extra_visits: usize,
    future_work_visits: u64,
    future_work_bytes: u64,
}

struct State<'a, E, F, S, G> {
    map_bytes: fn(usize) -> Option<usize>,
    features: RawValueFeatures,
    charge: RefCell<&'a mut F>,
    reserve_scratch: RefCell<&'a mut S>,
    control: RefCell<Option<E>>,
    overflow: Cell<bool>,
    map_layout: Cell<bool>,
    shape: RefCell<Shape>,
    scratch_live: Cell<usize>,
    scratch_peak: Cell<usize>,
    marker: std::marker::PhantomData<G>,
}

impl<E, F, S, G> State<'_, E, F, S, G>
where
    F: FnMut(u64, u64, usize) -> Result<(), E>,
    S: FnMut(usize) -> Result<G, E>,
{
    fn charge(&self, visits: u64, bytes: u64, depth: usize) -> Result<(), serde_json::Error> {
        let result = (self.charge.borrow_mut())(visits, bytes, depth);
        if let Err(error) = result {
            let mut first = self.control.borrow_mut();
            if first.is_none() {
                *first = Some(error);
            }
            return Err(de::Error::custom("raw profile control"));
        }
        Ok(())
    }

    fn add_shape<T>(
        &self,
        update: impl FnOnce(&mut Shape) -> Option<()>,
    ) -> Result<(), serde_json::Error> {
        let _ = std::marker::PhantomData::<T>;
        if update(&mut self.shape.borrow_mut()).is_none() {
            self.overflow.set(true);
            return Err(de::Error::custom("raw profile arithmetic"));
        }
        Ok(())
    }

    fn reserve_parser_scratch(&self, scratch: usize) -> Result<G, ProfileError<E>> {
        let guard = (self.reserve_scratch.borrow_mut())(scratch).map_err(ProfileError::Control)?;
        let live = self
            .scratch_live
            .get()
            .checked_add(scratch)
            .ok_or(ProfileError::Overflow)?;
        self.scratch_live.set(live);
        self.scratch_peak.set(self.scratch_peak.get().max(live));
        Ok(guard)
    }

    fn release_scratch(&self, bytes: usize) {
        match self.scratch_live.get().checked_sub(bytes) {
            Some(live) => self.scratch_live.set(live),
            None => self.overflow.set(true),
        }
    }
}

struct ValueSeed<'s, 'a, E, F, S, G> {
    state: &'s State<'a, E, F, S, G>,
    depth: usize,
}
impl<'de, E, F, S, G> DeserializeSeed<'de> for ValueSeed<'_, '_, E, F, S, G>
where
    F: FnMut(u64, u64, usize) -> Result<(), E>,
    S: FnMut(usize) -> Result<G, E>,
{
    type Value = ();
    fn deserialize<D>(self, deserializer: D) -> Result<(), D::Error>
    where
        D: de::Deserializer<'de>,
    {
        self.state
            .charge(1, 0, self.depth)
            .map_err(|_| de::Error::custom("raw profile control"))?;
        deserializer.deserialize_any(ValueVisitor {
            state: self.state,
            depth: self.depth,
        })
    }
}

struct ValueVisitor<'s, 'a, E, F, S, G> {
    state: &'s State<'a, E, F, S, G>,
    depth: usize,
}
impl<'de, E, F, S, G> Visitor<'de> for ValueVisitor<'_, '_, E, F, S, G>
where
    F: FnMut(u64, u64, usize) -> Result<(), E>,
    S: FnMut(usize) -> Result<G, E>,
{
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("JSON value")
    }
    fn visit_unit<A: de::Error>(self) -> Result<(), A> {
        self.add_scalar::<A>()
    }
    fn visit_bool<A: de::Error>(self, _: bool) -> Result<(), A> {
        self.add_scalar::<A>()
    }
    fn visit_i64<A: de::Error>(self, _: i64) -> Result<(), A> {
        self.add_scalar::<A>()
    }
    fn visit_u64<A: de::Error>(self, _: u64) -> Result<(), A> {
        self.add_scalar::<A>()
    }
    fn visit_i128<A: de::Error>(self, _: i128) -> Result<(), A> {
        self.add_scalar::<A>()
    }
    fn visit_u128<A: de::Error>(self, _: u128) -> Result<(), A> {
        self.add_scalar::<A>()
    }
    fn visit_f64<A: de::Error>(self, _: f64) -> Result<(), A> {
        self.add_scalar::<A>()
    }
    fn visit_str<A: de::Error>(self, text: &str) -> Result<(), A> {
        self.state
            .charge(1, text.len() as u64, self.depth)
            .map_err(|_| A::custom("raw profile control"))?;
        self.state
            .add_shape::<E>(|shape| {
                shape.value_nodes = shape.value_nodes.checked_add(1)?;
                shape.parse_heap = shape.parse_heap.checked_add(text.len())?;
                shape.clone_heap = shape.clone_heap.checked_add(text.len())?;
                shape.future_work_visits = shape.future_work_visits.checked_add(1)?;
                shape.future_work_bytes = shape.future_work_bytes.checked_add(text.len() as u64)?;
                Some(())
            })
            .map_err(|_| A::custom("raw profile arithmetic"))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut access: A) -> Result<(), A::Error> {
        let mut len = 0usize;
        let mut previous = VecProfile {
            peak_bytes: 0,
            work_visits: 0,
            work_bytes: 0,
        };
        let mut peak_so_far = 0usize;
        let element_size = size_of::<JsonValue>();
        loop {
            let Some(()) = access.next_element_seed(ValueSeed {
                state: self.state,
                depth: self
                    .depth
                    .checked_add(1)
                    .ok_or_else(|| A::Error::custom("raw profile arithmetic"))?,
            })?
            else {
                break;
            };
            len = len
                .checked_add(1)
                .ok_or_else(|| A::Error::custom("raw profile arithmetic"))?;
            let profile = vec_profile::<JsonValue, E>(len, VecMode::ResultCollect)
                .map_err(|_| A::Error::custom("raw profile arithmetic"))?;
            let added = profile.peak_bytes.saturating_sub(peak_so_far);
            peak_so_far = peak_so_far.max(profile.peak_bytes);
            let added_visits = profile
                .work_visits
                .checked_sub(previous.work_visits)
                .ok_or_else(|| A::Error::custom("raw profile nonmonotone vector"))?;
            let added_work_bytes = profile
                .work_bytes
                .checked_sub(previous.work_bytes)
                .ok_or_else(|| A::Error::custom("raw profile nonmonotone vector"))?;
            previous = profile;
            self.state
                .add_shape::<E>(|shape| {
                    shape.parse_heap = shape.parse_heap.checked_add(added)?;
                    shape.clone_heap = shape.clone_heap.checked_add(element_size)?;
                    shape.future_work_visits =
                        shape.future_work_visits.checked_add(added_visits)?;
                    shape.future_work_bytes =
                        shape.future_work_bytes.checked_add(added_work_bytes)?;
                    Some(())
                })
                .map_err(|_| A::Error::custom("raw profile arithmetic"))?;
        }
        self.state
            .add_shape::<E>(|shape| {
                shape.value_nodes = shape.value_nodes.checked_add(1)?;
                shape.clone_extra_visits = shape.clone_extra_visits.checked_add(len)?;
                shape.future_work_visits = shape.future_work_visits.checked_add(1)?;
                Some(())
            })
            .map_err(|_| A::Error::custom("raw profile arithmetic"))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<(), A::Error> {
        let Some(first) = access.next_key_seed(KeySeed {
            state: self.state,
            depth: self.depth,
        })?
        else {
            return self
                .state
                .add_shape::<E>(|shape| {
                    shape.value_nodes = shape.value_nodes.checked_add(1)?;
                    shape.future_work_visits = shape.future_work_visits.checked_add(1)?;
                    Some(())
                })
                .map_err(|_| A::Error::custom("raw profile arithmetic"));
        };
        if first.raw && self.state.features.raw_value {
            let raw = access.next_value_seed(RawTextSeed {
                state: self.state,
                depth: self.depth,
            })?;
            return if raw.valid {
                Ok(())
            } else {
                Err(A::Error::custom("raw profile nested JSON"))
            };
        }
        if first.number && self.state.features.arbitrary_precision {
            let number = access.next_value_seed(NumberTextSeed {
                state: self.state,
                depth: self.depth,
            })?;
            return self.add_number::<A::Error>(number.len);
        }
        let mut entries = 0usize;
        let mut previous_map_bytes = 0usize;
        access.next_value_seed(ValueSeed {
            state: self.state,
            depth: self
                .depth
                .checked_add(1)
                .ok_or_else(|| A::Error::custom("raw profile arithmetic"))?,
        })?;
        entries = entries
            .checked_add(1)
            .ok_or_else(|| A::Error::custom("raw profile arithmetic"))?;
        self.add_map::<A::Error>(entries, first.len, &mut previous_map_bytes)?;
        loop {
            let Some((key, ())) = access.next_entry_seed(
                KeySeed {
                    state: self.state,
                    depth: self.depth,
                },
                ValueSeed {
                    state: self.state,
                    depth: self
                        .depth
                        .checked_add(1)
                        .ok_or_else(|| A::Error::custom("raw profile arithmetic"))?,
                },
            )?
            else {
                break;
            };
            entries = entries
                .checked_add(1)
                .ok_or_else(|| A::Error::custom("raw profile arithmetic"))?;
            self.add_map::<A::Error>(entries, key.len, &mut previous_map_bytes)?;
        }
        self.state
            .add_shape::<E>(|shape| {
                shape.value_nodes = shape.value_nodes.checked_add(1)?;
                shape.clone_extra_visits = shape.clone_extra_visits.checked_add(entries)?;
                shape.future_work_visits = shape.future_work_visits.checked_add(1)?;
                Some(())
            })
            .map_err(|_| A::Error::custom("raw profile arithmetic"))
    }
}

impl<E, F, S, G> ValueVisitor<'_, '_, E, F, S, G>
where
    F: FnMut(u64, u64, usize) -> Result<(), E>,
    S: FnMut(usize) -> Result<G, E>,
{
    fn add_scalar<A: de::Error>(self) -> Result<(), A> {
        self.state
            .add_shape::<E>(|shape| {
                shape.value_nodes = shape.value_nodes.checked_add(1)?;
                shape.future_work_visits = shape.future_work_visits.checked_add(1)?;
                Some(())
            })
            .map_err(|_| A::custom("raw profile arithmetic"))
    }

    fn add_map<A: de::Error>(
        &self,
        entries: usize,
        key_len: usize,
        previous_map_bytes: &mut usize,
    ) -> Result<(), A> {
        let Some(map_total) = (self.state.map_bytes)(entries) else {
            self.state.map_layout.set(true);
            return Err(A::custom("raw profile map layout"));
        };
        let Some(map_heap) = map_total.checked_sub(*previous_map_bytes) else {
            self.state.overflow.set(true);
            return Err(A::custom("raw profile map layout"));
        };
        *previous_map_bytes = map_total;
        self.state
            .charge(
                1,
                key_len as u64,
                self.depth
                    .checked_add(1)
                    .ok_or_else(|| A::custom("raw profile arithmetic"))?,
            )
            .map_err(|_| A::custom("raw profile control"))?;
        self.state
            .add_shape::<E>(|shape| {
                shape.parse_heap = shape
                    .parse_heap
                    .checked_add(map_heap)?
                    .checked_add(key_len)?;
                shape.clone_heap = shape
                    .clone_heap
                    .checked_add(map_heap)?
                    .checked_add(key_len)?;
                shape.future_work_visits = shape.future_work_visits.checked_add(1)?;
                shape.future_work_bytes = shape
                    .future_work_bytes
                    .checked_add(u64::try_from(map_heap).ok()?)?
                    .checked_add(u64::try_from(key_len).ok()?)?;
                Some(())
            })
            .map_err(|_| A::custom("raw profile arithmetic"))
    }

    fn add_number<A: de::Error>(self, len: usize) -> Result<(), A> {
        self.state
            .charge(1, len as u64, self.depth)
            .map_err(|_| A::custom("raw profile control"))?;
        self.state
            .add_shape::<E>(|shape| {
                shape.value_nodes = shape.value_nodes.checked_add(1)?;
                shape.parse_heap = shape.parse_heap.checked_add(len)?;
                shape.clone_heap = shape.clone_heap.checked_add(len)?;
                shape.future_work_visits = shape.future_work_visits.checked_add(1)?;
                shape.future_work_bytes = shape.future_work_bytes.checked_add(len as u64)?;
                Some(())
            })
            .map_err(|_| A::custom("raw profile arithmetic"))
    }
}

#[derive(Clone, Copy)]
struct KeyInfo {
    len: usize,
    raw: bool,
    number: bool,
}
struct KeySeed<'s, 'a, E, F, S, G> {
    state: &'s State<'a, E, F, S, G>,
    depth: usize,
}
impl<'de, E, F, S, G> DeserializeSeed<'de> for KeySeed<'_, '_, E, F, S, G>
where
    F: FnMut(u64, u64, usize) -> Result<(), E>,
    S: FnMut(usize) -> Result<G, E>,
{
    type Value = KeyInfo;
    fn deserialize<D>(self, deserializer: D) -> Result<KeyInfo, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        self.state
            .charge(
                1,
                0,
                self.depth
                    .checked_add(1)
                    .ok_or_else(|| D::Error::custom("raw profile arithmetic"))?,
            )
            .map_err(|_| D::Error::custom("raw profile control"))?;
        deserializer.deserialize_str(KeyVisitor)
    }
}
struct KeyVisitor;
impl<'de> Visitor<'de> for KeyVisitor {
    type Value = KeyInfo;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("string map key")
    }
    fn visit_str<E: de::Error>(self, text: &str) -> Result<KeyInfo, E> {
        Ok(KeyInfo {
            len: text.len(),
            raw: text == RAW_VALUE_TOKEN,
            number: text == NUMBER_TOKEN,
        })
    }
}

struct RawText {
    valid: bool,
}
struct RawTextSeed<'s, 'a, E, F, S, G> {
    state: &'s State<'a, E, F, S, G>,
    depth: usize,
}
impl<'de, E, F, S, G> DeserializeSeed<'de> for RawTextSeed<'_, '_, E, F, S, G>
where
    F: FnMut(u64, u64, usize) -> Result<(), E>,
    S: FnMut(usize) -> Result<G, E>,
{
    type Value = RawText;
    fn deserialize<D>(self, deserializer: D) -> Result<RawText, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        self.state
            .charge(
                1,
                0,
                self.depth
                    .checked_add(1)
                    .ok_or_else(|| D::Error::custom("raw profile arithmetic"))?,
            )
            .map_err(|_| D::Error::custom("raw profile control"))?;
        deserializer.deserialize_str(RawTextVisitor {
            state: self.state,
            depth: self.depth,
        })
    }
}
struct RawTextVisitor<'s, 'a, E, F, S, G> {
    state: &'s State<'a, E, F, S, G>,
    depth: usize,
}
impl<'de, E, F, S, G> Visitor<'de> for RawTextVisitor<'_, '_, E, F, S, G>
where
    F: FnMut(u64, u64, usize) -> Result<(), E>,
    S: FnMut(usize) -> Result<G, E>,
{
    type Value = RawText;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RawValue JSON text")
    }
    fn visit_str<A: de::Error>(self, text: &str) -> Result<RawText, A> {
        let valid = match parse_document(self.state, text, self.depth) {
            Ok(valid) => valid,
            Err(ProfileError::Control(error)) => {
                let mut first = self.state.control.borrow_mut();
                if first.is_none() {
                    *first = Some(error);
                }
                return Err(A::custom("raw profile nested control"));
            }
            Err(ProfileError::Overflow) => {
                self.state.overflow.set(true);
                return Err(A::custom("raw profile nested arithmetic"));
            }
            Err(ProfileError::MapLayout) => {
                self.state.map_layout.set(true);
                return Err(A::custom("raw profile nested map layout"));
            }
            Err(ProfileError::RawFeatureProbe | ProfileError::RawNumericUnsupported) => {
                self.state.overflow.set(true);
                return Err(A::custom("raw profile nested feature contract"));
            }
        };
        self.state
            .add_shape::<E>(|shape| {
                shape.parse_heap = shape.parse_heap.checked_add(text.len())?;
                shape.future_work_visits = shape.future_work_visits.checked_add(1)?;
                shape.future_work_bytes = shape.future_work_bytes.checked_add(text.len() as u64)?;
                Some(())
            })
            .map_err(|_| A::custom("raw profile arithmetic"))?;
        Ok(RawText { valid })
    }
}

struct NumberText {
    len: usize,
}
struct NumberTextSeed<'s, 'a, E, F, S, G> {
    state: &'s State<'a, E, F, S, G>,
    depth: usize,
}
impl<'de, E, F, S, G> DeserializeSeed<'de> for NumberTextSeed<'_, '_, E, F, S, G>
where
    F: FnMut(u64, u64, usize) -> Result<(), E>,
    S: FnMut(usize) -> Result<G, E>,
{
    type Value = NumberText;
    fn deserialize<D>(self, deserializer: D) -> Result<NumberText, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        deserializer.deserialize_str(NumberTextVisitor {
            state: self.state,
            depth: self.depth,
        })
    }
}
struct NumberTextVisitor<'s, 'a, E, F, S, G> {
    state: &'s State<'a, E, F, S, G>,
    depth: usize,
}
impl<E, F, S, G> Visitor<'_> for NumberTextVisitor<'_, '_, E, F, S, G>
where
    F: FnMut(u64, u64, usize) -> Result<(), E>,
    S: FnMut(usize) -> Result<G, E>,
{
    type Value = NumberText;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("arbitrary-precision number text")
    }
    fn visit_str<A: de::Error>(self, text: &str) -> Result<NumberText, A> {
        self.state
            .charge(1, text.len() as u64, self.depth)
            .map_err(|_| A::custom("raw profile control"))?;
        Ok(NumberText { len: text.len() })
    }
}

pub(super) fn profile_raw_text<E, F, S, G>(
    text: &str,
    depth: usize,
    map_bytes: fn(usize) -> Option<usize>,
    features: RawValueFeatures,
    mut charge: F,
    mut reserve_scratch: S,
) -> Result<(bool, RawValueMetrics), ProfileError<E>>
where
    F: FnMut(u64, u64, usize) -> Result<(), E>,
    S: FnMut(usize) -> Result<G, E>,
{
    let state = State {
        map_bytes,
        features,
        charge: RefCell::new(&mut charge),
        reserve_scratch: RefCell::new(&mut reserve_scratch),
        control: RefCell::new(None),
        overflow: Cell::new(false),
        map_layout: Cell::new(false),
        shape: RefCell::new(Shape::default()),
        scratch_live: Cell::new(0),
        scratch_peak: Cell::new(0),
        marker: std::marker::PhantomData,
    };
    let parsed = parse_document(&state, text, depth)?;
    if let Some(error) = state.control.into_inner() {
        return Err(ProfileError::Control(error));
    }
    if state.overflow.get() {
        return Err(ProfileError::Overflow);
    }
    if state.map_layout.get() {
        return Err(ProfileError::MapLayout);
    }
    let mut shape = state.shape.into_inner();
    if parsed {
        shape.future_work_visits = shape
            .future_work_visits
            .checked_add(as_u64::<E>(
                shape
                    .value_nodes
                    .checked_add(shape.clone_extra_visits)
                    .ok_or(ProfileError::Overflow)?,
            )?)
            .ok_or(ProfileError::Overflow)?;
        shape.future_work_bytes = shape
            .future_work_bytes
            .checked_add(as_u64::<E>(shape.clone_heap)?)
            .ok_or(ProfileError::Overflow)?;
    }
    let metrics = RawValueMetrics {
        parse_heap: shape.parse_heap,
        clone_heap: shape.clone_heap,
        raw_scratch_peak: state.scratch_peak.get(),
        future_work_visits: shape.future_work_visits,
        future_work_bytes: shape.future_work_bytes,
    };
    Ok((parsed, metrics))
}

fn parse_document<E, F, S, G>(
    state: &State<'_, E, F, S, G>,
    text: &str,
    depth: usize,
) -> Result<bool, ProfileError<E>>
where
    F: FnMut(u64, u64, usize) -> Result<(), E>,
    S: FnMut(usize) -> Result<G, E>,
{
    let text_len = as_u64::<E>(text.len())?;
    let read_visits = text_len
        .checked_mul(4)
        .and_then(|value| value.checked_add(1))
        .ok_or(ProfileError::Overflow)?;
    let read_bytes = text_len.checked_mul(3).ok_or(ProfileError::Overflow)?;
    let scratch_source = {
        let mut charge = state.charge.borrow_mut();
        profile_scratch_source::<E, _>(text, depth, &mut **charge)?
    };
    // 1.0.157 validates BoxedFromString's RawValue before parsing its Value.
    // ignore_raw_value uses an independent Vec<u8> frame stack with no depth
    // limit. At most text.len() frames are pushed; max(8, 3L) covers old/new
    // RawVec buffers, including inputs rejected later at Value depth 128.
    // Keep this conservative sum inside the nested parser lifetime guard.
    let validation_scratch = mul::<E>(text.len(), 3)?.max(8);
    let scratch_bytes = add(
        parser_scratch_bytes::<E>(scratch_source, state.features.arbitrary_precision)?,
        validation_scratch,
    )?;
    // Separate future work for validation, including its escaped ASCII-token
    // probe. Each object probes once and each probe consumes a disjoint key
    // prefix; 16L + 1 covers the scan, probe and frame-stack writes. This is
    // future original-parser work, not payment for this profiling traversal.
    let validation_visits = text_len
        .checked_mul(16)
        .and_then(|value| value.checked_add(1))
        .ok_or(ProfileError::Overflow)?;
    let validation_bytes = text_len.checked_mul(16).ok_or(ProfileError::Overflow)?;
    let guard = state.reserve_parser_scratch(scratch_bytes)?;
    if let Err(error) = (state.charge.borrow_mut())(read_visits, read_bytes, depth) {
        state.release_scratch(scratch_bytes);
        drop(guard);
        return Err(ProfileError::Control(error));
    }
    let mut parser = serde_json::Deserializer::from_str(text);
    let result = match (ValueSeed { state, depth }).deserialize(&mut parser) {
        Ok(()) => parser.end(),
        Err(error) => Err(error),
    };
    let valid = result.is_ok();
    // Drop the error, parser-owned scratch and only then its reservation.
    drop(result);
    drop(parser);
    state.release_scratch(scratch_bytes);
    drop(guard);
    if let Some(error) = state.control.borrow_mut().take() {
        return Err(ProfileError::Control(error));
    }
    if state.overflow.get() {
        return Err(ProfileError::Overflow);
    }
    if state.map_layout.get() {
        return Err(ProfileError::MapLayout);
    }
    let mut shape = state.shape.borrow_mut();
    shape.future_work_visits = shape
        .future_work_visits
        .checked_add(read_visits)
        .and_then(|value| value.checked_add(validation_visits))
        .ok_or(ProfileError::Overflow)?;
    shape.future_work_bytes = shape
        .future_work_bytes
        .checked_add(read_bytes)
        .and_then(|value| value.checked_add(validation_bytes))
        .ok_or(ProfileError::Overflow)?;
    Ok(valid)
}

#[cfg(test)]
#[path = "raw_value_profile_tests.rs"]
mod tests;
