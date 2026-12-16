//! Exact VersionActivationV1 commitment. No locator, certificate, self
//! digest or containing block can be part of this encoding.
use super::*;
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use serde::de::{SeqAccess, Visitor};

#[path = "activation_core_storage.rs"]
mod storage;

const SET_LIMIT: usize = 1024;
const SHAPE: &str = "activation core shape";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Ord, PartialOrd)]
pub(in crate::world) struct Hash32(pub RuleHashV1);

impl Hash32 {
    pub(super) fn hex(text: &str) -> Result<Self> {
        let mut hash = [0; 32];
        if text.len() != 64 || text.bytes().any(|c| c.is_ascii_uppercase()) {
            return Err(Invalid("noncanonical digest"));
        }
        hex::decode_to_slice(text, &mut hash).map_err(|_| Invalid("invalid digest"))?;
        Ok(Self(hash))
    }
}

impl Serialize for Hash32 {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_bytes(&self.0)
    }
}

impl<'de> Deserialize<'de> for Hash32 {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let bytes = <&[u8]>::deserialize(d)?;
        Ok(Self(bytes.try_into().map_err(|_| {
            serde::de::Error::custom("expected Hash32")
        })?))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::world) struct Scope {
    pub world_id: String,
    pub branch_id: String,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::world) struct Reference {
    pub digest: Hash32,
    pub byte_length: u64,
}

impl Reference {
    pub(super) fn check<C: FnMut() -> bool>(
        &self,
        bytes: &[u8],
        limit: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        if bytes.is_empty() || bytes.len() > limit || bytes.len() as u64 != self.byte_length {
            return Err(Invalid("activation reference length"));
        }
        if sha256(bytes, ctx)? != self.digest.0 {
            return Err(Invalid("activation reference digest"));
        }
        Ok(())
    }
}

