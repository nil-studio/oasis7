//! Metering-only visitor for serde_json's private RawValue Value branch.
//!
//! This visitor never builds the hidden Value graph and never decides a filter
//! result. It uses the pinned serde_json parser only to discover the tree,
//! depth, and allocation shape that the original Value visitor will build.
//! Syntax errors are discarded here; `SubscriptionFilters::deserialize` stays
//! the sole grammar and error oracle.

use super::generated::ProfileError;
use serde::Deserialize;
use serde::de::{self, DeserializeSeed, Error as _, MapAccess, Visitor};
use serde_json::Value as JsonValue;
use std::cell::{Cell, RefCell};
use std::fmt;
use std::mem::size_of;

#[path = "raw_value_scratch.rs"]
mod scratch;
#[path = "raw_value_visitor.rs"]
mod visitor;
#[cfg(test)]
use self::scratch::ScratchSource;
use self::scratch::{parser_scratch_bytes, profile_scratch_source};
use self::visitor::ValueSeed;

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
fn next_depth<A: de::Error>(depth: usize) -> Result<usize, A> {
    depth
        .checked_add(1)
        .ok_or_else(|| A::custom("raw profile arithmetic"))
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
    let _guard = reserve_scratch(token.len()).map_err(ProfileError::Control)?;
    let activated = Cell::new(None);
    let result = JsonValue::deserialize(de::value::MapAccessDeserializer::new(FeatureMap {
        token,
        sent: false,
        activated: &activated,
    }));
    drop(result);
    activated.get().ok_or(ProfileError::RawFeatureProbe)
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
pub(super) struct Shape {
    pub(super) parse_heap: usize,
    pub(super) clone_heap: usize,
    pub(super) value_nodes: usize,
    pub(super) clone_extra_visits: usize,
    pub(super) future_work_visits: u64,
    pub(super) future_work_bytes: u64,
}

pub(super) struct State<'a, E, F, S, G> {
    pub(super) map_bytes: fn(usize) -> Option<usize>,
    pub(super) features: RawValueFeatures,
    charge: RefCell<&'a mut F>,
    reserve_scratch: RefCell<&'a mut S>,
    control: RefCell<Option<E>>,
    pub(super) overflow: Cell<bool>,
    pub(super) map_layout: Cell<bool>,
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
    fn record_control(&self, error: E) {
        let mut first = self.control.borrow_mut();
        if first.is_none() {
            *first = Some(error);
        }
    }

    fn take_pending_error(&self) -> Result<(), ProfileError<E>> {
        if let Some(error) = self.control.borrow_mut().take() {
            return Err(ProfileError::Control(error));
        }
        if self.overflow.get() {
            return Err(ProfileError::Overflow);
        }
        if self.map_layout.get() {
            return Err(ProfileError::MapLayout);
        }
        Ok(())
    }

    pub(super) fn charge(
        &self,
        visits: u64,
        bytes: u64,
        depth: usize,
    ) -> Result<(), serde_json::Error> {
        if let Err(error) = (self.charge.borrow_mut())(visits, bytes, depth) {
            self.record_control(error);
            return Err(de::Error::custom("raw profile control"));
        }
        Ok(())
    }

    pub(super) fn add_shape<T>(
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

pub(super) struct RawText {
    pub(super) valid: bool,
}
pub(super) struct RawTextSeed<'s, 'a, E, F, S, G> {
    pub(super) state: &'s State<'a, E, F, S, G>,
    pub(super) depth: usize,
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
            .charge(1, 0, next_depth::<D::Error>(self.depth)?)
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
                self.state.record_control(error);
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
    state.take_pending_error()?;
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
    Ok((
        parsed,
        RawValueMetrics {
            parse_heap: shape.parse_heap,
            clone_heap: shape.clone_heap,
            raw_scratch_peak: state.scratch_peak.get(),
            future_work_visits: shape.future_work_visits,
            future_work_bytes: shape.future_work_bytes,
        },
    ))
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
    let validation_scratch = mul::<E>(text.len(), 3)?.max(8);
    let scratch_bytes = add(
        parser_scratch_bytes::<E>(scratch_source, state.features.arbitrary_precision)?,
        validation_scratch,
    )?;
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
    drop(result);
    drop(parser);
    state.release_scratch(scratch_bytes);
    drop(guard);
    state.take_pending_error()?;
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
