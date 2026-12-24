//! Private measurement of the serde_json::Value target for closed ABI DTOs.
//! This measures JSON allocation, never the layout of an arbitrary Serialize T.
use super::{add, mul, tree_comparisons};
use crate::world::effect_event_stage::StageError;
use crate::world::paged_actions::PagedActionError;
use crate::{ActionEnvelope, WorldError, WorldEvent};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, requested_btree_bytes};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use serde::{Serialize, Serializer, ser};
use serde_json::Value;
use std::{fmt, mem::size_of};

#[path = "paged_command_json_action_profile.rs"]
mod action_profile;
#[path = "paged_command_json_event_profile.rs"]
mod event_profile;

#[derive(Debug)]
struct Rejected;
impl fmt::Display for Rejected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("unsupported command JSON representation")
    }
}
impl std::error::Error for Rejected {}
impl ser::Error for Rejected {
    fn custom<T: fmt::Display>(_: T) -> Self {
        Self
    }
}
struct Measure<'a, 'ctx, C> {
    ctx: &'a mut ControlPageContext<'ctx, C>,
    heap: usize,
    visits: u64,
    bytes: u64,
    depth: usize,
    failure: Option<ControlPageError>,
    full_profile: bool,
    collect_str_allowed: bool,
    unit_enum_keys: bool,
}
impl<'m, 'ctx, C: FnMut() -> bool> Measure<'m, 'ctx, C> {
    fn work(&mut self, visits: u64, bytes: u64) -> Result<(), Rejected> {
        self.visits = self.visits.checked_add(visits).ok_or(Rejected)?;
        self.bytes = self.bytes.checked_add(bytes).ok_or(Rejected)?;
        self.ctx
            .charge_work_at_depth(visits, bytes, self.depth)
            .map_err(|e| {
                self.failure = Some(e);
                Rejected
            })
    }
    fn pay(&mut self, bytes: usize) -> Result<(), Rejected> {
        self.heap = self.heap.checked_add(bytes).ok_or(Rejected)?;
        Ok(())
    }
    fn child<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), Rejected> {
        self.depth = self.depth.checked_add(1).ok_or(Rejected)?;
        let r = v.serialize(&mut *self);
        self.depth -= 1;
        r
    }
    fn string(&mut self, v: &str) -> Result<(), Rejected> {
        self.work(1, v.len() as u64)?;
        self.pay(v.len())
    }
    fn container<'a>(
        &'a mut self,
        n: usize,
        map: bool,
        strict: bool,
    ) -> Result<Container<'a, 'm, 'ctx, C>, Rejected> {
        self.work(1, 0)?;
        let bytes = if map {
            requested_btree_bytes::<String, Value>(n).ok_or(Rejected)?
        } else {
            n.checked_mul(size_of::<Value>()).ok_or(Rejected)?
        };
        self.pay(bytes)?;
        Ok(Container {
            m: self,
            n,
            seen: 0,
            callbacks: 0,
            map,
            strict,
            longest: 0,
            key_pending: false,
        })
    }
    fn variant_header(&mut self, variant: &str) -> Result<(), Rejected> {
        if !self.full_profile {
            return Err(Rejected);
        }
        self.work(1, 0)?;
        self.pay(requested_btree_bytes::<String, Value>(1).ok_or(Rejected)?)?;
        self.string(variant)?;
        let comparisons = tree_comparisons(1, 1).map_err(|_| Rejected)?;
        self.work(comparisons as u64, 0)
    }
}
struct Container<'a, 'm, 'ctx, C> {
    m: &'a mut Measure<'m, 'ctx, C>,
    n: usize,
    seen: usize,
    callbacks: usize,
    map: bool,
    strict: bool,
    longest: usize,
    key_pending: bool,
}
impl<C: FnMut() -> bool> Container<'_, '_, '_, C> {
    fn element<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), Rejected> {
        if self.seen >= self.n {
            return Err(Rejected);
        }
        self.m.child(v)?;
        self.seen += 1;
        self.callbacks += 1;
        Ok(())
    }
    fn field<T: Serialize + ?Sized>(&mut self, k: &str, v: &T) -> Result<(), Rejected> {
        if !self.map || self.callbacks >= self.n {
            return Err(Rejected);
        }
        self.m.string(k)?;
        self.longest = self.longest.max(k.len());
        self.callbacks += 1;
        self.m.child(v)?;
        self.seen += 1;
        Ok(())
    }
    fn skip_field(&mut self) -> Result<(), Rejected> {
        if !self.map {
            return Err(Rejected);
        }
        self.m.work(1, 0)?;
        // serde_derive passes the number of serialized fields to
        // serialize_struct, excluding fields whose skip_serializing_if
        // predicate is true. A skipped field is still a callback, but it does
        // not consume that output-field count.
        Ok(())
    }
    fn map_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<(), Rejected> {
        if !self.map || self.callbacks >= self.n || self.key_pending {
            return Err(Rejected);
        }
        let mut measure = KeyMeasure {
            bytes: None,
            unit_enum_keys: self.m.unit_enum_keys,
        };
        key.serialize(&mut measure)?;
        let bytes = measure.bytes.ok_or(Rejected)?;
        self.m.work(1, bytes as u64)?;
        self.m.pay(bytes)?;
        self.longest = self.longest.max(bytes);
        self.key_pending = true;
        Ok(())
    }
    fn map_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Rejected> {
        if !self.key_pending || self.seen >= self.n {
            return Err(Rejected);
        }
        self.m.child(value)?;
        self.seen += 1;
        self.callbacks += 1;
        self.key_pending = false;
        Ok(())
    }
    fn finish(self) -> Result<(), Rejected> {
        if self.key_pending
            || self.seen > self.n
            || self.strict && self.seen != self.n
            || self.callbacks != self.n
        {
            return Err(Rejected);
        }
        if self.map {
            let comparisons = tree_comparisons(self.seen, self.seen).map_err(|_| Rejected)?;
            let bytes = mul(comparisons, mul(self.longest, 2).map_err(|_| Rejected)?)
                .map_err(|_| Rejected)?;
            self.m.work(comparisons as u64, bytes as u64)?;
        }
        Ok(())
    }
}

