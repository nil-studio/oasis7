//! Distinct private wire-3 records. The common engine sees only typed material
//! references; all authority and actual-execution checks remain in the adapter.
use super::super::super::super::storage as common_storage;
use super::super::formal_ledger::{Format, GenericLedger, OriginContract, RecordContract};
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub(super) const DIRECTORY: &str = common_storage::FORMAL_HEADER_PREFIX_DIRECTORY;
pub(super) const NODE_PRIVATE_DIRECTORY: &str = "node-private-v1";
pub(super) const MARKER: &str = common_storage::FORMAL_HEADER_PREFIX_MARKER;
pub(super) const DOWNGRADE_FENCE: &[u8] = common_storage::FORMAL_HEADER_PREFIX_DOWNGRADE_FENCE;
const ORIGIN_DOMAIN: &str = "oasis7.formal.bft.header_prefix.origin.v1";
pub(super) const RECORD_DOMAIN: &str = "oasis7.formal.bft.header_prefix.record.v1";

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Origin {
    schema_version: u32,
    domain: String,
    ledger_id: String,
    material_pin_digest: String,
    first_height: u64,
    format_lock: common_storage::LockCarrierIdentity,
    writer_lock: common_storage::LockCarrierIdentity,
}
impl OriginContract for Origin {
    fn validate(&self) -> Result<(), String> {
        for hash in [
            &self.ledger_id,
            &self.material_pin_digest,
            &self.format_lock.token,
            &self.writer_lock.token,
        ] {
            validate_hash(hash)?;
        }
        if self.schema_version != 1
            || self.domain != ORIGIN_DOMAIN
            || self.first_height == 0
            || self.first_height.checked_add(63).is_none()
            || self.format_lock.inode == 0
            || self.writer_lock.inode == 0
        {
            return Err("wire 3 ledger origin schema or carrier identity".into());
        }
        Ok(())
    }
    fn digest(&self) -> Result<String, String> {
        self.validate()?;
        digest(self)
    }
    fn material_pin_digest(&self) -> &str {
        &self.material_pin_digest
    }
    fn ledger_id(&self) -> &str {
        &self.ledger_id
    }
    fn first_height(&self) -> u64 {
        self.first_height
    }
    fn format_lock(&self) -> &common_storage::LockCarrierIdentity {
        &self.format_lock
    }
    fn writer_lock(&self) -> &common_storage::LockCarrierIdentity {
        &self.writer_lock
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Record {
    schema_version: u32,
    domain: String,
    origin_digest: String,
    parent_record_digest: String,
    height: u64,
    certificate: FormalBftCertifiedHeaderV3,
    #[serde(deserialize_with = "super::private::deserialize_actions")]
    actions_cbor: Vec<u8>,
    snapshot_ref: String,
    journal_ref: String,
    business_index_refs: Vec<String>,
}
impl Record {
    pub(super) fn from_actual(
        origin: &Origin,
        parent_record_digest: &str,
        input: &PrivateHeaderEntryV3,
        executed: &ExecutedFormalHeaderV3,
        business_index_refs: Vec<String>,
    ) -> Result<Self, String> {
        if input.certificate.header != executed.candidate.header
            || input.certificate.execution_commitment != executed.candidate.commitment
        {
            return Err("wire 3 private record was not actually reproduced".into());
        }
        input.validate_binding()?;
        let record = Self {
            schema_version: 1,
            domain: RECORD_DOMAIN.into(),
            origin_digest: origin.digest()?,
            parent_record_digest: parent_record_digest.into(),
            height: input.certificate.execution_commitment.height,
            certificate: input.certificate.clone(),
            actions_cbor: input.actions_cbor.clone(),
            snapshot_ref: blake3_hex(&executed.snapshot_bytes),
            journal_ref: blake3_hex(&executed.journal_bytes),
            business_index_refs,
        };
        record.validate(origin)?;
        Ok(record)
    }
    pub(super) fn certificate(&self) -> &FormalBftCertifiedHeaderV3 {
        &self.certificate
    }
    pub(super) fn actions(&self) -> &[u8] {
        &self.actions_cbor
    }
    pub(super) fn matches_entry(&self, entry: &PrivateHeaderEntryV3) -> bool {
        self.certificate == entry.certificate && self.actions_cbor == entry.actions_cbor
    }
    pub(super) fn input(&self) -> PrivateHeaderEntryV3 {
        PrivateHeaderEntryV3 {
            certificate: self.certificate.clone(),
            actions_cbor: self.actions_cbor.clone(),
        }
    }

    #[allow(dead_code)] // dark: #8337
    fn validate_metadata_binding(
        &self,
        origin: &Origin,
    ) -> Result<oasis7_formal_protocol::bft::BoundFormalBftHeaderV3, String> {
        for value in [
            &self.origin_digest,
            &self.parent_record_digest,
            &self.snapshot_ref,
            &self.journal_ref,
        ] {
            validate_hash(value)?;
        }
        let bound = self.certificate.validate_binding()?;
        if self.schema_version != 1
            || self.domain != RECORD_DOMAIN
            || self.origin_digest != origin.digest()?
            || self.height != self.certificate.execution_commitment.height
            || self.height < origin.first_height
            || self.height - origin.first_height >= 64
            || self.snapshot_ref != self.certificate.execution_commitment.execution_state_root
            || self.business_index_refs.len()
                > super::super::formal_dependencies::MAX_RETAINED_INDEX_NODES
            || !self
                .business_index_refs
                .windows(2)
                .all(|pair| pair[0] < pair[1])
        {
            return Err("wire 3 private ledger record binding or capacity".into());
        }
        for reference in &self.business_index_refs {
            validate_hash(reference)?;
        }
        Ok(bound)
    }

    /// Dark #8337. Validate record metadata and decode private actions under `MemoryBudget`.
    #[allow(dead_code)] // dark: #8337
    pub(super) fn decode_paid_actions(
        &self,
        origin: &Origin,
        raw_actions: &oasis7_proto::memory_budget::ReservedValue<Vec<u8>>,
        memory: &oasis7_proto::memory_budget::MemoryBudget,
        work: &mut usize,
        cancel: &mut dyn FnMut() -> bool,
    ) -> Result<oasis7_consensus::private_actions_budget_v3::PaidPrivateActions, PaidRecordError>
    {
        if raw_actions.as_slice() != self.actions_cbor.as_slice() {
            return Err(PaidRecordError::Binding(
                "budgeted record bytes differ from private ledger record".into(),
            ));
        }
        let bound = self
            .validate_metadata_binding(origin)
            .map_err(PaidRecordError::Binding)?;
        oasis7_consensus::private_actions_budget_v3::PaidPrivateActions::decode_bound(
            &bound,
            raw_actions,
            memory,
            work,
            cancel,
        )
        .map_err(PaidRecordError::Actions)
    }

    /// Dark #8337. Bridge a budgeted private ledger record into `OwnedBatch`,
    /// dropping `raw_actions` before catalog retention so decoded actions stay paid.
    #[allow(dead_code)] // dark: #8337
    pub(super) fn retain_paid_catalog(
        &self,
        origin: &Origin,
        raw_actions: oasis7_proto::memory_budget::ReservedValue<Vec<u8>>,
        policy: PaidRecordCatalogPolicy<'_>,
    ) -> Result<
        super::super::super::super::super::super::driver_replicated_input::borrowed_catalog::OwnedBatch,
        PaidRecordError,
    >{
        let paid = self.decode_paid_actions(
            origin,
            &raw_actions,
            policy.memory,
            policy.decode_work,
            policy.cancel,
        )?;
        drop(raw_actions);
        super::super::super::super::super::super::driver_replicated_input::borrowed_catalog::retain_paid_actions(
            paid.into_reserved(),
            policy.memory,
            policy.catalog_work,
            policy.cancel,
            policy.maximum,
        )
        .map_err(PaidRecordError::Catalog)
    }
}

#[allow(dead_code)] // dark: #8337
#[derive(Debug)]
pub(super) enum PaidRecordError {
    Binding(String),
    Actions(oasis7_consensus::private_actions_budget_v3::DecodeError),
    Catalog(
        super::super::super::super::super::super::driver_replicated_input::borrowed_catalog::Error,
    ),
}

#[allow(dead_code)] // dark: #8337
pub(super) struct PaidRecordCatalogPolicy<'a> {
    pub(super) memory: &'a oasis7_proto::memory_budget::MemoryBudget,
    pub(super) decode_work: &'a mut usize,
    pub(super) catalog_work: &'a mut oasis7_wasm_abi::CanonicalCborWorkV1,
    pub(super) cancel: &'a mut dyn FnMut() -> bool,
    pub(super) maximum: usize,
}
impl RecordContract<Origin> for Record {
    fn validate(&self, origin: &Origin) -> Result<(), String> {
        for value in [
            &self.origin_digest,
            &self.parent_record_digest,
            &self.snapshot_ref,
            &self.journal_ref,
        ] {
            validate_hash(value)?;
        }
        let bound = self.certificate.validate_binding()?;
        ValidatedBftPrivatePayloadV3::decode(bound, &self.actions_cbor)?;
        if self.schema_version != 1
            || self.domain != RECORD_DOMAIN
            || self.origin_digest != origin.digest()?
            || self.height != self.certificate.execution_commitment.height
            || self.height < origin.first_height
            || self.height - origin.first_height >= 64
            || self.snapshot_ref != self.certificate.execution_commitment.execution_state_root
            || self.business_index_refs.len()
                > super::super::formal_dependencies::MAX_RETAINED_INDEX_NODES
            || !self
                .business_index_refs
                .windows(2)
                .all(|pair| pair[0] < pair[1])
        {
            return Err("wire 3 private ledger record binding or capacity".into());
        }
        for reference in &self.business_index_refs {
            validate_hash(reference)?;
        }
        Ok(())
    }
    fn digest(&self) -> Result<String, String> {
        digest(self)
    }
    fn height(&self) -> u64 {
        self.height
    }
    fn origin_digest(&self) -> &str {
        &self.origin_digest
    }
    fn parent_record_digest(&self) -> &str {
        &self.parent_record_digest
    }
    fn snapshot_ref(&self) -> &str {
        &self.snapshot_ref
    }
    fn journal_ref(&self) -> &str {
        &self.journal_ref
    }
    fn business_index_refs(&self) -> &[String] {
        &self.business_index_refs
    }
    fn references(&self) -> BTreeSet<String> {
        self.business_index_refs
            .iter()
            .cloned()
            .chain([self.snapshot_ref.clone(), self.journal_ref.clone()])
            .collect()
    }
}

pub(super) struct HeaderFormat;
impl Format for HeaderFormat {
    type Origin = Origin;
    type Record = Record;
    const DIRECTORY: &'static str = DIRECTORY;
    const MARKER: &'static str = MARKER;
    const MARKER_BYTES: &'static [u8] = b"oasis7.formal.bft.header_prefix.required/v1\n";
    const DOWNGRADE_FENCE: &'static [u8] = DOWNGRADE_FENCE;
    const SCOPE: &'static str = DIRECTORY;
    const OTHER_DIRECTORY: &'static str = "formal-bft-prefix-v1";
    const OTHER_MARKER: &'static str = "formal-bft-prefix-required-v1";
    const EXTRA_PRIVATE_DIRECTORY: Option<&'static str> = Some(NODE_PRIVATE_DIRECTORY);
    fn new_origin(
        material_pin_digest: &str,
        first_height: u64,
        ledger_id: String,
        format_lock: common_storage::LockCarrierIdentity,
        writer_lock: common_storage::LockCarrierIdentity,
    ) -> Origin {
        Origin {
            schema_version: 1,
            domain: ORIGIN_DOMAIN.into(),
            ledger_id,
            material_pin_digest: material_pin_digest.into(),
            first_height,
            format_lock,
            writer_lock,
        }
    }
}
pub(super) type Ledger = GenericLedger<HeaderFormat>;

fn digest(value: &impl Serialize) -> Result<String, String> {
    // Keep the exact serde_cbor representation without staging the entire record.
    let mut hash = blake3::Hasher::new();
    serde_cbor::to_writer(&mut hash, value)
        .map_err(|_| "encode private header record".to_string())?;
    Ok(hash.finalize().to_hex().to_string())
}
fn validate_hash(value: &str) -> Result<(), String> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("private header ledger requires canonical BLAKE3 references".into());
    }
    Ok(())
}

