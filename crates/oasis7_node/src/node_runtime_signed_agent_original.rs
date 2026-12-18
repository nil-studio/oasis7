//! Dark #8337. Direct agent and signed task originals. No Runtime JSON conversion,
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
pub enum SignedAgentRefusal {
    Decode(DecodeError),
    Work(WorkError),
    Authority(ServiceAuthorityWorkErrorV1<MemoryReservation>),
    Unsupported,
    Correlation,
}

fn copy_identity(value: &str) -> Result<String, WorkError> {
    let mut out = String::new();
    out.try_reserve_exact(value.len())
        .map_err(|_| WorkError::ResourceLimited("Agent world allocation"))?;
    if out.capacity() != value.len() {
        return Err(WorkError::ResourceLimited("Agent world capacity"));
    }
    out.push_str(value);
    Ok(out)
}

/// #8337 Verify borrowed, already decoded agent fields against trusted local
/// identity. This checks neither the transport nor execution authorization.
/// The caller retains and pays for the input throughout verification.
pub fn verify_signed_agent_fields_v1(
    request: &oasis7_client_api::world_service::SubmitIntentRequest<WorldServicePayloadV1>,
    world_id: &str,
    local_genesis: &str,
    memory: &oasis7_proto::memory_budget::MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<(), SignedAgentRefusal> {
    use SignedAgentRefusal as Error;
    if request.contract_version != WORLD_SERVICE_CONTRACT_VERSION
        || request.deadline_unix_ms.is_some()
    {
        return Err(Error::Unsupported);
    }
    let source = Work {
        memory,
        counters: RefCell::new(work),
        cancelled: RefCell::new(cancelled),
    };

    // Correlation derives the world from local context. Independently
    // bind the world inside the signed bytes before retaining them.
    let signed_world = match &request.signed_payload {
        WorldServicePayloadV1::Scheduler(s) => &s.request.captured_base_binding.world_id,
        WorldServicePayloadV1::Cognition(s) => &s.request.request.captured_base_binding.world_id,
        WorldServicePayloadV1::Delegation(s) => &s.request.world_id,
        // The shared correlation derivation also checks the signed genesis
        // digest, owner (where present), and domain-specific request fields.
        WorldServicePayloadV1::GameParticipantRegister { owner, .. } => &owner.request.world_id,
        // Single-owner originals only. The shared verifier selects the
        // operation-specific signing domain. Ownership state is checked at execution.
        WorldServicePayloadV1::GameStarterClaim(s) => &s.request.world_id,
        WorldServicePayloadV1::SafeAlternative(s) => &s.request.world_id,
        WorldServicePayloadV1::GameTaskCreate(s) => &s.request.world_id,
        WorldServicePayloadV1::GameGoalPublish(s) => &s.request.world_id,
        WorldServicePayloadV1::GameExecutorControl(s) => &s.request.fence.world_id,
        WorldServicePayloadV1::GameNativeDelegation(s) => &s.request.fence.world_id,
        _ => return Err(Error::Unsupported),
    };
    charge(&source, 1, world_id.len()).map_err(Error::Work)?;
    if signed_world.as_str() != world_id {
        return Err(Error::Correlation);
    }
    verify_correlation(request, world_id, local_genesis, &source)
}

fn verify_correlation(
    request: &oasis7_client_api::world_service::SubmitIntentRequest<WorldServicePayloadV1>,
    world_id: &str,
    local_genesis: &str,
    source: &Work<'_>,
) -> Result<(), SignedAgentRefusal> {
    use SignedAgentRefusal as Error;
    let size = add(world_id.len(), local_genesis.len()).map_err(Error::Work)?;
    charge(source, 2, size).map_err(Error::Work)?;
    // Bridge the initial allocation until derivation has its own fee.
    let bridge = source.reserve(size).map_err(Error::Work)?;
    let world = WorldIdentity {
        world_id: copy_identity(world_id).map_err(Error::Work)?,
        genesis_digest: copy_identity(local_genesis).map_err(Error::Work)?,
    };
    // This verifies the original signed request and Scheduler revision,
    // then validates the entire derived key and payload digest.
    let derived = derive_correlation_with_work_v1(world, &request.signed_payload, source)
        .map_err(Error::Authority)?;
    drop(bridge);
    let expected = derived.correlation();
    // Correlation authenticates both signatures but intentionally hashes
    // only the owner request. Bind the renewable grant to that exact business
    // identity. Runtime still checks issuer, epoch history, branch and policy.
    if let WorldServicePayloadV1::GameParticipantRegister { owner, admission } =
        &request.signed_payload
    {
        let registration = &owner.request;
        let grant = &admission.request;
        for field in [
            &registration.identity_namespace.service_id,
            &registration.identity_namespace.environment_id,
            &registration.account_id,
            &registration.world_id,
            &registration.genesis_digest,
            &registration.owner_public_key,
            &expected.payload_digest,
        ] {
            charge(source, 1, field.len()).map_err(Error::Work)?;
        }
        if grant.api_rev != 1
            || !grant
                .identity_namespace
                .same_authority(&registration.identity_namespace)
            || grant.account_id != registration.account_id
            || grant.world_id != registration.world_id
            || grant.genesis_digest != registration.genesis_digest
            || grant.owner_public_key != registration.owner_public_key
            || grant.business_digest != expected.payload_digest
            || grant.valid_from_tick.0 > grant.valid_until_tick.0
        {
            return Err(Error::Correlation);
        }
    }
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
        charge(source, 1, field.len()).map_err(Error::Work)?;
    }
    if expected != &request.correlation {
        return Err(Error::Correlation);
    }
    Ok(())
}

