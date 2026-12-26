//! Budget-admitted decoding of existing original DATA, never authority.
use super::*;
use oasis7_proto::{
    budgeted_cbor::{
        CborSpan as Span, DecodeError, DecodeFrame, DecodeResult as FrameResult,
        decode_budgeted_cbor_root,
    },
    memory_budget::PaidValue,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    mem::{align_of, size_of},
};

fn invalid() -> DecodeError {
    DecodeError::Invalid
}
fn allocation() -> DecodeError {
    DecodeError::Memory
}

pub(super) fn frame_error(error: DecodeError) -> ControlPageError {
    match error {
        DecodeError::Invalid => ControlPageError::Invalid("Action original encoding"),
        DecodeError::Memory => ControlPageError::Invalid("Action original allocation"),
        DecodeError::Pool(error) => error.into(),
        DecodeError::Work => ValueTreeError::ResourceLimited("Action decode work").into(),
        DecodeError::Cancelled => ValueTreeError::Cancelled.into(),
        DecodeError::Verify => ControlPageError::Invalid("noncanonical control bytes"),
        DecodeError::CompareResource => {
            CanonicalCborStreamError::ResourceLimited("control canonical memory").into()
        }
        DecodeError::UnsupportedLayout => {
            ControlPageError::Invalid("unsupported Action allocation contract")
        }
    }
}