#[cfg(test)]
mod initialization_tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    struct Root(std::path::PathBuf);
    impl Drop for Root {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn retained_origin_pending_callback_resumes_original_bytes_before_finish() {
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).unwrap();
        let root = Root(
            std::env::temp_dir()
                .canonicalize()
                .unwrap()
                .join(format!("oasis7-wire3-init-retained-{}", hex::encode(nonce))),
        );
        fs::create_dir(&root.0).unwrap();
        fs::set_permissions(&root.0, fs::Permissions::from_mode(0o700)).unwrap();
        let records = root.0.join("ledger");
        let store = LocalCasStore::new(root.0.join("cas"));
        let bytes = b"unit retention callback material";
        let reference = blake3_hex(bytes);
        let expected = BTreeSet::from([reference.clone()]);
        let pin = blake3_hex(b"unit exact material binding");
        let mut ledger = Ledger::open(&records, true, bytes.len()).unwrap();
        assert!(
            ledger
                .bind_retained(&pin, 4, |origin, pending| {
                    assert!(pending);
                    assert_eq!(store.put_bytes(bytes).unwrap(), reference);
                    store
                        .replace_pin_scope_shard("wire3-init-test", &origin.digest()?, &expected)
                        .unwrap();
                    Err("injected after retention publication, before init finish".into())
                })
                .is_err()
        );
        let shard = ledger.origin_digest().unwrap();
        let intent = records.join(DIRECTORY).join("init-intent.cbor");
        let original = fs::read(&intent).unwrap();
        drop(ledger);
        let mut resumed = Ledger::open(&records, false, bytes.len()).unwrap();
        assert!(
            resumed
                .bind_retained(&blake3_hex(b"different H"), 4, |_, _| {
                    panic!("foreign material cannot reach retention callback")
                })
                .is_err()
        );
        assert_eq!(fs::read(&intent).unwrap(), original);
        resumed
            .bind_retained(&pin, 4, |origin, pending| {
                assert!(pending);
                assert_eq!(origin.digest()?, shard);
                store
                    .verify_pin_scope_shard("wire3-init-test", &shard, &expected)
                    .unwrap();
                assert_eq!(store.get_verified(&reference).unwrap(), bytes);
                Ok(())
            })
            .unwrap();
        assert!(!intent.exists());
        assert_eq!(
            fs::read(records.join(DIRECTORY).join("origin.cbor")).unwrap(),
            original
        );
        drop(resumed);
        store
            .remove_pin_scope_shard("wire3-init-test", &shard)
            .unwrap();
        let mut completed = Ledger::open(&records, true, bytes.len()).unwrap();
        assert!(
            completed
                .bind_retained(&pin, 4, |_, pending| {
                    assert!(
                        !pending,
                        "completed empty origin cannot publish its missing original pin"
                    );
                    store
                        .verify_pin_scope_shard("wire3-init-test", &shard, &expected)
                        .map_err(|_| "original retention receipt lost".into())
                })
                .is_err()
        );
        assert!(
            store
                .list_pin_scope_shards("wire3-init-test")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn paid_record_bridge_validates_metadata_keeps_budget_and_recovers() {
        use ed25519_dalek::SigningKey;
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
        let actions_cbor = serde_cbor::to_vec(&actions).unwrap();
        let scope = BftScopeV2 {
            world_id: "storage-paid".into(),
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
            height: 4,
            parent_commit_ref: h(3),
            parent_tick: 3,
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
            protocol_version: BFT_PROTOCOL_VERSION_V3,
            execution_commitment_hash: commitment.digest().unwrap(),
            actions_cbor_digest: actions_cbor_digest_v3(&actions_cbor).unwrap(),
        };
        let signing_key = SigningKey::from_bytes(&[7u8; 32]);
        let block_id = header.block_id().unwrap();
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
        let origin = Origin {
            schema_version: 1,
            domain: ORIGIN_DOMAIN.into(),
            ledger_id: h(13),
            material_pin_digest: h(14),
            first_height: 4,
            format_lock: common_storage::LockCarrierIdentity {
                device: 1,
                inode: 10,
                token: h(15),
            },
            writer_lock: common_storage::LockCarrierIdentity {
                device: 1,
                inode: 11,
                token: h(16),
            },
        };
        let record = Record {
            schema_version: 1,
            domain: RECORD_DOMAIN.into(),
            origin_digest: origin.digest().unwrap(),
            parent_record_digest: h(17),
            height: 4,
            certificate,
            actions_cbor: actions_cbor.clone(),
            snapshot_ref: h(9),
            journal_ref: h(18),
            business_index_refs: vec![h(19)],
        };
        let reserve_raw = |pool: &MemoryBudget, bytes: Vec<u8>| {
            pool.reserve(bytes.capacity(), MemoryClass::Ordinary)
                .unwrap()
                .retain(bytes)
        };
        let decode_limit = 4 * actions_cbor.len();

        // Mismatched raw bytes rejected before decode and refunded.
        let mut wrong = actions_cbor.clone();
        wrong[0] ^= 1;
        assert!(matches!(
            record.retain_paid_catalog(
                &origin,
                reserve_raw(&memory, wrong),
                PaidRecordCatalogPolicy {
                    memory: &memory,
                    decode_work: &mut { decode_limit },
                    catalog_work: &mut allowance(),
                    cancel: &mut || false,
                    maximum,
                },
            ),
            Err(PaidRecordError::Binding(_))
        ));
        assert_eq!(memory.used(), 0);

        // Wrong origin digest rejected before decode and refunded.
        let mut bad_record = record.clone();
        bad_record.origin_digest = h(99);
        assert!(matches!(
            bad_record.retain_paid_catalog(
                &origin,
                reserve_raw(&memory, actions_cbor.clone()),
                PaidRecordCatalogPolicy {
                    memory: &memory,
                    decode_work: &mut { decode_limit },
                    catalog_work: &mut allowance(),
                    cancel: &mut || false,
                    maximum,
                },
            ),
            Err(PaidRecordError::Binding(_))
        ));
        assert_eq!(memory.used(), 0);

        // Foreign pool rejected without leaking either pool.
        let foreign = MemoryBudget::new(maximum, 0).unwrap();
        assert!(matches!(
            record.retain_paid_catalog(
                &origin,
                reserve_raw(&foreign, actions_cbor.clone()),
                PaidRecordCatalogPolicy {
                    memory: &memory,
                    decode_work: &mut { decode_limit },
                    catalog_work: &mut allowance(),
                    cancel: &mut || false,
                    maximum,
                },
            ),
            Err(PaidRecordError::Actions(DecodeError::WrongOwner))
        ));
        assert_eq!(foreign.used(), 0);
        assert_eq!(memory.used(), 0);

        // Cancellation refunds cleanly.
        assert!(matches!(
            record.retain_paid_catalog(
                &origin,
                reserve_raw(&memory, actions_cbor.clone()),
                PaidRecordCatalogPolicy {
                    memory: &memory,
                    decode_work: &mut { decode_limit },
                    catalog_work: &mut allowance(),
                    cancel: &mut || true,
                    maximum,
                },
            ),
            Err(PaidRecordError::Actions(DecodeError::Cancelled))
        ));
        assert_eq!(memory.used(), 0);

        // Success: raw bytes drop, OwnedBatch stays paid, -0.0 preserved, drop refunds to 0.
        let raw = reserve_raw(&memory, actions_cbor);
        let raw_bytes = raw.reserved_bytes();
        let batch = record
            .retain_paid_catalog(
                &origin,
                raw,
                PaidRecordCatalogPolicy {
                    memory: &memory,
                    decode_work: &mut { decode_limit },
                    catalog_work: &mut allowance(),
                    cancel: &mut || false,
                    maximum,
                },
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