/// Borrow only from a successful canonical service result in this local world.
/// Never construct from the submitted ACK or from an untrusted peer.
pub(in super::super) struct FeedbackPublication<'a> {
    pub(in super::super) cognition: &'a ReservedValue<Vec<u8>>,
    pub(in super::super) feedback_id: &'a str,
    pub(in super::super) receipt_id: Option<&'a str>,
}

impl NodeRuntime {
    /// Match the retained-history publication key only. Runtime still owns outbox
    /// sequence, envelope digest, receipt lineage and delegation authorization.
    /// No standalone ACK may enter the ordinary pending path through this check.
    pub(in super::super) fn check_paid_feedback_publication_v1(
        &self,
        publication: FeedbackPublication<'_>,
        raw: &ReservedValue<Vec<u8>>,
        genesis: &str,
        work: &mut CanonicalCborWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<(), SignedAgentRefusal> {
        use SignedAgentRefusal as Error;
        let limit = self.config.max_consensus_action_payload_bytes;
        let memory = &self.memory_budget;
        let world = &self.config.world_id;
        let prior =
            decode_paid_native_catalog_v1(publication.cognition, memory, work, cancelled, limit)
                .map_err(Error::Decode)?;
        let ConsensusActionPayloadBody::WorldServiceIntent { request: previous } =
            &prior.value().body
        else {
            return Err(Error::Unsupported);
        };
        let WorldServicePayloadV1::Cognition(c) = &previous.signed_payload else {
            return Err(Error::Unsupported);
        };
        verify_signed_agent_fields_v1(previous, world, genesis, memory, work, cancelled)?;
        let turn = &c.request.request;
        let typed = decode_paid_native_catalog_v1(raw, memory, work, cancelled, limit)
            .map_err(Error::Decode)?;
        let ConsensusActionPayloadBody::WorldServiceIntent { request } = &typed.value().body else {
            return Err(Error::Unsupported);
        };
        let WorldServicePayloadV1::FeedbackAck(signed) = &request.signed_payload else {
            return Err(Error::Unsupported);
        };
        if request.contract_version != WORLD_SERVICE_CONTRACT_VERSION
            || request.deadline_unix_ms.is_some()
        {
            return Err(Error::Unsupported);
        }
        let source = Work {
            memory,
            counters: RefCell::new(work),
            cancelled: RefCell::new(cancelled),
        };
        verify_correlation(request, world, genesis, &source)?;
        let ack = &signed.request;
        for (actual, expected) in [
            (ack.agent_id.as_str(), turn.agent_id.as_str()),
            (&ack.agent_session_id, &turn.agent_session_id),
            (&ack.agent_turn_id, &turn.agent_turn_id),
            (&ack.decision_request_id, &turn.decision_request_id),
            (&ack.request_digest, &turn.request_digest),
            (&ack.feedback_id, publication.feedback_id),
        ] {
            charge(&source, 1, actual.len()).map_err(Error::Work)?;
            if actual != expected {
                return Err(Error::Correlation);
            }
        }
        charge(
            &source,
            1,
            ack.runtime_receipt_id.as_ref().map_or(0, String::len),
        )
        .map_err(Error::Work)?;
        if ack.runtime_receipt_id.as_deref() != publication.receipt_id {
            return Err(Error::Correlation);
        }
        Ok(())
    }
}
impl NodeRuntime {
    /// The caller must supply the trusted local genesis digest independently
    /// of the wire request. Deadline checks belong to the service owner.
    pub(in super::super) fn prepare_paid_signed_agent_original_v1(
        &self,
        action_id: u64,
        raw: &ReservedValue<Vec<u8>>,
        local_genesis: &str,
        work: &mut CanonicalCborWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<ReservedValue<crate::NodeConsensusAction>, SignedAgentRefusal> {
        use SignedAgentRefusal as Error;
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
            verify_signed_agent_fields_v1(
                request,
                &self.config.world_id,
                local_genesis,
                &self.memory_budget,
                work,
                cancelled,
            )?;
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
                .prepare_paid_signed_agent_original_v1(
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
        // The output owns its charge independently of the retained queue.
        let mut checkpoints = 0;
        let encoded = pending
            .encode_proposal_window(19, &mut work, &mut || {
                checkpoints += 1;
                false
            })
            .unwrap();
        assert!(encoded.uses_budget(&pool));
        assert_eq!(encoded.reserved_bytes(), encoded.capacity());
        assert_eq!(pool.used(), held + encoded.capacity());
        let decoded =
            oasis7_consensus::formal_bft_payload_v3::decode_private_actions_v3(&encoded).unwrap();
        assert_eq!(decoded.len(), 19);
        assert!(pending.originals().eq(decoded.iter()));
        assert_eq!(
            encoded.as_slice(),
            serde_cbor::to_vec(&decoded).unwrap().as_slice()
        );
        let size = encoded.len();
        drop(encoded);
        let mut seen = 0;
        assert!(matches!(
            pending.encode_proposal_window(19, &mut work, &mut || {
                seen += 1;
                seen == checkpoints
            }),
            Err(WorkError::Cancelled)
        ));
        assert_eq!(seen, checkpoints);
        assert_eq!(pool.used(), held);
        // Enough room for the pointer array but one byte short for output.
        let index = 19 * std::mem::size_of::<&crate::NodeConsensusAction>();
        let pressure = pool
            .reserve((32 << 20) - held - index - size + 1, MemoryClass::Ordinary)
            .unwrap();
        assert!(matches!(
            pending.encode_proposal_window(19, &mut work, &mut || false),
            Err(WorkError::ResourceLimited(_))
        ));
        drop(pressure);
        assert_eq!(pool.used(), held);
        let retry = pending
            .encode_proposal_window(2, &mut work, &mut || false)
            .unwrap();
        assert_eq!(
            retry.as_slice(),
            serde_cbor::to_vec(&&decoded[..2]).unwrap().as_slice()
        );
        drop(retry);
        assert_eq!(pool.used(), held);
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
                runtime(&pool, world).prepare_paid_signed_agent_original_v1(
                    7,
                    &raw,
                    genesis,
                    &mut work,
                    &mut || false
                ),
                Err(SignedAgentRefusal::Correlation)
            ));
            assert_eq!(pool.used(), held);
        }
        let mut changed = request.clone();
        changed.correlation.payload_digest.push('0');
        let mismatch = original(&pool, changed);
        assert!(matches!(
            node.prepare_paid_signed_agent_original_v1(
                7,
                &mismatch,
                "genesis",
                &mut work,
                &mut || false
            ),
            Err(SignedAgentRefusal::Correlation)
        ));
        drop(mismatch);
        let mut changed = request;
        let WorldServicePayloadV1::Scheduler(signed) = &mut changed.signed_payload else {
            panic!("expected Scheduler")
        };
        signed.signature_hex = "00".repeat(64);
        let invalid = original(&pool, changed);
        assert!(matches!(
            node.prepare_paid_signed_agent_original_v1(
                7,
                &invalid,
                "genesis",
                &mut work,
                &mut || { false }
            ),
            Err(SignedAgentRefusal::Authority(
                ServiceAuthorityWorkErrorV1::Protocol(_)
            ))
        ));
        drop(invalid);
        assert_eq!(pool.used(), held);
        let pressure = pool
            .reserve((16 << 20) - held, MemoryClass::Ordinary)
            .unwrap();
        assert!(matches!(
            node.prepare_paid_signed_agent_original_v1(7, &raw, "genesis", &mut work, &mut || {
                false
            }),
            Err(SignedAgentRefusal::Decode(DecodeError::Pool(_)))
        ));
        drop(pressure);
        assert!(
            node.prepare_paid_signed_agent_original_v1(7, &raw, "genesis", &mut work, &mut || true)
                .is_err()
        );
        assert_eq!(pool.used(), held);
        let entry = node
            .prepare_paid_signed_agent_original_v1(7, &raw, "genesis", &mut work, &mut || false)
            .unwrap();
        assert_eq!(entry.payload_cbor.as_slice(), raw.as_slice());
        drop(entry);
        drop(raw);
        assert_eq!(pool.used(), baseline);
    }

