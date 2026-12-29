//! Borrowed traversal of the original RuleDecision declarations.
//! Only destination fields are owned; enum buffering never copies a source subtree.
use serde::{
    Deserialize, Deserializer,
    de::{self, Error as _, MapAccess, Visitor},
};
use serde_json::{Error, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    marker::PhantomData,
};
type Result<T> = std::result::Result<T, Error>;
#[derive(Clone, Copy)]
struct Input<'a> {
    value: &'a Value,
    content: bool,
    offset: usize,
    policy: Option<&'a dyn allocation::Policy>,
    depth: usize,
}
impl<'a> Input<'a> {
    fn child(self, value: &'a Value) -> Self {
        Self {
            value,
            offset: 0,
            depth: self.depth.saturating_add(1),
            ..self
        }
    }
}
struct Seed<T>(PhantomData<T>);
trait Read {
    type Value;
    fn read(input: Input<'_>) -> Result<Self::Value>;
    // Number's Content representation has a single owned String leaf. Move
    // that leaf into its actual destination instead of cloning it into a DOM.
    fn owned_string(value: String) -> Result<Self::Value> {
        let value = Value::String(value);
        Self::read(Input {
            value: &value,
            content: true,
            offset: 0,
            policy: None,
            depth: 0,
        })
    }
}
pub(super) fn decode(value: &Value) -> Result<super::super::rules::RuleDecision> {
    <Seed<crate::rules::RuleDecision> as Read>::read(Input {
        value,
        content: false,
        offset: 0,
        policy: None,
        depth: 0,
    })
}
struct Expected<'a>(&'a str);
impl de::Expected for Expected<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}
struct SequenceExpected<'a> {
    name: &'a str,
    count: usize,
}
impl de::Expected for SequenceExpected<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} with {} {}",
            self.name,
            self.count,
            if self.count == 1 {
                "element"
            } else {
                "elements"
            }
        )
    }
}
struct Reject<'a>(&'a str);
impl<'de> Visitor<'de> for Reject<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}
fn invalid(input: Input<'_>, expected: &str) -> Error {
    if input.content {
        content::Borrowed(input.value)
            .deserialize_any(Reject(expected))
            .unwrap_err()
    } else {
        input
            .value
            .deserialize_struct("", &[], Reject(expected))
            .unwrap_err()
    }
}
fn leaf<T: for<'de> Deserialize<'de>>(input: Input<'_>) -> Result<T> {
    if input.content {
        T::deserialize(content::Borrowed(input.value))
    } else {
        T::deserialize(input.value)
    }
}
mod allocation;
mod diagnostics;
use diagnostics::RULE_SCHEMA_BYTES as SCHEMA_DIAGNOSTIC_BYTES;
mod paid;
pub use paid::{OwnedRuleJsonError, OwnedTickRuleDecision, TickRuleDecodeFailure};
pub use safe_alternative::OwnedTickSafeAlternativeCommand;
mod content;
mod number;
fn extra_sequence(input: Input<'_>, actual: usize, expected: usize) -> Error {
    if input.content {
        Error::invalid_length(
            actual,
            &Expected(&format!(
                "{expected} {} in sequence",
                if expected == 1 { "element" } else { "elements" }
            )),
        )
    } else {
        Error::invalid_length(actual, &Expected("fewer elements in array"))
    }
}
macro_rules! leaves {($($ty:ty),* $(,)?)=>{$(impl Read for Seed<$ty> {type Value=$ty;fn read(input:Input<'_>)->Result<Self::Value>{input.work(1,0)?;leaf::<$ty>(input)} fn owned_string(value:String)->Result<Self::Value>{<$ty>::deserialize(de::value::StringDeserializer::<Error>::new(value))}})*};}
leaves!(bool, u8, u16, u32, u64, usize, i8, i16, i32, i64, f32, f64,);
mod scalar_reads;
trait RuleMapKey {
    fn allocation(text: &str) -> usize;
}
impl RuleMapKey for Seed<String> {
    fn allocation(text: &str) -> usize {
        text.len()
    }
}
impl RuleMapKey for Seed<oasis7_agent_api::world_action::ResourceKind> {
    fn allocation(_: &str) -> usize {
        0
    }
}
impl<K: Ord + for<'de> Deserialize<'de>, V> Read for Seed<BTreeMap<K, V>>
where
    Seed<K>: RuleMapKey,
    Seed<V>: Read<Value = V>,
{
    type Value = BTreeMap<K, V>;
    fn read(input: Input<'_>) -> Result<Self::Value> {
        map::<K, V>(input, None)
    }
}
// The original Value map-key deserializer parses numeric JSON keys; buffered
// serde Content keys instead use StringDeserializer. Keep those two paths.
fn map<K: Ord + for<'de> Deserialize<'de>, V>(
    input: Input<'_>,
    limit: Option<usize>,
) -> Result<BTreeMap<K, V>>
where
    Seed<K>: RuleMapKey,
    Seed<V>: Read<Value = V>,
{
    if input.content && input.value.is_number() {
        return number::map::<K, V>(input, limit);
    }
    let Value::Object(values) = input.value else {
        return Err(invalid(
            input,
            if limit.is_some() {
                "at most 32 unique governance signer signatures"
            } else {
                "a map"
            },
        ));
    };
    input.map_keys(values)?;
    if input.content {
        let mut out = BTreeMap::new();
        for (key, value) in values {
            input.owned(Seed::<K>::allocation(key))?;
            let key = K::deserialize(de::value::BorrowedStrDeserializer::<Error>::new(key))?;
            let value = <Seed<V> as Read>::read(input.child(value))?;
            if limit.is_none_or(|n| out.len() < n) {
                input.tree_growth::<K, V>(out.len(), out.len() + 1)?;
            }
            if limit.is_some_and(|n| out.len() >= n)
                || out.insert(key, value).is_some() && limit.is_some()
            {
                return Err(Error::custom("duplicate or excessive governance signer"));
            }
        }
        return Ok(out);
    }
    struct Map<'a, K, V> {
        input: Input<'a>,
        limit: Option<usize>,
        marker: PhantomData<(K, V)>,
        failure: &'a mut Option<Error>,
    }
    impl<'de, K: Ord + Deserialize<'de>, V> Visitor<'de> for Map<'_, K, V>
    where
        Seed<K>: RuleMapKey,
        Seed<V>: Read<Value = V>,
    {
        type Value = BTreeMap<K, V>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a map")
        }
        fn visit_map<A: MapAccess<'de>>(
            self,
            mut access: A,
        ) -> std::result::Result<Self::Value, A::Error> {
            let Value::Object(values) = self.input.value else {
                unreachable!()
            };
            let mut entries = values.iter();
            let mut out = BTreeMap::new();
            loop {
                let source = entries.next();
                if let Some((key, _)) = source {
                    self.input
                        .owned(Seed::<K>::allocation(key))
                        .map_err(|error| {
                            *self.failure = Some(error);
                            A::Error::custom("borrowed rule field failed")
                        })?;
                }
                let Some(key) = access.next_key::<K>()? else {
                    break;
                };
                let value = match <Seed<V> as Read>::read(self.input.child(source.unwrap().1)) {
                    Ok(value) => value,
                    Err(error) => {
                        *self.failure = Some(error);
                        return Err(A::Error::custom("borrowed rule field failed"));
                    }
                };
                access.next_value::<de::IgnoredAny>()?;
                if self.limit.is_none_or(|n| out.len() < n) {
                    self.input
                        .tree_growth::<K, V>(out.len(), out.len() + 1)
                        .map_err(|error| {
                            *self.failure = Some(error);
                            A::Error::custom("borrowed rule field failed")
                        })?;
                }
                if self.limit.is_some_and(|n| out.len() >= n)
                    || out.insert(key, value).is_some() && self.limit.is_some()
                {
                    return Err(A::Error::custom("duplicate or excessive governance signer"));
                }
            }
            Ok(out)
        }
    }
    let mut failure = None;
    let result = input.value.deserialize_map(Map::<K, V> {
        input,
        limit,
        marker: PhantomData,
        failure: &mut failure,
    });
    match failure {
        Some(error) => Err(error),
        None => result,
    }
}
fn signatures(input: Input<'_>) -> Result<BTreeMap<String, String>> {
    map::<String, String>(input, Some(32))
}
mod tagged;
use tagged::{EnumSpec, Tagged, VariantIndex, outer_unknown, tagged};
// GeoPos's owner uses an untagged scalar helper. Test the same scalar arms
// without constructing Content for a malformed container coordinate.
enum Coordinate {
    Integer(i64),
    Float(f64),
}
impl Read for Seed<Coordinate> {
    type Value = Coordinate;
    fn read(input: Input<'_>) -> Result<Self::Value> {
        input.content_check()?;
        if let Ok(value) = leaf::<i64>(Input {
            content: true,
            ..input
        }) {
            return Ok(Coordinate::Integer(value));
        }
        if let Ok(value) = leaf::<f64>(Input {
            content: true,
            ..input
        }) {
            return Ok(Coordinate::Float(value));
        }
        Err(Error::custom(
            "data did not match any variant of untagged enum GeoCoordValue",
        ))
    }
}
impl Coordinate {
    fn into_i64(self, field: &str) -> Result<i64> {
        let geo_err = |detail: &str, sep: &str, value: f64| {
            Error::custom(format!("GeoPos field `{field}` {detail}{sep}{value}"))
        };
        match self {
            Coordinate::Integer(value) => Ok(value),
            Coordinate::Float(value) => {
                if !value.is_finite() {
                    return Err(geo_err("must be finite", ", got ", value));
                }
                if value < i64::MIN as f64 || value > i64::MAX as f64 {
                    return Err(geo_err("is out of i64 range", ": ", value));
                }
                if value.trunc() != value {
                    return Err(geo_err(
                        "must be an integer centimeter value",
                        ", got ",
                        value,
                    ));
                }
                Ok(value as i64)
            }
        }
    }
}
impl Read for Seed<oasis7_agent_api::world_action::GeoPos> {
    type Value = oasis7_agent_api::world_action::GeoPos;
    fn read(input: Input<'_>) -> Result<Self::Value> {
        input.fields(&["x_cm", "y_cm", "z_cm"])?;
        input.work(16, 0)?;
        let (mut x, mut y, mut z) = (None, None, None);
        match input.value {
            Value::Object(map) => {
                for (key, value) in map {
                    match key.as_str() {
                        "x_cm" => x = Some(<Seed<Coordinate> as Read>::read(input.child(value))?),
                        "y_cm" => y = Some(<Seed<Coordinate> as Read>::read(input.child(value))?),
                        "z_cm" => z = Some(<Seed<Coordinate> as Read>::read(input.child(value))?),
                        _ => {}
                    }
                }
            }
            Value::Number(_) if input.content => {
                number::ignore_map(input, "struct GeoPosRepr")?;
            }
            Value::Array(values) => {
                for (i, target) in [&mut x, &mut y, &mut z].into_iter().enumerate() {
                    let Some(value) = values.get(i) else {
                        return Err(Error::invalid_length(
                            i,
                            &Expected("struct GeoPosRepr with 3 elements"),
                        ));
                    };
                    *target = Some(<Seed<Coordinate> as Read>::read(input.child(value))?);
                }
                if values.len() > 3 {
                    return Err(extra_sequence(input, values.len(), 3));
                }
            }
            _ => return Err(invalid(input, "struct GeoPosRepr")),
        }
        let x = x.ok_or_else(|| Error::missing_field("x_cm"))?;
        let y = y.ok_or_else(|| Error::missing_field("y_cm"))?;
        let z = z.ok_or_else(|| Error::missing_field("z_cm"))?;
        Ok(oasis7_agent_api::world_action::GeoPos {
            x_cm: x.into_i64("x_cm")?,
            y_cm: y.into_i64("y_cm")?,
            z_cm: z.into_i64("z_cm")?,
        })
    }
}
// Construction metadata is emitted from the original declarations, including
// distinct map and sequence defaults. No destination field-name table is handwritten.
macro_rules! missing {
    ($wire:literal,default) => {
        Default::default()
    };
    ($wire:literal,scalar($value:expr)) => {
        $value
    };
    ($wire:literal,$mode:ident) => {
        return Err(Error::missing_field($wire))
    };
}
macro_rules! sequence_missing {
    ($index:expr,$expected:expr,default) => {
        Default::default()
    };
    ($index:expr,$expected:expr,scalar($value:expr)) => {
        $value
    };
    ($index:expr,$expected:expr,$mode:ident) => {
        return Err(Error::invalid_length($index, &$expected))
    };
}
macro_rules! read_value {
    ($input:expr,$ty:ty,unique_signatures) => {
        signatures($input)
    };
    ($input:expr,$ty:ty,$mode:ident $(($arg:expr))?) => {
        <Seed<$ty> as Read>::read($input)
    };
}
macro_rules! signature_mode {
    (unique_signatures) => {
        true
    };
    ($other:ident) => {
        false
    };
}
macro_rules! fields {
    ($input:ident,$expected:expr,$deny:expr,$ignore:expr,{$($field:ident:($wire:literal,$ty:ty,$mode:ident $(($arg:expr))?,$seq:ident $(($seqarg:expr))?),)*})=>{{
        $input.fields(&[$($wire,)*])?;
        $(let mut $field=None;)*
        match $input.value {
            Value::Object(map)=>for(key,value)in map{match key.as_str(){
                $($wire=>$field=Some(read_value!($input.child(value),$ty,$mode $(($arg))?)?),)*
                unknown=>if Some(unknown)!=$ignore&&$deny{return Err(Error::unknown_field(unknown,&[$($wire,)*]));},
            }},
            Value::Number(_) if $input.content=>{
                struct NumberFields<'a>{failure:&'a mut Option<Error>,ignore:Option<&'a str>,expected:&'a str}
                impl<'de> Visitor<'de> for NumberFields<'_>{
                    type Value=($(Option<$ty>,)*);
                    fn expecting(&self,f:&mut fmt::Formatter<'_>)->fmt::Result{f.write_str(self.expected)}
                    fn visit_map<A:MapAccess<'de>>(self,mut map:A)->std::result::Result<Self::Value,A::Error>{
                        $(let mut $field=None;)*
                        while let Some(key)=map.next_key::<&'de str>()?{match key{
                            $($wire=>$field=Some(map.next_value_seed(number::StringSeed::<$ty>::new(&mut *self.failure,signature_mode!($mode)))?),)*
                            unknown=>{
                                if Some(unknown)!=self.ignore&&$deny{return Err(A::Error::unknown_field(unknown,&[$($wire,)*]));}
                                map.next_value::<de::IgnoredAny>()?;
                            }
                        }}
                        Ok(($($field,)*))
                    }
                }
                let mut failure=None;
                let result=$input.value.deserialize_any(NumberFields{failure:&mut failure,ignore:$ignore,expected:$expected});
                if let Some(error)=failure{return Err(error);}
                ($($field,)*)=result?;
            }
            Value::Array(all_values)=>{
                let values=&all_values[$input.offset..];
                let count=0usize $(+{let _=$wire;1})*;
                let mut iter=values.iter().enumerate();
                let mut field_indices=0..count;
                $(
                    let _field_index=field_indices.next().expect("one index per declared field");
                    $field=Some(match iter.next(){
                        Some((_,value))=>read_value!($input.child(value),$ty,$mode $(($arg))?)?,
                        None=>sequence_missing!(_field_index,SequenceExpected{name:$expected,count},$seq $(($seqarg))?),
                    });
                )*
                if values.len()>count{return Err(extra_sequence($input,values.len(),count));}
            }
            _=>return Err(invalid($input,&$expected)),
        }
        ($(match $field{Some(value)=>value,None=>missing!($wire,$mode $(($arg))?)},)*)
    }};
}
macro_rules! json_struct {
    ($($ty:ident)::+,$name:literal,$deny:literal {$($field:ident:$spec:tt,)*})=>{
        const _: () = assert!(6 * $name.len() + 64 + diagnostic_fields!({$($field:$spec,)*})
            <= SCHEMA_DIAGNOSTIC_BYTES);
        impl Read for Seed<$($ty)::+>{type Value=$($ty)::+;
            fn read(input:Input<'_>)->Result<Self::Value>{
                let($($field,)*)=fields!(input,concat!("struct ",$name),$deny,None::<&str>,{$($field:$spec,)*});
                Ok($($ty)::+{$($field,)*})
            }
        }
    };
}
macro_rules! enum_value {
    ($tagged:ident,$($ty:ident)::+,$name:literal,$deny:literal,$kind:ident,$tag:literal,$variant:ident)=>{{
        $tagged.unit()?;Ok($($ty)::+::$variant)
    }};
    ($tagged:ident,$($ty:ident)::+,$name:literal,$deny:literal,$kind:ident,$tag:literal,$variant:ident,($ft:ty))=>{{
        Ok($($ty)::+::$variant(<Seed<$ft> as Read>::read($tagged.required_content()?)?))
    }};
    ($tagged:ident,$($ty:ident)::+,$name:literal,$deny:literal,$kind:ident,$tag:literal,$variant:ident,{$($field:ident:$spec:tt,)*})=>{{
        let input=$tagged.required_content()?;
        if stringify!($kind)=="adjacent" && input.value.is_array(){
            return Err(invalid(input,concat!("struct variant ",$name,"::",stringify!($variant))));
        }
        let ignored=if stringify!($kind)=="internal"{Some($tag)}else{None};
        let($($field,)*)=fields!(input,concat!("struct variant ",$name,"::",stringify!($variant)),$deny,ignored,{$($field:$spec,)*});
        Ok($($ty)::+::$variant{$($field,)*})
    }};
}
macro_rules! diagnostic_fields {
    ({$($field:ident:($wire:literal,$ty:ty,$mode:ident $(($arg:expr))?,$seq:ident $(($seqarg:expr))?),)*}) => {
        diagnostics::schema_words(&[$($wire,)*])
    };
}
macro_rules! diagnostic_variant {
    ($variant:ident, {$($fields:tt)*}) => {
        6 * stringify!($variant).len() + diagnostic_fields!({$($fields)*})
    };
    ($variant:ident $(, ($tuple:ty))?) => {
        6 * stringify!($variant).len()
    };
}
macro_rules! json_enum {
    ($($ty:ident)::+,$name:literal,$deny:literal,external,$tag:literal,$content:literal,{$($wire:literal=>$variant:ident,)*})=>{
        const _: () = assert!(diagnostics::enum_schema($name, $tag, $content, &[$($wire,)*],
            &[$(diagnostic_variant!($variant),)*]) <= SCHEMA_DIAGNOSTIC_BYTES);
        impl Read for Seed<$($ty)::+>{type Value=$($ty)::+;fn read(input:Input<'_>)->Result<Self::Value>{
            input.variant_work(&[$($wire,)*])?;
            leaf::<$($ty)::+>(input)
        }}
    };
    ($($ty:ident)::+,$name:literal,$deny:literal,$kind:ident,$tag:literal,$content:literal,{$($wire:literal=>$variant:ident $({$($fields:tt)*})? $(($tuple:ty))?,)*})=>{
        const _: () = assert!(diagnostics::enum_schema($name, $tag, $content, &[$($wire,)*],
            &[$(diagnostic_variant!($variant $(, {$($fields)*})? $(, ($tuple))?),)*])
            <= SCHEMA_DIAGNOSTIC_BYTES);
        impl Read for Seed<$($ty)::+>{type Value=$($ty)::+;fn read(input:Input<'_>)->Result<Self::Value>{
            type This=$($ty)::+;
            let tagged=tagged(input,EnumSpec{name:$name,kind:stringify!($kind),tag:$tag,content:$content,names:&[$($wire,)*],deny:$deny,outer_fields:&[$tag,$content]})?;
            let result=match tagged.name {
                $($wire=>enum_value!(tagged,This,$name,$deny,$kind,$tag,$variant $(,{$($fields)*})? $(,($tuple))?),)*
                _=>unreachable!(),
            };
            tagged.finish(result)
        }}
    };
}

#[cfg(test)]
mod contract_tests;
mod generated;
#[cfg(test)]
mod paid_tests;
mod safe_alternative;
