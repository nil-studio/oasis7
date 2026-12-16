//! Validate the same field types as the owned manifest without collecting
//! unused buffers. Keep the original field list and Serde attributes shared.
use super::{ArtifactRole, FormalExecutionManifestV1};
use serde::de::{Deserialize, Deserializer, Error, MapAccess, SeqAccess, Unexpected, Visitor};
use std::fmt;

pub(super) type ReceiptManifest = FormalExecutionManifestV1<Text, Policy, Roots>;

#[derive(Default)]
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