pub(super) fn sha256<C: FnMut() -> bool>(
    bytes: &[u8],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<RuleHashV1> {
    let mut digest = Sha256::new();
    for chunk in bytes.chunks(8192) {
        let bytes = chunk.len() as u64;
        ctx.charge_work(1 + bytes.div_ceil(64), bytes)?;
        digest.update(chunk);
    }
    Ok(digest.finalize().into())
}

pub(super) fn domain_hash(domain: &[u8], bytes: &[u8]) -> RuleHashV1 {
    Sha256::new()
        .chain_update(domain)
        .chain_update([0u8])
        .chain_update(bytes)
        .finalize()
        .into()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::world) struct Binding {
    pub module_id: String,
    pub module_version: String,
    pub wasm_hash: Hash32,
    pub artifact_identity_hash: Hash32,
}

impl Binding {
    pub(super) fn key(&self) -> (&str, &str, Hash32) {
        (&self.module_id, &self.module_version, self.wasm_hash)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::world) struct Migration {
    pub object_kind: String,
    pub namespace: String,
    pub name: String,
    pub from_schema_version: u64,
    pub to_schema_version: u64,
    pub from_schema_hash: Hash32,
    pub to_schema_hash: Hash32,
    pub migration_wasm_hash: Hash32,
    pub migration_manifest_hash: Hash32,
    pub instance_id: String,
    pub entity_id: String,
    pub output_limit_bytes: u64,
}

impl Migration {
    fn key(&self) -> (&str, &str, &str, &str, &str) {
        (
            &self.object_kind,
            &self.namespace,
            &self.name,
            &self.instance_id,
            &self.entity_id,
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::world) struct Core {
    pub schema_version: String,
    pub scope: Scope,
    pub proposal_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prior_activation_id: Option<Hash32>,
    pub base_manifest_hash: Hash32,
    pub new_manifest_hash: Hash32,
    pub from_execution_version: String,
    pub to_execution_version: String,
    pub effective_canonical_height: u64,
    pub metering_schedule_version: String,
    pub metering_schedule_hash: Hash32,
    #[serde(deserialize_with = "bounded_set")]
    pub artifact_identities: Vec<Binding>,
    pub compatibility_declaration_hash: Hash32,
    #[serde(deserialize_with = "bounded_set")]
    pub migrations: Vec<Migration>,
    pub governance_receipt_ref: Reference,
}

// Local admission ceiling. Reject oversized CBOR length hints before
// allocating a typed Vec, including when almost no actual bytes follow.
fn bounded_set<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Vec<T>, D::Error> {
    struct Set<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> Visitor<'de> for Set<T> {
        type Value = Vec<T>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a bounded definite set")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<Vec<T>, A::Error> {
            let Some(len @ 0..=SET_LIMIT) = seq.size_hint() else {
                return Err(serde::de::Error::custom("activation set length"));
            };
            let mut values = Vec::new();
            values
                .try_reserve_exact(len)
                .map_err(|_| serde::de::Error::custom("activation set capacity"))?;
            if values.capacity() != len {
                return Err(serde::de::Error::custom("activation set capacity"));
            }
            for _ in 0..len {
                values.push(
                    seq.next_element()?
                        .ok_or_else(|| serde::de::Error::custom("short set"))?,
                );
            }
            Ok(values)
        }
    }
    d.deserialize_seq(Set(std::marker::PhantomData))
}

pub(super) fn id(text: &str) -> bool {
    (1..=256).contains(&text.len())
}

// Preserve the schema-specific error for malformed evidence, but never
// relabel exhaustion, cancellation or a previously failed control context.
fn evidence_error(
    error: oasis7_world_state::control_page_cbor::ControlPageError,
    mismatch: &'static str,
) -> StageError {
    match error {
        oasis7_world_state::control_page_cbor::ControlPageError::Invalid(_) => Invalid(mismatch),
        other => StageError::Control(other),
    }
}

// The caller has already checked the byte bound. Scan the original before
// serde allocates typed fields. Canonical comparison is still required.
pub(super) fn decode_original<T: serde::de::DeserializeOwned, C: FnMut() -> bool>(
    bytes: &[u8],
    mismatch: &'static str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<T> {
    ctx.preflight_definite_cbor(bytes)
        .map_err(|error| evidence_error(error, mismatch))?;
    serde_cbor::from_slice(bytes).map_err(|_| Invalid(mismatch))
}

pub(super) fn require_original<T: Serialize, C: FnMut() -> bool>(
    value: &T,
    original: &[u8],
    mismatch: &'static str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    ctx.require_canonical_cbor(value, original)
        .map_err(|error| evidence_error(error, mismatch))
}

pub(super) fn decode<C: FnMut() -> bool>(
    bytes: &[u8],
    limit: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<Core>> {
    if bytes.len() > limit {
        return Err(Invalid("activation core limit"));
    }
    ctx.charge_work(1, bytes.len() as u64)?;
    ctx.preflight_definite_cbor(bytes)
        .map_err(|error| evidence_error(error, SHAPE))?;
    ctx.qualify_owned_control_allocations()?;
    // The separate borrowed pass cannot use the declared counts as an
    // allocation hint. Pay for the scan before inspecting either list.
    ctx.charge_work(1 + bytes.len() as u64, bytes.len() as u64)?;
    let required = storage::required(bytes).ok_or(Invalid(SHAPE))?;
    ctx.charge_work(1, required as u64)?;
    let reservation = ctx
        .memory_budget()
        .reserve(required, MemoryClass::Ordinary)?;
    let core: Core = serde_cbor::from_slice(bytes).map_err(|_| Invalid(SHAPE))?;
    if core.schema_version != "VersionActivationV1"
        || ![
            &core.scope.world_id,
            &core.scope.branch_id,
            &core.proposal_id,
            &core.from_execution_version,
            &core.to_execution_version,
            &core.metering_schedule_version,
        ]
        .into_iter()
        .all(|v| id(v))
    {
        return Err(Invalid("unsupported activation version or identifier"));
    }
    let mut previous = None;
    for binding in &core.artifact_identities {
        ctx.charge_work(1, 0)?;
        let key = binding.key();
        if !id(key.0) || !id(key.1) || previous.is_some_and(|last| last >= key) {
            return Err(Invalid("invalid activation artifact set"));
        }
        previous = Some(key);
    }
    let mut previous = None;
    for migration in &core.migrations {
        ctx.charge_work(1, 0)?;
        let key = migration.key();
        if !matches!(key.0, "component" | "event")
            || ![key.1, key.2, key.3, key.4].into_iter().all(id)
            || migration.from_schema_version == 0
            || migration.to_schema_version == 0
            || migration.from_schema_version == migration.to_schema_version
            || migration.output_limit_bytes == 0
            || previous.is_some_and(|last| last >= key)
        {
            return Err(Invalid("invalid activation migration set"));
        }
        previous = Some(key);
    }
    ctx.charge_work(1, bytes.len() as u64)?;
    require_original(&core, bytes, "noncanonical activation core", ctx)?;
    Ok(reservation.retain(core))
}