    #[test]
    fn signed_world_survives_outer_relabel_and_delegation_requires_original_signature() {
        use oasis7_client_api::{
            legacy_world_service::derive_correlation, world_service::sign_read_request,
            world_service_wire::AgentSignerDelegationChangeV1,
        };
        let key = "11".repeat(32);
        let change = AgentSignerDelegationChangeV1 {
            world_id: "world".into(),
            branch_id: "main".into(),
            agent_id: "agent".into(),
            owner_binding: sign_read_request("key", (), &key)
                .unwrap()
                .subject_public_key,
            agent_identity_generation: 1,
            generation: 1,
            delegate_public_key: sign_read_request("key", (), &"22".repeat(32))
                .unwrap()
                .subject_public_key,
            revoked: false,
            nonce: 7,
        };
        let signed_payload = WorldServicePayloadV1::Delegation(
            sign_read_request("delegation", change, &key).unwrap(),
        );
        let correlation = derive_correlation(
            WorldIdentity {
                world_id: "world".into(),
                genesis_digest: "genesis".into(),
            },
            &signed_payload,
        )
        .unwrap();
        let mut delegation = SubmitIntentRequest {
            contract_version: 1,
            deadline_unix_ms: None,
            correlation,
            signed_payload,
        };
        let pool = MemoryBudget::new(32 << 20, 0).unwrap();
        let node = runtime(&pool, "world");
        let other = runtime(&pool, "other");
        let baseline = pool.used();
        let mut work = allowance();
        for mut request in [requests().remove(0), delegation.clone()] {
            request.correlation.key.world.world_id = "other".into();
            let raw = original(&pool, request);
            assert!(matches!(
                other.prepare_paid_signed_agent_original_v1(
                    7,
                    &raw,
                    "genesis",
                    &mut work,
                    &mut || false
                ),
                Err(SignedAgentRefusal::Correlation)
            ));
            drop(raw);
            assert_eq!(pool.used(), baseline);
        }
        let raw = original(&pool, delegation.clone());
        let entry = node
            .prepare_paid_signed_agent_original_v1(7, &raw, "genesis", &mut work, &mut || false)
            .unwrap();
        assert_eq!(entry.payload_cbor.as_slice(), raw.as_slice());
        drop(raw);
        assert_eq!(pool.used(), baseline + entry.reserved_bytes());
        drop(entry);
        let WorldServicePayloadV1::Delegation(signed) = &mut delegation.signed_payload else {
            panic!("expected delegation")
        };
        signed.request.nonce += 1;
        let invalid = original(&pool, delegation);
        assert!(matches!(
            node.prepare_paid_signed_agent_original_v1(
                7,
                &invalid,
                "genesis",
                &mut work,
                &mut || false
            ),
            Err(SignedAgentRefusal::Authority(
                ServiceAuthorityWorkErrorV1::Protocol(_)
            ))
        ));
        drop(invalid);
        assert_eq!(pool.used(), baseline);
    }

