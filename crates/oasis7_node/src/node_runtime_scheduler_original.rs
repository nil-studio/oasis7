//! Dark #8337. Direct Scheduler originals only. No Runtime JSON conversion,
//! queue permit, service authorization or execution decision.
use super::super::{DecodeError, MemoryReservation};
use super::{
    CanonicalCborAllocator, CanonicalCborWorkV1, NodeRuntime, RefCell, ReservedValue, Work,
    WorkError, add, charge,
};
use oasis7_client_api::{
    consensus_action_wire::{ConsensusActionPayloadBody, decode_paid_native_catalog_v1},
    legacy_world_service::{WorldServicePayloadV1, derive_correlation_with_work_v1},
    world_service::{ServiceAuthorityWorkErrorV1, WORLD_SERVICE_CONTRACT_VERSION, WorldIdentity},
};

#[derive(Debug)]
pub(in super::super) enum SchedulerRefusal {
    Decode(DecodeError),
    Work(WorkError),
    Authority(ServiceAuthorityWorkErrorV1<MemoryReservation>),
    Unsupported,
    Correlation,
}

fn copy_identity(value: &str) -> Result<String, WorkError> {
    let mut out = String::new();
    out.try_reserve_exact(value.len())
        .map_err(|_| WorkError::ResourceLimited("Scheduler world allocation"))?;
    if out.capacity() != value.len() {
        return Err(WorkError::ResourceLimited("Scheduler world capacity"));
    }
    out.push_str(value);
    Ok(out)
}

