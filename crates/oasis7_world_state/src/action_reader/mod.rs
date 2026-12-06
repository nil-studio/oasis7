//! Budget-admitted decoding of the existing Action original, never authority.
use super::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    mem::{align_of, size_of},
};

#[derive(Clone, Copy)]
struct Span {
    start: usize,
    end: usize,
}
fn invalid() -> ControlPageError {
    ControlPageError::Invalid("Action original encoding")
}
fn allocation() -> ControlPageError {
    ControlPageError::Invalid("Action original allocation")
}

/// This is a requested-allocation contract for the pinned Global/RawVec and
/// BTree implementation, not allocator metadata, stack or process-RSS metering.
pub(super) fn qualify_allocations() -> Result<()> {
    // serde_json's pinned source has two possible Map backends and two Number
    // representations. These layouts distinguish the actual unified features,
    // including features enabled through a different workspace consumer.
    if env!("O7_ACTION_READER_JSON_QUALIFIED") != "true"
        || env!("O7_ACTION_READER_RUSTC") != "1.96.0"
        || env!("O7_ACTION_READER_RUSTC_COMMIT") != "ac68faa20c58cbccd01ee7208bf3b6e93a7d7f96"
        || !cfg!(target_pointer_width = "64")
        || size_of::<serde_json::Map<String, serde_json::Value>>()
            != size_of::<BTreeMap<String, serde_json::Value>>()
        || align_of::<serde_json::Map<String, serde_json::Value>>()
            != align_of::<BTreeMap<String, serde_json::Value>>()
        || size_of::<serde_json::Number>() != 16
    {
        return Err(ControlPageError::Invalid(
            "unsupported Action allocation contract",
        ));
    }
    Ok(())
}
struct Decoder<'b, 'c, 'io, C> {
    bytes: &'b [u8],
    ctx: &'c mut ControlPageContext<'io, C>,
    fee: MemoryReservation,
    maximum: usize,
}
trait Decode: Sized {
    fn read<C: FnMut() -> bool>(
        d: &mut Decoder<'_, '_, '_, C>,
        s: Span,
        depth: usize,
    ) -> Result<Self>;
    fn read_ignoring<C: FnMut() -> bool>(
        d: &mut Decoder<'_, '_, '_, C>,
        s: Span,
        depth: usize,
        ignore: Option<&str>,
    ) -> Result<Self> {
        if ignore.is_some() {
            return Err(invalid());
        }
        Self::read(d, s, depth)
    }
}
impl<'b, C: FnMut() -> bool> Decoder<'b, '_, '_, C> {
    fn pay(&mut self, n: usize) -> Result<()> {
        if self
            .fee
            .bytes()
            .checked_add(n)
            .is_none_or(|v| v > self.maximum)
        {
            return Err(allocation());
        }
        let mut next = self.ctx.memory.reserve(n, MemoryClass::Ordinary)?;
        self.fee.merge(&mut next).map_err(ControlPageError::Invalid)
    }
    fn work(&mut self, n: usize, depth: usize) -> Result<()> {
        self.ctx.check()?;
        let w = self.ctx.work.as_mut().ok_or(ControlPageError::Poisoned)?;
        if depth > w.max_depth {
            return Err(invalid());
        }
        w.bytes_remaining = w
            .bytes_remaining
            .checked_sub(n as u64)
            .ok_or(ValueTreeError::ResourceLimited("Action decode bytes"))?;
        w.visits_remaining = w
            .visits_remaining
            .checked_sub(1)
            .ok_or(ValueTreeError::ResourceLimited("Action decode visits"))?;
        Ok(())
    }
    fn comparisons(&mut self, count: usize, bytes_each: usize) -> Result<()> {
        self.ctx.check()?;
        let bytes = count.checked_mul(bytes_each).ok_or_else(allocation)?;
        let w = self.ctx.work.as_mut().ok_or(ControlPageError::Poisoned)?;
        w.bytes_remaining = w
            .bytes_remaining
            .checked_sub(bytes as u64)
            .ok_or(ValueTreeError::ResourceLimited("Action comparison bytes"))?;
        w.visits_remaining = w
            .visits_remaining
            .checked_sub(count as u64)
            .ok_or(ValueTreeError::ResourceLimited("Action comparison visits"))?;
        Ok(())
    }
    fn tree_comparisons<K>(&mut self, n: usize, encoded_key: usize) -> Result<()> {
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
    fn head(&mut self, p: usize, depth: usize) -> Result<(u8, u64, usize)> {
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
    fn skip(&mut self, p: usize, depth: usize) -> Result<usize> {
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
    fn scalar(&mut self, s: Span, depth: usize) -> Result<(u8, u64)> {
        let (m, n, end) = self.head(s.start, depth)?;
        if end != s.end {
            return Err(invalid());
        }
        Ok((m, n))
    }
    fn text(&mut self, s: Span, depth: usize) -> Result<&'b str> {
        let (m, n, start) = self.head(s.start, depth)?;
        if m != 3 || start.checked_add(usize::try_from(n).map_err(|_| invalid())?) != Some(s.end) {
            return Err(invalid());
        }
        self.work(s.end - start, depth)?;
        {
            let bytes = self.bytes;
            std::str::from_utf8(&bytes[start..s.end]).map_err(|_| invalid())
        }
    }
    fn named<const N: usize>(
        &mut self,
        s: Span,
        names: [&str; N],
        ignore: Option<&str>,
        depth: usize,
    ) -> Result<[Option<Span>; N]> {
        let (m, n, mut at) = self.head(s.start, depth)?;
        if m != 5 {
            return Err(invalid());
        }
        let mut out = [None; N];
        let mut ignored = false;
        for _ in 0..n {
            let end = self.skip(at, depth + 1)?;
            let key = self.text(Span { start: at, end }, depth + 1)?;
            let key_len = key.len();
            self.comparisons(N + usize::from(ignore.is_some()), key_len)?;
            let key = self.text(Span { start: at, end }, depth + 1)?;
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
                out[i] = Some(Span { start: at, end });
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
    fn fields<const N: usize>(
        &mut self,
        s: Span,
        names: [&str; N],
        ignore: Option<&str>,
        depth: usize,
    ) -> Result<[Option<Span>; N]> {
        self.named(s, names, ignore, depth)
    }
    fn tag(
        &mut self,
        s: Span,
        kind: &str,
        tag: &str,
        content: &str,
        depth: usize,
        ignore: Option<&str>,
    ) -> Result<(StringTag<'b>, Option<Span>, usize)> {
        let (m, _, _) = self.head(s.start, depth)?;
        if kind == "external" {
            if m == 3 {
                let value = self.text(s, depth)?;
                return Ok((StringTag(value), None, depth));
            }
            let (m, n, at) = self.head(s.start, depth)?;
            if m != 5 || n != 1 {
                return Err(invalid());
            }
            let end = self.skip(at, depth + 1)?;
            let data = Span {
                start: end,
                end: s.end,
            };
            let value = self.text(Span { start: at, end }, depth + 1)?;
            return Ok((StringTag(value), Some(data), depth + 1));
        }
        // The tag is copied only into a fixed stack identifier by enum macros.
        // This scan borrows ranges even when canonical data precedes the tag.
        if kind == "adjacent" {
            let [t, p] = self.named(s, [tag, content], ignore, depth)?;
            let value = self.text(t.ok_or_else(invalid)?, depth + 1)?;
            Ok((StringTag(value), p, depth + 1))
        } else {
            let (m, n, mut at) = self.head(s.start, depth)?;
            if m != 5 {
                return Err(invalid());
            }
            let mut found = None;
            for _ in 0..n {
                let ke = self.skip(at, depth + 1)?;
                let key = self.text(Span { start: at, end: ke }, depth + 1)?;
                self.comparisons(1, key.len())?;
                let is_tag = key == tag;
                at = ke;
                let end = self.skip(at, depth + 1)?;
                if is_tag {
                    if found.is_some() {
                        return Err(invalid());
                    }
                    found = Some(Span { start: at, end });
                }
                at = end;
            }
            if at != s.end {
                return Err(invalid());
            }
            let value = self.text(found.ok_or_else(invalid)?, depth + 1)?;
            Ok((StringTag(value), Some(s), depth))
        }
    }
    fn required<T: Decode>(&mut self, s: Option<Span>, depth: usize) -> Result<T> {
        T::read(self, s.ok_or_else(invalid)?, depth)
    }
    fn optional<T: Decode + Default>(&mut self, s: Option<Span>, depth: usize) -> Result<T> {
        match s {
            Some(s) => T::read(self, s, depth),
            None => {
                self.work(0, depth)?;
                Ok(T::default())
            }
        }
    }
    fn signatures(&mut self, s: Option<Span>, depth: usize) -> Result<BTreeMap<String, String>> {
        let s = s.ok_or_else(invalid)?;
        let (m, n, _) = self.head(s.start, depth)?;
        if m != 5 || n > 32 {
            return Err(invalid());
        }
        BTreeMap::read(self, s, depth)
    }
}
struct StringTag<'a>(&'a str);

macro_rules! field_value {
    ($d:ident,$s:expr,$depth:expr,$ty:ty,required) => {
        $d.required::<$ty>($s, $depth)
    };
    ($d:ident,$s:expr,$depth:expr,$ty:ty,default) => {
        $d.optional::<$ty>($s, $depth)
    };
    ($d:ident,$s:expr,$depth:expr,$ty:ty,unique_signatures) => {
        $d.signatures($s, $depth)
    };
    ($d:ident,$s:expr,$depth:expr,$ty:ty,scalar($value:expr)) => {
        match $s {
            Some(s) => <$ty>::read($d, s, $depth),
            None => Ok($value),
        }
    };
}
#[cfg(test)]
pub(super) fn each_world_event_body_fixture(f: impl FnMut(crate::world_event::WorldEventBody)) {
    <crate::world_event::WorldEventBody as Fixture>::each(f);
}
#[cfg(test)]
trait Fixture: Sized {
    fn fixture() -> Self;
    fn each(mut f: impl FnMut(Self)) {
        f(Self::fixture());
    }
}
#[cfg(test)]
macro_rules! variant_fixture {
    ($variant:ident)=>{Self::$variant};
    ($variant:ident ($ft:ty))=>{Self::$variant(<$ft as Fixture>::fixture())};
    ($variant:ident {$($field:ident:($wire:literal,$ft:ty,$mode:ident $(($arg:expr))?),)*})=>{Self::$variant{$($field:<$ft as Fixture>::fixture(),)*}};
}
#[cfg(test)]
macro_rules! first_fixture {
    ({$first:ident $({$($fields:tt)*})? $(($tuple:ty))?, $($rest:tt)*})=>{variant_fixture!($first $({$($fields)*})? $(($tuple))?)};
}
// The single source generic wrapper uses the same field visitor as concrete
// structs. Concrete argument fixtures are reached through their owning roots.
macro_rules! decode_generic_struct {
    ($($ty:ident)::+, $param:ident {$($field:ident:($wire:literal,$ft:ty,$mode:ident $(($arg:expr))?),)*})=>{
        impl<$param: Decode> Decode for $($ty)::+<$param> {
            fn read<C:FnMut()->bool>(d:&mut Decoder<'_, '_, '_, C>,s:Span,depth:usize)->Result<Self>{
                let [$($field,)*]=d.fields(s,[$($wire,)*],None,depth)?;
                Ok(Self{$($field:field_value!(d,$field,depth+1,$ft,$mode $(($arg))?)?,)*})
            }
        }
        #[cfg(test)] impl<$param:Fixture> Fixture for $($ty)::+<$param> {
            fn fixture()->Self {Self{$($field:<$ft as Fixture>::fixture(),)*}}
        }
    };
}
macro_rules! decode_flattened_struct {
    ($ty:path, $test:ident {
        $field:ident:($wire:literal,$ft:ty,$mode:ident $(($arg:expr))?),
        $flat:ident:($child:ty,$tag:literal,$content:literal)
    })=>{
        impl Decode for $ty {
            fn read<C:FnMut()->bool>(d:&mut Decoder<'_, '_, '_, C>,s:Span,depth:usize)->Result<Self>{
                let [$field,_,_]=d.fields(s,[$wire,$tag,$content],None,depth)?;
                Ok(Self {
                    $field:field_value!(d,$field,depth+1,$ft,$mode $(($arg))?)?,
                    $flat:<$child as Decode>::read_ignoring(d,s,depth,Some($wire))?,
                })
            }
        }
        #[cfg(test)] impl Fixture for $ty {
            fn fixture()->Self { Self { $field:<$ft as Fixture>::fixture(), $flat:<$child as Fixture>::fixture() } }
            fn each(mut f:impl FnMut(Self)) { <$child as Fixture>::each(|value| f(Self { $field:<$ft as Fixture>::fixture(), $flat:value })); }
        }
        #[cfg(test)] #[test] fn $test(){<$ty as Fixture>::each(crate::control_page_cbor::action_reader::tests::roundtrip);}
    };
}
macro_rules! decode_struct {
    ($ty:path, $test:ident {$($field:ident:($wire:literal,$ft:ty,$mode:ident $(($arg:expr))?),)*})=>{
        impl Decode for $ty {
            fn read<C:FnMut()->bool>(d:&mut Decoder<'_, '_, '_, C>,s:Span,depth:usize)->Result<Self>{
                let [$($field,)*]=d.fields(s,[$($wire,)*],None,depth)?;
                Ok(Self{$($field:field_value!(d,$field,depth+1,$ft,$mode $(($arg))?)?,)*})
            }
        }
        #[cfg(test)] impl Fixture for $ty {
            fn fixture()->Self {Self{$($field:<$ft as Fixture>::fixture(),)*}}
        }
        #[cfg(test)] #[test] fn $test(){<$ty as Fixture>::each(crate::control_page_cbor::action_reader::tests::roundtrip);}
    };
}
macro_rules! enum_value {
    ($d:ident,$s:expr,$depth:expr,$variant:ident,$ignore:expr,($ft:ty))=>{
        { let _ = $ignore; Ok(Self::$variant(<$ft as Decode>::read($d,$s.ok_or_else(invalid)?,$depth)?)) }
    };
    ($d:ident,$s:expr,$depth:expr,$variant:ident,$ignore:expr)=>{{if let Some(s)=$s{let []=$d.fields(s,[],$ignore,$depth)?;}Ok(Self::$variant)}};
    ($d:ident,$s:expr,$depth:expr,$variant:ident,$ignore:expr,{$($field:ident:($wire:literal,$ft:ty,$mode:ident $(($arg:expr))?),)*})=>{{
        let [$($field,)*]=$d.fields($s.ok_or_else(invalid)?,[$($wire,)*],$ignore,$depth)?;
        Ok(Self::$variant{$($field:field_value!($d,$field,$depth+1,$ft,$mode $(($arg))?)?,)*})
    }};
}
macro_rules! decode_enum {
    ($ty:path,$test:ident,$kind:ident,$tag:literal,$content:literal,{$($wire:literal=>$variant:ident $({$($fields:tt)*})? $(($tuple:ty))?,)*})=>{
        impl Decode for $ty {
            fn read<C:FnMut()->bool>(d:&mut Decoder<'_, '_, '_, C>,s:Span,depth:usize)->Result<Self>{
                Self::read_ignoring(d,s,depth,None)
            }
            fn read_ignoring<C:FnMut()->bool>(d:&mut Decoder<'_, '_, '_, C>,s:Span,depth:usize,outer_ignore:Option<&str>)->Result<Self>{
                // No owned tag String: matching this bounded stack copy ends
                // the immutable input borrow before nested mutable decoding.
                let (name,payload,pdepth)=d.tag(s,stringify!($kind),$tag,$content,depth,outer_ignore)?;
                let mut tag=[0u8;128];let len=name.0.len();if len>tag.len(){return Err(invalid())}
                let cases:usize=0 $(+{let _=$wire;1})*;
                d.comparisons(cases,len)?;d.work(len,depth)?;
                tag[..len].copy_from_slice(name.0.as_bytes());
                let name=std::str::from_utf8(&tag[..len]).map_err(|_|invalid())?;
                let ignore=if stringify!($kind)=="internal"{Some($tag)}else{None};
                match name {$($wire=>enum_value!(d,payload,pdepth,$variant,ignore $(,{$($fields)*})? $(,($tuple))?),)*_=>Err(invalid())}
            }
        }
        #[cfg(test)] impl Fixture for $ty {
            fn fixture()->Self {first_fixture!({$($variant $({$($fields)*})? $(($tuple))?,)*})}
            fn each(mut f:impl FnMut(Self)) {$(f(variant_fixture!($variant $({$($fields)*})? $(($tuple))?));)*}
        }
        #[cfg(test)] #[test] fn $test(){<$ty as Fixture>::each(crate::control_page_cbor::action_reader::tests::roundtrip);}
    };
}
macro_rules! integer {
    ($($t:ty),*)=>{$(impl Decode for $t {
        fn read<C:FnMut()->bool>(d:&mut Decoder<'_, '_, '_, C>,s:Span,depth:usize)->Result<Self>{
            let (m,n)=d.scalar(s,depth)?;let n=match m{0=>i128::from(n),1=>-1-i128::from(n),_=>return Err(invalid())};
            Self::try_from(n).map_err(|_|invalid())
        }
    })*};
}
integer!(u8, u16, u32, u64, usize, i8, i16, i32, i64);
impl Decode for bool {
    fn read<C: FnMut() -> bool>(
        d: &mut Decoder<'_, '_, '_, C>,
        s: Span,
        depth: usize,
    ) -> Result<Self> {
        match d.scalar(s, depth)? {
            (7, 20) => Ok(false),
            (7, 21) => Ok(true),
            _ => Err(invalid()),
        }
    }
}
impl Decode for String {
    fn read<C: FnMut() -> bool>(
        d: &mut Decoder<'_, '_, '_, C>,
        s: Span,
        depth: usize,
    ) -> Result<Self> {
        let (major, n, start) = d.head(s.start, depth)?;
        let n = usize::try_from(n).map_err(|_| invalid())?;
        if major != 3 || start.checked_add(n) != Some(s.end) {
            return Err(invalid());
        }
        // Validate and copy are separate full byte passes, both prepaid.
        d.comparisons(2, n)?;
        let raw = d.bytes;
        let text = std::str::from_utf8(&raw[start..s.end]).map_err(|_| invalid())?;
        d.pay(n)?;
        let mut value = String::new();
        value.try_reserve_exact(n).map_err(|_| allocation())?;
        value.push_str(text);
        Ok(value)
    }
}
impl<T: Decode> Decode for Option<T> {
    fn read<C: FnMut() -> bool>(
        d: &mut Decoder<'_, '_, '_, C>,
        s: Span,
        depth: usize,
    ) -> Result<Self> {
        if d.bytes.get(s.start) == Some(&0xf6) && s.end == s.start + 1 {
            d.work(1, depth)?;
            Ok(None)
        } else {
            T::read(d, s, depth).map(Some)
        }
    }
}
impl<T: Decode> Decode for Box<T> {
    fn read<C: FnMut() -> bool>(
        d: &mut Decoder<'_, '_, '_, C>,
        s: Span,
        depth: usize,
    ) -> Result<Self> {
        d.pay(size_of::<T>())?;
        T::read(d, s, depth).map(Box::new)
    }
}
impl<T: Decode> Decode for Vec<T> {
    fn read<C: FnMut() -> bool>(
        d: &mut Decoder<'_, '_, '_, C>,
        s: Span,
        depth: usize,
    ) -> Result<Self> {
        let (m, n, mut at) = d.head(s.start, depth)?;
        if m != 4 {
            return Err(invalid());
        }
        let n = usize::try_from(n).map_err(|_| invalid())?;
        d.pay(n.checked_mul(size_of::<T>()).ok_or_else(allocation)?)?;
        let mut out = Vec::new();
        out.try_reserve_exact(n).map_err(|_| allocation())?;
        for _ in 0..n {
            let end = d.skip(at, depth + 1)?;
            out.push(T::read(d, Span { start: at, end }, depth + 1)?);
            at = end;
        }
        if at != s.end {
            return Err(invalid());
        }
        Ok(out)
    }
}
impl<T: Decode, const N: usize> Decode for [T; N] {
    fn read<C: FnMut() -> bool>(
        d: &mut Decoder<'_, '_, '_, C>,
        s: Span,
        depth: usize,
    ) -> Result<Self> {
        let (m, n, mut at) = d.head(s.start, depth)?;
        if m != 4 || n != N as u64 {
            return Err(invalid());
        }
        let mut out: [Option<T>; N] = std::array::from_fn(|_| None);
        for item in &mut out {
            let end = d.skip(at, depth + 1)?;
            *item = Some(T::read(d, Span { start: at, end }, depth + 1)?);
            at = end;
        }
        if at != s.end {
            return Err(invalid());
        }
        Ok(out.map(|v| v.expect("all fixed array slots decoded")))
    }
}
pub(super) fn tree_charge<K, V>(n: usize) -> Result<usize> {
    oasis7_proto::memory_budget::requested_btree_bytes::<K, V>(n).ok_or_else(allocation)
}
impl<K: Decode + Ord, V: Decode> Decode for BTreeMap<K, V> {
    fn read<C: FnMut() -> bool>(
        d: &mut Decoder<'_, '_, '_, C>,
        s: Span,
        depth: usize,
    ) -> Result<Self> {
        let (m, n, mut at) = d.head(s.start, depth)?;
        if m != 5 {
            return Err(invalid());
        }
        let n = usize::try_from(n).map_err(|_| invalid())?;
        d.pay(tree_charge::<K, V>(n)?)?;
        let mut out = Self::new();
        for _ in 0..n {
            let end = d.skip(at, depth + 1)?;
            let key_bytes = end - at;
            let k = K::read(d, Span { start: at, end }, depth + 1)?;
            at = end;
            let end = d.skip(at, depth + 1)?;
            let v = V::read(d, Span { start: at, end }, depth + 1)?;
            at = end;
            d.tree_comparisons::<K>(n, key_bytes)?;
            if out.insert(k, v).is_some() {
                return Err(invalid());
            }
        }
        if at != s.end {
            return Err(invalid());
        }
        Ok(out)
    }
}
impl<T: Decode + Ord> Decode for BTreeSet<T> {
    fn read<C: FnMut() -> bool>(
        d: &mut Decoder<'_, '_, '_, C>,
        s: Span,
        depth: usize,
    ) -> Result<Self> {
        let (m, n, mut at) = d.head(s.start, depth)?;
        if m != 4 {
            return Err(invalid());
        }
        let n = usize::try_from(n).map_err(|_| invalid())?;
        d.pay(tree_charge::<T, ()>(n)?)?;
        let mut out = Self::new();
        for _ in 0..n {
            let end = d.skip(at, depth + 1)?;
            let key_bytes = end - at;
            let v = T::read(d, Span { start: at, end }, depth + 1)?;
            at = end;
            d.tree_comparisons::<T>(n, key_bytes)?;
            if !out.insert(v) {
                return Err(invalid());
            }
        }
        if at != s.end {
            return Err(invalid());
        }
        Ok(out)
    }
}
fn half(v: u16) -> f64 {
    let sign = if v & 0x8000 == 0 { 1.0 } else { -1.0 };
    let e = (v >> 10) & 31;
    let m = v & 1023;
    match e {
        0 => sign * f64::from(m) * 2f64.powi(-24),
        31 => {
            if m == 0 {
                sign * f64::INFINITY
            } else {
                f64::NAN
            }
        }
        _ => sign * (1.0 + f64::from(m) / 1024.0) * 2f64.powi(i32::from(e) - 15),
    }
}
impl Decode for f64 {
    fn read<C: FnMut() -> bool>(
        d: &mut Decoder<'_, '_, '_, C>,
        s: Span,
        depth: usize,
    ) -> Result<Self> {
        let (m, n) = d.scalar(s, depth)?;
        match (m, d.bytes[s.start] & 31) {
            (0, _) => Ok(n as f64),
            (1, _) => Ok((-1i128 - i128::from(n)) as f64),
            (7, 25) => Ok(half(n as u16)),
            (7, 26) => Ok(f64::from(f32::from_bits(n as u32))),
            (7, 27) => Ok(f64::from_bits(n)),
            _ => Err(invalid()),
        }
    }
}
impl Decode for f32 {
    fn read<C: FnMut() -> bool>(
        d: &mut Decoder<'_, '_, '_, C>,
        s: Span,
        depth: usize,
    ) -> Result<Self> {
        f64::read(d, s, depth).map(|v| v as f32)
    }
}
impl Decode for serde_json::Value {
    fn read<C: FnMut() -> bool>(
        d: &mut Decoder<'_, '_, '_, C>,
        s: Span,
        depth: usize,
    ) -> Result<Self> {
        use serde_json::Value;
        let (m, n, _) = d.head(s.start, depth)?;
        match m {
            0 => Ok(Value::Number(n.into())),
            1 => {
                let n = i64::try_from(-1 - i128::from(n)).map_err(|_| invalid())?;
                Ok(Value::Number(n.into()))
            }
            3 => String::read(d, s, depth).map(Value::String),
            4 => Vec::read(d, s, depth).map(Value::Array),
            5 => {
                let values = BTreeMap::<String, Value>::read(d, s, depth)?;
                let mut out = serde_json::Map::new();
                // A second tree is live during conversion, and must be paid
                // before its first insertion; the first tree keeps its charge.
                d.pay(tree_charge::<String, Value>(values.len())?)?;
                let n = values.len();
                for (k, v) in values {
                    d.tree_comparisons::<String>(n, k.len())?;
                    out.insert(k, v);
                }
                Ok(Value::Object(out))
            }
            7 => match d.bytes[s.start] & 31 {
                20 => Ok(Value::Bool(false)),
                21 => Ok(Value::Bool(true)),
                22 => Ok(Value::Null),
                _ => serde_json::Number::from_f64(f64::read(d, s, depth)?)
                    .map(Value::Number)
                    .ok_or_else(invalid),
            },
            _ => Err(invalid()),
        }
    }
}
impl Decode for oasis7_agent_api::world_action::MaterialLedgerId {
    fn read<C: FnMut() -> bool>(
        d: &mut Decoder<'_, '_, '_, C>,
        s: Span,
        depth: usize,
    ) -> Result<Self> {
        let (major, n, start) = d.head(s.start, depth)?;
        if major != 3
            || start.checked_add(usize::try_from(n).map_err(|_| invalid())?) != Some(s.end)
        {
            return Err(invalid());
        }
        let n = s.end - start;
        d.work(n, depth)?;
        let raw = d.bytes;
        let value = std::str::from_utf8(&raw[start..s.end]).map_err(|_| invalid())?;
        d.comparisons(1, n.min(5))?;
        if value == "world" {
            return Ok(Self::World);
        }
        let mut selected = None;
        for (kind, prefix) in [(0, "agent:"), (1, "site:"), (2, "factory:")] {
            d.comparisons(1, n.min(prefix.len()))?;
            if let Some(rest) = value.strip_prefix(prefix) {
                selected = Some((kind, rest));
                break;
            }
        }
        let (kind, rest) = selected.ok_or_else(invalid)?;
        d.work(rest.len(), depth)?;
        if rest.trim().is_empty() {
            return Err(invalid());
        }
        d.work(rest.len(), depth)?;
        d.pay(rest.len())?;
        let mut suffix = String::new();
        suffix
            .try_reserve_exact(rest.len())
            .map_err(|_| allocation())?;
        suffix.push_str(rest);
        Ok(match kind {
            0 => Self::Agent(suffix),
            1 => Self::Site(suffix),
            _ => Self::Factory(suffix),
        })
    }
}

