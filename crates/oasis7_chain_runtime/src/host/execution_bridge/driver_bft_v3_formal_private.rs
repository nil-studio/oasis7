//! Explicit private import material. Neither type implements Serialize or Debug;
//! callers must deliberately request private bytes or a public-only projection.
use super::*;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, ReservedValue};
use oasis7_wasm_abi::{
    CanonicalCborAllocator, CanonicalCborStreamContextV1, CanonicalCborStreamError,
    CanonicalCborWorkV1, compare_canonical_cbor_v1, stream_canonical_cbor_v1,
};
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{self, SeqAccess, Visitor},
};
use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;

pub(crate) const PRIVATE_HEADER_PREFIX_MAX_BYTES_V3: usize = 32 * 1024 * 1024;
const MAX_HEIGHTS: usize = oasis7_formal_protocol::bft::BFT_FORMAL_HEADER_PREFIX_MAX_HEIGHTS_V3;
const MAX_ACTION_BYTES: usize = oasis7_bft_protocol::BFT_MAX_ACTIONS_CBOR_BYTES_V1;

use super::super::super::super::super::super::driver_replicated_input::borrowed_catalog;

#[allow(dead_code)] // dark: #8337
#[derive(Debug)]
pub(super) enum PaidPrivateEntryError {
    Binding(String),
    Actions(oasis7_consensus::private_actions_budget_v3::DecodeError),
    Catalog(borrowed_catalog::Error),
}

#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PrivateHeaderEntryV3 {
    pub(crate) certificate: FormalBftCertifiedHeaderV3,
    #[serde(deserialize_with = "deserialize_actions")]
    pub(crate) actions_cbor: Vec<u8>,
}
impl PrivateHeaderEntryV3 {
    pub(crate) fn validate_binding(&self) -> Result<(), String> {
        self.view().validate_binding()
    }

    /// Dark #8337. Decode certified private entry actions under `MemoryBudget`.
    #[allow(dead_code)] // dark: #8337
    pub(super) fn decode_paid_actions(
        &self,
        raw_actions: &ReservedValue<Vec<u8>>,
        memory: &MemoryBudget,
        work: &mut usize,
        cancel: &mut dyn FnMut() -> bool,
    ) -> Result<
        oasis7_consensus::private_actions_budget_v3::PaidPrivateActions,
        PaidPrivateEntryError,
    > {
        if raw_actions.as_slice() != self.actions_cbor.as_slice() {
            return Err(PaidPrivateEntryError::Binding(
                "budgeted entry bytes differ from private header entry".into(),
            ));
        }
        let bound = self
            .certificate
            .validate_binding()
            .map_err(PaidPrivateEntryError::Binding)?;
        oasis7_consensus::private_actions_budget_v3::PaidPrivateActions::decode_bound(
            &bound,
            raw_actions,
            memory,
            work,
            cancel,
        )
        .map_err(PaidPrivateEntryError::Actions)
    }

    /// Dark #8337. Bridge a budgeted certified entry into `OwnedBatch`, dropping
    /// `raw_actions` before catalog retention so decoded actions stay covered.
    #[allow(dead_code)] // dark: #8337
    pub(super) fn retain_paid_catalog(
        &self,
        raw_actions: ReservedValue<Vec<u8>>,
        memory: &MemoryBudget,
        decode_work: &mut usize,
        catalog_work: &mut CanonicalCborWorkV1,
        cancel: &mut dyn FnMut() -> bool,
        maximum: usize,
    ) -> Result<borrowed_catalog::OwnedBatch, PaidPrivateEntryError> {
        let paid = self.decode_paid_actions(&raw_actions, memory, decode_work, cancel)?;
        drop(raw_actions);
        borrowed_catalog::retain_paid_actions(
            paid.into_reserved(),
            memory,
            catalog_work,
            cancel,
            maximum,
        )
        .map_err(PaidPrivateEntryError::Catalog)
    }

    fn view(&self) -> EntryView<'_> {
        EntryView {
            certificate: &self.certificate,
            actions_cbor: &self.actions_cbor,
        }
    }
}

