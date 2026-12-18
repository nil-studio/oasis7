//! Original private Node candidates, retained before any remote signing request.
//! The canonical ledger's OS claim protects this subordinate directory.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;

const MAX_RECORD: usize = 4 * 1024 * 1024;
const SCOPE: &str = "formal-bft-header-node-private-v3";
const MARKER: &[u8] = b"oasis7.formal.bft.node_private.required/v3\n";
const COVERED_SOURCE_ORIGIN_DOMAIN: &str = "oasis7.formal.bft.node_private_covered_origin.v1";
const COVERED_SOURCE_LOCAL_DOMAIN: &str = "oasis7.formal.bft.node_private_protected_input.v1";
const COVERED_SOURCE_RECEIVED_DOMAIN: &str =
    "oasis7.formal.bft.node_private_protected_received_input.v1";
const DOMAIN: &str = "oasis7.formal.bft.node_private.v3";
const MULTI_DOMAIN: &str = "oasis7.formal.bft.node_private_candidate.v4";
const SELECTION_DOMAIN: &str = "oasis7.formal.bft.node_private_selection.v5";
const MAX_CANDIDATES_PER_HEIGHT: usize = 16;
const MAX_CANDIDATES: usize = 256;
#[path = "driver_bft_v3_node_private_multivalue.rs"]
mod multivalue;
#[path = "driver_bft_v3_source_private_activation.rs"]
pub(super) mod source_activation;
use source_activation::SourceActivationBindingV1;

#[allow(dead_code)] // Dark #8337. No production switch until joint admission review.
#[derive(Debug)]
pub(super) enum PaidStoreError {
    Record(String),
    Actions(oasis7_consensus::private_actions_budget_v3::DecodeError),
    Catalog(crate::host::execution_bridge::driver_replicated_input::borrowed_catalog::Error),
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Data {
    schema_version: u32,
    domain: String,
    origin: bool,
    ledger_origin_digest: String,
    material_identity: String,
    instance_id: String,
    height: u64,
    value: Option<BftHeaderValueV3>,
    #[serde(deserialize_with = "super::super::super::private::deserialize_actions")]
    actions_cbor: Vec<u8>,
    #[serde(deserialize_with = "bounded_references")]
    references: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    publication_reservation_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_activation: Option<SourceActivationBindingV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    protected_source_origin_ref: Option<String>,
}
impl Data {
    fn validate(&self) -> Result<(), String> {
        if !matches!(
            (self.schema_version, self.domain.as_str()),
            (3, DOMAIN)
                | (4, MULTI_DOMAIN)
                | (5, SELECTION_DOMAIN)
                | (8, COVERED_SOURCE_ORIGIN_DOMAIN)
                | (9, COVERED_SOURCE_LOCAL_DOMAIN)
                | (10, COVERED_SOURCE_RECEIVED_DOMAIN)
        ) || self.height == 0
            || !canonical_hash(&self.ledger_origin_digest)
            || !canonical_hash(&self.material_identity)
            || !canonical_hash(&self.instance_id)
            || self.references.len()
                > super::super::super::super::formal_dependencies::MAX_RETAINED_INDEX_NODES
            || !self.references.windows(2).all(|pair| pair[0] < pair[1])
            || self
                .references
                .iter()
                .any(|reference| !canonical_hash(reference))
        {
            return Err("invalid original Node private record identity or capacity".into());
        }
        if (self.schema_version == 8) != self.source_activation.is_some()
            || (self.schema_version == 8 && !self.origin)
        {
            return Err("covered private Origin activation schema differs".into());
        }
        if let Some(activation) = &self.source_activation {
            activation.validate()?;
        }
        match (
            &self.publication_reservation_ref,
            &self.protected_source_origin_ref,
        ) {
            (Some(metadata), Some(origin))
                if matches!(self.schema_version, 9 | 10)
                    && !self.origin
                    && canonical_hash(metadata)
                    && canonical_hash(origin) => {}
            (None, None) if !matches!(self.schema_version, 9 | 10) => {}
            _ => return Err("covered first original material refs do not match schema".into()),
        }
        if self.schema_version == 5 {
            if self.origin || !self.actions_cbor.is_empty() || self.references.len() != 1 {
                return Err("invalid original local selection".into());
            }
            let value = self
                .value
                .as_ref()
                .ok_or("local selection has no public value")?;
            value.validate_binding()?;
            if value.execution_commitment.height != self.height {
                return Err("local selection height differs".into());
            }
        } else if self.origin {
            if !matches!(self.schema_version, 3 | 8) {
                return Err("foreign Node origin schema".into());
            }
            if self.value.is_some() || !self.actions_cbor.is_empty() {
                return Err("Node H retention record contains candidate data".into());
            }
        } else {
            let value = self
                .value
                .as_ref()
                .ok_or("Node candidate has no public value")?;
            if value.execution_commitment.height != self.height {
                return Err("Node private candidate height differs from commitment".into());
            }
            ValidatedBftPrivatePayloadV3::decode(value.validate_binding()?, &self.actions_cbor)
                .map_err(|_| "original Node private candidate binding rejected")?;
        }
        Ok(())
    }