    fn cognition() -> SubmitIntentRequest<WorldServicePayloadV1> {
        use oasis7_agent_api::{
            world_action::Action,
            world_cognition::{
                RuntimeCognitionBaseBindingV1, RuntimeCognitionCommitRequestV1,
                RuntimeCognitionResponseArtifactV1,
            },
        };
        use oasis7_client_api::{
            legacy_world_service::derive_correlation, world_service::sign_read_request,
            world_service_wire::CognitionIntentV1,
        };
        let key = "07".repeat(32);
        let digest = |b: &str| format!("blake3:{}", b.repeat(64));
        let base = RuntimeCognitionBaseBindingV1 {
            world_id: "world".into(),
            branch_id: "main".into(),
            finality_epoch: 1,
            finality_block_hash: None,
            finality_status: "pending".into(),
            base_tick: 1,
            base_world_hash: digest("a"),
            reorg_epoch: 0,
            runtime_manifest_hash: digest("b"),
        };
        let request = RuntimeCognitionCommitRequestV1 {
            agent_id: "agent-a".into(),
            agent_session_id: "node-session".into(),
            agent_turn_id: "node-turn".into(),
            decision_request_id: "node-decision".into(),
            retry_seq: 1,
            transport_attempt: 1,
            request_digest: digest("1"),
            observation_digest: digest("2"),
            context_digest: digest("3"),
            capability_snapshot_hash: digest("4"),
            authority_context_hash: digest("5"),
            captured_base_binding: base,
        };
        let mut artifact = RuntimeCognitionResponseArtifactV1 {
            schema_version: 1,
            context_discriminator: RuntimeCognitionResponseArtifactV1::CONTEXT_DISCRIMINATOR.into(),
            context_version: 1,
            agent_session_id: request.agent_session_id.clone(),
            agent_turn_id: request.agent_turn_id.clone(),
            decision_request_id: request.decision_request_id.clone(),
            retry_seq: 1,
            transport_attempt: 1,
            request_digest: request.request_digest.clone(),
            response_digest: digest("6"),
            artifact_digest: String::new(),
        };
        artifact.refresh_artifact_digest();
        let signed = sign_read_request(
            "cognition",
            CognitionIntentV1 {
                request,
                action: Action::MoveAgent {
                    agent_id: "agent-a".into(),
                    to: oasis7_agent_api::world_action::GeoPos::new(10, 0, 0),
                },
                response_artifact: artifact,
                delegation_generation: 0,
                causal_proposal: None,
                task_fence: None,
            },
            &key,
        )
        .unwrap();

        let signed_payload = WorldServicePayloadV1::Cognition(signed);
        let correlation = derive_correlation(
            WorldIdentity {
                world_id: "world".into(),
                genesis_digest: "genesis".into(),
            },
            &signed_payload,
        )
        .unwrap();
        SubmitIntentRequest {
            contract_version: 1,
            deadline_unix_ms: None,
            correlation,
            signed_payload,
        }
    }