impl EntryView<'_> {
    fn validate_binding(&self) -> Result<(), String> {
        if self.actions_cbor.len() > MAX_ACTION_BYTES {
            return Err("private BFT header action byte capacity".into());
        }
        let bound = self.certificate.validate_binding()?;
        let memory = MemoryBudget::new(16 << 20, 0)
            .map_err(|_| "private BFT entry decode memory budget".to_string())?;
        let raw_bytes = self.actions_cbor.to_vec();
        let raw = memory
            .reserve(raw_bytes.capacity(), MemoryClass::Ordinary)
            .map_err(|_| "private BFT entry raw wire memory budget".to_string())?
            .retain(raw_bytes);
        let mut work = raw.len().saturating_mul(4).saturating_add(4096);
        oasis7_consensus::private_actions_budget_v3::PaidPrivateActions::decode_bound(
            &bound,
            &raw,
            &memory,
            &mut work,
            &mut || false,
        )
        .map_err(|err| format!("private BFT header entry payload rejected: {err:?}"))?;
        Ok(())
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct PrivateHeaderPrefixV3 {
    entries: Vec<PrivateHeaderEntryV3>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    schema_version: u32,
    #[serde(deserialize_with = "deserialize_entries")]
    entries: Vec<PrivateHeaderEntryV3>,
}
#[derive(Clone, Copy, Serialize)]
struct EntryView<'a> {
    certificate: &'a FormalBftCertifiedHeaderV3,
    actions_cbor: &'a [u8],
}
#[derive(Serialize)]
struct PrefixView<'a> {
    schema_version: u32,
    entries: Vec<EntryView<'a>>,
}

impl PrivateHeaderPrefixV3 {
    pub(crate) fn from_entries(entries: Vec<PrivateHeaderEntryV3>) -> Result<Self, String> {
        let value = Self::validated(entries)?;
        value.view().encoded_size(&PrefixScratch::new()?)?;
        Ok(value)
    }

    fn validated(entries: Vec<PrivateHeaderEntryV3>) -> Result<Self, String> {
        validate_views(
            entries.len(),
            entries.iter().map(PrivateHeaderEntryV3::view),
        )?;
        Ok(Self { entries })
    }

    pub(crate) fn entries(&self) -> &[PrivateHeaderEntryV3] {
        &self.entries
    }

    pub(crate) fn decode_private_canonical(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > PRIVATE_HEADER_PREFIX_MAX_BYTES_V3 {
            return Err("private BFT header prefix byte capacity".into());
        }
        let input: Input = serde_cbor::from_slice(bytes)
            .map_err(|_| "invalid bounded private BFT header prefix".to_string())?;
        if input.schema_version != 1 {
            return Err("unsupported private BFT header prefix schema".into());
        }
        let value = Self::validated(input.entries)?;
        if !value.view().matches(bytes)? {
            return Err("noncanonical private BFT header prefix".into());
        }
        Ok(value)
    }

    /// Serialization entry points are deliberately labeled private.
    /// This preserves the existing offline-preview history schema byte-for-byte.
    pub(crate) fn canonical_private_bytes(&self) -> Result<Vec<u8>, String> {
        self.view().encode()
    }

