//! Private measurement of the serde_json::Value target for closed ABI DTOs.
//! This measures JSON allocation, never the layout of an arbitrary Serialize T.
use super::{add, mul, tree_comparisons};
use crate::world::paged_actions::PagedActionError;
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, requested_btree_bytes};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use serde::{Serialize, Serializer, ser};
use serde_json::Value;
use std::{fmt, mem::size_of};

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
            map,
            longest: 0,
            key_pending: false,
        })
    }
}
struct Container<'a, 'm, 'ctx, C> {
    m: &'a mut Measure<'m, 'ctx, C>,
    n: usize,
    seen: usize,
    map: bool,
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
        Ok(())
    }
    fn field<T: Serialize + ?Sized>(&mut self, k: &str, v: &T) -> Result<(), Rejected> {
        self.m.string(k)?;
        self.longest = self.longest.max(k.len());
        self.element(v)
    }
    fn finish(self) -> Result<(), Rejected> {
        if self.seen != self.n || self.key_pending {
            return Err(Rejected);
        }
        if self.map {
            let comparisons = tree_comparisons(self.n, self.n).map_err(|_| Rejected)?;
            let bytes = mul(comparisons, mul(self.longest, 2).map_err(|_| Rejected)?)
                .map_err(|_| Rejected)?;
            self.m.work(comparisons as u64, bytes as u64)?;
        }
        Ok(())
    }
}
impl<'a, 'm, 'ctx, C: FnMut() -> bool> Serializer for &'a mut Measure<'m, 'ctx, C> {
    type Ok = ();
    type Error = Rejected;
    type SerializeSeq = Container<'a, 'm, 'ctx, C>;
    type SerializeTuple = Container<'a, 'm, 'ctx, C>;
    type SerializeTupleStruct = Container<'a, 'm, 'ctx, C>;
    type SerializeTupleVariant = ser::Impossible<(), Rejected>;
    type SerializeMap = ser::Impossible<(), Rejected>;
    type SerializeStruct = Container<'a, 'm, 'ctx, C>;
    type SerializeStructVariant = ser::Impossible<(), Rejected>;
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
    fn serialize_f32(self, _: f32) -> Result<(), Rejected> {
        self.work(1, size_of::<f32>() as u64)
    }
    fn serialize_f64(self, _: f64) -> Result<(), Rejected> {
        self.work(1, size_of::<f64>() as u64)
    }
    fn serialize_char(self, _: char) -> Result<(), Rejected> {
        Err(Rejected)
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
        _: &'static str,
        _: &T,
    ) -> Result<(), Rejected> {
        Err(Rejected)
    }
    fn serialize_seq(self, n: Option<usize>) -> Result<Self::SerializeSeq, Rejected> {
        self.container(n.ok_or(Rejected)?, false)
    }
    fn serialize_tuple(self, n: usize) -> Result<Self::SerializeTuple, Rejected> {
        self.container(n, false)
    }
    fn serialize_tuple_struct(
        self,
        _: &'static str,
        n: usize,
    ) -> Result<Self::SerializeTupleStruct, Rejected> {
        self.container(n, false)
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
        n: usize,
    ) -> Result<Self::SerializeStruct, Rejected> {
        self.container(n, true)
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
    fn end(self) -> Result<(), Rejected> {
        self.finish()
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

#[cfg(test)]
#[path = "paged_command_json_tests.rs"]
mod tests;
