use super::*;

#[derive(Clone, Copy)]
pub(super) enum Scalar {
    Unsigned(u64),
    Other,
}
pub(super) struct Deferred {
    value: Option<Scalar>,
    duplicate: bool,
}
impl Deferred {
    pub(super) fn new() -> Self {
        Self {
            value: None,
            duplicate: false,
        }
    }
    pub(super) fn set(&mut self, value: Scalar) {
        if self.value.is_some() {
            self.duplicate = true;
        } else {
            self.value = Some(value);
        }
    }
    pub(super) fn take<T: de::DeserializeOwned, E: de::Error>(&self) -> std::result::Result<T, E> {
        if self.duplicate {
            return Err(shape());
        }
        match self.value {
            Some(Scalar::Unsigned(v)) => T::deserialize(de::value::U64Deserializer::<E>::new(v)),
            _ => Err(shape()),
        }
    }
}
impl Wire for Scalar {
    fn read<'de, D: de::Deserializer<'de>, C: FnMut() -> bool>(
        seed: Seed<'_, '_, '_, C, Self>,
        d: D,
    ) -> std::result::Result<Self, D::Error> {
        struct V<'s, 'a, 'io, C>(Seed<'s, 'a, 'io, C, Scalar>);
        impl<'de, C: FnMut() -> bool> Visitor<'de> for V<'_, '_, '_, C> {
            type Value = Scalar;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("deferred scalar")
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> std::result::Result<Scalar, E> {
                Ok(Scalar::Unsigned(v))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> std::result::Result<Scalar, E> {
                Ok(u64::try_from(v).map_or(Scalar::Other, Scalar::Unsigned))
            }
            fn visit_i128<E: de::Error>(self, _: i128) -> std::result::Result<Scalar, E> {
                Err(shape())
            }
            fn visit_bool<E: de::Error>(self, _: bool) -> std::result::Result<Scalar, E> {
                Ok(Scalar::Other)
            }
            fn visit_unit<E: de::Error>(self) -> std::result::Result<Scalar, E> {
                Ok(Scalar::Other)
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> std::result::Result<Scalar, E> {
                Ok(Scalar::Other)
            }
            fn visit_str<E: de::Error>(self, v: &str) -> std::result::Result<Scalar, E> {
                self.0.work(1, v.len())?;
                Ok(Scalar::Other)
            }
            fn visit_bytes<E: de::Error>(self, v: &[u8]) -> std::result::Result<Scalar, E> {
                self.0.work(1, v.len())?;
                Ok(Scalar::Other)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, a: A) -> std::result::Result<Scalar, A::Error> {
                IgnoreVisitor(Seed::<C, Ignored<true>> {
                    state: self.0.state,
                    depth: self.0.depth,
                    marker: PhantomData,
                })
                .visit_seq(a)
                .map(|_| Scalar::Other)
            }
            fn visit_map<A: MapAccess<'de>>(self, a: A) -> std::result::Result<Scalar, A::Error> {
                IgnoreVisitor(Seed::<C, Ignored<true>> {
                    state: self.0.state,
                    depth: self.0.depth,
                    marker: PhantomData,
                })
                .visit_map(a)
                .map(|_| Scalar::Other)
            }
        }
        d.deserialize_any(V(seed))
    }
}
macro_rules! wire_missing_map {
    ($value:ident,$ty:ty,default) => {
        Ok::<$ty, E>($value.unwrap_or_default())
    };
    ($value:ident,$ty:ty,required) => {
        match $value {
            Some(v) => Ok(v),
            None => <$ty as Wire>::missing::<E>(),
        }
    };
}
macro_rules! wire_missing_seq {
    ($value:ident,$ty:ty,default) => {
        $value.unwrap_or_default()
    };
    ($value:ident,$ty:ty,required) => {
        $value.ok_or_else(shape)?
    };
}
pub(super) trait FieldsWire: Wire {
    const NAMES: &'static [&'static str];
    const TAGGED: bool;
    fn seq<'de, A: SeqAccess<'de>, C: FnMut() -> bool>(
        seed: Seed<'_, '_, '_, C, Self>,
        a: A,
    ) -> std::result::Result<Self, A::Error>;
    fn map<'de, A: MapAccess<'de>, C: FnMut() -> bool>(
        seed: Seed<'_, '_, '_, C, Self>,
        a: A,
    ) -> std::result::Result<Self, A::Error>;
}
struct FieldsVisitor<'s, 'a, 'io, C, T>(Seed<'s, 'a, 'io, C, T>);
impl<'de, C: FnMut() -> bool, T: FieldsWire> Visitor<'de> for FieldsVisitor<'_, '_, '_, C, T> {
    type Value = T;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("source-derived fields")
    }
    fn visit_u64<E: de::Error>(self, _: u64) -> std::result::Result<Self::Value, E> {
        Err(shape())
    }
    fn visit_i64<E: de::Error>(self, _: i64) -> std::result::Result<Self::Value, E> {
        Err(shape())
    }
    fn visit_i128<E: de::Error>(self, _: i128) -> std::result::Result<Self::Value, E> {
        Err(shape())
    }
    fn visit_u128<E: de::Error>(self, _: u128) -> std::result::Result<Self::Value, E> {
        Err(shape())
    }
    fn visit_f64<E: de::Error>(self, _: f64) -> std::result::Result<Self::Value, E> {
        Err(shape())
    }
    fn visit_str<E: de::Error>(self, _: &str) -> std::result::Result<T, E> {
        Err(shape())
    }
    fn visit_seq<A: SeqAccess<'de>>(self, a: A) -> std::result::Result<T, A::Error> {
        T::seq(self.0, a)
    }
    fn visit_map<A: MapAccess<'de>>(self, a: A) -> std::result::Result<T, A::Error> {
        T::map(self.0, a)
    }
}
pub(super) fn read_fields<'de, T: FieldsWire, D: de::Deserializer<'de>, C: FnMut() -> bool>(
    seed: Seed<'_, '_, '_, C, T>,
    d: D,
) -> std::result::Result<T, D::Error> {
    if T::TAGGED {
        d.deserialize_any(FieldsVisitor(seed))
    } else {
        d.deserialize_struct("ModuleOutput wire", T::NAMES, FieldsVisitor(seed))
    }
}
macro_rules! wire_struct {
    ($ty:path,$roundtrip:ident{$($field:ident:($wire:literal,$ft:ty,$mode:ident)),*$(,)?}) => {
        impl Wire for $ty {
            fn read<'de, D: de::Deserializer<'de>, C: FnMut() -> bool>(
                seed: Seed<'_, '_, '_, C, Self>, d: D,
            ) -> std::result::Result<Self, D::Error> {
                read_fields(seed, d)
            }
        }
        impl FieldsWire for $ty {
            const NAMES: &'static [&'static str] = &[$($wire),*];
            const TAGGED: bool = false;
            fn seq<'de, A: SeqAccess<'de>, C: FnMut() -> bool>(
                seed: Seed<'_, '_, '_, C, Self>, mut a: A,
            ) -> std::result::Result<Self, A::Error> {
                type Original = $ty;
                $(
                    let $field = a.next_element_seed(seed.child::<$ft>())?;
                    let $field = wire_missing_seq!($field, $ft, $mode);
                )*
                seed.work(1, 0)?;
                if a.next_element_seed(seed.child::<Ignored>())?.is_some() {
                    return Err(shape());
                }
                Ok(Original {$($field),*})
            }
            fn map<'de, A: MapAccess<'de>, C: FnMut() -> bool>(
                seed: Seed<'_, '_, '_, C, Self>, mut a: A,
            ) -> std::result::Result<Self, A::Error> {
                type Original = $ty;
                $(let mut $field: Option<$ft> = None;)*
                loop {
                    seed.work(1, 0)?;
                    let Some(key) = a.next_key_seed(KeySeed {
                        state: seed.state, depth: seed.depth + 1,
                        names: &[$($wire),*], tag: None, tolerant: false,
                    })? else { break };
                    match key {
                        $(Key::Field($wire) => {
                            if $field.is_some() { return Err(shape()); }
                            $field = Some(a.next_value_seed(seed.child::<$ft>())?);
                        })*
                        _ => { a.next_value_seed(seed.child::<Ignored>())?; }
                    }
                }
                fn finish<E: de::Error>($($field: Option<$ft>),*) -> std::result::Result<$ty, E> {
                    Ok(Original {$($field: wire_missing_map!($field, $ft, $mode)?),*})
                }
                finish($($field),*)
            }
        }
    }
}
macro_rules! wire_key_check {
    ($invalid:ident;) => {};
    ($invalid:ident; {$($field:ident),*}) => {
        if $invalid {
            return Err(shape());
        }
    };
}
macro_rules! wire_enum {
    ($ty:path,$roundtrip:ident,internal,$tag:literal,$content:literal,{$($wire:literal=>$variant:ident $( { $($field:ident:($fw:literal,$ft:ty,$mode:ident)),*$(,)? } )? ),*$(,)?}) => {
        impl Wire for $ty {
            fn read<'de, D: de::Deserializer<'de>, C: FnMut() -> bool>(
                seed: Seed<'_, '_, '_, C, Self>, d: D,
            ) -> std::result::Result<Self, D::Error> {
                read_fields(seed, d)
            }
        }
        impl FieldsWire for $ty {
            const NAMES: &'static [&'static str] = &[];
            const TAGGED: bool = true;
            fn map<'de, A: MapAccess<'de>, C: FnMut() -> bool>(
                seed: Seed<'_, '_, '_, C, Self>, mut a: A,
            ) -> std::result::Result<Self, A::Error> {
                type Original = $ty;
                let mut tag = None;
                let mut invalid_keys = false;
                $($($(let mut $field = Deferred::new();)*)?)*
                loop {
                    seed.work(1, 0)?;
                    let Some(key) = a.next_key_seed(KeySeed {
                        state: seed.state, depth: seed.depth + 1,
                        names: &[$($($($fw),*)?),*], tag: Some($tag), tolerant: true,
                    })? else { break };
                    match key {
                        Key::InvalidIdentifier => {
                            invalid_keys = true;
                            a.next_value_seed(seed.child::<Ignored<true>>())?;
                        }
                        Key::Tag => {
                            if tag.is_some() { return Err(shape()); }
                            tag = Some(a.next_value_seed(KeySeed {
                                state: seed.state, depth: seed.depth + 1,
                                names: &[$($wire),*], tag: None, tolerant: false,
                            })?);
                        }
                        $($($(Key::Field($fw) => {
                            $field.set(a.next_value_seed(seed.child::<Scalar>())?);
                        },)*)?)*
                        _ => { a.next_value_seed(seed.child::<Ignored<true>>())?; }
                    }
                }
                match tag {
                    $(Some(Key::Field($wire)) => {
                        wire_key_check!(invalid_keys; $({$($field),*})?);
                        Ok(Original::$variant $({$($field: $field.take::<$ft, A::Error>()?),*})?)
                    },)*
                    _ => Err(shape()),
                }
            }
            fn seq<'de, A: SeqAccess<'de>, C: FnMut() -> bool>(
                seed: Seed<'_, '_, '_, C, Self>, mut a: A,
            ) -> std::result::Result<Self, A::Error> {
                type Original = $ty;
                let tag = a.next_element_seed(KeySeed {
                    state: seed.state, depth: seed.depth + 1,
                    names: &[$($wire),*], tag: None, tolerant: false,
                })?.ok_or_else(shape)?;
                match tag {
                    $(Key::Field($wire) => {
                        $($(let $field = a.next_element_seed(seed.child::<$ft>())?.ok_or_else(shape)?;)*)?
                        if a.next_element_seed(seed.child::<Ignored<true>>())?.is_some() {
                            return Err(shape());
                        }
                        Ok(Original::$variant $({$($field),*})?)
                    },)*
                    _ => Err(shape()),
                }
            }
        }
    }
}