    fn view(&self) -> PrefixView<'_> {
        PrefixView {
            schema_version: 1,
            entries: self
                .entries
                .iter()
                .map(PrivateHeaderEntryV3::view)
                .collect(),
        }
    }

    pub(super) fn canonical_private_records<'a>(
        records: impl Iterator<Item = &'a super::storage::Record>,
        output_pool: &MemoryBudget,
    ) -> Result<ReservedValue<Vec<u8>>, String> {
        let entries: Vec<_> = records
            .take(MAX_HEIGHTS + 1)
            .map(|record| EntryView {
                certificate: record.certificate(),
                actions_cbor: record.actions(),
            })
            .collect();
        validate_views(entries.len(), entries.iter().copied())?;
        let view = PrefixView {
            schema_version: 1,
            entries,
        };
        let scratch = PrefixScratch::in_pool(output_pool.clone())?;
        let size = view.encoded_size(&scratch)?;
        let fee = output_pool
            .reserve(size, MemoryClass::Ordinary)
            .map_err(|_| "private archive prefix output budget")?;
        let bytes = view.encode_sized(size, &scratch)?;
        Ok(fee.retain(bytes))
    }

    /// This projection has no route by which raw private actions can escape.
    pub(crate) fn public_prefix(
        &self,
    ) -> Result<oasis7_formal_protocol::bft::FormalBftCertifiedHeaderPrefixV3, String> {
        let value = oasis7_formal_protocol::bft::FormalBftCertifiedHeaderPrefixV3 {
            schema_version: 1,
            entries: self
                .entries
                .iter()
                .map(|entry| entry.certificate.clone())
                .collect(),
        };
        value.canonical_bytes()?;
        Ok(value)
    }
}

fn validate_views<'a>(
    count: usize,
    entries: impl Iterator<Item = EntryView<'a>>,
) -> Result<(), String> {
    if count > MAX_HEIGHTS {
        return Err("private BFT header prefix height capacity".into());
    }
    for entry in entries {
        if entry.actions_cbor.len() > MAX_ACTION_BYTES {
            return Err("private BFT header action byte capacity".into());
        }
        entry.validate_binding()?;
    }
    Ok(())
}

// This synchronous traversal reuses the admitted high-water mark across
// siblings and both passes. Live frames still consume distinct space.
struct PrefixScratch {
    pool: MemoryBudget,
    state: Rc<ScratchState>,
}

struct ScratchState {
    live: Cell<usize>,
    peak: RefCell<MemoryReservation>,
}

struct ScratchFrame {
    state: Rc<ScratchState>,
    bytes: usize,
}

impl Drop for ScratchFrame {
    fn drop(&mut self) {
        self.state.live.set(self.state.live.get() - self.bytes);
    }
}

impl CanonicalCborAllocator for PrefixScratch {
    type Charge = ScratchFrame;

    fn use_static_struct_keys(&self) -> bool {
        true
    }

    fn reserve(&self, bytes: usize) -> Result<Self::Charge, CanonicalCborStreamError> {
        let limited = || CanonicalCborStreamError::ResourceLimited("private prefix scratch");
        let live = self
            .state
            .live
            .get()
            .checked_add(bytes)
            .filter(|n| *n <= PRIVATE_HEADER_PREFIX_MAX_BYTES_V3)
            .ok_or_else(limited)?;
        let mut peak = self.state.peak.borrow_mut();
        if live > peak.bytes() {
            let mut extra = self
                .pool
                .reserve(live - peak.bytes(), MemoryClass::Ordinary)
                .map_err(|_| limited())?;
            peak.merge(&mut extra).map_err(|_| limited())?;
        }
        self.state.live.set(live);
        Ok(ScratchFrame {
            state: self.state.clone(),
            bytes,
        })
    }
}

impl PrefixScratch {
    fn new() -> Result<Self, String> {
        Self::in_pool(MemoryBudget::new(PRIVATE_HEADER_PREFIX_MAX_BYTES_V3, 0)?)
    }

    fn in_pool(pool: MemoryBudget) -> Result<Self, String> {
        let peak = pool
            .reserve(0, MemoryClass::Ordinary)
            .map_err(|_| "private prefix scratch")?;
        Ok(Self {
            pool,
            state: Rc::new(ScratchState {
                live: Cell::new(0),
                peak: RefCell::new(peak),
            }),
        })
    }

    fn context(&self) -> CanonicalCborStreamContextV1<'_, Self, impl FnMut() -> bool> {
        // Fixed schema with small static field names. Include ordinal replay,
        // array counting and key discovery in addition to wire bytes.
        let limit = PRIVATE_HEADER_PREFIX_MAX_BYTES_V3 as u64;
        CanonicalCborStreamContextV1::new(
            self,
            CanonicalCborWorkV1 {
                visits_remaining: limit * 128,
                bytes_remaining: limit * 16,
                max_depth: 64,
                max_map_keys: 256,
                max_key_bytes: 1024,
            },
            || false,
        )
    }
}