struct KeyMeasure {
    bytes: Option<usize>,
    unit_enum_keys: bool,
}
impl Serializer for &mut KeyMeasure {
    type Ok = ();
    type Error = Rejected;
    type SerializeSeq = ser::Impossible<(), Rejected>;
    type SerializeTuple = ser::Impossible<(), Rejected>;
    type SerializeTupleStruct = ser::Impossible<(), Rejected>;
    type SerializeTupleVariant = ser::Impossible<(), Rejected>;
    type SerializeMap = ser::Impossible<(), Rejected>;
    type SerializeStruct = ser::Impossible<(), Rejected>;
    type SerializeStructVariant = ser::Impossible<(), Rejected>;
    fn serialize_str(self, value: &str) -> Result<(), Rejected> {
        self.bytes = Some(value.len());
        Ok(())
    }
    // Action roots admit String keys only. The separate closed WorldEvent
    // profile also admits derived unit-enum keys with their actual encoded
    // variant names. Other entry points and wrappers fail closed.
    fn serialize_char(self, _: char) -> Result<(), Rejected> {
        Err(Rejected)
    }
    fn serialize_some<T: Serialize + ?Sized>(self, _: &T) -> Result<(), Rejected> {
        Err(Rejected)
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: &T,
    ) -> Result<(), Rejected> {
        Err(Rejected)
    }
    fn serialize_bool(self, _: bool) -> Result<(), Rejected> {
        Err(Rejected)
    }
    fn serialize_i8(self, _: i8) -> Result<(), Rejected> {
        Err(Rejected)
    }
    fn serialize_i16(self, _: i16) -> Result<(), Rejected> {
        Err(Rejected)
    }
    fn serialize_i32(self, _: i32) -> Result<(), Rejected> {
        Err(Rejected)
    }
    fn serialize_i64(self, _: i64) -> Result<(), Rejected> {
        Err(Rejected)
    }
    fn serialize_i128(self, _: i128) -> Result<(), Rejected> {
        Err(Rejected)
    }
    fn serialize_u8(self, _: u8) -> Result<(), Rejected> {
        Err(Rejected)
    }
    fn serialize_u16(self, _: u16) -> Result<(), Rejected> {
        Err(Rejected)
    }
    fn serialize_u32(self, _: u32) -> Result<(), Rejected> {
        Err(Rejected)
    }
    fn serialize_u64(self, _: u64) -> Result<(), Rejected> {
        Err(Rejected)
    }
    fn serialize_u128(self, _: u128) -> Result<(), Rejected> {
        Err(Rejected)
    }
    fn serialize_f32(self, _: f32) -> Result<(), Rejected> {
        Err(Rejected)
    }
    fn serialize_f64(self, _: f64) -> Result<(), Rejected> {
        Err(Rejected)
    }
    fn serialize_bytes(self, _: &[u8]) -> Result<(), Rejected> {
        Err(Rejected)
    }
    fn serialize_none(self) -> Result<(), Rejected> {
        Err(Rejected)
    }
    fn serialize_unit(self) -> Result<(), Rejected> {
        Err(Rejected)
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<(), Rejected> {
        Err(Rejected)
    }
    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
    ) -> Result<(), Rejected> {
        if !self.unit_enum_keys {
            return Err(Rejected);
        }
        self.bytes = Some(variant.len());
        Ok(())
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Result<(), Rejected> {
        Err(Rejected)
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq, Rejected> {
        Err(Rejected)
    }
    fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple, Rejected> {
        Err(Rejected)
    }
    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleStruct, Rejected> {
        Err(Rejected)
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant, Rejected> {
        Err(Rejected)
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap, Rejected> {
        Err(Rejected)
    }
    fn serialize_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStruct, Rejected> {
        Err(Rejected)
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStructVariant, Rejected> {
        Err(Rejected)
    }
    fn collect_str<T: fmt::Display + ?Sized>(self, _: &T) -> Result<(), Rejected> {
        Err(Rejected)
    }
}

struct TupleVariant<'a, 'm, 'ctx, C> {
    content: Container<'a, 'm, 'ctx, C>,
}
struct StructVariant<'a, 'm, 'ctx, C> {
    content: Container<'a, 'm, 'ctx, C>,
}
impl<'a, 'm, 'ctx, C: FnMut() -> bool> Serializer for &'a mut Measure<'m, 'ctx, C> {
    type Ok = ();
    type Error = Rejected;
    type SerializeSeq = Container<'a, 'm, 'ctx, C>;
    type SerializeTuple = Container<'a, 'm, 'ctx, C>;
    type SerializeTupleStruct = Container<'a, 'm, 'ctx, C>;
    type SerializeTupleVariant = TupleVariant<'a, 'm, 'ctx, C>;
    type SerializeMap = Container<'a, 'm, 'ctx, C>;
    type SerializeStruct = Container<'a, 'm, 'ctx, C>;
    type SerializeStructVariant = StructVariant<'a, 'm, 'ctx, C>;
    fn serialize_bool(self, _: bool) -> Result<(), Rejected> {
        self.work(1, size_of::<bool>() as u64)
    }
    fn serialize_i8(self, _: i8) -> Result<(), Rejected> {
        self.work(1, size_of::<i8>() as u64)
    }
    fn serialize_i16(self, _: i16) -> Result<(), Rejected> {
        self.work(1, size_of::<i16>() as u64)
    }
    fn serialize_i32(self, _: i32) -> Result<(), Rejected> {
        self.work(1, size_of::<i32>() as u64)
    }
    fn serialize_i64(self, _: i64) -> Result<(), Rejected> {
        self.work(1, size_of::<i64>() as u64)
    }
    fn serialize_i128(self, _: i128) -> Result<(), Rejected> {
        self.work(1, size_of::<i128>() as u64)
    }
    fn serialize_u8(self, _: u8) -> Result<(), Rejected> {
        self.work(1, size_of::<u8>() as u64)
    }
    fn serialize_u16(self, _: u16) -> Result<(), Rejected> {
        self.work(1, size_of::<u16>() as u64)
    }
    fn serialize_u32(self, _: u32) -> Result<(), Rejected> {
        self.work(1, size_of::<u32>() as u64)
    }
    fn serialize_u64(self, _: u64) -> Result<(), Rejected> {
        self.work(1, size_of::<u64>() as u64)
    }
    fn serialize_u128(self, _: u128) -> Result<(), Rejected> {
        self.work(1, size_of::<u128>() as u64)
    }
    fn serialize_f32(self, _: f32) -> Result<(), Rejected> {
        self.work(1, size_of::<f32>() as u64)
    }
    fn serialize_f64(self, _: f64) -> Result<(), Rejected> {
        self.work(1, size_of::<f64>() as u64)
    }
    fn serialize_char(self, value: char) -> Result<(), Rejected> {
        let len = value.len_utf8();
        self.work(1, len as u64)?;
        self.pay(len)
    }
    fn serialize_str(self, v: &str) -> Result<(), Rejected> {
        self.string(v)
    }
    fn serialize_bytes(self, v: &[u8]) -> Result<(), Rejected> {
        self.work(v.len() as u64, v.len() as u64)?;
        self.pay(v.len().checked_mul(size_of::<Value>()).ok_or(Rejected)?)
    }
    fn serialize_none(self) -> Result<(), Rejected> {
        self.work(1, 0)
    }
    fn serialize_some<T: Serialize + ?Sized>(self, v: &T) -> Result<(), Rejected> {
        v.serialize(self)
    }
    fn serialize_unit(self) -> Result<(), Rejected> {
        self.work(1, 0)
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<(), Rejected> {
        self.serialize_unit()
    }
    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        v: &'static str,
    ) -> Result<(), Rejected> {
        self.string(v)
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        v: &T,
    ) -> Result<(), Rejected> {
        v.serialize(self)
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<(), Rejected> {
        if !self.full_profile {
            return Err(Rejected);
        }
        self.variant_header(variant)?;
        self.child(value)
    }
    fn serialize_seq(self, n: Option<usize>) -> Result<Self::SerializeSeq, Rejected> {
        self.container(n.ok_or(Rejected)?, false, true)
    }
    fn serialize_tuple(self, n: usize) -> Result<Self::SerializeTuple, Rejected> {
        self.container(n, false, true)
    }
    fn serialize_tuple_struct(
        self,
        _: &'static str,
        n: usize,
    ) -> Result<Self::SerializeTupleStruct, Rejected> {
        self.container(n, false, true)
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        n: usize,
    ) -> Result<Self::SerializeTupleVariant, Rejected> {
        if !self.full_profile {
            return Err(Rejected);
        }
        self.variant_header(variant)?;
        Ok(TupleVariant {
            content: self.container(n, false, true)?,
        })
    }
    fn serialize_map(self, n: Option<usize>) -> Result<Self::SerializeMap, Rejected> {
        if !self.full_profile {
            return Err(Rejected);
        }
        self.container(n.ok_or(Rejected)?, true, true)
    }
    fn serialize_struct(
        self,
        _: &'static str,
        n: usize,
    ) -> Result<Self::SerializeStruct, Rejected> {
        self.container(n, true, false)
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        n: usize,
    ) -> Result<Self::SerializeStructVariant, Rejected> {
        if !self.full_profile {
            return Err(Rejected);
        }
        self.variant_header(variant)?;
        Ok(StructVariant {
            content: self.container(n, true, false)?,
        })
    }
    fn collect_str<T: fmt::Display + ?Sized>(self, value: &T) -> Result<(), Rejected> {
        if !self.full_profile || !self.collect_str_allowed {
            return Err(Rejected);
        }
        struct Counter(usize);
        impl fmt::Write for Counter {
            fn write_str(&mut self, text: &str) -> fmt::Result {
                self.0 = self.0.checked_add(text.len()).ok_or(fmt::Error)?;
                Ok(())
            }
        }
        // Both root profiles bind the one concrete MaterialLedgerId Display:
        // at most a fixed prefix and borrowed String, no allocation or scan in
        // this length pass. Pay its bounded formatter work before calling it.
        self.work(64, 0)?;
        let mut counter = Counter(0);
        fmt::write(&mut counter, format_args!("{value}")).map_err(|_| Rejected)?;
        let len = counter.0;
        // Locked serde_json moves ToString's buffer into Value::String. Bound
        // String's minimum capacity and simultaneous old/new geometric growth;
        // this is a peak bound, not a claim that capacity equals text length.
        let peak = len.max(8).checked_mul(3).ok_or(Rejected)?;
        self.work(64, u64::try_from(peak).map_err(|_| Rejected)?)?;
        self.pay(peak)
    }
}
impl<C: FnMut() -> bool> ser::SerializeSeq for Container<'_, '_, '_, C> {
    type Ok = ();
    type Error = Rejected;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), Rejected> {
        self.element(v)
    }
    fn end(self) -> Result<(), Rejected> {
        self.finish()
    }
}
impl<C: FnMut() -> bool> ser::SerializeTuple for Container<'_, '_, '_, C> {
    type Ok = ();
    type Error = Rejected;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), Rejected> {
        self.element(v)
    }
    fn end(self) -> Result<(), Rejected> {
        self.finish()
    }
}
impl<C: FnMut() -> bool> ser::SerializeTupleStruct for Container<'_, '_, '_, C> {
    type Ok = ();
    type Error = Rejected;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), Rejected> {
        self.element(v)
    }
    fn end(self) -> Result<(), Rejected> {
        self.finish()
    }
}
impl<C: FnMut() -> bool> ser::SerializeMap for Container<'_, '_, '_, C> {
    type Ok = ();
    type Error = Rejected;
    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<(), Rejected> {
        self.map_key(key)
    }
    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Rejected> {
        self.map_value(value)
    }
    fn serialize_entry<K: Serialize + ?Sized, V: Serialize + ?Sized>(
        &mut self,
        key: &K,
        value: &V,
    ) -> Result<(), Rejected> {
        self.map_key(key)?;
        self.map_value(value)
    }
    fn end(self) -> Result<(), Rejected> {
        self.finish()
    }
}
impl<C: FnMut() -> bool> ser::SerializeStruct for Container<'_, '_, '_, C> {
    type Ok = ();
    type Error = Rejected;
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        k: &'static str,
        v: &T,
    ) -> Result<(), Rejected> {
        self.field(k, v)
    }
    fn skip_field(&mut self, _: &'static str) -> Result<(), Rejected> {
        self.skip_field()
    }
    fn end(self) -> Result<(), Rejected> {
        self.finish()
    }
}
impl<C: FnMut() -> bool> ser::SerializeTupleVariant for TupleVariant<'_, '_, '_, C> {
    type Ok = ();
    type Error = Rejected;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Rejected> {
        self.content.element(value)
    }
    fn end(self) -> Result<(), Rejected> {
        self.content.finish()
    }
}
impl<C: FnMut() -> bool> ser::SerializeStructVariant for StructVariant<'_, '_, '_, C> {
    type Ok = ();
    type Error = Rejected;
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Rejected> {
        self.content.field(key, value)
    }
    fn skip_field(&mut self, _: &'static str) -> Result<(), Rejected> {
        self.content.skip_field()
    }
    fn end(self) -> Result<(), Rejected> {
        self.content.finish()
    }
}
// Only these immutable, derived/borrowed DTOs may reach the original to_value.
// No public/generic qualification of a custom serializer is exposed.
fn convert<T: Serialize + ?Sized, C: FnMut() -> bool>(
    v: &T,
    ctx: &mut ControlPageContext<'_, C>,
    depth: usize,
) -> Result<(Value, MemoryReservation), PagedActionError> {
    ctx.qualify_owned_control_allocations()?;
    let mut m = Measure {
        ctx,
        heap: 0,
        visits: 0,
        bytes: 0,
        depth,
        failure: None,
        full_profile: false,
        collect_str_allowed: false,
        unit_enum_keys: false,
    };
    if v.serialize(&mut m).is_err() {
        return Err(m
            .failure
            .take()
            .map(PagedActionError::from)
            .unwrap_or(PagedActionError::Invalid("command JSON shape")));
    }
    let heap = add(m.heap, size_of::<Value>())?;
    let visits = m.visits;
    let bytes = m.bytes;
    m.ctx.charge_work(visits, bytes)?;
    let fee = m.ctx.memory_budget().reserve(heap, MemoryClass::Ordinary)?;
    let value = serde_json::to_value(v)
        .map_err(|_| PagedActionError::Invalid("command JSON serialization"))?;
    m.ctx.charge_work(0, 0)?;
    Ok((value, fee))
}

