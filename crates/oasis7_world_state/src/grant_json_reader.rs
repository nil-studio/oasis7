//! DATA decoding of the existing Grant declarations, without a cloned JSON
//! tree or Serde's internally-tagged Content workspace. Never authorization.
use super::*;
use serde_json::Value;
use std::mem::size_of;

fn malformed() -> ControlPageError {
    ControlPageError::Invalid("capability grant JSON shape")
}
fn limited() -> ControlPageError {
    ValueTreeError::ResourceLimited("capability grant allocation").into()
}
struct Reader<'a, 'ctx, C> {
    ctx: &'a mut ControlPageContext<'ctx, C>,
    fee: MemoryReservation,
    maximum: usize,
}
trait Decode: Sized {
    fn read<C: FnMut() -> bool>(
        reader: &mut Reader<'_, '_, C>,
        value: &Value,
        depth: usize,
    ) -> Result<Self>;
}
impl<C: FnMut() -> bool> Reader<'_, '_, C> {
    fn work(&mut self, steps: u64, bytes: usize, depth: usize) -> Result<()> {
        self.ctx.charge_work_at_depth(steps, bytes as u64, depth)
    }
    fn pay(&mut self, bytes: usize) -> Result<()> {
        if self
            .fee
            .bytes()
            .checked_add(bytes)
            .is_none_or(|n| n > self.maximum)
        {
            return Err(limited());
        }
        let mut next = self.ctx.memory.reserve(bytes, MemoryClass::Ordinary)?;
        self.fee.merge(&mut next).map_err(ControlPageError::Invalid)
    }
    fn lookup<'v>(
        &mut self,
        object: &'v serde_json::Map<String, Value>,
        key: &str,
        depth: usize,
    ) -> Result<Option<&'v Value>> {
        // Pinned Map is BTree: at most eleven comparisons per node, a single
        // path, and depth no greater than the bit length of its key count.
        // Comparing against a fixed probe reads at most probe.len() bytes.
        let height = usize::BITS - object.len().max(1).leading_zeros();
        let comparisons = u64::from(height) * 11;
        let bytes = key
            .len()
            .checked_mul(2)
            .and_then(|n| n.checked_mul(comparisons as usize))
            .ok_or_else(limited)?;
        self.work(comparisons + u64::from(height) + 1, bytes, depth)?;
        Ok(object.get(key))
    }
    fn fields<'v, const N: usize>(
        &mut self,
        value: &'v Value,
        names: [&str; N],
        _ignore: Option<&str>,
        depth: usize,
    ) -> Result<[Option<&'v Value>; N]> {
        self.work(1, 0, depth)?;
        let mut out = [None; N];
        match value {
            Value::Object(object) => {
                // Derived Grant structs ignore unknown fields. Do not clone,
                // validate or retain an unrelated unknown value graph.
                for (slot, name) in out.iter_mut().zip(names) {
                    *slot = self.lookup(object, name, depth + 1)?;
                }
            }
            Value::Array(values) if values.len() <= N => {
                // serde_json's struct deserializer also accepts a sequence.
                // Generated required/default handling preserves a short tail.
                self.work(values.len() as u64, 0, depth + 1)?;
                for (slot, value) in out.iter_mut().zip(values) {
                    *slot = Some(value);
                }
            }
            _ => return Err(malformed()),
        }
        Ok(out)
    }
    fn tag<'v>(
        &mut self,
        value: &'v Value,
        kind: &str,
        tag: &str,
        _content: &str,
        depth: usize,
    ) -> Result<(&'v str, &'v Value)> {
        if kind != "internal" {
            return Err(malformed());
        }
        self.work(1, 0, depth)?;
        let Value::Object(object) = value else {
            return Err(malformed());
        };
        let name = self
            .lookup(object, tag, depth + 1)?
            .and_then(Value::as_str)
            .ok_or_else(malformed)?;
        Ok((name, value))
    }
    fn required<T: Decode>(&mut self, value: Option<&Value>, depth: usize) -> Result<T> {
        T::read(self, value.ok_or_else(malformed)?, depth)
    }
    fn optional<T: Decode + Default>(&mut self, value: Option<&Value>, depth: usize) -> Result<T> {
        match value {
            Some(value) => T::read(self, value, depth),
            None => {
                self.work(1, 0, depth)?;
                Ok(T::default())
            }
        }
    }
}
impl Decode for String {
    fn read<C: FnMut() -> bool>(
        d: &mut Reader<'_, '_, C>,
        value: &Value,
        depth: usize,
    ) -> Result<Self> {
        d.work(1, 0, depth)?;
        let text = value.as_str().ok_or_else(malformed)?;
        d.work(1, text.len(), depth)?;
        d.pay(text.len())?;
        Ok(text.to_owned())
    }
}
impl Decode for u64 {
    fn read<C: FnMut() -> bool>(
        d: &mut Reader<'_, '_, C>,
        value: &Value,
        depth: usize,
    ) -> Result<Self> {
        d.work(1, size_of::<u64>(), depth)?;
        value.as_u64().ok_or_else(malformed)
    }
}
impl Decode for u32 {
    fn read<C: FnMut() -> bool>(
        d: &mut Reader<'_, '_, C>,
        value: &Value,
        depth: usize,
    ) -> Result<Self> {
        u32::try_from(u64::read(d, value, depth)?).map_err(|_| malformed())
    }
}
impl<T: Decode> Decode for Option<T> {
    fn read<C: FnMut() -> bool>(
        d: &mut Reader<'_, '_, C>,
        value: &Value,
        depth: usize,
    ) -> Result<Self> {
        d.work(1, 0, depth)?;
        if value.is_null() {
            Ok(None)
        } else {
            T::read(d, value, depth).map(Some)
        }
    }
}
impl<T: Decode> Decode for Vec<T> {
    fn read<C: FnMut() -> bool>(
        d: &mut Reader<'_, '_, C>,
        value: &Value,
        depth: usize,
    ) -> Result<Self> {
        d.work(1, 0, depth)?;
        let values = value.as_array().ok_or_else(malformed)?;
        d.work(values.len() as u64, 0, depth + 1)?;
        d.pay(
            values
                .len()
                .checked_mul(size_of::<T>())
                .ok_or_else(limited)?,
        )?;
        let mut out = Vec::with_capacity(values.len());
        if size_of::<T>() != 0 && out.capacity() != values.len() {
            return Err(limited());
        }
        for value in values {
            out.push(T::read(d, value, depth + 1)?);
        }
        Ok(out)
    }
}
macro_rules! field_value {
    ($d:ident,$value:expr,$depth:expr,$ty:ty,required) => {
        $d.required::<$ty>($value, $depth)
    };
    ($d:ident,$value:expr,$depth:expr,$ty:ty,default) => {
        $d.optional::<$ty>($value, $depth)
    };
    ($d:ident,$value:expr,$depth:expr,$ty:ty,scalar($default:expr)) => {
        match $value {
            Some(v) => <$ty>::read($d, v, $depth),
            None => Ok($default),
        }
    };
}
macro_rules! decode_struct {
    ($ty:path,$test:ident {$($field:ident:($wire:literal,$ft:ty,$mode:ident $(($arg:expr))?),)*}) => {
        impl Decode for $ty {
            fn read<C:FnMut()->bool>(d:&mut Reader<'_, '_, C>,v:&Value,depth:usize)->Result<Self>{
                let [$($field,)*]=d.fields(v,[$($wire,)*],None,depth)?;
                Ok(Self{$($field:field_value!(d,$field,depth+1,$ft,$mode $(($arg))?)?,)*})
            }
        }
    };
}
macro_rules! enum_value {
    ($d:ident,$v:ident,$depth:expr,$variant:ident,$tag:expr) => {{
        let []=$d.fields($v,[],Some($tag),$depth)?; Ok(Self::$variant)
    }};
    ($d:ident,$v:ident,$depth:expr,$variant:ident,$tag:expr,{$($field:ident:($wire:literal,$ft:ty,$mode:ident $(($arg:expr))?),)*}) => {{
        let [$($field,)*]=$d.fields($v,[$($wire,)*],Some($tag),$depth)?;
        Ok(Self::$variant{$($field:field_value!($d,$field,$depth+1,$ft,$mode $(($arg))?)?,)*})
    }};
}
macro_rules! decode_enum {
    ($ty:path,$test:ident,$kind:ident,$tag:literal,$content:literal,{$($wire:literal=>$variant:ident $({$($fields:tt)*})?,)*}) => {
        impl Decode for $ty {
            fn read<C:FnMut()->bool>(d:&mut Reader<'_, '_, C>,v:&Value,depth:usize)->Result<Self>{
                let (name,payload)=d.tag(v,stringify!($kind),$tag,$content,depth)?;
                let cases=0u64 $(+{let _=$wire;1})*;
                d.work(cases,name.len().checked_mul(cases as usize).ok_or_else(limited)?,depth+1)?;
                match name {$($wire=>enum_value!(d,payload,depth,$variant,$tag $(,{$($fields)*})?),)*_=>Err(malformed())}
            }
        }
    };
}
#[path = "grant_json_generated.rs"]
mod generated;