    /// Dark #8337. Decode candidate actions under `MemoryBudget` without mutating
    /// production `Data::validate` or `usage_with`.
    #[allow(dead_code)]
    pub(super) fn decode_paid_actions(
        &self,
        raw_actions: &oasis7_proto::memory_budget::ReservedValue<Vec<u8>>,
        memory: &oasis7_proto::memory_budget::MemoryBudget,
        work: &mut usize,
        cancel: &mut dyn FnMut() -> bool,
    ) -> Result<oasis7_consensus::private_actions_budget_v3::PaidPrivateActions, PaidStoreError>
    {
        if self.origin || self.schema_version == 5 {
            return Err(PaidStoreError::Record(
                "Node private record is not an action candidate".into(),
            ));
        }
        let value = self
            .value
            .as_ref()
            .ok_or_else(|| PaidStoreError::Record("Node candidate has no public value".into()))?;
        if value.execution_commitment.height != self.height {
            return Err(PaidStoreError::Record(
                "Node private candidate height differs from commitment".into(),
            ));
        }
        if raw_actions.as_slice() != self.actions_cbor.as_slice() {
            return Err(PaidStoreError::Record(
                "budgeted candidate bytes differ from retained private record".into(),
            ));
        }
        let bound = value.validate_binding().map_err(PaidStoreError::Record)?;
        oasis7_consensus::private_actions_budget_v3::PaidPrivateActions::decode_bound(
            &bound,
            raw_actions,
            memory,
            work,
            cancel,
        )
        .map_err(PaidStoreError::Actions)
    }

