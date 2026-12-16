//! Validate the same field types as the owned manifest without collecting
//! unused buffers. Keep the original field list and Serde attributes shared.
use super::{ArtifactRole, FormalExecutionManifestV1};
use serde::de::{Deserialize, Deserializer, Error, MapAccess, SeqAccess, Unexpected, Visitor};
use std::fmt;

// The release security policy has only booleans. Keep its original defaults.
// For nested owners, finish the original typed decode and drop that field
// before asking for the next one. Individual DTOs still allocate during decode.
pub(super) type ReceiptManifest = FormalExecutionManifestV1<
    Text,
    Policy,
    Roots,
    Checked<super::FormalWorldIdentityV1>,
    Checked<super::FormalHeadRefV1>,
    Checked<oasis7_world_service::formal_result::FormalBusinessResultTreeV1>,
    Checked<super::FormalQualifiedCommitProofV1>,
    Checked<super::SignedNormalDurableSetTransitionV1>,
>;

pub(super) struct Checked<T>(std::marker::PhantomData<fn() -> T>);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Checked<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        drop(T::deserialize(d)?);
        Ok(Self(std::marker::PhantomData))
    }
}

pub(super) struct Text;
pub(super) struct Policy;
pub(super) struct Roots;

impl<'de> Deserialize<'de> for Text {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_string(Self)
    }
}
impl<'de> Visitor<'de> for Text {
    type Value = Self;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a string")
    }
    fn visit_str<E: Error>(self, _: &str) -> Result<Self, E> {
        Ok(Self)
    }
    // String also accepts byte strings when they are valid UTF-8.
    fn visit_bytes<E: Error>(self, bytes: &[u8]) -> Result<Self, E> {
        std::str::from_utf8(bytes)
            .map(|_| Self)
            .map_err(|_| E::invalid_value(Unexpected::Bytes(bytes), &self))
    }
}

impl<'de> Deserialize<'de> for Policy {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_seq(Self)
    }
}
impl<'de> Visitor<'de> for Policy {
    type Value = Self;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a sequence")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self, A::Error> {
        while seq.next_element::<u8>()?.is_some() {}
        Ok(Self)
    }
}

impl<'de> Deserialize<'de> for Roots {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_map(Self)
    }
}
impl<'de> Visitor<'de> for Roots {
    type Value = Self;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a map")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self, A::Error> {
        while map.next_entry::<ArtifactRole, Text>()?.is_some() {}
        Ok(Self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::de::DeserializeOwned;
    use std::collections::BTreeMap;

    #[test]
    fn nested_owners_drop_before_the_next_field_even_on_late_error() {
        use std::cell::Cell;
        thread_local! { static LIVE: Cell<usize> = const { Cell::new(0) }; }
        struct Owner(String);
        impl<'de> Deserialize<'de> for Owner {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                LIVE.with(|count| assert_eq!(count.get(), 0));
                let text = String::deserialize(d)?;
                LIVE.with(|count| count.set(1));
                Ok(Self(text))
            }
        }
        impl Drop for Owner {
            fn drop(&mut self) {
                assert_eq!(self.0, "ok");
                LIVE.with(|count| assert_eq!(count.replace(0), 1));
            }
        }
        type Pair = (Checked<Owner>, Option<Checked<Owner>>);
        for second in [Some("ok"), None] {
            let raw = serde_cbor::to_vec(&("ok", second)).unwrap();
            let pair = serde_cbor::from_slice::<Pair>(&raw).unwrap();
            assert_eq!(pair.1.is_some(), second.is_some());
            LIVE.with(|count| assert_eq!(count.get(), 0));
        }
        let invalid = serde_cbor::to_vec(&("ok", false)).unwrap();
        assert!(serde_cbor::from_slice::<Pair>(&invalid).is_err());
        LIVE.with(|count| assert_eq!(count.get(), 0));
    }

    fn compare<Owned: DeserializeOwned, Stream: DeserializeOwned>(raw: &[u8]) {
        let owned = serde_cbor::from_slice::<Owned>(raw).is_ok();
        assert_eq!(
            serde_cbor::from_slice::<Stream>(raw).is_ok(),
            owned,
            "{raw:?}"
        );
    }

    #[test]
    fn receipt_fields_preserve_owned_cbor_acceptance() {
        for raw in [
            &[0x61, b'a'][..],
            &[0x41, b'a'],
            &[0x41, 0xff],
            &[0x7f, 0x61, b'a', 0xff],
            &[0x82, 0, 0x18, 255],
            &[0x9f, 0, 0xff],
            &[0x81, 0x19, 1, 0],
            &[0x81, 0x20],
            &[0xa0],
            &[0xa1, 0x61, b'x', 0x60],
            &[0xa1, 0, 0x41, 0xff],
        ] {
            compare::<String, Text>(raw);
            compare::<Vec<u8>, Policy>(raw);
            compare::<BTreeMap<ArtifactRole, String>, Roots>(raw);
        }
        let mut roots = serde_cbor::to_vec(&BTreeMap::from([
            (ArtifactRole::Input, "input"),
            (ArtifactRole::Result, "result"),
        ]))
        .unwrap();
        for end in 0..=roots.len() {
            compare::<BTreeMap<ArtifactRole, String>, Roots>(&roots[..end]);
        }
        roots.push(0);
        compare::<BTreeMap<ArtifactRole, String>, Roots>(&roots);
    }
}