/// This is a requested-allocation contract for the pinned Global/RawVec and
/// BTree implementation, not allocator metadata, stack or process-RSS metering.
pub(super) fn qualify_allocations() -> super::Result<()> {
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
trait Decode: Sized {
    fn read(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> FrameResult<Self>;
    fn read_ignoring(
        d: &mut DecodeFrame<'_, '_>,
        s: Span,
        depth: usize,
        ignore: Option<&str>,
    ) -> FrameResult<Self> {
        if ignore.is_some() {
            return Err(invalid());
        }
        Self::read(d, s, depth)
    }
}

trait Fields {
    fn required<T: Decode>(&mut self, s: Option<Span>, depth: usize) -> FrameResult<T>;
    fn optional<T: Decode + Default>(&mut self, s: Option<Span>, depth: usize) -> FrameResult<T>;
}
impl Fields for DecodeFrame<'_, '_> {
    fn required<T: Decode>(&mut self, s: Option<Span>, depth: usize) -> FrameResult<T> {
        T::read(self, s.ok_or_else(invalid)?, depth)
    }
    fn optional<T: Decode + Default>(&mut self, s: Option<Span>, depth: usize) -> FrameResult<T> {
        match s {
            Some(s) => T::read(self, s, depth),
            None => {
                self.work(0, depth)?;
                Ok(T::default())
            }
        }
    }
}

macro_rules! field_value {
    ($d:ident,$s:expr,$depth:expr,$ty:ty,required) => {
        $d.required::<$ty>($s, $depth)
    };
    ($d:ident,$s:expr,$depth:expr,$ty:ty,default) => {
        $d.optional::<$ty>($s, $depth)
    };
    ($d:ident,$s:expr,$depth:expr,$ty:ty,scalar($value:expr)) => {
        match $s {
            Some(s) => <$ty>::read($d, s, $depth),
            None => Ok($value),
        }
    };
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
            fn read(d:&mut DecodeFrame<'_, '_>,s:Span,depth:usize)->FrameResult<Self>{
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
            fn read(d:&mut DecodeFrame<'_, '_>,s:Span,depth:usize)->FrameResult<Self>{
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
            fn read(d:&mut DecodeFrame<'_, '_>,s:Span,depth:usize)->FrameResult<Self>{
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
            fn read(d:&mut DecodeFrame<'_, '_>,s:Span,depth:usize)->FrameResult<Self>{
                Self::read_ignoring(d,s,depth,None)
            }
            fn read_ignoring(d:&mut DecodeFrame<'_, '_>,s:Span,depth:usize,outer_ignore:Option<&str>)->FrameResult<Self>{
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
        fn read(d:&mut DecodeFrame<'_, '_>,s:Span,depth:usize)->FrameResult<Self>{d.integer(s,depth)}
    })*};
}
integer!(u8, u16, u32, u64, usize, i8, i16, i32, i64);
impl Decode for u128 {
    fn read(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> FrameResult<Self> {
        if d.bytes(s)?.first().is_some_and(|byte| (byte >> 5) == 3) {
            d.decimal_u128(s, depth)
        } else {
            d.u128_scalar(s, depth)
        }
    }
}
impl Decode for bool {
    fn read(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> FrameResult<Self> {
        d.boolean(s, depth)
    }
}
impl Decode for String {
    fn read(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> FrameResult<Self> {
        d.string(s, depth)
    }
}
impl<T: Decode> Decode for Option<T> {
    fn read(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> FrameResult<Self> {
        if d.null(s, depth)? {
            Ok(None)
        } else {
            T::read(d, s, depth).map(Some)
        }
    }
}
impl<T: Decode> Decode for Box<T> {
    fn read(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> FrameResult<Self> {
        d.boxed(s, depth, T::read)
    }
}
impl<T: Decode> Decode for Vec<T> {
    fn read(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> FrameResult<Self> {
        d.sequence(s, depth, T::read)
    }
}
impl<T: Decode, const N: usize> Decode for [T; N] {
    fn read(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> FrameResult<Self> {
        d.fixed_array(s, depth, T::read)
    }
}
pub(super) fn tree_charge<K, V>(n: usize) -> super::Result<usize> {
    oasis7_proto::memory_budget::requested_btree_bytes::<K, V>(n)
        .ok_or(ControlPageError::Invalid("Action original allocation"))
}
fn frame_tree_charge<K, V>(n: usize) -> FrameResult<usize> {
    oasis7_proto::memory_budget::requested_btree_bytes::<K, V>(n).ok_or_else(allocation)
}
impl<K: Decode + Ord, V: Decode> Decode for BTreeMap<K, V> {
    fn read(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> FrameResult<Self> {
        d.ordered_map(s, depth, K::read, V::read)
    }
}
impl<T: Decode + Ord> Decode for BTreeSet<T> {
    fn read(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> FrameResult<Self> {
        d.ordered_set(s, depth, T::read)
    }
}
impl Decode for f64 {
    fn read(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> FrameResult<Self> {
        d.floating(s, depth)
    }
}
impl Decode for f32 {
    fn read(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> FrameResult<Self> {
        d.floating(s, depth).map(|v| v as f32)
    }
}

impl Decode for serde_json::Value {
    fn read(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> FrameResult<Self> {
        use serde_json::Value;
        let (m, n, _) = d.head(s.start(), depth)?;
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
                d.pay(frame_tree_charge::<String, Value>(values.len())?)?;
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
                _ => serde_json::Number::from_f64(f64::read(d, s, depth)?)
                    .map(Value::Number)
                    .ok_or_else(invalid),
            },
            _ => Err(invalid()),
        }
    }
}

impl Decode for oasis7_agent_api::game::DecimalU64 {
    fn read(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> FrameResult<Self> {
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
impl Decode for oasis7_agent_api::game::DecimalU128 {
    fn read(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> FrameResult<Self> {
        d.decimal_u128(s, depth).map(Self)
    }
}
#[cfg(test)]
impl Fixture for oasis7_agent_api::game::DecimalU128 {
    fn fixture() -> Self {
        Self(0)
    }
}

// Local trait adapters are generated from the retained roots' verified AST.
macro_rules! delegate_shared_decode {
    ($ty:path) => {
        impl Decode for $ty {
            fn read(d: &mut DecodeFrame<'_, '_>, s: Span, depth: usize) -> FrameResult<Self> {
                <$ty as oasis7_client_api::action_seed::ActionSeedDecode>::read_in_frame(
                    d, s, depth,
                )
            }
            fn read_ignoring(
                d: &mut DecodeFrame<'_, '_>,
                s: Span,
                depth: usize,
                ignore: Option<&str>,
            ) -> FrameResult<Self> {
                <$ty as oasis7_client_api::action_seed::ActionSeedDecode>::read_ignoring_in_frame(
                    d, s, depth, ignore,
                )
            }
        }
    };
}
macro_rules! delegate_shared_seed {
    ($ty:path) => {
        delegate_shared_decode!($ty);
    };
    ($ty:path, fixture) => {
        delegate_shared_decode!($ty);
        #[cfg(test)]
        impl Fixture for $ty {
            fn fixture() -> Self {
                <$ty as oasis7_client_api::action_seed::ActionSeedDecode>::minimal_seed_fixture()
            }
        }
    };
}

mod generated;

/// Internal adapter; Proto owns the graph and its reservation.
pub(super) struct PaidAction<T = ActionEnvelope>(PaidValue<T>);
impl<T> PaidAction<T> {
    pub(super) fn value(&self) -> &T {
        self.0.value()
    }
    pub(super) fn retain(self) -> ReservedValue<T> {
        self.0.retain()
    }
    pub(super) fn insert(
        self,
        key: String,
        values: &mut BTreeMap<String, T>,
        fee: &mut MemoryReservation,
    ) -> super::Result<()> {
        self.0
            .insert_unique_btree(key, values, fee)
            .map_err(ControlPageError::Invalid)
    }
    pub(super) fn append(
        self,
        values: &mut Vec<T>,
        fee: &mut MemoryReservation,
    ) -> super::Result<()> {
        self.0
            .append_into_preallocated_vec(values, fee)
            .map_err(ControlPageError::Invalid)
    }
}
pub(super) fn decode<C: FnMut() -> bool>(
    bytes: &[u8],
    ctx: &mut ControlPageContext<'_, C>,
) -> super::Result<ReservedValue<ActionEnvelope>> {
    Ok(decode_owned(bytes, ctx, usize::MAX)?.retain())
}
pub(super) fn decode_owned<C: FnMut() -> bool>(
    bytes: &[u8],
    ctx: &mut ControlPageContext<'_, C>,
    maximum: usize,
) -> super::Result<PaidAction> {
    decode_typed_owned(bytes, ctx, maximum)
}
pub(super) fn decode_effect_owned<C: FnMut() -> bool>(
    bytes: &[u8],
    ctx: &mut ControlPageContext<'_, C>,
    maximum: usize,
) -> super::Result<PaidAction<crate::effect::EffectIntent>> {
    decode_typed_owned(bytes, ctx, maximum)
}
pub(super) fn decode_link_owned<C: FnMut() -> bool>(
    bytes: &[u8],
    ctx: &mut ControlPageContext<'_, C>,
    maximum: usize,
) -> super::Result<PaidAction<crate::capability_authorization::CapabilityEffectReceiptLink>> {
    decode_typed_owned(bytes, ctx, maximum)
}
pub(super) fn decode_world_event_owned<C: FnMut() -> bool>(
    bytes: &[u8],
    ctx: &mut ControlPageContext<'_, C>,
    maximum: usize,
) -> super::Result<PaidAction<crate::world_event::WorldEvent>> {
    decode_typed_owned(bytes, ctx, maximum)
}

pub(super) fn decode_world_manifest_owned<C: FnMut() -> bool>(
    bytes: &[u8],
    ctx: &mut ControlPageContext<'_, C>,
    maximum: usize,
) -> super::Result<PaidAction<crate::manifest::Manifest>> {
    decode_typed_owned(bytes, ctx, maximum)
}

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Read an original certificate as DATA only. The caller bounds the
    /// borrowed bytes and verifies their origin, signatures and historical
    /// scope. Decoded storage stays charged to this pool until drop.
    pub fn decode_governance_certificate(
        &mut self,
        bytes: &[u8],
    ) -> super::Result<ReservedValue<oasis7_agent_api::world_action::GovernanceFinalityCertificate>>
    {
        self.run(|ctx| decode_typed_owned(bytes, ctx, usize::MAX).map(PaidAction::retain))
    }

    #[doc(hidden)]
    pub fn decode_world_manifest_original(
        &mut self,
        bytes: &[u8],
        maximum: usize,
    ) -> super::Result<ReservedValue<crate::manifest::Manifest>> {
        self.run(|ctx| decode_world_manifest_owned(bytes, ctx, maximum).map(PaidAction::retain))
    }
}

fn decode_typed_owned<T: Decode + Serialize, C: FnMut() -> bool>(
    bytes: &[u8],
    ctx: &mut ControlPageContext<'_, C>,
    maximum: usize,
) -> super::Result<PaidAction<T>> {
    qualify_allocations()?;
    ctx.check()?;
    let cancelled = &ctx.0.cancelled;
    decode_budgeted_cbor_root(
        bytes,
        ctx.0.memory,
        ctx.0.work.as_mut().ok_or(ControlPageError::Poisoned)?,
        &mut || (cancelled.borrow_mut())(),
        maximum,
        |frame, span| T::read(frame, span, 0),
    )
    .map(PaidAction)
    .map_err(frame_error)
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod world_event_tests;

/// Host uses these generated field readers inside its paid Bootstrap root.
/// Decoding the fields does not validate authority or install a grant.
pub trait BootstrapFieldV1: Sized {
    fn read_bootstrap_field(
        frame: &mut DecodeFrame<'_, '_>,
        span: Span,
        depth: usize,
    ) -> FrameResult<Self>;
}

macro_rules! bootstrap_fields {
    ($($ty:ty),+ $(,)?) => {$(
        impl BootstrapFieldV1 for $ty {
            fn read_bootstrap_field(frame: &mut DecodeFrame<'_, '_>, span: Span, depth: usize) -> FrameResult<Self> {
                <Self as Decode>::read(frame, span, depth)
            }
        }
    )+};
}

bootstrap_fields!(
    crate::capability_authorization::CapabilityAgentIdentity,
    crate::capability_authorization::CapabilityAuthorityRecord,
    crate::capability_authorization::CapabilityAuthorityFinalityProof,
    oasis7_wasm_abi::CapabilityGrantV2,
    oasis7_agent_api::CapabilityInvocationContext,
);