impl PrefixView<'_> {
    fn preflight(&self) -> Result<(), String> {
        if self.entries.len() > MAX_HEIGHTS {
            return Err("private BFT header prefix height capacity".into());
        }
        preflight_entries(&self.entries, PRIVATE_HEADER_PREFIX_MAX_BYTES_V3)
    }

    fn encoded_size(&self, scratch: &PrefixScratch) -> Result<usize, String> {
        self.preflight()?;
        let size = stream_canonical_cbor_v1(self, &mut scratch.context(), &mut std::io::sink())
            .map_err(|error| error.to_string())?
            .encoded_bytes;
        if size > PRIVATE_HEADER_PREFIX_MAX_BYTES_V3 as u64 {
            return Err("private BFT header prefix byte capacity".into());
        }
        Ok(size as usize)
    }

    fn matches(&self, bytes: &[u8]) -> Result<bool, String> {
        self.preflight()?;
        let scratch = PrefixScratch::new()?;
        let result = compare_canonical_cbor_v1(self, bytes, &mut scratch.context());
        result.map_err(|error| error.to_string())
    }

    fn encode(&self) -> Result<Vec<u8>, String> {
        let scratch = PrefixScratch::new()?;
        self.encode_sized(self.encoded_size(&scratch)?, &scratch)
    }

    fn encode_sized(&self, size: usize, scratch: &PrefixScratch) -> Result<Vec<u8>, String> {
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(size)
            .map_err(|_| "private BFT header prefix allocation")?;
        if bytes.capacity() != size {
            return Err("private BFT header prefix allocation capacity".into());
        }
        bytes.resize(size, 0);
        let mut output = bytes.as_mut_slice();
        stream_canonical_cbor_v1(self, &mut scratch.context(), &mut output)
            .map_err(|error| error.to_string())?;
        if !output.is_empty() {
            return Err("private BFT header prefix size changed".into());
        }
        Ok(bytes)
    }
}

fn preflight_entries(entries: &[EntryView<'_>], mut remaining: usize) -> Result<(), String> {
    for entry in entries {
        remaining -= super::super::super::write_bounded_cbor(
            entry,
            std::io::sink(),
            remaining,
            "private BFT header prefix byte capacity",
            "measure private BFT header entry",
        )?;
    }
    Ok(())
}

#[cfg(test)]
impl PrivateHeaderPrefixV3 {
    pub(crate) fn archive_peak_for_test(&self) -> usize {
        let scratch = PrefixScratch::new().unwrap();
        let size = self.view().encoded_size(&scratch).unwrap();
        assert_eq!(scratch.state.live.get(), 0);
        assert!(scratch.pool.used() > 0);
        size + scratch.pool.used()
    }

    pub(super) fn assert_entry_budget(&self) {
        let views: Vec<_> = self
            .entries
            .iter()
            .map(PrivateHeaderEntryV3::view)
            .collect();
        let view = self.view();
        let mut original = oasis7_wasm_abi::encode_canonical_cbor(&view).unwrap();
        assert_eq!(view.encode().unwrap(), original);
        assert!(view.matches(&original).unwrap());
        original.push(0);
        assert!(!view.matches(&original).unwrap());
        let scratch = PrefixScratch::in_pool(MemoryBudget::new(1, 0).unwrap()).unwrap();
        assert!(matches!(
            stream_canonical_cbor_v1(&view, &mut scratch.context(), &mut std::io::sink()),
            Err(CanonicalCborStreamError::ResourceLimited(_))
        ));
        assert_eq!(scratch.pool.used(), 0);
        let exact: usize = views
            .iter()
            .map(|entry| serde_cbor::to_vec(entry).unwrap().len())
            .sum();
        preflight_entries(&views, exact).unwrap();
        assert_eq!(
            preflight_entries(&views, exact - 1).unwrap_err(),
            "private BFT header prefix byte capacity"
        );
    }
}

fn bounded_sequence<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
    maximum: usize,
) -> Result<Vec<T>, D::Error> {
    struct Bounded<T> {
        maximum: usize,
        marker: std::marker::PhantomData<T>,
    }
    impl<'de, T: Deserialize<'de>> Visitor<'de> for Bounded<T> {
        type Value = Vec<T>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a bounded private BFT sequence")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            if seq.size_hint().is_some_and(|n| n > self.maximum) {
                return Err(de::Error::custom(
                    "private BFT sequence count exceeds bound",
                ));
            }
            let mut values = Vec::new();
            while values.len() < self.maximum {
                match seq.next_element()? {
                    Some(value) => values.push(value),
                    None => return Ok(values),
                }
            }
            if seq.next_element::<de::IgnoredAny>()?.is_some() {
                return Err(de::Error::custom(
                    "private BFT sequence count exceeds bound",
                ));
            }
            Ok(values)
        }
    }
    deserializer.deserialize_seq(Bounded {
        maximum,
        marker: std::marker::PhantomData,
    })
}
fn deserialize_entries<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Vec<PrivateHeaderEntryV3>, D::Error> {
    bounded_sequence(d, MAX_HEIGHTS)
}

