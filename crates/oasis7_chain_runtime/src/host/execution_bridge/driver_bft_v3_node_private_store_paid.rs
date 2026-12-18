//! Dark #8337. Budgeted V3 private store candidate decode & catalog bridge.
use super::super::super::super::super::super::super::super::super::driver_replicated_input::borrowed_catalog;
use super::*;

#[allow(dead_code)] // dark: #8337
#[derive(Debug)]
pub(in super::super) enum PaidStoreError {
    Record(String),
    Actions(oasis7_consensus::private_actions_budget_v3::DecodeError),
    Catalog(borrowed_catalog::Error),
}

impl Data {
    /// Dark #8337. Decode candidate actions under `MemoryBudget` without mutating
    /// production `Data::validate` or `usage_with`.
    #[allow(dead_code)] // dark: #8337
    pub(in super::super) fn decode_paid_actions(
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
    #[allow(dead_code)] // dark: #8337
    pub(in super::super) fn retain_paid_catalog(
        &self,
        raw_actions: oasis7_proto::memory_budget::ReservedValue<Vec<u8>>,
        memory: &oasis7_proto::memory_budget::MemoryBudget,
        decode_work: &mut usize,
        catalog_work: &mut oasis7_wasm_abi::CanonicalCborWorkV1,
        cancel: &mut dyn FnMut() -> bool,
        maximum: usize,
    ) -> Result<borrowed_catalog::OwnedBatch, PaidStoreError> {
        let paid = self.decode_paid_actions(&raw_actions, memory, decode_work, cancel)?;
        drop(raw_actions);
        borrowed_catalog::retain_paid_actions(
            paid.into_reserved(),
            memory,
            catalog_work,
            cancel,
            maximum,
        )
        .map_err(PaidStoreError::Catalog)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