impl Decode for oasis7_agent_api::game::DecimalU64 {
    fn read<C: FnMut() -> bool>(
        d: &mut Decoder<'_, '_, '_, C>,
        s: Span,
        depth: usize,
    ) -> Result<Self> {
        let text = d.text(s, depth)?;
        d.comparisons(2, text.len())?;
        let text = d.text(s, depth)?;
        if text.is_empty()
            || (text.len() > 1 && text.starts_with('0'))
            || !text.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(invalid());
        }
        Ok(Self(text.parse::<u64>().map_err(|_| invalid())?))
    }
}
#[cfg(test)]
impl Fixture for oasis7_agent_api::game::DecimalU64 {
    fn fixture() -> Self {
        Self(0)
    }
}

mod generated;
/// Internal move-only original: typed children always die before their fee.
pub(super) struct PaidAction<T = ActionEnvelope> {
    value: Option<T>,
    fee: MemoryReservation,
}
impl<T> PaidAction<T> {
    pub(super) fn value(&self) -> &T {
        self.value.as_ref().expect("owned Action")
    }
    pub(super) fn retain(self) -> ReservedValue<T> {
        let Self { value, fee } = self;
        fee.retain(value.expect("owned Action"))
    }
    pub(super) fn insert(
        mut self,
        key: String,
        values: &mut BTreeMap<String, T>,
        fee: &mut MemoryReservation,
    ) -> Result<()> {
        if values.contains_key(&key) {
            return Err(ControlPageError::Invalid("duplicate snapshot map key"));
        }
        fee.merge(&mut self.fee)
            .map_err(ControlPageError::Invalid)?;
        values.insert(key, self.value.take().expect("owned original"));
        Ok(())
    }
    pub(super) fn append(mut self, values: &mut Vec<T>, fee: &mut MemoryReservation) -> Result<()> {
        if values.len() == values.capacity() {
            return Err(allocation());
        }
        fee.merge(&mut self.fee)
            .map_err(ControlPageError::Invalid)?;
        values.push(self.value.take().expect("owned Action"));
        Ok(())
    }
}
pub(super) fn decode<C: FnMut() -> bool>(
    bytes: &[u8],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<ActionEnvelope>> {
    Ok(decode_owned(bytes, ctx, usize::MAX)?.retain())
}
pub(super) fn decode_owned<C: FnMut() -> bool>(
    bytes: &[u8],
    ctx: &mut ControlPageContext<'_, C>,
    maximum: usize,
) -> Result<PaidAction> {
    decode_typed_owned(bytes, ctx, maximum)
}
pub(super) fn decode_effect_owned<C: FnMut() -> bool>(
    bytes: &[u8],
    ctx: &mut ControlPageContext<'_, C>,
    maximum: usize,
) -> Result<PaidAction<crate::effect::EffectIntent>> {
    decode_typed_owned(bytes, ctx, maximum)
}
pub(super) fn decode_link_owned<C: FnMut() -> bool>(
    bytes: &[u8],
    ctx: &mut ControlPageContext<'_, C>,
    maximum: usize,
) -> Result<PaidAction<crate::capability_authorization::CapabilityEffectReceiptLink>> {
    decode_typed_owned(bytes, ctx, maximum)
}
pub(super) fn decode_world_event_owned<C: FnMut() -> bool>(
    bytes: &[u8],
    ctx: &mut ControlPageContext<'_, C>,
    maximum: usize,
) -> Result<PaidAction<crate::world_event::WorldEvent>> {
    decode_typed_owned(bytes, ctx, maximum)
}
fn decode_typed_owned<T: Decode + Serialize, C: FnMut() -> bool>(
    bytes: &[u8],
    ctx: &mut ControlPageContext<'_, C>,
    maximum: usize,
) -> Result<PaidAction<T>> {
    qualify_allocations()?;
    ctx.preflight(bytes)?;
    if size_of::<T>() > maximum {
        return Err(allocation());
    }
    let fee = ctx.memory.reserve(size_of::<T>(), MemoryClass::Ordinary)?;
    let mut d = Decoder {
        bytes,
        ctx,
        fee,
        maximum,
    };
    let value = T::read(
        &mut d,
        Span {
            start: 0,
            end: bytes.len(),
        },
        0,
    )?;
    compare(d.ctx, &value, bytes)?;
    Ok(PaidAction {
        value: Some(value),
        fee: d.fee,
    })
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod world_event_tests;
