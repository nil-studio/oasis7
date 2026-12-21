use super::wire::MAX_PACKAGE;
#[cfg(test)]
use super::wire::encode;
use super::*;
use serde::de::{self, SeqAccess, Visitor};
use std::io::{self, Write};
#[path = "package_reader.rs"]
mod reader;
pub(super) use reader::staged as decode_staged;
const DOMAIN: &str = "oasis7.bft.private-candidate.package.v1";
#[derive(Serialize)]
struct Out<'a> {
    domain: &'static str,
    schema_version: u32,
    public_value: &'a BftHeaderValueV3,
    #[serde(serialize_with = "bytes")]
    actions_cbor: &'a [u8],
    dependency_nodes: Vec<OutNode<'a>>,
}
#[derive(Serialize)]
struct OutNode<'a> {
    digest: &'a str,
    #[serde(serialize_with = "bytes")]
    bytes: &'a [u8],
}
fn bytes<S: serde::Serializer>(v: &&[u8], s: S) -> Result<S::Ok, S::Error> {
    s.serialize_bytes(v)
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct In {
    domain: String,
    schema_version: u32,
    public_value: BftHeaderValueV3,
    #[serde(deserialize_with = "actions", serialize_with = "vec_bytes")]
    actions_cbor: Vec<u8>,
    #[serde(deserialize_with = "nodes")]
    dependency_nodes: Vec<InNode>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct InNode {
    digest: String,
    #[serde(deserialize_with = "node_bytes", serialize_with = "vec_bytes")]
    bytes: Vec<u8>,
}
fn vec_bytes<S: serde::Serializer>(v: &[u8], s: S) -> Result<S::Ok, S::Error> {
    s.serialize_bytes(v)
}
fn actions<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
    read_bytes(d, 1024 * 1024)
}
fn node_bytes<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
    read_bytes(d, 4 * 1024 * 1024 + 128)
}
fn read_bytes<'de, D: serde::Deserializer<'de>>(d: D, max: usize) -> Result<Vec<u8>, D::Error> {
    struct Bound(usize);
    impl Visitor<'_> for Bound {
        type Value = Vec<u8>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("bounded compact private bytes")
        }
        fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<Vec<u8>, E> {
            if v.len() > self.0 {
                return Err(E::custom("private bytes capacity"));
            }
            Ok(v.to_vec())
        }
    }
    d.deserialize_bytes(Bound(max))
}
fn nodes<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<InNode>, D::Error> {
    struct Nodes;
    impl<'de> Visitor<'de> for Nodes {
        type Value = Vec<InNode>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("at most4096private nodes")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Self::Value, A::Error> {
            if a.size_hint().is_some_and(|n| n > 4096) {
                return Err(de::Error::custom("private nodes declared count"));
            }
            let mut nodes = Vec::new();
            let mut total = 0usize;
            while let Some(n) = a.next_element::<InNode>()? {
                if nodes.len() == 4096 {
                    return Err(de::Error::custom("private nodes count"));
                }
                total = total
                    .checked_add(n.bytes.len())
                    .filter(|n| *n <= 64 * 1024 * 1024)
                    .ok_or_else(|| de::Error::custom("private dependency bytes"))?;
                nodes.push(n);
            }
            Ok(nodes)
        }
    }
    d.deserialize_seq(Nodes)
}
fn validate_dependency_nodes(nodes: &[(String, Vec<u8>)]) -> Result<(), String> {
    if nodes.len() > 4096 || !nodes.windows(2).all(|n| n[0].0 < n[1].0) {
        return Err("private dependency count/order".into());
    }
    let mut total = 0usize;
    for (d, b) in nodes {
        wire::hash(d)?;
        if b.len() > 4 * 1024 * 1024 + 128 || blake3::hash(b).to_hex().as_str() != d {
            return Err("private dependency digest/bytes".into());
        }
        oasis7_formal_protocol::controlled_authority::formal::business_index::BusinessIndexNodeV1::decode(b)
            .map_err(|_| "private dependency node schema")?;
        total = total
            .checked_add(b.len())
            .filter(|n| *n <= 64 * 1024 * 1024)
            .ok_or("private closure byte capacity")?;
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum PaidPackageError {
    Binding(String),
    Actions(oasis7_consensus::private_actions_budget_v3::DecodeError),
    Dependency(String),
}

/// Validate a V3 private candidate package under `MemoryBudget`.
/// Returned `PaidPrivateActions` keeps its own reservation after `raw_actions` drops;
/// any failure drops decoded actions and refunds their budget before returning.
pub(super) fn validate_paid(
    public_value: &BftHeaderValueV3,
    raw_actions: &oasis7_proto::memory_budget::ReservedValue<Vec<u8>>,
    dependency_nodes: &[(String, Vec<u8>)],
    memory: &oasis7_proto::memory_budget::MemoryBudget,
    work: &mut usize,
    cancel: &mut dyn FnMut() -> bool,
) -> Result<oasis7_consensus::private_actions_budget_v3::PaidPrivateActions, PaidPackageError> {
    public_value
        .header
        .validate()
        .map_err(PaidPackageError::Binding)?;
    public_value
        .execution_commitment
        .validate()
        .map_err(PaidPackageError::Binding)?;
    let bound = public_value
        .validate_binding()
        .map_err(PaidPackageError::Binding)?;
    let paid = oasis7_consensus::private_actions_budget_v3::PaidPrivateActions::decode_bound(
        &bound,
        raw_actions,
        memory,
        work,
        cancel,
    )
    .map_err(PaidPackageError::Actions)?;
    validate_dependency_nodes(dependency_nodes).map_err(PaidPackageError::Dependency)?;
    Ok(paid)
}

pub(super) fn validate(p: &NodeBftPrivateCandidatePackageV3) -> Result<(), String> {
    if p.candidate.actions_cbor.len() > oasis7_bft_protocol::BFT_MAX_ACTIONS_CBOR_BYTES_V1 {
        return Err("private actions byte capacity".into());
    }
    let memory = oasis7_proto::memory_budget::MemoryBudget::new(16 << 20, 0)
        .map_err(|_| "private package decode memory budget".to_string())?;
    let bytes = p.candidate.actions_cbor.clone();
    let raw = memory
        .reserve(
            bytes.capacity(),
            oasis7_proto::memory_budget::MemoryClass::Ordinary,
        )
        .map_err(|_| "private package raw wire memory budget".to_string())?
        .retain(bytes);
    let mut work = raw.len().saturating_mul(4).saturating_add(4096);
    let _paid = validate_paid(
        &p.candidate.public_value,
        &raw,
        &p.dependency_nodes,
        &memory,
        &mut work,
        &mut || false,
    )
    .map_err(|err| match err {
        PaidPackageError::Binding(msg) | PaidPackageError::Dependency(msg) => msg,
        PaidPackageError::Actions(err) => format!("private actions rejected: {err:?}"),
    })?;
    Ok(())
}
/// Count canonical serialized bytes before any full encoded Vec allocation.
/// This avoids the geometric `Vec` growth of `serde_cbor::to_vec` coexisting
/// with the original near-66MiB source and the shared server reservation.
struct BoundedEncodedSize(usize);
impl Write for BoundedEncodedSize {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self
            .0
            .checked_add(bytes.len())
            .filter(|n| *n <= MAX_PACKAGE)
            .ok_or_else(|| io::Error::other("private package encoded capacity"))?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) fn encode_package(p: &NodeBftPrivateCandidatePackageV3) -> Result<Vec<u8>, String> {
    validate(p)?;
    let out = Out {
        domain: DOMAIN,
        schema_version: 1,
        public_value: &p.candidate.public_value,
        actions_cbor: &p.candidate.actions_cbor,
        dependency_nodes: p
            .dependency_nodes
            .iter()
            .map(|(digest, bytes)| OutNode { digest, bytes })
            .collect(),
    };
    let mut size = BoundedEncodedSize(0);
    serde_cbor::to_writer(&mut size, &out).map_err(|_| "private package encoded capacity")?;
    let mut b = Vec::new();
    b.try_reserve_exact(size.0)
        .map_err(|_| "private package encoded allocation")?;
    serde_cbor::to_writer(&mut b, &out).map_err(|_| "private typed encode")?;
    if b.len() != size.0 || b.capacity() > MAX_PACKAGE {
        return Err("private package canonical size or owned capacity differs".into());
    }
    Ok(b)
}
pub(super) fn decode_package(b: &[u8]) -> Result<NodeBftPrivateCandidatePackageV3, String> {
    if b.len() > MAX_PACKAGE {
        return Err("private package capacity".into());
    }
    reader::slice(b)
}
fn finish(p: In) -> Result<NodeBftPrivateCandidatePackageV3, String> {
    let p = NodeBftPrivateCandidatePackageV3 {
        candidate: crate::NodeBftPrivateCandidateV3 {
            public_value: p.public_value,
            actions_cbor: p.actions_cbor,
        },
        dependency_nodes: p
            .dependency_nodes
            .into_iter()
            .map(|n| (n.digest, n.bytes))
            .collect(),
    };
    validate(&p)?;
    Ok(p)
}
pub(super) fn package_digest(b: &[u8]) -> String {
    wire::digest(DOMAIN.as_bytes(), b)
}
