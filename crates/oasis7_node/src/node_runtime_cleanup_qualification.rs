//! Dark #8337. Qualify a borrowed original without issuing a queue permit.
use super::{
    CanonicalCborAllocator, CanonicalCborWorkV1, DecodeError, MemoryReservation, NodeRuntime,
    RefCell, ReservedValue, Work, WorkError,
};
use oasis7_client_api::{
    consensus_action_wire::{ConsensusActionPayloadBody, decode_paid_cleanup_consensus_payload_v1},
    world_service::ServiceAuthorityWorkErrorV1,
};

#[derive(Debug)]
pub(super) enum Refusal {
    Decode(DecodeError),
    Owner(ServiceAuthorityWorkErrorV1<MemoryReservation>),
    Work(WorkError),
    LocalIdentity,
    MissingHook,
    Busy,
    Poisoned,
    Profile,
}

impl NodeRuntime {
    pub(super) fn qualify_paid_cleanup_v2(
        &self,
        raw: &ReservedValue<Vec<u8>>,
        local_genesis: &str,
        work: &mut CanonicalCborWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<(), Refusal> {
        let typed = decode_paid_cleanup_consensus_payload_v1(
            raw,
            &self.memory_budget,
            work,
            cancelled,
            self.config.max_consensus_action_payload_bytes,
        )
        .map_err(Refusal::Decode)?;
        let ConsensusActionPayloadBody::WorldCleanupV2 { request } = &typed.value().body else {
            return Err(Refusal::Decode(DecodeError::Invalid));
        };
        let source = Work {
            memory: &self.memory_budget,
            counters: RefCell::new(work),
            cancelled: RefCell::new(cancelled),
        };
        request
            .verify_owner_signature_with_work_v1(&source)
            .map_err(Refusal::Owner)?;
        // Owner verification binds expected_world to the signed fence.
        // Compare it with independent local context before calling the hook.
        for (expected, local) in [
            (
                &request.expected_world.world_id,
                self.config.world_id.as_str(),
            ),
            (&request.expected_world.genesis_digest, local_genesis),
        ] {
            super::charge(&source, 1, expected.len()).map_err(Refusal::Work)?;
            if expected.as_str() != local {
                return Err(Refusal::LocalIdentity);
            }
        }
        source.charge_work(1, 0).map_err(Refusal::Work)?;
        // Never wait for a busy driver while retaining the decoded graph.
        // The legacy hook owns its internal costs. Drop its guard and any
        // dynamic diagnostic before calling back into the cancellation source.
        let accepted = self
            .execution_hook
            .as_ref()
            .ok_or(Refusal::MissingHook)?
            .try_lock()
            .map_err(|error| match error {
                std::sync::TryLockError::WouldBlock => Refusal::Busy,
                std::sync::TryLockError::Poisoned(_) => Refusal::Poisoned,
            })?
            .validate_cleanup_v2_action_payload(request)
            .is_ok();
        source.charge_work(0, 0).map_err(Refusal::Work)?;
        if !accepted {
            return Err(Refusal::Profile);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        NodeConfig, NodeExecutionCommitContext, NodeExecutionCommitResult, NodeExecutionHook,
        NodeRole,
    };
    use oasis7_client_api::{
        consensus_action_wire::CleanupPayloadEnvelopeV1,
        world_service::task_cleanup_v2::TaskCleanupSubmitV2,
    };
    use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    struct Hook(Arc<AtomicUsize>, bool);
    impl NodeExecutionHook for Hook {
        fn validate_cleanup_v2_action_payload(
            &self,
            request: &TaskCleanupSubmitV2,
        ) -> Result<(), String> {
            assert_eq!(request.api_revision, 2);
            self.0.fetch_add(1, Ordering::SeqCst);
            if self.1 {
                Ok(())
            } else {
                Err("profile refused".into())
            }
        }
        fn on_commit(
            &mut self,
            _: NodeExecutionCommitContext,
        ) -> Result<NodeExecutionCommitResult, String> {
            panic!("qualification must not commit")
        }
    }
    fn original(pool: &MemoryBudget, corrupt: bool) -> ReservedValue<Vec<u8>> {
        let mut request = crate::node_runtime_core::cleanup_v2_tests::request();
        if corrupt {
            request.original.signature_hex = "00".repeat(64);
        }
        let envelope = CleanupPayloadEnvelopeV1 {
            version: 1,
            gameplay_submission_origin: None,
            auth: None,
            body: ConsensusActionPayloadBody::WorldCleanupV2 { request },
        };
        let bytes = oasis7_wasm_abi::encode_canonical_cbor(&envelope).unwrap();
        pool.reserve(bytes.capacity(), MemoryClass::Ordinary)
            .unwrap()
            .retain(bytes)
    }
    fn allowance() -> CanonicalCborWorkV1 {
        CanonicalCborWorkV1 {
            visits_remaining: 1_000_000,
            bytes_remaining: 16 << 20,
            max_depth: 64,
            max_map_keys: 256,
            max_key_bytes: 4096,
        }
    }
    #[test]
    fn stream_callbacks_keep_extra_charges_and_do_not_rebill_mirrored_work() {
        use oasis7_wasm_abi::CapabilityCanonicalWorkV1;
        let pool = MemoryBudget::new(4096, 0).unwrap();
        let mut remaining = allowance();
        remaining.visits_remaining = 3;
        remaining.bytes_remaining = 12;
        let mut never = || false;
        let source = Work {
            memory: &pool,
            counters: RefCell::new(&mut remaining),
            cancelled: RefCell::new(&mut never),
        };
        {
            let mut loan = source.loan_canonical_work();
            drop(source.reserve(16).unwrap());
            source.charge_work(1, 5).unwrap();
            loan.visits_remaining -= 1;
            loan.bytes_remaining -= 5;
            source.charge_work(0, 6).unwrap();
            assert!(matches!(
                source.charge_work(0, 2),
                Err(WorkError::ResourceLimited(_))
            ));
        }
        assert_eq!(pool.used(), 0);
        let next = source.loan_canonical_work();
        assert_eq!((next.visits_remaining, next.bytes_remaining), (2, 1));
    }

    #[test]
    fn busy_profile_releases_decoded_owner_and_allows_original_retry() {
        let calls = Arc::new(AtomicUsize::new(0));
        let runtime =
            NodeRuntime::new(NodeConfig::new("node", "world", NodeRole::Observer).unwrap())
                .with_execution_hook(Hook(calls.clone(), true));
        let pool = &runtime.memory_budget;
        let baseline = pool.used();
        let raw = original(pool, false);
        let mut work = allowance();
        let hook = runtime.execution_hook.as_ref().unwrap().clone();
        let (ready, locked) = std::sync::mpsc::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let driver = std::thread::spawn(move || {
            let _guard = hook.lock().unwrap();
            ready.send(()).unwrap();
            // Bound the test even if qualification regresses to a blocking lock.
            let _ = wait.recv_timeout(std::time::Duration::from_secs(10));
        });
        locked.recv().unwrap();
        let result = runtime.qualify_paid_cleanup_v2(&raw, "genesis", &mut work, &mut || false);
        let _ = release.send(());
        driver.join().unwrap();
        assert!(matches!(result, Err(Refusal::Busy)));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(pool.used(), baseline + raw.reserved_bytes());
        let remaining = work.bytes_remaining;
        assert!(remaining < allowance().bytes_remaining);
        runtime
            .qualify_paid_cleanup_v2(&raw, "genesis", &mut work, &mut || false)
            .unwrap();
        assert!(work.bytes_remaining < remaining);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(runtime.pending_consensus_actions.lock().unwrap().is_empty());
        drop(raw);
        assert_eq!(pool.used(), baseline);
    }

    #[test]
    fn cleanup_retention_requires_identity_owner_and_profile_before_copy() {
        let calls = Arc::new(AtomicUsize::new(0));
        let runtime =
            NodeRuntime::new(NodeConfig::new("node", "world", NodeRole::Observer).unwrap())
                .with_execution_hook(Hook(calls.clone(), false));
        let pool = runtime.memory_budget.clone();
        let baseline = pool.used();
        let raw = original(&pool, false);
        let held = pool.used();
        for id in [0, crate::REPLICATED_EXECUTION_INPUT_ACTION_ID] {
            assert!(matches!(
                runtime.prepare_paid_cleanup_original_v1(
                    id,
                    &raw,
                    "genesis",
                    &mut allowance(),
                    &mut || false
                ),
                Err(Refusal::Work(WorkError::Invalid(_)))
            ));
        }
        let invalid = original(&pool, true);
        assert!(matches!(
            runtime.prepare_paid_cleanup_original_v1(
                7,
                &invalid,
                "genesis",
                &mut allowance(),
                &mut || false
            ),
            Err(Refusal::Owner(_))
        ));
        drop(invalid);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(matches!(
            runtime.prepare_paid_cleanup_original_v1(
                7,
                &raw,
                "genesis",
                &mut allowance(),
                &mut || false
            ),
            Err(Refusal::Profile)
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(pool.used(), held);
        drop(raw);
        assert_eq!(pool.used(), baseline);
    }

    #[test]
    fn cleanup_original_retries_after_copy_work_exhaustion_and_pending_cancellation() {
        use super::super::PaidPendingOwnerV1;
        let calls = Arc::new(AtomicUsize::new(0));
        let runtime =
            NodeRuntime::new(NodeConfig::new("node", "world", NodeRole::Observer).unwrap())
                .with_execution_hook(Hook(calls.clone(), true));
        let pool = runtime.memory_budget.clone();
        let baseline = pool.used();
        let raw = original(&pool, false);
        let held = pool.used();
        let mut measured = allowance();
        runtime
            .qualify_paid_cleanup_v2(&raw, "genesis", &mut measured, &mut || false)
            .unwrap();
        let mut short = allowance();
        short.visits_remaining -= measured.visits_remaining;
        assert!(matches!(
            runtime.prepare_paid_cleanup_original_v1(7, &raw, "genesis", &mut short, &mut || false),
            Err(Refusal::Work(WorkError::ResourceLimited(_)))
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(pool.used(), held);

        let entry = runtime
            .prepare_paid_cleanup_original_v1(7, &raw, "genesis", &mut allowance(), &mut || false)
            .unwrap();
        assert_eq!(entry.payload_cbor.as_slice(), raw.as_slice());
        assert_eq!(entry.submitter_player_id, "node");
        entry.validate().unwrap();
        let pointer = entry.payload_cbor.as_ptr();
        let fee = entry.reserved_bytes();
        assert_eq!(pool.used(), held + fee);
        drop(raw);
        assert_eq!(pool.used(), baseline + fee);
        let mut pending = PaidPendingOwnerV1::new(&pool, 1, entry.payload_cbor.len()).unwrap();
        let charged = pool.used();
        let mut candidate = Some(entry);
        assert!(matches!(
            pending.admit_bft(&mut candidate, &mut allowance(), &mut || true),
            Err(WorkError::Cancelled)
        ));
        assert_eq!(pending.len(), 0);
        assert_eq!(candidate.as_ref().unwrap().payload_cbor.as_ptr(), pointer);
        assert_eq!(pool.used(), charged);
        assert!(
            pending
                .admit_bft(&mut candidate, &mut allowance(), &mut || false)
                .unwrap()
        );
        assert!(candidate.is_none());
        let moved = pending.pop().unwrap();
        assert_eq!(moved.payload_cbor.as_ptr(), pointer);
        assert_eq!(pending.payload_bytes(), 0);
        drop(pending);
        assert_eq!(pool.used(), baseline + fee);
        drop(moved);
        assert_eq!(pool.used(), baseline);
        assert!(runtime.pending_consensus_actions.lock().unwrap().is_empty());
    }

    #[test]
    fn cleanup_requires_owner_then_profile_and_never_enqueues() {
        let runtime =
            NodeRuntime::new(NodeConfig::new("node", "world", NodeRole::Observer).unwrap());
        let pool = runtime.memory_budget.clone();
        let baseline = pool.used();
        let raw = original(&pool, false);
        let retained = pool.used();
        assert!(matches!(
            runtime.qualify_paid_cleanup_v2(&raw, "genesis", &mut allowance(), &mut || false),
            Err(Refusal::MissingHook)
        ));
        assert_eq!(pool.used(), retained);
        let calls = Arc::new(AtomicUsize::new(0));
        let runtime = runtime.with_execution_hook(Hook(calls.clone(), false));
        let foreign = original(&MemoryBudget::new(16 << 20, 0).unwrap(), false);
        assert!(matches!(
            runtime.qualify_paid_cleanup_v2(&foreign, "genesis", &mut allowance(), &mut || false),
            Err(Refusal::Decode(DecodeError::Memory))
        ));
        let bad = original(&pool, true);
        assert!(matches!(
            runtime.qualify_paid_cleanup_v2(&bad, "genesis", &mut allowance(), &mut || false),
            Err(Refusal::Owner(ServiceAuthorityWorkErrorV1::Protocol(_)))
        ));
        drop(bad);
        assert_eq!(pool.used(), retained);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(matches!(
            runtime.qualify_paid_cleanup_v2(&raw, "genesis", &mut allowance(), &mut || false),
            Err(Refusal::Profile)
        ));
        assert_eq!(pool.used(), retained);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let runtime = runtime.with_execution_hook(Hook(calls.clone(), true));
        assert!(matches!(
            runtime.qualify_paid_cleanup_v2(&raw, "genesis", &mut allowance(), &mut || calls
                .load(Ordering::SeqCst)
                > 1),
            Err(Refusal::Work(WorkError::Cancelled))
        ));
        assert_eq!(pool.used(), retained);
        let mut work = allowance();
        runtime
            .qualify_paid_cleanup_v2(&raw, "genesis", &mut work, &mut || false)
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        assert_eq!(pool.used(), retained);
        let mut short = allowance();
        short.visits_remaining -= work.visits_remaining + 1;
        assert!(matches!(
            runtime.qualify_paid_cleanup_v2(&raw, "genesis", &mut short, &mut || false),
            Err(Refusal::Work(WorkError::ResourceLimited(_)))
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        assert!(runtime.pending_consensus_actions.lock().unwrap().is_empty());
        drop(raw);
        assert_eq!(pool.used(), baseline);
    }

    #[test]
    fn local_cleanup_pending_rejects_foreign_pool_before_hook_and_rechecks_duplicate() {
        use super::super::paid_pending_owner::{LocalOriginal, LocalRefusal, PaidPendingOwnerV1};
        let calls = Arc::new(AtomicUsize::new(0));
        let runtime =
            NodeRuntime::new(NodeConfig::new("node", "world", NodeRole::Observer).unwrap())
                .with_execution_hook(Hook(calls.clone(), true));
        let pool = runtime.memory_budget.clone();
        let input = original(&pool, false);
        let mut work = allowance();
        let foreign = MemoryBudget::new(16 << 20, 0).unwrap();
        let mut wrong = PaidPendingOwnerV1::new(&foreign, 1, 16 << 20).unwrap();
        assert!(matches!(
            wrong.admit_local_original(
                &runtime,
                LocalOriginal::Cleanup {
                    local_genesis: "genesis"
                },
                7,
                &input,
                &mut work,
                &mut || false
            ),
            Err(LocalRefusal::Pending(WorkError::Invalid(_)))
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        let mut pending = PaidPendingOwnerV1::new(&pool, 1, 16 << 20).unwrap();
        let baseline = pool.used();
        for inserted in [true, false] {
            assert_eq!(
                pending
                    .admit_local_original(
                        &runtime,
                        LocalOriginal::Cleanup {
                            local_genesis: "genesis"
                        },
                        7,
                        &input,
                        &mut work,
                        &mut || false
                    )
                    .unwrap(),
                inserted
            );
        }
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(
            pending.pop().unwrap().payload_cbor.as_slice(),
            input.as_slice()
        );
        assert_eq!(pool.used(), baseline);
    }
}