impl NodeRuntime {
    /// The caller must supply the trusted local genesis digest independently
    /// of the wire request. Deadline checks belong to the service owner.
    pub(in super::super) fn prepare_paid_scheduler_original_v1(
        &self,
        action_id: u64,
        raw: &ReservedValue<Vec<u8>>,
        local_genesis: &str,
        work: &mut CanonicalCborWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<ReservedValue<crate::NodeConsensusAction>, SchedulerRefusal> {
        use SchedulerRefusal as Error;
        let player = self.checked_local_player(action_id).map_err(Error::Work)?;
        {
            let typed = decode_paid_native_catalog_v1(
                raw,
                &self.memory_budget,
                work,
                cancelled,
                self.config.max_consensus_action_payload_bytes,
            )
            .map_err(Error::Decode)?;
            let ConsensusActionPayloadBody::WorldServiceIntent { request } = &typed.value().body
            else {
                return Err(Error::Unsupported);
            };
            if request.contract_version != WORLD_SERVICE_CONTRACT_VERSION
                || request.deadline_unix_ms.is_some()
                || !matches!(&request.signed_payload, WorldServicePayloadV1::Scheduler(_))
            {
                return Err(Error::Unsupported);
            }
            let source = Work {
                memory: &self.memory_budget,
                counters: RefCell::new(work),
                cancelled: RefCell::new(cancelled),
            };
            let world_id = self.config.world_id.as_str();
            let size = add(world_id.len(), local_genesis.len()).map_err(Error::Work)?;
            charge(&source, 2, size).map_err(Error::Work)?;
            // Bridge the initial allocation until derivation has its own fee.
            let bridge = source.reserve(size).map_err(Error::Work)?;
            let world = WorldIdentity {
                world_id: copy_identity(world_id).map_err(Error::Work)?,
                genesis_digest: copy_identity(local_genesis).map_err(Error::Work)?,
            };
            // This verifies the original signed request and Scheduler revision,
            // then validates the entire derived key and payload digest.
            let derived = derive_correlation_with_work_v1(world, &request.signed_payload, &source)
                .map_err(Error::Authority)?;
            drop(bridge);
            let expected = derived.correlation();
            let key = &expected.key;
            for field in [
                &key.world.world_id,
                &key.world.genesis_digest,
                &key.verified_subject,
                &key.operation_domain,
                &key.nonce_scope,
                &key.request_id_or_nonce,
                &expected.payload_digest,
            ] {
                charge(&source, 1, field.len()).map_err(Error::Work)?;
            }
            if expected != &request.correlation {
                return Err(Error::Correlation);
            }
        }
        self.retain_local_original(action_id, player, raw, work, cancelled)
            .map_err(Error::Work)
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::paid_pending_owner::PaidPendingOwnerV1;
    use super::*;
    use crate::{NodeConfig, NodeRole};
    use oasis7_client_api::{
        consensus_action_wire::NativeCatalogEnvelopeV1, world_service::SubmitIntentRequest,
    };
    use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
    use oasis7_wasm_abi::encode_canonical_cbor;

    fn allowance() -> CanonicalCborWorkV1 {
        CanonicalCborWorkV1 {
            visits_remaining: 100_000_000,
            bytes_remaining: 1 << 30,
            max_depth: 64,
            max_map_keys: 4096,
            max_key_bytes: 4096,
        }
    }

    fn requests() -> Vec<SubmitIntentRequest<WorldServicePayloadV1>> {
        let corpus: serde_json::Value = serde_json::from_str(include_str!(
            "../../oasis7_client_api/tests/fixtures/legacy_scheduler_baseline.json"
        ))
        .unwrap();
        corpus["records"]
            .as_array()
            .unwrap()
            .iter()
            .map(|record| SubmitIntentRequest {
                contract_version: 1,
                correlation: serde_json::from_value(record["correlation"].clone()).unwrap(),
                deadline_unix_ms: None,
                signed_payload: serde_json::from_str(record["json"].as_str().unwrap()).unwrap(),
            })
            .collect()
    }

    fn original(
        pool: &MemoryBudget,
        request: SubmitIntentRequest<WorldServicePayloadV1>,
    ) -> ReservedValue<Vec<u8>> {
        let envelope = NativeCatalogEnvelopeV1 {
            version: 1,
            gameplay_submission_origin: None,
            auth: None,
            body: ConsensusActionPayloadBody::WorldServiceIntent { request },
        };
        let bytes = encode_canonical_cbor(&envelope).unwrap();
        pool.reserve(bytes.capacity(), MemoryClass::Ordinary)
            .unwrap()
            .retain(bytes)
    }

    fn runtime(pool: &MemoryBudget, world: &str) -> NodeRuntime {
        NodeRuntime::new_with_memory_budget(
            NodeConfig::new("node", world, NodeRole::Observer).unwrap(),
            pool.clone(),
        )
    }

    #[test]
    fn scheduler_originals_bind_all_frozen_operations_and_transfer_in_order() {
        let pool = MemoryBudget::new(32 << 20, 0).unwrap();
        let node = runtime(&pool, "world");
        let baseline = pool.used();
        let requests = requests();
        assert_eq!(requests.len(), 19);
        let mut pending = PaidPendingOwnerV1::new(&pool, requests.len(), 16 << 20).unwrap();
        let mut work = allowance();
        let mut held = pool.used();
        for (i, request) in requests.into_iter().enumerate() {
            let raw = original(&pool, request);
            let entry = node
                .prepare_paid_scheduler_original_v1(
                    i as u64 + 1,
                    &raw,
                    "genesis",
                    &mut work,
                    &mut || false,
                )
                .unwrap();
            assert_eq!(entry.payload_cbor.as_slice(), raw.as_slice());
            entry.validate().unwrap();
            held += entry.reserved_bytes();
            drop(raw);
            let mut candidate = Some(entry);
            assert!(
                pending
                    .admit_bft(&mut candidate, &mut work, &mut || false)
                    .unwrap()
            );
            assert!(candidate.is_none());
            assert_eq!(pool.used(), held);
        }
        for id in 1..=19 {
            let entry = pending.pop().unwrap();
            assert_eq!(entry.action_id, id);
            held -= entry.reserved_bytes();
            drop(entry);
            assert_eq!(pool.used(), held);
        }
        drop(pending);
        assert_eq!(pool.used(), baseline);
        assert!(node.pending_consensus_actions.lock().unwrap().is_empty());
    }

    #[test]
    fn scheduler_rejects_foreign_bindings_and_recovers_without_rewriting_the_original() {
        let pool = MemoryBudget::new(16 << 20, 0).unwrap();
        let node = runtime(&pool, "world");
        let baseline = pool.used();
        let request = requests().remove(0);
        let raw = original(&pool, request.clone());
        let held = pool.used();
        let mut work = allowance();
        for (world, genesis) in [("other", "genesis"), ("world", "other")] {
            assert!(matches!(
                runtime(&pool, world).prepare_paid_scheduler_original_v1(
                    7,
                    &raw,
                    genesis,
                    &mut work,
                    &mut || false
                ),
                Err(SchedulerRefusal::Correlation)
            ));
            assert_eq!(pool.used(), held);
        }
        let mut changed = request.clone();
        changed.correlation.payload_digest.push('0');
        let mismatch = original(&pool, changed);
        assert!(matches!(
            node.prepare_paid_scheduler_original_v1(
                7,
                &mismatch,
                "genesis",
                &mut work,
                &mut || false
            ),
            Err(SchedulerRefusal::Correlation)
        ));
        drop(mismatch);
        let mut changed = request;
        let WorldServicePayloadV1::Scheduler(signed) = &mut changed.signed_payload else {
            panic!("expected Scheduler")
        };
        signed.signature_hex = "00".repeat(64);
        let invalid = original(&pool, changed);
        assert!(matches!(
            node.prepare_paid_scheduler_original_v1(7, &invalid, "genesis", &mut work, &mut || {
                false
            }),
            Err(SchedulerRefusal::Authority(
                ServiceAuthorityWorkErrorV1::Protocol(_)
            ))
        ));
        drop(invalid);
        assert_eq!(pool.used(), held);
        let pressure = pool
            .reserve((16 << 20) - held, MemoryClass::Ordinary)
            .unwrap();
        assert!(matches!(
            node.prepare_paid_scheduler_original_v1(7, &raw, "genesis", &mut work, &mut || false),
            Err(SchedulerRefusal::Decode(DecodeError::Pool(_)))
        ));
        drop(pressure);
        assert!(
            node.prepare_paid_scheduler_original_v1(7, &raw, "genesis", &mut work, &mut || true)
                .is_err()
        );
        assert_eq!(pool.used(), held);
        let entry = node
            .prepare_paid_scheduler_original_v1(7, &raw, "genesis", &mut work, &mut || false)
            .unwrap();
        assert_eq!(entry.payload_cbor.as_slice(), raw.as_slice());
        drop(entry);
        drop(raw);
        assert_eq!(pool.used(), baseline);
    }
}