/// Paid complete JSON from one of the closed routing source roots.
/// The value cannot outlive this source-derived allocation owner.
#[derive(Debug)]
pub(in crate::world) struct PaidRouteJson {
    value: Value,
    _fee: MemoryReservation,
}
impl PaidRouteJson {
    pub(in crate::world) fn value(&self) -> &Value {
        &self.value
    }

    pub(in crate::world) fn qualify<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        ctx.qualify_owned_control_allocations()?;
        if !self._fee.uses_budget(ctx.memory_budget()) {
            return Err(PagedActionError::Invalid("routing JSON pool"));
        }
        Ok(())
    }
}

/// Original Serde failure whose source Error and final WorldError string were
/// both admitted before the original `to_value` call.
#[derive(Debug)]
pub(in crate::world) struct PaidRouteSerdeFailure {
    error: WorldError,
    _fee: MemoryReservation,
}
impl PaidRouteSerdeFailure {
    pub(in crate::world) fn into_fatal(self) -> PagedActionError {
        let Self { error, _fee } = self;
        StageError::PaidWorld { error, _fee }.into()
    }
}

#[derive(Debug)]
pub(in crate::world) enum PaidRouteJsonError {
    Preparation(PagedActionError),
    Serde(PaidRouteSerdeFailure),
}
impl PaidRouteJsonError {
    pub(in crate::world) fn into_fatal(self) -> PagedActionError {
        match self {
            Self::Preparation(error) => error,
            Self::Serde(error) => error.into_fatal(),
        }
    }
}