    #[test]
    fn paid_feedback_requires_matching_publication_and_recovers_after_late_cancel() {
        use oasis7_client_api::{
            legacy_world_service::derive_correlation, world_service::sign_read_request,
            world_service_wire::FeedbackAckIntentV1,
        };
        let pool = MemoryBudget::new(32 << 20, 0).unwrap();
        let node = runtime(&pool, "world");
        let baseline = pool.used();
        {
            let prior = original(&pool, cognition());
            let make = |session: &str| {
                let digest = format!("blake3:{}", "1".repeat(64));
                let signed_payload = WorldServicePayloadV1::FeedbackAck(
                    sign_read_request(
                        "feedback_ack",
                        FeedbackAckIntentV1 {
                            agent_id: "agent-a".into(),
                            agent_session_id: session.into(),
                            agent_turn_id: "node-turn".into(),
                            decision_request_id: "node-decision".into(),
                            request_digest: digest.clone(),
                            feedback_id: "feedback".into(),
                            feedback_seq: 1,
                            original_envelope_digest: digest.clone(),
                            private_acceptance_digest: digest,
                            runtime_receipt_id: Some("receipt".into()),
                            delegation_generation: 1,
                        },
                        &"07".repeat(32),
                    )
                    .unwrap(),
                );
                let correlation = derive_correlation(
                    WorldIdentity {
                        world_id: "world".into(),
                        genesis_digest: "genesis".into(),
                    },
                    &signed_payload,
                )
                .unwrap();
                SubmitIntentRequest {
                    contract_version: 1,
                    deadline_unix_ms: None,
                    correlation,
                    signed_payload,
                }
            };
            let raw = original(&pool, make("node-session"));
            let retained = pool.used();
            let check = |input: &ReservedValue<Vec<u8>>,
                         feedback_id: &str,
                         receipt_id: Option<&str>,
                         cancel: &mut dyn FnMut() -> bool| {
                node.check_paid_feedback_publication_v1(
                    FeedbackPublication {
                        cognition: &prior,
                        feedback_id,
                        receipt_id,
                    },
                    input,
                    "genesis",
                    &mut allowance(),
                    cancel,
                )
            };
            let receipt = Some("receipt");
            assert!(matches!(
                node.prepare_paid_signed_agent_original_v1(
                    1,
                    &raw,
                    "genesis",
                    &mut allowance(),
                    &mut || false
                ),
                Err(SignedAgentRefusal::Unsupported)
            ));
            assert!(check(&raw, "other", receipt, &mut || false).is_err());
            assert!(check(&raw, "feedback", None, &mut || false).is_err());
            assert!(
                check(
                    &original(&pool, make("other")),
                    "feedback",
                    receipt,
                    &mut || false
                )
                .is_err()
            );
            let mut foreign = make("node-session");
            foreign.correlation.key.world.world_id = "other".into();
            assert!(
                check(&original(&pool, foreign), "feedback", receipt, &mut || {
                    false
                })
                .is_err()
            );
            let mut bad = make("node-session");
            let WorldServicePayloadV1::FeedbackAck(s) = &mut bad.signed_payload else {
                panic!()
            };
            s.signature_hex = "00".repeat(64);
            assert!(matches!(
                check(&original(&pool, bad), "feedback", receipt, &mut || false),
                Err(SignedAgentRefusal::Authority(_))
            ));
            let mut count = 0;
            check(&raw, "feedback", receipt, &mut || {
                count += 1;
                false
            })
            .unwrap();
            assert!(count > 1);
            let mut seen = 0;
            assert!(
                check(&raw, "feedback", receipt, &mut || {
                    seen += 1;
                    seen == count
                })
                .is_err()
            );
            assert_eq!(pool.used(), retained);
            check(&raw, "feedback", receipt, &mut || false).unwrap();
        }
        assert_eq!(pool.used(), baseline);
    }