pub(super) fn deserialize_candidate_dependencies<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Vec<String>, D::Error> {
    bounded_sequence(
        d,
        super::super::formal_dependencies::MAX_RETAINED_INDEX_NODES,
    )
}

pub(super) fn deserialize_actions<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
    bounded_sequence(d, MAX_ACTION_BYTES)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_frames_reuse_peak_and_refund_after_partial_failure() {
        let pool = MemoryBudget::new(100, 0).unwrap();
        let scratch = PrefixScratch::in_pool(pool.clone()).unwrap();
        let first = scratch.reserve(60).unwrap();
        assert!(scratch.reserve(41).is_err());
        assert_eq!(pool.used(), 60);
        let second = scratch.reserve(40).unwrap();
        drop(first);
        drop(second);
        assert_eq!(pool.used(), 100);
        let last = scratch.reserve(100).unwrap();
        drop(scratch);
        assert_eq!(pool.used(), 100);
        drop(last);
        assert_eq!(pool.used(), 0);
    }

    #[test]
    fn declared_private_history_and_action_counts_are_rejected_before_content() {
        #[derive(Deserialize)]
        struct Entries(
            #[serde(deserialize_with = "deserialize_entries")] Vec<PrivateHeaderEntryV3>,
        );
        assert!(
            serde_cbor::from_slice::<Entries>(&[0x98, 65])
                .err()
                .unwrap()
                .to_string()
                .contains("count exceeds bound")
        );
        assert!(
            serde_cbor::from_slice::<Entries>(&[0x80])
                .unwrap()
                .0
                .is_empty()
        );
        #[derive(Deserialize)]
        struct Actions(#[serde(deserialize_with = "deserialize_actions")] Vec<u8>);
        let _empty = serde_cbor::from_slice::<Actions>(&[0x80]).unwrap().0;
        assert!(
            serde_cbor::from_slice::<Actions>(&[0x9a, 0x00, 0x10, 0x00, 0x01])
                .err()
                .unwrap()
                .to_string()
                .contains("count exceeds bound")
        );
    }

    #[test]
    fn paid_private_entry_retains_catalog_after_raw_wire_drop_and_recovers() {
        use oasis7_bft_protocol::{
            v2::BftScopeV2,
            v3::{
                BftBlockHeaderV3, BftHeaderCommitCertificateV3, BftProposalHeaderV3,
                BftVotePhaseV3, BftVoteV3, BftVoteValueV3, actions_cbor_digest_v3,
            },
        };
        use oasis7_consensus::{
            node_consensus_action::{NodeConsensusAction, compute_consensus_action_root},
            private_actions_budget_v3::DecodeError,
            tendermint_v3::FormalBftExecutionCommitmentV1,
        };
        use oasis7_runtime::Action as RuntimeAction;
        use oasis7_simulator::{Action as SimulatorAction, ActionSubmitter};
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
        let scope = BftScopeV2 {
            world_id: "formal-private-paid".into(),
            chain_id: "chain".into(),
            genesis_hash: h(2),
        };
        let commitment = FormalBftExecutionCommitmentV1 {
            domain: "oasis7.formal.bft.execution.v1".into(),
            schema_version: 1,
            profile: "bft".into(),
            profile_version: 1,
            activation_digest: h(1),
            scope: scope.clone(),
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
        let header = BftBlockHeaderV3 {
            protocol_version: 3,
            execution_commitment_hash: commitment.digest().unwrap(),
            actions_cbor_digest: actions_cbor_digest_v3(&actions_cbor).unwrap(),
        };
        let block_id = header.block_id().unwrap();
        let signing_key = ed25519_dalek::SigningKey::from_bytes(&[11u8; 32]);
        let proposal = BftProposalHeaderV3::sign(
            scope.clone(),
            commitment.height,
            0,
            commitment.active_validator_set_hash.clone(),
            commitment.schedule_policy_hash.clone(),
            "val-1".into(),
            block_id.clone(),
            None,
            &signing_key,
        )
        .unwrap();
        let precommit = BftVoteV3::sign(
            scope,
            commitment.height,
            0,
            BftVotePhaseV3::Precommit,
            commitment.active_validator_set_hash.clone(),
            commitment.schedule_policy_hash.clone(),
            BftVoteValueV3::Block { block_id },
            "val-1".into(),
            &signing_key,
        )
        .unwrap();
        let certificate = FormalBftCertifiedHeaderV3::new(
            BftHeaderCommitCertificateV3 {
                proposal,
                valid_round_evidence: None,
                precommits: vec![precommit],
            },
            header,
            commitment,
        )
        .unwrap();
        let entry = PrivateHeaderEntryV3 {
            certificate,
            actions_cbor: actions_cbor.clone(),
        };

        let reserve_raw = |pool: &MemoryBudget, bytes: Vec<u8>| {
            pool.reserve(bytes.capacity(), MemoryClass::Ordinary)
                .unwrap()
                .retain(bytes)
        };
        let decode_limit = 4 * actions_cbor.len();

        // Mismatched wire buffer is rejected before decode and refunds raw bytes.
        let mut wrong = actions_cbor.clone();
        wrong[0] ^= 1;
        let wrong_raw = reserve_raw(&memory, wrong);
        assert!(matches!(
            entry.retain_paid_catalog(
                wrong_raw,
                &memory,
                &mut { decode_limit },
                &mut allowance(),
                &mut || false,
                maximum,
            ),
            Err(PaidPrivateEntryError::Binding(_))
        ));
        assert_eq!(memory.used(), 0);

        // Foreign pool is rejected without touching target pool.
        let foreign = MemoryBudget::new(maximum, 0).unwrap();
        let foreign_raw = reserve_raw(&foreign, actions_cbor.clone());
        assert!(matches!(
            entry.retain_paid_catalog(
                foreign_raw,
                &memory,
                &mut { decode_limit },
                &mut allowance(),
                &mut || false,
                maximum,
            ),
            Err(PaidPrivateEntryError::Actions(DecodeError::WrongOwner))
        ));
        assert_eq!(foreign.used(), 0);
        assert_eq!(memory.used(), 0);

        // Cancellation refunds raw wire bytes and decoded allocations cleanly.
        let cancel_raw = reserve_raw(&memory, actions_cbor.clone());
        assert!(matches!(
            entry.retain_paid_catalog(
                cancel_raw,
                &memory,
                &mut { decode_limit },
                &mut allowance(),
                &mut || true,
                maximum,
            ),
            Err(PaidPrivateEntryError::Actions(DecodeError::Cancelled))
        ));
        assert_eq!(memory.used(), 0);

        // Success: raw_actions drops inside retain_paid_catalog while OwnedBatch stays paid.
        let raw = reserve_raw(&memory, actions_cbor);
        let raw_bytes = raw.reserved_bytes();
        let batch = entry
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