fn serde_error_owner_bytes(source: usize) -> Result<usize, PagedActionError> {
    // serde_json 1.0.157 first formats the custom message into a String, then
    // boxes it inside ErrorImpl. Reserve for String growth plus the old/new
    // buffers during into_boxed_str, and for the ErrorImpl allocation itself.
    let serde_message_peak = add(
        source
            .checked_mul(3)
            .ok_or(PagedActionError::Invalid("action JSON error size"))?,
        256,
    )?;
    let serde_error_peak = add(size_of::<serde_json::Error>(), serde_message_peak)?;
    // The returned WorldError owns a separately pre-sized display String.
    let display = add(source, 128)?;
    let world_error = add(size_of::<WorldError>(), add(size_of::<String>(), display)?)?;
    add(serde_error_peak, world_error)
}

// Only the two typed entrypoints below choose these generated profiles.
// An arbitrary Serialize source cannot provide its own byte qualification.
struct RoutingJsonProfile {
    fingerprint: &'static str,
    error_max_bytes: usize,
    collect_str_allowed: bool,
    unit_enum_keys: bool,
}

pub(in crate::world) fn action_envelope_json<C: FnMut() -> bool>(
    envelope: &ActionEnvelope,
    maximum_owned_bytes: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<PaidRouteJson, PaidRouteJsonError> {
    source_json(
        envelope,
        RoutingJsonProfile {
            fingerprint: action_profile::ACTION_ENVELOPE_JSON_PROFILE_FINGERPRINT,
            error_max_bytes: action_profile::ACTION_ENVELOPE_SERDE_CUSTOM_ERROR_MAX_BYTES,
            collect_str_allowed: action_profile::ACTION_ENVELOPE_COLLECT_STR_ALLOWED,
            unit_enum_keys: action_profile::ACTION_ENVELOPE_UNIT_ENUM_MAP_KEYS_ALLOWED,
        },
        maximum_owned_bytes,
        ctx,
    )
}

pub(in crate::world) fn world_event_json<C: FnMut() -> bool>(
    event: &WorldEvent,
    maximum_owned_bytes: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<PaidRouteJson, PaidRouteJsonError> {
    source_json(
        event,
        RoutingJsonProfile {
            fingerprint: event_profile::WORLD_EVENT_JSON_PROFILE_FINGERPRINT,
            error_max_bytes: event_profile::WORLD_EVENT_SERDE_CUSTOM_ERROR_MAX_BYTES,
            collect_str_allowed: event_profile::WORLD_EVENT_COLLECT_STR_ALLOWED,
            unit_enum_keys: event_profile::WORLD_EVENT_UNIT_ENUM_MAP_KEYS_ALLOWED,
        },
        maximum_owned_bytes,
        ctx,
    )
}

// Both passes invoke the actual original Serialize implementation. The
// source/Serde profile and error owner are admitted before destination to_value.
fn source_json<T: Serialize, C: FnMut() -> bool>(
    source: &T,
    profile: RoutingJsonProfile,
    maximum_owned_bytes: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<PaidRouteJson, PaidRouteJsonError> {
    ctx.qualify_owned_control_allocations()
        .map_err(|error| PaidRouteJsonError::Preparation(error.into()))?;
    if profile.fingerprint.is_empty() {
        return Err(PaidRouteJsonError::Preparation(PagedActionError::Invalid(
            "routing JSON source profile",
        )));
    }
    let mut measure = Measure {
        ctx,
        heap: 0,
        visits: 0,
        bytes: 0,
        depth: 0,
        failure: None,
        full_profile: true,
        collect_str_allowed: profile.collect_str_allowed,
        unit_enum_keys: profile.unit_enum_keys,
    };
    if source.serialize(&mut measure).is_err() {
        let failure = measure.failure.take().map(PagedActionError::from);
        return Err(PaidRouteJsonError::Preparation(
            failure.unwrap_or(PagedActionError::Invalid("routing JSON profile")),
        ));
    }
    let output_bytes =
        add(measure.heap, size_of::<Value>()).map_err(PaidRouteJsonError::Preparation)?;
    if output_bytes > maximum_owned_bytes {
        return Err(PaidRouteJsonError::Preparation(PagedActionError::Invalid(
            "routing JSON maximum bytes",
        )));
    }
    let error_bytes = serde_error_owner_bytes(profile.error_max_bytes)
        .map_err(PaidRouteJsonError::Preparation)?;
    let total_bytes = add(output_bytes, error_bytes).map_err(PaidRouteJsonError::Preparation)?;
    let visits = measure.visits.checked_add(1).ok_or_else(|| {
        PaidRouteJsonError::Preparation(PagedActionError::Invalid("routing JSON work size"))
    })?;
    // The source profile permits only literal serializer errors. Prepay their
    // maximum formatting before invoking to_value, where serde_json constructs
    // ErrorImpl and its boxed message on the original serialization path.
    let error_work = profile.error_max_bytes.checked_add(128).ok_or_else(|| {
        PaidRouteJsonError::Preparation(PagedActionError::Invalid("routing JSON work size"))
    })? as u64;
    let work_bytes = measure.bytes.checked_add(error_work).ok_or_else(|| {
        PaidRouteJsonError::Preparation(PagedActionError::Invalid("routing JSON work size"))
    })?;
    measure
        .ctx
        .charge_work(visits, work_bytes)
        .map_err(|error| PaidRouteJsonError::Preparation(error.into()))?;
    let mut fee = measure
        .ctx
        .memory_budget()
        .reserve(total_bytes, MemoryClass::Ordinary)
        .map_err(|error| PaidRouteJsonError::Preparation(PagedActionError::from(error)))?;
    let error_fee = fee.split(error_bytes).map_err(|_| {
        PaidRouteJsonError::Preparation(PagedActionError::Invalid("routing JSON error allocation"))
    })?;
    match serde_json::to_value(source) {
        Ok(value) => {
            measure
                .ctx
                .charge_work(0, 0)
                .map_err(|error| PaidRouteJsonError::Preparation(error.into()))?;
            drop(error_fee);
            Ok(PaidRouteJson { value, _fee: fee })
        }
        Err(error) => {
            struct Counter(usize);
            impl fmt::Write for Counter {
                fn write_str(&mut self, text: &str) -> fmt::Result {
                    self.0 = self.0.checked_add(text.len()).ok_or(fmt::Error)?;
                    Ok(())
                }
            }
            let mut counter = Counter(0);
            fmt::write(&mut counter, format_args!("{error}")).map_err(|_| {
                PaidRouteJsonError::Preparation(PagedActionError::Invalid(
                    "routing Serde error profile",
                ))
            })?;
            let max_display = profile.error_max_bytes.checked_add(128).ok_or_else(|| {
                PaidRouteJsonError::Preparation(PagedActionError::Invalid(
                    "routing Serde error profile",
                ))
            })?;
            if counter.0 > max_display {
                return Err(PaidRouteJsonError::Preparation(PagedActionError::Invalid(
                    "routing Serde error profile",
                )));
            }
            measure
                .ctx
                .charge_work(1, counter.0 as u64)
                .map_err(|error| PaidRouteJsonError::Preparation(error.into()))?;
            // Keep the original serde_json display, but format into the
            // already-admitted destination capacity instead of growing an
            // untracked String through ToString's geometric reserve path.
            let mut message = String::with_capacity(max_display);
            fmt::write(&mut message, format_args!("{error}")).map_err(|_| {
                PaidRouteJsonError::Preparation(PagedActionError::Invalid(
                    "routing Serde error profile",
                ))
            })?;
            drop(fee);
            Err(PaidRouteJsonError::Serde(PaidRouteSerdeFailure {
                error: WorldError::Serde(message),
                _fee: error_fee,
            }))
        }
    }
}

/// Owned temporary JSON; borrowed validation cannot detach its charge.
pub(in crate::world) struct PaidCommandJson {
    pub(super) value: Value,
    pub(super) fee: MemoryReservation,
}
impl std::borrow::Borrow<Value> for PaidCommandJson {
    fn borrow(&self) -> &Value {
        &self.value
    }
}
impl PaidCommandJson {
    pub(in crate::world) fn value(&self) -> &Value {
        &self.value
    }
}
pub(in crate::world) fn grant<C: FnMut() -> bool>(
    v: &oasis7_wasm_abi::CapabilityGrantV2,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<PaidCommandJson, PagedActionError> {
    convert(v, ctx, 0).map(|(value, fee)| PaidCommandJson { value, fee })
}
pub(in crate::world) fn subject<C: FnMut() -> bool>(
    v: &oasis7_wasm_abi::CapabilitySubject,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<PaidCommandJson, PagedActionError> {
    convert(v, ctx, 0).map(|(value, fee)| PaidCommandJson { value, fee })
}
pub(in crate::world) fn presenter<C: FnMut() -> bool>(
    v: &oasis7_wasm_abi::CapabilityPresenter,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<PaidCommandJson, PagedActionError> {
    convert(v, ctx, 0).map(|(value, fee)| PaidCommandJson { value, fee })
}
pub(in crate::world) fn audience<C: FnMut() -> bool>(
    v: &oasis7_wasm_abi::CapabilityAudience,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<PaidCommandJson, PagedActionError> {
    convert(v, ctx, 0).map(|(value, fee)| PaidCommandJson { value, fee })
}

pub(super) fn subject_at_depth<C: FnMut() -> bool>(
    v: &oasis7_wasm_abi::CapabilitySubject,
    depth: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<PaidCommandJson, PagedActionError> {
    convert(v, ctx, depth).map(|(value, fee)| PaidCommandJson { value, fee })
}
pub(super) fn presenter_at_depth<C: FnMut() -> bool>(
    v: &oasis7_wasm_abi::CapabilityPresenter,
    depth: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<PaidCommandJson, PagedActionError> {
    convert(v, ctx, depth).map(|(value, fee)| PaidCommandJson { value, fee })
}
pub(super) fn audience_at_depth<C: FnMut() -> bool>(
    v: &oasis7_wasm_abi::CapabilityAudience,
    depth: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<PaidCommandJson, PagedActionError> {
    convert(v, ctx, depth).map(|(value, fee)| PaidCommandJson { value, fee })
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_command_json_tests.rs"]
mod tests;

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_action_envelope_json_tests.rs"]
mod action_envelope_tests;

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_world_event_json_tests.rs"]
mod event_json_tests;