    #[test]
    fn cognition_binds_world_signature_and_response_before_retention() {
        let pool = MemoryBudget::new(32 << 20, 0).unwrap();
        let node = runtime(&pool, "world");
        let other = runtime(&pool, "other");
        let baseline = pool.used();
        let mut work = allowance();
        let mut foreign = cognition();
        foreign.correlation.key.world.world_id = "other".into();
        let raw = original(&pool, foreign);
        assert!(matches!(
            other.prepare_paid_signed_agent_original_v1(7, &raw, "genesis", &mut work, &mut || {
                false
            }),
            Err(SignedAgentRefusal::Correlation)
        ));
        drop(raw);
        assert_eq!(pool.used(), baseline);
        for resign in [false, true] {
            let mut request = cognition();
            let WorldServicePayloadV1::Cognition(signed) = &mut request.signed_payload else {
                panic!("expected cognition")
            };
            if resign {
                signed.request.response_artifact.agent_turn_id.push('x');
                // Valid signature and artifact digest, but mismatched request binding.
                signed.request.response_artifact.refresh_artifact_digest();
                *signed = oasis7_client_api::world_service::sign_read_request(
                    "cognition",
                    signed.request.clone(),
                    &"07".repeat(32),
                )
                .unwrap();
            } else {
                signed.signature_hex = "00".repeat(64);
            }
            let raw = original(&pool, request);
            assert!(matches!(
                node.prepare_paid_signed_agent_original_v1(
                    7,
                    &raw,
                    "genesis",
                    &mut work,
                    &mut || false
                ),
                Err(SignedAgentRefusal::Authority(
                    ServiceAuthorityWorkErrorV1::Protocol(_)
                ))
            ));
            drop(raw);
            assert_eq!(pool.used(), baseline);
        }
    }