fn decode_grant_value<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    value: &Value,
    max_owned: usize,
) -> Result<ReservedValue<oasis7_wasm_abi::CapabilityGrantV2>> {
    action_reader::qualify_allocations()?;
    ctx.charge_work(1, 0)?;
    let bytes = size_of::<oasis7_wasm_abi::CapabilityGrantV2>();
    if bytes > max_owned {
        return Err(limited());
    }
    let fee = ctx.memory.reserve(bytes, MemoryClass::Ordinary)?;
    let mut reader = Reader {
        ctx,
        fee,
        maximum: max_owned,
    };
    let value = oasis7_wasm_abi::CapabilityGrantV2::read(&mut reader, value, 0)?;
    Ok(reader.fee.retain(value))
}

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Decode existing Grant JSON with the original derived shape/default rules.
    /// The returned graph holds its Ordinary allocation fee until actual drop.
    /// This does not validate hashes, signatures, status, scope or authority.
    pub fn decode_capability_grant_value(
        &mut self,
        value: &Value,
        max_owned: usize,
    ) -> Result<ReservedValue<oasis7_wasm_abi::CapabilityGrantV2>> {
        self.run(|ctx| decode_grant_value(ctx, value, max_owned))
    }

    /// Preserve a legacy DATA predicate where a malformed Grant means absent.
    /// Only the private shape sentinel becomes None. Work is never refunded;
    /// resource, unsupported-layout, cancellation and panic failures stay fatal.
    /// A successful shape decode still grants no authorization or validity.
    pub fn try_decode_capability_grant_value(
        &mut self,
        value: &Value,
        max_owned: usize,
    ) -> Result<Option<ReservedValue<oasis7_wasm_abi::CapabilityGrantV2>>> {
        self.run(|ctx| match decode_grant_value(ctx, value, max_owned) {
            Err(ControlPageError::Invalid("capability grant JSON shape")) => Ok(None),
            result => result.map(Some),
        })
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "grant_json_reader_tests.rs"]
mod tests;
