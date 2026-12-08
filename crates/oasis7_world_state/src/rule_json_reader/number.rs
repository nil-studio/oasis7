//! The pinned Number::deserialize_any may expose a single-key String map.
//! Use that public dispatch, not a private-token grammar or a Value roundtrip.
use super::*;
use serde::de::DeserializeSeed;
pub(super) struct StringSeed<'a, T> {
    failure: &'a mut Option<Error>,
    signatures: bool,
    marker: PhantomData<T>,
}
impl<'a, T> StringSeed<'a, T> {
    pub(super) fn new(failure: &'a mut Option<Error>, signatures: bool) -> Self {
        Self {
            failure,
            signatures,
            marker: PhantomData,
        }
    }
}
impl<'de, T> DeserializeSeed<'de> for StringSeed<'_, T>
where
    Seed<T>: Read<Value = T>,
{
    type Value = T;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> std::result::Result<T, D::Error> {
        let value = String::deserialize(d)?;
        let result = if self.signatures {
            Err(Error::invalid_type(
                de::Unexpected::Str(&value),
                &Expected("at most 32 unique governance signer signatures"),
            ))
        } else {
            <Seed<T> as Read>::owned_string(value)
        };
        result.map_err(|error| {
            if self.failure.is_none() {
                *self.failure = Some(error);
            }
            D::Error::custom("borrowed rule field failed")
        })
    }
}
pub(super) fn map<K: Ord + for<'de> Deserialize<'de>, V>(
    input: Input<'_>,
    limit: Option<usize>,
) -> Result<BTreeMap<K, V>>
where
    Seed<V>: Read<Value = V>,
{
    struct Map<'a, K, V> {
        failure: &'a mut Option<Error>,
        limit: Option<usize>,
        marker: PhantomData<(K, V)>,
    }
    impl<'de, K: Ord + Deserialize<'de>, V> Visitor<'de> for Map<'_, K, V>
    where
        Seed<V>: Read<Value = V>,
    {
        type Value = BTreeMap<K, V>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(if self.limit.is_some() {
                "at most 32 unique governance signer signatures"
            } else {
                "a map"
            })
        }
        fn visit_map<A: MapAccess<'de>>(
            self,
            mut map: A,
        ) -> std::result::Result<Self::Value, A::Error> {
            let mut out = BTreeMap::new();
            while let Some(raw) = map.next_key::<&'de str>()? {
                let key =
                    match K::deserialize(de::value::BorrowedStrDeserializer::<Error>::new(raw)) {
                        Ok(key) => key,
                        Err(error) => {
                            *self.failure = Some(error);
                            return Err(A::Error::custom("borrowed rule map key failed"));
                        }
                    };
                let value = map.next_value_seed(StringSeed::<V>::new(&mut *self.failure, false))?;
                if self.limit.is_some_and(|limit| out.len() >= limit)
                    || out.insert(key, value).is_some() && self.limit.is_some()
                {
                    return Err(A::Error::custom("duplicate or excessive governance signer"));
                }
            }
            Ok(out)
        }
    }
    let mut failure = None;
    let result = input.value.deserialize_any(Map::<K, V> {
        failure: &mut failure,
        limit,
        marker: PhantomData,
    });
    match failure {
        Some(error) => Err(error),
        None => result,
    }
}
pub(super) fn ignore_map(input: Input<'_>, expected: &str) -> Result<()> {
    struct Ignore<'a>(&'a str);
    impl<'de> Visitor<'de> for Ignore<'_> {
        type Value = ();
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(self.0)
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<(), A::Error> {
            while map
                .next_entry::<de::IgnoredAny, de::IgnoredAny>()?
                .is_some()
            {}
            Ok(())
        }
    }
    input.value.deserialize_any(Ignore(expected))
}
pub(super) fn tagged<'a>(input: Input<'a>, spec: EnumSpec) -> Result<Tagged<'a>> {
    struct Tag<'a> {
        input: Input<'a>,
        spec: EnumSpec,
    }
    impl<'a, 'de> Visitor<'de> for Tag<'a> {
        type Value = Tagged<'a>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(
                f,
                "{} tagged enum {}",
                if self.spec.kind == "internal" {
                    "internally"
                } else {
                    "adjacently"
                },
                self.spec.name
            )
        }
        fn visit_map<A: MapAccess<'de>>(
            self,
            mut map: A,
        ) -> std::result::Result<Self::Value, A::Error> {
            let mut index = None;
            while let Some(key) = map.next_key::<&'de str>()? {
                if key == self.spec.tag {
                    index = Some(map.next_value_seed(VariantIndex(self.spec.names))?);
                } else if self.spec.kind != "internal" && key != self.spec.content && self.spec.deny
                {
                    return Err(A::Error::custom(outer_unknown(key, self.spec.outer_fields)));
                } else {
                    map.next_value::<de::IgnoredAny>()?;
                }
            }
            let index = index.ok_or_else(|| A::Error::missing_field(self.spec.tag))?;
            Ok(Tagged {
                name: self.spec.names[index],
                payload: if self.spec.kind == "internal" {
                    Some(Input {
                        content: true,
                        ..self.input
                    })
                } else {
                    None
                },
                kind: self.spec.kind,
                content: self.spec.content,
                extra: None,
                unknown: None,
                outer_fields: self.spec.outer_fields,
            })
        }
    }
    input.value.deserialize_any(Tag { input, spec })
}