    #[test]
    fn cognition_pending_capacity_returns_original_for_retry_after_scheduler_drains() {
        let pool = MemoryBudget::new(32 << 20, 0).unwrap();
        let node = runtime(&pool, "world");
        let baseline = pool.used();
        let mut work = allowance();
        let mut pending = PaidPendingOwnerV1::new(&pool, 1, 16 << 20).unwrap();
        let scheduler = original(&pool, requests().remove(0));
        let mut first = Some(
            node.prepare_paid_signed_agent_original_v1(
                1,
                &scheduler,
                "genesis",
                &mut work,
                &mut || false,
            )
            .unwrap(),
        );
        assert!(
            pending
                .admit_bft(&mut first, &mut work, &mut || false)
                .unwrap()
        );
        drop(scheduler);
        let raw = original(&pool, cognition());
        let mut next = Some(
            node.prepare_paid_signed_agent_original_v1(2, &raw, "genesis", &mut work, &mut || {
                false
            })
            .unwrap(),
        );
        let held = pool.used();
        assert!(matches!(
            pending.admit_bft(&mut next, &mut work, &mut || false),
            Err(WorkError::ResourceLimited(_))
        ));
        assert_eq!(pool.used(), held);
        assert_eq!(
            next.as_ref().unwrap().payload_cbor.as_slice(),
            raw.as_slice()
        );
        assert_eq!(pending.pop().unwrap().action_id, 1);
        assert!(
            pending
                .admit_bft(&mut next, &mut work, &mut || false)
                .unwrap()
        );
        assert!(next.is_none());
        let entry = pending.pop().unwrap();
        assert_eq!(entry.payload_cbor.as_slice(), raw.as_slice());
        entry.validate().unwrap();
        drop((entry, pending, raw));
        assert_eq!(pool.used(), baseline);
        assert!(node.pending_consensus_actions.lock().unwrap().is_empty());
    }

    #[test]
    fn local_agent_pending_rejects_wrong_route_conflict_and_capacity_without_leaks() {
        use super::super::super::paid_pending_owner::{LocalOriginal, LocalRefusal};
        let pool = MemoryBudget::new(32 << 20, 0).unwrap();
        let node = runtime(&pool, "world");
        let mut pending = PaidPendingOwnerV1::new(&pool, 1, 16 << 20).unwrap();
        let first = original(&pool, requests().remove(0));
        let second = original(&pool, cognition());
        let baseline = pool.used();
        let mut work = allowance();
        assert!(matches!(
            pending.admit_local_original(
                &node,
                LocalOriginal::MainToken,
                1,
                &first,
                &mut work,
                &mut || false
            ),
            Err(LocalRefusal::MainToken(_))
        ));
        assert_eq!(pool.used(), baseline);
        let route = || LocalOriginal::SignedAgent {
            local_genesis: "genesis",
        };
        assert!(
            pending
                .admit_local_original(&node, route(), 1, &first, &mut work, &mut || false)
                .unwrap()
        );
        let held = pool.used();
        assert!(matches!(
            pending.admit_local_original(&node, route(), 1, &second, &mut work, &mut || false),
            Err(LocalRefusal::Pending(WorkError::Invalid(_)))
        ));
        assert_eq!(pool.used(), held);
        assert!(matches!(
            pending.admit_local_original(&node, route(), 2, &second, &mut work, &mut || false),
            Err(LocalRefusal::Pending(WorkError::ResourceLimited(_)))
        ));
        assert_eq!(pool.used(), held);
        assert_eq!(
            pending.pop().unwrap().payload_cbor.as_slice(),
            first.as_slice()
        );
        assert!(
            pending
                .admit_local_original(&node, route(), 2, &second, &mut work, &mut || false)
                .unwrap()
        );
        assert_eq!(
            pending.pop().unwrap().payload_cbor.as_slice(),
            second.as_slice()
        );
        assert_eq!(pool.used(), baseline);
        assert!(node.pending_consensus_actions.lock().unwrap().is_empty());
    }
}
