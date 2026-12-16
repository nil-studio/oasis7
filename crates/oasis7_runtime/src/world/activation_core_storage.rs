//! Storage for the private VersionActivationV1 projection only. The outer
//! preflight has already checked the complete definite CBOR tree and depth.
use super::{Binding, Core, Migration, SET_LIMIT};
use serde::{
    Deserialize, Deserializer,
    de::{Error, IgnoredAny, MapAccess, SeqAccess, Visitor},
};
use std::fmt;

struct Count(usize);

impl<'de> Deserialize<'de> for Count {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Entries;
        impl<'de> Visitor<'de> for Entries {
            type Value = Count;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("bounded activation set")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Count, A::Error> {
                let Some(n @ 0..=SET_LIMIT) = seq.size_hint() else {
                    return Err(A::Error::custom("activation set length"));
                };
                for _ in 0..n {
                    seq.next_element::<IgnoredAny>()?
                        .ok_or_else(|| A::Error::custom("short activation set"))?;
                }
                Ok(Count(n))
            }
        }
        d.deserialize_seq(Entries)
    }
}

struct Storage;
impl<'de> Visitor<'de> for Storage {
    type Value = usize;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("activation core map")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<usize, A::Error> {
        let mut bindings = None;
        let mut migrations = None;
        // Require borrowed names. Positional or numeric keys must never let
        // the subsequent struct decoder select an uncounted set.
        while let Some(key) = map.next_key::<&str>()? {
            let field = match key {
                "artifact_identities" => &mut bindings,
                "migrations" => &mut migrations,
                _ => {
                    map.next_value::<IgnoredAny>()?;
                    continue;
                }
            };
            if field.is_some() {
                return Err(A::Error::custom("duplicate activation set"));
            }
            *field = Some(map.next_value::<Count>()?.0);
        }
        let (Some(bindings), Some(migrations)) = (bindings, migrations) else {
            return Err(A::Error::custom("missing activation set"));
        };
        // Both counts are bounded by SET_LIMIT before multiplication.
        Ok(size_of::<Core>()
            + bindings * size_of::<Binding>()
            + migrations * size_of::<Migration>())
    }
}

pub(super) fn required(bytes: &[u8]) -> Option<usize> {
    let mut decoder = serde_cbor::Deserializer::from_slice(bytes);
    let records = decoder.deserialize_map(Storage).ok()?;
    decoder.end().ok()?;
    // Each owned String copies a distinct part of this definite body.
    // Conservatively retain the whole input length for those payloads.
    records.checked_add(bytes.len())
}