    /// Dark #8337. Bridge a budgeted V3 candidate directly into `OwnedBatch`:
    /// `raw_actions` is dropped before catalog retention so decoded actions stay
    /// continuously covered by `MemoryBudget` across wire-buffer release.
    #[allow(dead_code)]
    pub(super) fn retain_paid_catalog(
        &self,
        raw_actions: oasis7_proto::memory_budget::ReservedValue<Vec<u8>>,
        memory: &oasis7_proto::memory_budget::MemoryBudget,
        decode_work: &mut usize,
        catalog_work: &mut oasis7_wasm_abi::CanonicalCborWorkV1,
        cancel: &mut dyn FnMut() -> bool,
        maximum: usize,
    ) -> Result<
        crate::host::execution_bridge::driver_replicated_input::borrowed_catalog::OwnedBatch,
        PaidStoreError,
    > {
        let paid = self.decode_paid_actions(&raw_actions, memory, decode_work, cancel)?;
        drop(raw_actions);
        crate::host::execution_bridge::driver_replicated_input::borrowed_catalog::retain_paid_actions(
            paid.into_reserved(),
            memory,
            catalog_work,
            cancel,
            maximum,
        )
        .map_err(PaidStoreError::Catalog)
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        self.validate()?;
        let bytes = serde_cbor::to_vec(self).map_err(|_| "encode original private Node record")?;
        if bytes.len() > MAX_RECORD {
            return Err("private Node record byte capacity".into());
        }
        Ok(bytes)
    }
    fn digest(&self) -> Result<String, String> {
        Ok(blake3_hex(&self.bytes()?))
    }
    fn retained(&self) -> Result<BTreeSet<String>, String> {
        Ok(self
            .references
            .iter()
            .cloned()
            .chain(self.source_activation.iter().map(|a| a.reference.clone()))
            .chain(self.publication_reservation_ref.iter().cloned())
            .chain(self.protected_source_origin_ref.iter().cloned())
            .chain([self.digest()?])
            .collect())
    }
    fn shard(&self) -> String {
        if self.schema_version == 5 {
            format!(
                "ledger-{}-selection-{:020}",
                self.ledger_origin_digest, self.height
            )
        } else if matches!(self.schema_version, 4 | 10) {
            format!(
                "ledger-{}-height-{:020}-header-{}",
                self.ledger_origin_digest,
                self.height,
                self.value
                    .as_ref()
                    .expect("validated candidate")
                    .header
                    .block_id()
                    .expect("validated header")
            )
        } else if self.origin {
            format!("ledger-{}-origin", self.ledger_origin_digest)
        } else {
            format!(
                "ledger-{}-height-{:020}",
                self.ledger_origin_digest, self.height
            )
        }
    }
}

#[derive(Clone)]
struct Slot {
    data: Data,
    complete: bool,
}

pub(super) struct NodePrivateStore {
    instance_id: String,
    dir: PathBuf,
    store: LocalCasStore,
    origin: Option<Slot>,
    candidates: BTreeMap<u64, Slot>,
    values: BTreeMap<(u64, String), Slot>,
    selections: BTreeMap<u64, Slot>,
}

struct SeedReader {
    nodes: BTreeMap<String, Vec<u8>>,
    pending_references: Option<BTreeSet<String>>,
    fallback: Arc<dyn BusinessIndexNodeReader + Send + Sync>,
}
impl BusinessIndexNodeReader for SeedReader {
    fn read_node(&self, digest: &str) -> Result<Option<Vec<u8>>, String> {
        if let Some(bytes) = self.nodes.get(digest) {
            return Ok(Some(bytes.clone()));
        }
        if self
            .pending_references
            .as_ref()
            .is_none_or(|refs| refs.contains(digest))
        {
            return self.fallback.read_node(digest);
        }
        Ok(None)
    }
}

impl NodePrivateStore {
    /// A completed H record supplies only its original verified CAS nodes.
    /// Fallback is allowed solely before original Node initialization completes.
    pub(super) fn open(
        records: &Path,
        store: LocalCasStore,
        fallback: Arc<dyn BusinessIndexNodeReader + Send + Sync>,
    ) -> Result<(Self, Arc<dyn BusinessIndexNodeReader + Send + Sync>), String> {
        let dir = records
            .join(storage::DIRECTORY)
            .join(storage::NODE_PRIVATE_DIRECTORY);
        if fs::symlink_metadata(&dir).is_ok() {
            crate::controlled_live_config::require_private_owned(&dir, true)?;
        }
        let origin = read_slot(&dir.join("origin.cbor"))?;
        let instance_id = match &origin {
            Some(slot) => slot.data.instance_id.clone(),
            None => {
                let mut nonce = [0u8; 32];
                getrandom::fill(&mut nonce)
                    .map_err(|_| "generate private Node instance identity")?;
                hex::encode(nonce)
            }
        };
        let mut nodes = BTreeMap::new();
        let pending_references = match &origin {
            Some(slot) => {
                if !slot.data.origin || slot.data.schema_version != 3 {
                    return Err("ordinary Node requires its original uncovered Origin".into());
                }
                let marker = common_storage::read_optional_bytes(&dir.join("ready"), MARKER.len())?;
                if marker.is_some()
                    && common_storage::read_optional_bytes(&dir.join("origin.cbor"), MAX_RECORD)?
                        .is_none()
                {
                    return Err("Node ready marker lost its original origin record".into());
                }
                if slot.complete && marker.as_deref() != Some(MARKER) {
                    return Err("completed Node origin lost its original marker".into());
                }
                let retention_required = retention_required(&dir.join("origin.cbor"))?;
                if retention_required {
                    verify_material(&store, &slot.data)?;
                }
                let mut retained_bytes = 0usize;
                for reference in &slot.data.references {
                    match common_storage::read_cas_bounded(
                        &store,
                        reference,
                        formal_dependencies::BUSINESS_INDEX_MAX_NODE_BYTES,
                    ) {
                        Ok(bytes) => {
                            retained_bytes = retained_bytes
                                .checked_add(bytes.len())
                                .ok_or("Node H dependency byte capacity")?;
                            if retained_bytes > formal_dependencies::MAX_RETAINED_INDEX_TOTAL_BYTES
                            {
                                return Err("Node H dependency byte capacity".into());
                            }
                            nodes.insert(reference.clone(), bytes);
                        }
                        Err(_) if !retention_required => {}
                        Err(_) => return Err("original Node H dependency is missing".into()),
                    }
                }
                if slot.complete {
                    Some(BTreeSet::new())
                } else {
                    Some(slot.data.references.iter().cloned().collect())
                }
            }
            None => {
                match fs::read_dir(&dir) {
                    Ok(mut entries) => {
                        if entries.next().is_some() {
                            return Err("Node private files lost their original origin".into());
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => return Err("inspect original Node private directory".into()),
                }
                None
            }
        };
        let source = Arc::new(SeedReader {
            nodes,
            pending_references,
            fallback,
        });
        Ok((
            Self {
                instance_id,
                dir,
                store,
                origin,
                candidates: BTreeMap::new(),
                values: BTreeMap::new(),
                selections: BTreeMap::new(),
            },
            source,
        ))
    }

    pub(super) fn instance_id(&self) -> &str {
        &self.instance_id
    }

    pub(super) fn bind_origin(
        &mut self,
        ledger_origin: &str,
        material: &str,
        h: u64,
        nodes: &BTreeMap<String, Vec<u8>>,
        reserve: &mut impl FnMut(usize) -> Result<(), String>,
    ) -> Result<(), String> {
        let data = Data {
            schema_version: 3,
            domain: DOMAIN.into(),
            origin: true,
            ledger_origin_digest: ledger_origin.into(),
            material_identity: material.into(),
            instance_id: self.instance_id.clone(),
            height: h,
            value: None,
            actions_cbor: Vec::new(),
            references: nodes.keys().cloned().collect(),
            publication_reservation_ref: None,
            source_activation: None,
            protected_source_origin_ref: None,
        };
        if self.origin.as_ref().is_some_and(|slot| slot.data != data) {
            return Err("Node private origin differs from its exact qualified H".into());
        }
        if self.origin.is_none() {
            let prefix = format!("ledger-{}-", data.ledger_origin_digest);
            if self
                .store
                .list_pin_scope_shards(SCOPE)
                .map_err(|_| "inspect original Node H receipt")?
                .iter()
                .any(|shard| shard.starts_with(&prefix))
            {
                return Err(
                    "original Node H metadata is missing; receipt cannot initialize it".into(),
                );
            }
        }
        ensure_private_directory(&self.dir)?;
        self.origin.get_or_insert(Slot {
            data: data.clone(),
            complete: false,
        });
        self.load_inventory(ledger_origin, material, h)?;
        reserve(self.usage_with(None, nodes)?)?;
        publish(
            &self.store,
            &self.dir.join("origin.cbor"),
            &data,
            nodes,
            self.origin.as_ref().unwrap().complete,
            true,
        )?;
        self.origin = Some(Slot {
            data,
            complete: true,
        });
        self.verify_inventory_pins()?;
        Ok(())
    }

    fn load_inventory(&mut self, origin: &str, material: &str, h: u64) -> Result<(), String> {
        let mut heights = BTreeSet::new();
        let mut multi = BTreeSet::new();
        let mut selections = BTreeSet::new();
        let mut inventory_bytes = 0u64;
        for (count, entry) in fs::read_dir(&self.dir)
            .map_err(|_| "read private Node inventory")?
            .enumerate()
        {
            if count > 8 * (MAX_CANDIDATES + 64) + 8 {
                return Err("private Node directory capacity".into());
            }
            let entry = entry.map_err(|_| "inspect private Node inventory")?;
            if !entry
                .file_type()
                .map_err(|_| "inspect Node inventory file type")?
                .is_file()
            {
                return Err("private Node inventory contains a nonregular file".into());
            }
            inventory_bytes = inventory_bytes
                .checked_add(
                    entry
                        .metadata()
                        .map_err(|_| "inspect Node inventory bytes")?
                        .len(),
                )
                .filter(|bytes| *bytes <= 512 * 1024 * 1024)
                .ok_or("private Node inventory cumulative byte capacity")?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| "non-UTF8 private Node file")?;
            let target = files::stage_target(&name).unwrap_or(&name);
            if [
                "origin.cbor",
                "origin.intent.cbor",
                "origin.reservation.cbor",
                "ready",
            ]
            .contains(&target)
            {
                continue;
            }
            if let Some((height, id)) = multivalue::parse_target(target)? {
                if height <= h || height - h > 64 {
                    return Err("private Node height capacity".into());
                }
                if let Some(id) = id {
                    multi.insert((height, id));
                } else {
                    selections.insert(height);
                }
                continue;
            }
            let rest = target
                .strip_prefix("candidate-")
                .ok_or("unknown private Node file; preserved")?;
            let digits = rest.get(..20).ok_or("invalid private Node filename")?;
            let suffix = rest.get(20..).ok_or("invalid private Node filename")?;
            if ![".cbor", ".intent.cbor", ".reservation.cbor"].contains(&suffix)
                || !digits.bytes().all(|byte| byte.is_ascii_digit())
            {
                return Err("invalid private Node candidate filename".into());
            }
            let height: u64 = digits.parse().map_err(|_| "private Node height overflow")?;
            if height <= h || height - h > 64 {
                return Err("private Node height capacity".into());
            }
            heights.insert(height);
        }
        if heights.len() + multi.len() > MAX_CANDIDATES || selections.len() > 64 {
            return Err("Node candidate inventory count capacity".into());
        }
        let mut per_height = BTreeMap::<u64, usize>::new();
        for height in heights
            .iter()
            .copied()
            .chain(multi.iter().map(|(height, _)| *height))
        {
            let count = per_height.entry(height).or_default();
            *count += 1;
            if *count > MAX_CANDIDATES_PER_HEIGHT {
                return Err("Node per-height candidate inventory capacity".into());
            }
        }
        for height in heights {
            let slot = read_slot(&self.candidate_path(height))?
                .ok_or("private Node candidate identity is missing")?;
            if slot.data.schema_version != 3
                || slot.data.origin
                || slot.data.height != height
                || slot.data.ledger_origin_digest != origin
                || slot.data.material_identity != material
                || slot.data.instance_id != self.instance_id
            {
                return Err("private Node candidate differs from original H identity".into());
            }
            if retention_required(&self.candidate_path(height))? {
                verify_material(&self.store, &slot.data)?;
            }
            self.candidates.insert(height, slot);
        }
        self.load_multivalue_inventory(origin, material, &multi, &selections)?;
        self.check_counts(None)?;
        Ok(())
    }
    fn verify_inventory_pins(&self) -> Result<(), String> {
        let origin = self.origin.as_ref().ok_or("Node origin unavailable")?;
        let prefix = format!("ledger-{}-", origin.data.ledger_origin_digest);
        let known: BTreeSet<_> = std::iter::once(origin.data.shard())
            .chain(self.candidates.values().map(|slot| slot.data.shard()))
            .chain(self.values.values().map(|slot| slot.data.shard()))
            .chain(self.selections.values().map(|slot| slot.data.shard()))
            .collect();
        for shard in self
            .store
            .list_pin_scope_shards(SCOPE)
            .map_err(|_| "read Node retention inventory")?
        {
            if shard.starts_with(&prefix) && !known.contains(&shard) {
                return Err("Node retention receipt lost its original private metadata".into());
            }
        }
        Ok(())
    }
    pub(super) fn origin_nodes(&self) -> Result<Vec<(String, Vec<u8>)>, String> {
        let slot = self.origin.as_ref().ok_or("Node origin unavailable")?;
        verify_original_slot(&self.store, &self.dir.join("origin.cbor"), slot)?;
        if common_storage::read_optional_bytes(&self.dir.join("ready"), MARKER.len())?.as_deref()
            != Some(MARKER)
        {
            return Err("original Node ready marker is missing or changed".into());
        }
        let origin = &slot.data;
        origin
            .references
            .iter()
            .map(|reference| {
                common_storage::read_cas_bounded(
                    &self.store,
                    reference,
                    formal_dependencies::BUSINESS_INDEX_MAX_NODE_BYTES,
                )
                .map(|bytes| (reference.clone(), bytes))
            })
            .collect()
    }
    pub(super) fn candidate(
        &self,
        height: u64,
    ) -> Result<Option<NodeBftPrivateCandidateV3>, String> {
        let Some(slot) = self.candidates.get(&height) else {
            return self.selected_candidate(height);
        };
        verify_original_slot(&self.store, &self.candidate_path(height), slot)?;
        Ok(Some(NodeBftPrivateCandidateV3 {
            public_value: slot
                .data
                .value
                .clone()
                .ok_or("private Node candidate value missing")?,
            actions_cbor: slot.data.actions_cbor.clone(),
        }))
    }
    pub(super) fn retain(
        &mut self,
        candidate: &NodeBftPrivateCandidateV3,
        nodes: &BTreeMap<String, Vec<u8>>,
        reserve: &mut impl FnMut(usize) -> Result<(), String>,
    ) -> Result<String, String> {
        let height = candidate.public_value.execution_commitment.height;
        if self.selections.contains_key(&height)
            || self
                .values
                .contains_key(&(height, candidate.public_value.block_id()?))
        {
            return self.select_received(candidate, nodes, reserve);
        }
        self.check_counts(Some((height, candidate.public_value.block_id()?)))?;
        let origin = &self
            .origin
            .as_ref()
            .ok_or("private Node origin unavailable")?
            .data;
        if height <= origin.height || height - origin.height > 64 {
            return Err("private Node height capacity".into());
        }
        let data = Data {
            schema_version: 3,
            domain: DOMAIN.into(),
            origin: false,
            ledger_origin_digest: origin.ledger_origin_digest.clone(),
            material_identity: origin.material_identity.clone(),
            instance_id: self.instance_id.clone(),
            height,
            value: Some(candidate.public_value.clone()),
            actions_cbor: candidate.actions_cbor.clone(),
            references: nodes.keys().cloned().collect(),
            publication_reservation_ref: None,
            source_activation: None,
            protected_source_origin_ref: None,
        };
        data.validate()?;
        if self
            .candidates
            .get(&height)
            .is_some_and(|slot| slot.data != data)
        {
            return Err(
                "Node height already retains a different original private candidate".into(),
            );
        }
        if let Some(slot) = self.candidates.get(&height) {
            verify_original_slot(&self.store, &self.candidate_path(height), slot)?;
        }
        let complete = self
            .candidates
            .get(&height)
            .is_some_and(|slot| slot.complete);
        reserve(self.usage_with(Some(&data), nodes)?)?;
        self.candidates.entry(height).or_insert(Slot {
            data: data.clone(),
            complete: false,
        });
        publish(
            &self.store,
            &self.candidate_path(height),
            &data,
            nodes,
            complete,
            false,
        )?;
        self.candidates.insert(
            height,
            Slot {
                data: data.clone(),
                complete: true,
            },
        );
        data.digest()
    }
    pub(super) fn usage(&self) -> Result<usize, String> {
        self.usage_with(None, &BTreeMap::new())
    }
    fn usage_with(
        &self,
        additional: Option<&Data>,
        nodes: &BTreeMap<String, Vec<u8>>,
    ) -> Result<usize, String> {
        let mut bytes = 0usize;
        let mut refs = BTreeSet::new();
        for data in self
            .origin
            .iter()
            .map(|slot| &slot.data)
            .chain(
                self.candidates
                    .values()
                    .chain(self.values.values())
                    .chain(self.selections.values())
                    .filter(|slot| additional.is_none_or(|a| a.shard() != slot.data.shard()))
                    .map(|slot| &slot.data),
            )
            .chain(additional)
        {
            bytes = bytes
                .checked_add(
                    data.bytes()?
                        .len()
                        .checked_mul(2)
                        .ok_or("Node capacity overflow")?,
                )
                .filter(|sum| *sum <= 512 * 1024 * 1024)
                .ok_or("Node cumulative material capacity")?;
            if data.schema_version != 5 {
                refs.extend(data.references.iter().cloned());
            }
        }
        if refs.len() > formal_dependencies::MAX_RETAINED_INDEX_NODES {
            return Err("Node retained index count capacity".into());
        }
        let mut dependency_bytes = 0usize;
        for reference in refs {
            let size = if let Some(data) = nodes.get(&reference) {
                data.len()
            } else {
                common_storage::read_cas_bounded(
                    &self.store,
                    &reference,
                    formal_dependencies::BUSINESS_INDEX_MAX_NODE_BYTES,
                )?
                .len()
            };
            dependency_bytes = dependency_bytes
                .checked_add(size)
                .filter(|sum| *sum <= formal_dependencies::MAX_RETAINED_INDEX_TOTAL_BYTES)
                .ok_or("Node cumulative dependency byte capacity")?;
            bytes = bytes
                .checked_add(size)
                .filter(|sum| *sum <= 512 * 1024 * 1024)
                .ok_or("Node cumulative material capacity")?;
        }
        Ok(bytes)
    }
    fn candidate_path(&self, height: u64) -> PathBuf {
        self.dir.join(format!("candidate-{height:020}.cbor"))
    }
}

fn ensure_private_directory(path: &Path) -> Result<(), String> {
    super::super::super::super::super::super::super::super::controlled_live::private_directory(path)
}

fn read_slot(path: &Path) -> Result<Option<Slot>, String> {
    let parent = path.parent().ok_or("private Node record parent missing")?;
    match fs::symlink_metadata(parent) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("inspect private Node record directory".into()),
        Ok(metadata) if !metadata.is_dir() || metadata.file_type().is_symlink() => {
            return Err("invalid private Node record directory".into());
        }
        Ok(_) => {}
    }
    let intent = path.with_extension("intent.cbor");
    let reservation = path.with_extension("reservation.cbor");
    let record: Option<Data> = common_storage::read_optional_canonical(path, MAX_RECORD)
        .map_err(|_| "invalid original private Node record")?;
    let pending: Option<Data> = common_storage::read_optional_canonical(&intent, MAX_RECORD)
        .map_err(|_| "invalid original private Node intent")?;
    let reserved: Option<Data> = common_storage::read_optional_canonical(&reservation, MAX_RECORD)
        .map_err(|_| "invalid original private Node reservation")?;
    let staged_intent: Option<Data> = files::staged_value(&intent, MAX_RECORD)
        .map_err(|_| "invalid original private Node intent stage")?;
    let staged_reservation: Option<Data> = files::staged_value(&reservation, MAX_RECORD)
        .map_err(|_| "invalid original private Node reservation stage")?;
    if !files::stages(path)?.is_empty() {
        return Err("private Node record has unsupported direct staging".into());
    }
    let values = [
        record.as_ref(),
        pending.as_ref(),
        reserved.as_ref(),
        staged_intent.as_ref(),
        staged_reservation.as_ref(),
    ];
    let Some(first) = values.into_iter().flatten().next() else {
        return Ok(None);
    };
    first.validate()?;
    if values.into_iter().flatten().any(|data| data != first) {
        return Err("private Node original transaction bytes conflict".into());
    }
    match (record.is_some(), pending.is_some()) {
        (true, true) => files::same_pair(path, &intent)?,
        (true, false) => {
            files::single_link(path)?;
            if reserved.is_some() || staged_intent.is_some() || staged_reservation.is_some() {
                return Err("completed Node record has foreign pending material".into());
            }
        }
        (false, true) => files::single_link(&intent)?,
        _ => {}
    }
    if reserved.is_some() {
        files::single_link(&reservation)?;
    }
    Ok(Some(Slot {
        data: first.clone(),
        complete: record.is_some() && pending.is_none(),
    }))
}
fn verify_original_slot(store: &LocalCasStore, path: &Path, expected: &Slot) -> Result<(), String> {
    let actual = read_slot(path)?.ok_or("original private Node metadata is missing")?;
    if actual.data != expected.data || (expected.complete && !actual.complete) {
        return Err("original private Node metadata changed or regressed".into());
    }
    if retention_required(path)? {
        verify_material(store, &actual.data)?;
    }
    Ok(())
}
fn verify_material(store: &LocalCasStore, data: &Data) -> Result<(), String> {
    store
        .verify_pin_scope_shard(SCOPE, &data.shard(), &data.retained()?)
        .map_err(|_| "original Node retention receipt missing or changed")?;
    if common_storage::read_cas_bounded(store, &data.digest()?, MAX_RECORD)? != data.bytes()? {
        return Err("original private Node CAS record changed".into());
    }
    if let Some(activation) = &data.source_activation {
        let bytes = common_storage::read_cas_bounded(
            store,
            &activation.reference,
            source_activation::MAX_ACTIVATION_BYTES,
        )?;
        if bytes.len() as u64 != activation.encoded_bytes {
            return Err("covered private Origin activation bytes changed".into());
        }
    }
    if let Some(metadata) = &data.publication_reservation_ref {
        common_storage::read_cas_bounded(store, metadata, 16 * 1024)?;
    }
    if let Some(origin) = &data.protected_source_origin_ref {
        common_storage::read_cas_bounded(store, origin, MAX_RECORD)?;
    }
    for reference in &data.references {
        common_storage::read_cas_bounded(
            store,
            reference,
            formal_dependencies::BUSINESS_INDEX_MAX_NODE_BYTES,
        )?;
    }
    Ok(())
}
fn retention_required(path: &Path) -> Result<bool, String> {
    let intent = path.with_extension("intent.cbor");
    Ok(
        common_storage::read_optional_bytes(path, MAX_RECORD)?.is_some()
            || common_storage::read_optional_bytes(&intent, MAX_RECORD)?.is_some()
            || !files::stages(&intent)?.is_empty(),
    )
}
fn publish(
    store: &LocalCasStore,
    path: &Path,
    data: &Data,
    nodes: &BTreeMap<String, Vec<u8>>,
    complete: bool,
    origin: bool,
) -> Result<(), String> {
    publish_checked(store, path, data, nodes, complete, origin, &|| Ok(()))
}

fn publish_checked(
    store: &LocalCasStore,
    path: &Path,
    data: &Data,
    nodes: &BTreeMap<String, Vec<u8>>,
    complete: bool,
    origin: bool,
    guard: &dyn Fn() -> Result<(), String>,
) -> Result<(), String> {
    guard()?;
    if complete {
        return verify_material(store, data);
    }
    // An intent or record can exist only after original retention succeeded.
    // Its loss cannot authorize a new pin publication, even before finish.
    let already_retained = retention_required(path)?;
    if already_retained {
        verify_material(store, data)?;
    }
    let bytes = data.bytes()?;
    let intent = path.with_extension("intent.cbor");
    let reservation = path.with_extension("reservation.cbor");
    if common_storage::read_optional_bytes(&intent, MAX_RECORD)?.is_none()
        && common_storage::read_optional_bytes(path, MAX_RECORD)?.is_none()
    {
        guard()?;
        files::publish(&reservation, &bytes)?;
    }
    let has_pins = store
        .list_pin_scope_shards(SCOPE)
        .map_err(|_| "inspect Node original pins")?
        .contains(&data.shard());
    if has_pins {
        verify_material(store, data)?;
    } else {
        if already_retained {
            return Err("original Node retention receipt is missing".into());
        }
        guard()?;
        common_storage::put_cas_durable(store, &bytes, MAX_RECORD)?;
        for reference in &data.references {
            if let Some(bytes) = nodes.get(reference) {
                if blake3_hex(bytes) != *reference {
                    return Err("Node retained dependency identity mismatch".into());
                }
                guard()?;
                common_storage::put_cas_durable(
                    store,
                    bytes,
                    formal_dependencies::BUSINESS_INDEX_MAX_NODE_BYTES,
                )?;
            } else {
                common_storage::read_cas_bounded(
                    store,
                    reference,
                    formal_dependencies::BUSINESS_INDEX_MAX_NODE_BYTES,
                )?;
            }
        }
        guard()?;
        store
            .replace_pin_scope_shard(SCOPE, &data.shard(), &data.retained()?)
            .map_err(|_| "publish original Node pins")?;
        verify_material(store, data)?;
    }
    if common_storage::read_optional_bytes(path, MAX_RECORD)?.is_some() {
        files::same_pair(path, &intent)?;
    } else {
        // Promotion already consumed the reservation in an intent-only crash.
        // Resume the retained original intent; never recreate its material.
        if common_storage::read_optional_bytes(&intent, MAX_RECORD)?.is_none() {
            guard()?;
            files::promote(&reservation, &intent, &bytes)?;
        }
        guard()?;
        files::link_record(path, &intent, &bytes)?;
    }
    if origin {
        guard()?;
        files::publish(
            &path
                .parent()
                .ok_or("Node origin parent missing")?
                .join("ready"),
            MARKER,
        )?;
    }
    guard()?;
    files::finish(path, &intent, &bytes)
}
fn canonical_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}
fn bounded_references<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    struct Refs;
    impl<'de> serde::de::Visitor<'de> for Refs {
        type Value = Vec<String>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("bounded Node references")
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut seq: A,
        ) -> Result<Self::Value, A::Error> {
            let max = super::super::super::super::formal_dependencies::MAX_RETAINED_INDEX_NODES;
            if seq.size_hint().is_some_and(|n| n > max) {
                return Err(serde::de::Error::custom("Node references exceed bound"));
            }
            let mut values = Vec::new();
            while values.len() < max {
                let Some(value) = seq.next_element()? else {
                    return Ok(values);
                };
                values.push(value);
            }
            if seq.next_element::<serde::de::IgnoredAny>()?.is_some() {
                return Err(serde::de::Error::custom("Node references exceed bound"));
            }
            Ok(values)
        }
    }
    d.deserialize_seq(Refs)
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::os::unix::fs::PermissionsExt;
    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            let suffix = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().canonicalize().unwrap().join(format!(
                "oasis7-node-private-{}-{suffix}",
                std::process::id()
            ));
            fs::create_dir(&path).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
            Self(path)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn data() -> Data {
        Data {
            schema_version: 3,
            domain: DOMAIN.into(),
            origin: true,
            ledger_origin_digest: "a".repeat(64),
            material_identity: "b".repeat(64),
            instance_id: "c".repeat(64),
            height: 3,
            value: None,
            actions_cbor: Vec::new(),
            references: Vec::new(),
            publication_reservation_ref: None,
            source_activation: None,
            protected_source_origin_ref: None,
        }
    }

    #[test]
    fn formal_read_node_private_intent_and_link_cannot_republish_lost_pins() {
        for linked in [false, true] {
            let root = Scratch::new();
            let store = LocalCasStore::new(root.path().join("cas"));
            let path = root.path().join("origin.cbor");
            let intent = path.with_extension("intent.cbor");
            let original = data();
            let bytes = original.bytes().unwrap();
            files::publish(&intent, &bytes).unwrap();
            if linked {
                files::link_record(&path, &intent, &bytes).unwrap();
            }
            common_storage::put_cas_durable(&store, &bytes, MAX_RECORD).unwrap();
            store
                .replace_pin_scope_shard(SCOPE, &original.shard(), &original.retained().unwrap())
                .unwrap();
            store
                .remove_pin_scope_shard(SCOPE, &original.shard())
                .unwrap();
            assert!(publish(&store, &path, &original, &BTreeMap::new(), false, true).is_err());
            assert_eq!(fs::read(&intent).unwrap(), bytes);
            assert_eq!(path.exists(), linked);
            assert!(!path.parent().unwrap().join("ready").exists());
            assert!(store.list_pin_scope_shards(SCOPE).unwrap().is_empty());
        }
    }

    #[test]
    fn formal_read_node_private_live_metadata_loss_is_rejected() {
        let root = Scratch::new();
        let store = LocalCasStore::new(root.path().join("cas"));
        let path = root.path().join("origin.cbor");
        let original = data();
        publish(&store, &path, &original, &BTreeMap::new(), false, true).unwrap();
        let slot = read_slot(&path).unwrap().unwrap();
        assert!(slot.complete);
        verify_original_slot(&store, &path, &slot).unwrap();
        fs::remove_file(&path).unwrap();
        assert!(verify_original_slot(&store, &path, &slot).is_err());
        assert!(!path.exists());
        verify_material(&store, &original).unwrap();
    }

    #[test]
    fn paid_candidate_store_bridge_keeps_budget_after_raw_wire_drop_and_recovers() {
        use oasis7_bft_protocol::{
            v2::BftScopeV2,
            v3::{BftBlockHeaderV3, actions_cbor_digest_v3},
        };
        use oasis7_consensus::{
            node_consensus_action::{NodeConsensusAction, compute_consensus_action_root},
            private_actions_budget_v3::DecodeError,
            tendermint_v3::FormalBftExecutionCommitmentV1,
        };
        use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
        use oasis7_runtime::Action as RuntimeAction;
        use oasis7_simulator::{Action as SimulatorAction, ActionSubmitter};
        use oasis7_wasm_abi::CanonicalCborWorkV1;
        use oasis7_world_service::consensus_action_payload::{
            ConsensusActionPayloadEnvelope, encode_paid_canonical_consensus_payload_v1,
        };

        let h = |n: u8| format!("{n:02x}").repeat(32);
        let maximum = 16 << 20;
        let memory = MemoryBudget::new(maximum, 0).unwrap();
        let allowance = || CanonicalCborWorkV1 {
            visits_remaining: 1_000_000,
            bytes_remaining: 16 << 20,
            max_depth: 64,
            max_map_keys: 256,
            max_key_bytes: 4096,
        };
        let envelopes = [
            ConsensusActionPayloadEnvelope::from_simulator_action(
                SimulatorAction::RegisterPowerPlant {
                    facility_id: "plant".into(),
                    location_id: "site".into(),
                    owner: oasis7_simulator::ResourceOwner::Location {
                        location_id: "site".into(),
                    },
                    capacity_per_tick: 100,
                    fuel_cost_per_pu: 1,
                    maintenance_cost: 2,
                    efficiency: 0.1,
                    degradation: -0.0,
                },
                ActionSubmitter::System,
            ),
            ConsensusActionPayloadEnvelope::from_runtime_action(RuntimeAction::RegisterAgent {
                agent_id: "runtime".into(),
                pos: oasis7_agent_api::world_action::GeoPos::new(1, 2, 3),
            }),
        ];
        let actions: Vec<NodeConsensusAction> = {
            let mut work = allowance();
            envelopes
                .iter()
                .enumerate()
                .map(|(i, env)| {
                    let wire = encode_paid_canonical_consensus_payload_v1(
                        env,
                        &memory,
                        &mut work,
                        &mut || false,
                        maximum,
                    )
                    .unwrap();
                    NodeConsensusAction::from_payload(1 + i as u64, "transport", wire.to_vec())
                        .unwrap()
                })
                .collect()
        };
        assert_eq!(memory.used(), 0);
        let actions_cbor = serde_cbor::to_vec(&actions).unwrap();
        let commitment = FormalBftExecutionCommitmentV1 {
            domain: "oasis7.formal.bft.execution.v1".into(),
            schema_version: 1,
            profile: "bft".into(),
            profile_version: 1,
            activation_digest: h(1),
            scope: BftScopeV2 {
                world_id: "store-paid".into(),
                chain_id: "chain".into(),
                genesis_hash: h(2),
            },
            height: 3,
            parent_commit_ref: h(3),
            parent_tick: 2,
            parent_semantic_state_root: h(4),
            authority_epoch: 1,
            active_validator_set_hash: h(5),
            schedule_policy_hash: h(6),
            manifest_hash: h(7),
            post_manifest_hash: h(7),
            action_root: compute_consensus_action_root(&actions).unwrap(),
            event_root: h(8),
            execution_state_root: h(9),
            state_root: h(10),
            projection_root: h(11),
            result_root: h(12),
            transition: None,
            transition_ref: None,
        };
        let value = BftHeaderValueV3 {
            header: BftBlockHeaderV3 {
                protocol_version: 3,
                execution_commitment_hash: commitment.digest().unwrap(),
                actions_cbor_digest: actions_cbor_digest_v3(&actions_cbor).unwrap(),
            },
            execution_commitment: commitment,
        };
        let mut candidate = data();
        candidate.origin = false;
        candidate.value = Some(value);
        candidate.actions_cbor = actions_cbor.clone();

        let reserve_raw = |pool: &MemoryBudget, bytes: Vec<u8>| {
            pool.reserve(bytes.capacity(), MemoryClass::Ordinary)
                .unwrap()
                .retain(bytes)
        };
        let decode_limit = 4 * actions_cbor.len();

        // Origin record is rejected and refunds raw bytes.
        let origin_raw = reserve_raw(&memory, actions_cbor.clone());
        assert!(matches!(
            data().retain_paid_catalog(
                origin_raw,
                &memory,
                &mut { decode_limit },
                &mut allowance(),
                &mut || false,
                maximum,
            ),
            Err(PaidStoreError::Record(_))
        ));
        assert_eq!(memory.used(), 0);

        // Foreign pool is rejected without charging target pool.
        let foreign = MemoryBudget::new(maximum, 0).unwrap();
        let foreign_raw = reserve_raw(&foreign, actions_cbor.clone());
        assert!(matches!(
            candidate.retain_paid_catalog(
                foreign_raw,
                &memory,
                &mut { decode_limit },
                &mut allowance(),
                &mut || false,
                maximum,
            ),
            Err(PaidStoreError::Actions(DecodeError::WrongOwner))
        ));
        assert_eq!(foreign.used(), 0);
        assert_eq!(memory.used(), 0);

        // Cancellation refunds both raw wire bytes and any intermediate allocations.
        let cancel_raw = reserve_raw(&memory, actions_cbor.clone());
        assert!(matches!(
            candidate.retain_paid_catalog(
                cancel_raw,
                &memory,
                &mut { decode_limit },
                &mut allowance(),
                &mut || true,
                maximum,
            ),
            Err(PaidStoreError::Actions(DecodeError::Cancelled))
        ));
        assert_eq!(memory.used(), 0);

        // Success: raw_actions is dropped inside retain_paid_catalog while OwnedBatch
        // retains continuous MemoryBudget coverage for decoded actions and envelopes.
        let raw = reserve_raw(&memory, actions_cbor);
        let raw_bytes = raw.reserved_bytes();
        let batch = candidate
            .retain_paid_catalog(
                raw,
                &memory,
                &mut { decode_limit },
                &mut allowance(),
                &mut || false,
                maximum,
            )
            .unwrap();
        assert!(batch.uses_budget(&memory));
        assert!(memory.used() > 0 && memory.used() != raw_bytes);
        assert_eq!(batch.actions().len(), envelopes.len());
        for (i, (_, record)) in batch.records().enumerate() {
            assert_eq!(record.envelope(), &envelopes[i]);
        }
        let sim: Vec<_> = batch.simulator_actions().collect();
        assert_eq!(sim.len(), 1);
        if let SimulatorAction::RegisterPowerPlant { degradation, .. } = sim[0].1 {
            assert_eq!(degradation.to_bits(), (-0.0_f64).to_bits());
        } else {
            panic!("expected RegisterPowerPlant simulator action");
        }
        drop(batch);
        assert_eq!(memory.used(), 0);
    }
}
