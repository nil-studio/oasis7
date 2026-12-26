//! Native shared Action seed; transition owner #8335, consumer #8336/#8337.
//! Only repository-reviewed Proto roots may use this composition seam.
use oasis7_proto::budgeted_cbor::{
    CborSpan as Span, DecodeError, DecodeFrame, DecodeResult as Result,
};
use std::collections::{BTreeMap, BTreeSet};

mod sealed {
    pub trait Sealed: Sized {
        fn fixture() -> Self;
        fn each(mut f: impl FnMut(Self)) {
            f(Self::fixture());
        }
    }
}
use sealed::Sealed as Fixture;

/// Sealed native seed for the existing owner types. This is not an extension
/// point for arbitrary Deserialize implementations or execution authority.
pub trait ActionSeedDecode: sealed::Sealed {
    fn read_in_frame(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> Result<Self>;
    fn read_ignoring_in_frame(
        d: &mut DecodeFrame<'_, '_>,
        s: Span,
        depth: usize,
        ignore: Option<&str>,
    ) -> Result<Self> {
        if ignore.is_some() {
            return Err(DecodeError::Invalid);
        }
        Self::read_in_frame(d, s, depth)
    }
    #[doc(hidden)]
    fn minimal_seed_fixture() -> Self {
        Self::fixture()
    }
}
fn invalid() -> DecodeError {
    DecodeError::Invalid
}
fn allocation() -> DecodeError {
    DecodeError::Memory
}
trait Fields {
    fn required<T: ActionSeedDecode>(&mut self, span: Option<Span>, depth: usize) -> Result<T>;
    fn optional<T: ActionSeedDecode + Default>(
        &mut self,
        span: Option<Span>,
        depth: usize,
    ) -> Result<T>;
    fn signatures(&mut self, span: Option<Span>, depth: usize) -> Result<BTreeMap<String, String>>;
}
impl Fields for DecodeFrame<'_, '_> {
    fn required<T: ActionSeedDecode>(&mut self, span: Option<Span>, depth: usize) -> Result<T> {
        T::read_in_frame(self, span.ok_or_else(invalid)?, depth)
    }
    fn optional<T: ActionSeedDecode + Default>(
        &mut self,
        span: Option<Span>,
        depth: usize,
    ) -> Result<T> {
        match span {
            Some(s) => T::read_in_frame(self, s, depth),
            None => {
                self.work(0, depth)?;
                Ok(T::default())
            }
        }
    }
    fn signatures(&mut self, span: Option<Span>, depth: usize) -> Result<BTreeMap<String, String>> {
        use oasis7_agent_api::world_action::{
            GOVERNANCE_SIGNATURE_LIMIT, governance_signature_slot_allowed,
        };
        let s = span.ok_or_else(invalid)?;
        let (major, n, mut at) = self.head(s.start(), depth)?;
        let n = usize::try_from(n).map_err(|_| invalid())?;
        if major != 5 || n > GOVERNANCE_SIGNATURE_LIMIT {
            return Err(invalid());
        }
        self.pay(tree_charge::<String, String>(n)?)?;
        let mut result = BTreeMap::new();
        for _ in 0..n {
            let end = self.skip(at, depth + 1)?;
            if end > s.end() {
                return Err(invalid());
            }
            let key_bytes = end - at;
            let key = self.string(self.span(at, end)?, depth + 1)?;
            at = end;
            let end = self.skip(at, depth + 1)?;
            if end > s.end() {
                return Err(invalid());
            }
            self.tree_comparisons::<String>(n, key_bytes)?;
            if !governance_signature_slot_allowed(result.len(), result.contains_key(&key)) {
                return Err(invalid());
            }
            let value = self.string(self.span(at, end)?, depth + 1)?;
            self.tree_comparisons::<String>(n, key_bytes)?;
            result.insert(key, value);
            at = end;
        }
        if at != s.end() {
            return Err(invalid());
        }
        Ok(result)
    }
}
fn tree_charge<K, V>(n: usize) -> Result<usize> {
    oasis7_proto::memory_budget::requested_btree_bytes::<K, V>(n).ok_or_else(allocation)
}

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
    ($d:ident,$s:expr,$depth:expr,$ty:ty,text_default($value:expr)) => {
        match $s {
            Some(s) => <$ty>::read_in_frame($d, s, $depth),
            None => {
                let text: &str = $value;
                $d.work(text.len(), $depth)?;
                $d.pay(text.len())?;
                let mut value = String::new();
                value
                    .try_reserve_exact(text.len())
                    .map_err(|_| allocation())?;
                if value.capacity() != text.len() {
                    return Err(allocation());
                }
                value.push_str(text);
                Ok(value)
            }
        }
    };
    ($d:ident,$s:expr,$depth:expr,$ty:ty,scalar($value:expr)) => {
        match $s {
            Some(s) => <$ty>::read_in_frame($d, s, $depth),
            None => Ok($value),
        }
    };
}
macro_rules! variant_fixture {
    ($variant:ident)=>{Self::$variant};
    ($variant:ident ($ft:ty))=>{Self::$variant(<$ft as Fixture>::fixture())};
    ($variant:ident {$($field:ident:($wire:literal,$ft:ty,$mode:ident $(($arg:expr))?),)*})=>{Self::$variant{$($field:<$ft as Fixture>::fixture(),)*}};
}
macro_rules! first_fixture {
    ({$first:ident $({$($fields:tt)*})? $(($tuple:ty))?, $($rest:tt)*})=>{variant_fixture!($first $({$($fields)*})? $(($tuple))?)};
}
// The single source generic wrapper uses the same field visitor as concrete
// structs. Concrete argument fixtures are reached through their owning roots.
macro_rules! decode_struct {
    ($ty:path, $test:ident {$($field:ident:($wire:literal,$ft:ty,$mode:ident $(($arg:expr))?),)*})=>{
        impl ActionSeedDecode for $ty {
            fn read_in_frame(d:&mut DecodeFrame<'_, '_>,s:Span,depth:usize)->Result<Self>{
                let [$($field,)*]=d.fields(s,[$($wire,)*],None,depth)?;
                Ok(Self{$($field:field_value!(d,$field,depth+1,$ft,$mode $(($arg))?)?,)*})
            }
        }
        impl sealed::Sealed for $ty {
            fn fixture()->Self {Self{$($field:<$ft as Fixture>::fixture(),)*}}
        }
        #[cfg(test)] #[test] fn $test(){<$ty as Fixture>::each(crate::action_seed::tests::roundtrip);}
    };
}
// A transparent String wrapper uses the exact same span and prepaid String
// construction, with no extra wire container or allocating conversion.
macro_rules! decode_transparent_string {
    ($ty:path, $test:ident) => {
        impl ActionSeedDecode for $ty {
            fn read_in_frame(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> Result<Self> {
                String::read_in_frame(d, s, depth).map(Self)
            }
        }
        impl sealed::Sealed for $ty {
            fn fixture() -> Self {
                Self(String::fixture())
            }
        }
        #[cfg(test)]
        #[test]
        fn $test() {
            crate::action_seed::tests::roundtrip(<$ty as Fixture>::fixture());
        }
    };
}
macro_rules! decode_generic_struct {
    ($($ty:ident)::+, $param:ident {$($field:ident:($wire:literal,$ft:ty,$mode:ident $(($arg:expr))?),)*})=>{
        impl<$param: ActionSeedDecode> ActionSeedDecode for $($ty)::+<$param> {
            fn read_in_frame(d:&mut DecodeFrame<'_, '_>,s:Span,depth:usize)->Result<Self>{
                let [$($field,)*]=d.fields(s,[$($wire,)*],None,depth)?;
                Ok(Self{$($field:field_value!(d,$field,depth+1,$ft,$mode $(($arg))?)?,)*})
            }
        }
        impl<$param: Fixture> sealed::Sealed for $($ty)::+<$param> {
            fn fixture()->Self {Self{$($field:<$ft as Fixture>::fixture(),)*}}
        }
    };
}
macro_rules! enum_value {
    ($d:ident,$s:expr,$depth:expr,$variant:ident,$ignore:expr,($ft:ty))=>{
        { let _ = $ignore; Ok(Self::$variant(<$ft as ActionSeedDecode>::read_in_frame($d,$s.ok_or_else(invalid)?,$depth)?)) }
    };
    ($d:ident,$s:expr,$depth:expr,$variant:ident,$ignore:expr)=>{{if let Some(s)=$s{let []=$d.fields(s,[],$ignore,$depth)?;}Ok(Self::$variant)}};
    ($d:ident,$s:expr,$depth:expr,$variant:ident,$ignore:expr,{$($field:ident:($wire:literal,$ft:ty,$mode:ident $(($arg:expr))?),)*})=>{{
        let [$($field,)*]=$d.fields($s.ok_or_else(invalid)?,[$($wire,)*],$ignore,$depth)?;
        Ok(Self::$variant{$($field:field_value!($d,$field,$depth+1,$ft,$mode $(($arg))?)?,)*})
    }};
}
macro_rules! decode_enum {
    ($ty:path,$test:ident,$kind:ident,$tag:literal,$content:literal,{$($wire:literal=>$variant:ident $({$($fields:tt)*})? $(($tuple:ty))?,)*})=>{
        impl ActionSeedDecode for $ty {
            fn read_in_frame(d:&mut DecodeFrame<'_, '_>,s:Span,depth:usize)->Result<Self>{
                Self::read_ignoring_in_frame(d,s,depth,None)
            }
            fn read_ignoring_in_frame(d:&mut DecodeFrame<'_, '_>,s:Span,depth:usize,outer_ignore:Option<&str>)->Result<Self>{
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
        impl sealed::Sealed for $ty {
            fn fixture()->Self {first_fixture!({$($variant $({$($fields)*})? $(($tuple))?,)*})}
            fn each(mut f:impl FnMut(Self)) {$(f(variant_fixture!($variant $({$($fields)*})? $(($tuple))?));)*}
        }
        #[cfg(test)] #[test] fn $test(){<$ty as Fixture>::each(crate::action_seed::tests::roundtrip);}
    };
}

macro_rules! integers {
    ($($t:ty),*) => {$(impl ActionSeedDecode for $t {
        fn read_in_frame(d:&mut DecodeFrame<'_, '_>,s:Span,depth:usize)->Result<Self>{d.integer(s,depth)}
    })*};
}
integers!(u8, u16, u32, u64, usize, i8, i16, i32, i64);
impl ActionSeedDecode for u128 {
    fn read_in_frame(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> Result<Self> {
        if d.bytes(s)?.first().is_some_and(|byte| (byte >> 5) == 3) {
            d.decimal_u128(s, depth)
        } else {
            d.u128_scalar(s, depth)
        }
    }
}
impl ActionSeedDecode for bool {
    fn read_in_frame(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> Result<Self> {
        d.boolean(s, depth)
    }
}
impl ActionSeedDecode for String {
    fn read_in_frame(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> Result<Self> {
        d.string(s, depth)
    }
}
impl<T: ActionSeedDecode> ActionSeedDecode for Option<T> {
    fn read_in_frame(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> Result<Self> {
        if d.null(s, depth)? {
            Ok(None)
        } else {
            T::read_in_frame(d, s, depth).map(Some)
        }
    }
}
impl<T: ActionSeedDecode> ActionSeedDecode for Box<T> {
    fn read_in_frame(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> Result<Self> {
        d.boxed(s, depth, T::read_in_frame)
    }
}
impl<T: ActionSeedDecode> ActionSeedDecode for Vec<T> {
    fn read_in_frame(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> Result<Self> {
        d.sequence(s, depth, T::read_in_frame)
    }
}
impl<T: ActionSeedDecode, const N: usize> ActionSeedDecode for [T; N] {
    fn read_in_frame(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> Result<Self> {
        d.fixed_array(s, depth, T::read_in_frame)
    }
}
impl<K: ActionSeedDecode + Ord, V: ActionSeedDecode> ActionSeedDecode for BTreeMap<K, V> {
    fn read_in_frame(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> Result<Self> {
        d.ordered_map(s, depth, K::read_in_frame, V::read_in_frame)
    }
}
impl<T: ActionSeedDecode + Ord> ActionSeedDecode for BTreeSet<T> {
    fn read_in_frame(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> Result<Self> {
        d.ordered_set(s, depth, T::read_in_frame)
    }
}
impl ActionSeedDecode for f64 {
    fn read_in_frame(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> Result<Self> {
        d.floating(s, depth)
    }
}
impl ActionSeedDecode for f32 {
    fn read_in_frame(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> Result<Self> {
        d.floating(s, depth).map(|v| v as f32)
    }
}

impl ActionSeedDecode for serde_json::Value {
    fn read_in_frame(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> Result<Self> {
        use serde_json::Value;
        let (m, n, _) = d.head(s.start(), depth)?;
        match m {
            0 => Ok(Value::Number(n.into())),
            1 => {
                let n = i64::try_from(-1 - i128::from(n)).map_err(|_| invalid())?;
                Ok(Value::Number(n.into()))
            }
            3 => String::read_in_frame(d, s, depth).map(Value::String),
            4 => Vec::read_in_frame(d, s, depth).map(Value::Array),
            5 => {
                let values = BTreeMap::<String, Value>::read_in_frame(d, s, depth)?;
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
            7 => match d.bytes(s)?[0] & 31 {
                20 => Ok(Value::Bool(false)),
                21 => Ok(Value::Bool(true)),
                22 => Ok(Value::Null),
                _ => serde_json::Number::from_f64(f64::read_in_frame(d, s, depth)?)
                    .map(Value::Number)
                    .ok_or_else(invalid),
            },
            _ => Err(invalid()),
        }
    }
}

impl ActionSeedDecode for oasis7_agent_api::world_action::MaterialLedgerId {
    fn read_in_frame(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> Result<Self> {
        use oasis7_domain_types::ledger::{
            BorrowedMaterialLedgerId as Borrowed, classify_material_ledger,
        };
        let value = d.text(s, depth)?;
        d.comparisons(4, value.len().min(8))?;
        d.work(value.len(), depth)?;
        let classified = classify_material_ledger(value).map_err(|_| invalid())?;
        let (suffix, constructor): (&str, fn(String) -> Self) = match classified {
            Borrowed::World => return Ok(Self::World),
            Borrowed::Agent(s) => (s, Self::Agent),
            Borrowed::Site(s) => (s, Self::Site),
            Borrowed::Factory(s) => (s, Self::Factory),
        };
        d.work(suffix.len(), depth)?;
        d.pay(suffix.len())?;
        let mut owned = String::new();
        owned
            .try_reserve_exact(suffix.len())
            .map_err(|_| allocation())?;
        if owned.capacity() != suffix.len() {
            return Err(allocation());
        }
        owned.push_str(suffix);
        Ok(constructor(owned))
    }
}

impl ActionSeedDecode for oasis7_agent_api::game::DecimalU64 {
    fn read_in_frame(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> Result<Self> {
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
impl sealed::Sealed for oasis7_agent_api::game::DecimalU64 {
    fn fixture() -> Self {
        Self(0)
    }
}
impl ActionSeedDecode for oasis7_agent_api::game::DecimalU128 {
    fn read_in_frame(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> Result<Self> {
        d.decimal_u128(s, depth).map(Self)
    }
}
impl sealed::Sealed for oasis7_agent_api::game::DecimalU128 {
    fn fixture() -> Self {
        Self(0)
    }
}

macro_rules! primitive_fixture {($($t:ty=>$v:expr),*)=>{$(impl sealed::Sealed for $t{fn fixture()->Self{$v}})*};}
primitive_fixture!(u8=>1,u16=>1,u32=>1,u64=>1,u128=>1,usize=>1,i8=>1,i16=>1,i32=>1,i64=>1,bool=>true,f32=>1.25,f64=>1.25);
impl sealed::Sealed for String {
    fn fixture() -> Self {
        "fixture".into()
    }
}
impl<T> sealed::Sealed for Option<T> {
    fn fixture() -> Self {
        None
    }
}
impl<T> sealed::Sealed for Vec<T> {
    fn fixture() -> Self {
        Vec::new()
    }
}
impl<K, V> sealed::Sealed for BTreeMap<K, V> {
    fn fixture() -> Self {
        Self::new()
    }
}
impl<T> sealed::Sealed for BTreeSet<T> {
    fn fixture() -> Self {
        Self::new()
    }
}
impl<T: Fixture> sealed::Sealed for Box<T> {
    fn fixture() -> Self {
        Box::new(T::fixture())
    }
}
impl<T: Fixture, const N: usize> sealed::Sealed for [T; N] {
    fn fixture() -> Self {
        std::array::from_fn(|_| T::fixture())
    }
}
impl sealed::Sealed for serde_json::Value {
    fn fixture() -> Self {
        Self::Null
    }
}
impl sealed::Sealed for oasis7_agent_api::world_action::MaterialLedgerId {
    fn fixture() -> Self {
        Self::World
    }
}

/// Repository compatibility tests use the original generated 92-variant
/// sample iteration; this constructs fixtures only, never decodes or authorizes.
#[doc(hidden)]
pub fn for_each_action_seed_fixture(f: impl FnMut(oasis7_agent_api::world_action::Action)) {
    <oasis7_agent_api::world_action::Action as Fixture>::each(f);
}

// The specialized, native and WorldService roots all retain the signed original.
decode_struct!(
    crate::world_service::task_cleanup_v2::TaskCleanupSubmitV2,
    roundtrip_task_cleanup_submit_v2 {
        api_revision: ("api_revision", u32, required),
        expected_world: ("expected_world", crate::world_service::WorldIdentity, required),
        original: (
            "original",
            crate::world_service::SignedReadRequest<oasis7_agent_api::game::GameTaskRevokeAndCloseV2>,
            required
        ),
    }
);

mod generated;
mod legacy_correlation_seed;

#[cfg(test)]
mod tests;
