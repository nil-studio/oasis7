#![cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]
use super::*;
use crate::world::{
    World,
    cognition_expiry::continuation_writes::tests::{keys, read_work, record_limits, write_work},
    paged_actions::tests::{limits, pages, quota, work},
};
use oasis7_formal_protocol::{
    controlled_authority::formal::bounded_context::FormalBoundedWorkV1,
    incremental_execution::{ExecutionFactKindV1, ExecutionFactRefV1, RootSetV1},
    incremental_state::StateNamespaceV1,
    incremental_value::ValueReadContext,
};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_incremental::{
    incremental_cognition_proof_binding::test_support::signed_whole_proof_ledger_for_state,
    incremental_field_member::MemberRecordWriteContext,
};
use serde_json::json;
use std::cell::Cell;

#[derive(Clone, Copy)]
enum Case {
    ExactPair,
    WrongDigest,
    InvalidUnmatchedMarker,
    InvalidReceiptBeforeMarker,
}

impl World {
    pub(crate) fn assert_paid_committed_receipt_exact_pair_for_test(
        &self,
        actual: &WorldCommitRecordV1,
    ) {
        self.assert_paid_committed_receipt_case(actual, Case::ExactPair);
    }

    pub(crate) fn assert_paid_committed_receipt_wrong_digest_for_test(
        &self,
        actual: &WorldCommitRecordV1,
    ) {
        self.assert_paid_committed_receipt_case(actual, Case::WrongDigest);
    }

    pub(crate) fn assert_paid_committed_receipt_unmatched_marker_for_test(
        &self,
        actual: &WorldCommitRecordV1,
    ) {
        self.assert_paid_committed_receipt_case(actual, Case::InvalidUnmatchedMarker);
    }

    pub(crate) fn assert_paid_committed_receipt_invalid_receipt_before_marker_for_test(
        &self,
        actual: &WorldCommitRecordV1,
    ) {
        self.assert_paid_committed_receipt_case(actual, Case::InvalidReceiptBeforeMarker);
    }

    fn assert_paid_committed_receipt_case(&self, actual: &WorldCommitRecordV1, case: Case) {
        let mut world = self.clone();
        let wrong = json!({"receipt_id": actual.receipt_id, "receipt_digest": "unrelated-digest"});
        let unreferenced =
            json!({"receipt_id": "unreferenced-receipt", "receipt_digest": actual.receipt_digest});
        let registry = world.cognition["receipt_registry"].as_array_mut().unwrap();
        if matches!(case, Case::WrongDigest) {
            registry.clear();
        }
        registry.insert(0, wrong);
        registry.push(unreferenced);
        if matches!(case, Case::InvalidReceiptBeforeMarker) {
            registry.push(json!({"receipt_id": 3, "receipt_digest": "untyped-id"}));
        }
        if matches!(
            case,
            Case::InvalidUnmatchedMarker | Case::InvalidReceiptBeforeMarker
        ) {
            let mut bad = actual.clone();
            bad.schema_version = "malformed-marker".into();
            bad.receipt_id = "unregistered-marker".into();
            world.cognition["commit_records"]
                .as_array_mut()
                .unwrap()
                .push(json!(bad));
        }
        run_signed_case(&world, &actual.receipt_id, case);
    }
}

fn run_signed_case(world: &World, receipt_id: &str, case: Case) {
    let expected = world.cognition_committed_evidence();
    let memory = MemoryBudget::new(24 << 20, 0).unwrap();
    let pages = pages(&memory);
    let mut sink = pages.clone();
    let root = RootSetV1::empty("native-committed-receipts-fixture".into(), [82; 32]).unwrap();
    let mut value_io = quota();
    let mut semantic = keys();
    let mut physical = WorldFieldReadContextV1 {
        root: root.state_root(StateNamespaceV1::Artifacts),
        state: &pages,
        values: ValueReadContext {
            source: &pages,
            memory: &memory,
            class: MemoryClass::Ordinary,
            io: &mut value_io,
        },
        key_work: &mut semantic,
        semantic_bytes: 4096,
        record_bytes: 128 << 10,
        take_state_error: || None,
        cancelled: || false,
    };
    let (parent, signed) = signed_whole_proof_ledger_for_state(
        root.state.clone(),
        &world.cognition,
        &mut MemberRecordWriteContext {
            sink: &mut sink,
            memory: &memory,
            io: &mut quota(),
            key_work: &mut keys(),
            limits: record_limits(),
            cancelled: || false,
        },
        &mut write_work(),
        &mut physical,
        &mut read_work(),
    );
    let live = parent.fence().unwrap();
    let begin = || {
        ExecutionTransaction::begin(
            parent.clone(),
            [83 + case as u8; 32],
            &pages,
            &memory,
            limits(),
        )
        .unwrap()
    };
    let baseline = memory.used();
    let mut tx = begin();
    let guard = tx.guard();
    let meter = FormalBoundedWorkV1::new(1 << 24, 1 << 28).unwrap();
    let mut stop = || false;
    let mut common = FormalBoundedContextV1::new(&memory, &meter, &mut stop);
    let mut control_io = quota();
    let cancelled = Cell::new(false);
    let mut ctx = ControlPageContext::new(&memory, &mut control_io, work(), 1 << 20, || {
        cancelled.get()
    })
    .unwrap();
    let result = read_paid_committed_receipts(
        CognitionProofLedgerArraysRequestV1 {
            accepted: &signed,
            guard: &guard,
            live: &live,
            maximum_rows: 32,
        },
        CommittedReceiptLimits {
            raw_row_heap_bytes: 256 << 10,
            owned_bytes: 4 << 20,
        },
        &mut tx,
        &mut common,
        &mut physical,
        &mut read_work(),
        &mut ctx,
    );
    match case {
        Case::ExactPair | Case::WrongDigest => {
            let (_, native_ids) = expected.unwrap();
            let evidence = result.unwrap();
            for id in [receipt_id, "unreferenced-receipt", "unknown-id"] {
                assert_eq!(
                    PaidCommittedReceipts::contains(
                        &evidence,
                        id,
                        &mut tx,
                        &live,
                        &mut common,
                        &mut ctx
                    )
                    .unwrap(),
                    native_ids.contains(id),
                );
            }
            if matches!(case, Case::ExactPair) {
                let mut twin = begin();
                let mut twin_io = quota();
                let mut twin_ctx =
                    ControlPageContext::new(&memory, &mut twin_io, work(), 32, || false).unwrap();
                assert!(matches!(
                    PaidCommittedReceipts::contains(
                        &evidence,
                        receipt_id,
                        &mut twin,
                        &live,
                        &mut common,
                        &mut twin_ctx
                    ),
                    Err(CommittedReceiptError::Native(PagedActionError::Execution(
                        ExecutionError::StaleGuard
                    )))
                ));
                assert!(twin_ctx.is_poisoned());
                tx.append_fact(ExecutionFactRefV1 {
                    kind: ExecutionFactKindV1::Event,
                    id: [88; 32],
                })
                .unwrap();
                assert!(matches!(
                    PaidCommittedReceipts::contains(
                        &evidence,
                        receipt_id,
                        &mut tx,
                        &live,
                        &mut common,
                        &mut ctx
                    ),
                    Err(CommittedReceiptError::Native(PagedActionError::Execution(
                        ExecutionError::StaleGuard
                    )))
                ));
            } else {
                cancelled.set(true);
                assert!(matches!(
                    PaidCommittedReceipts::contains(
                        &evidence,
                        receipt_id,
                        &mut tx,
                        &live,
                        &mut common,
                        &mut ctx
                    ),
                    Err(CommittedReceiptError::Native(PagedActionError::Page(
                        ControlPageError::Value(ValueTreeError::Cancelled)
                    )))
                ));
            }
        }
        Case::InvalidUnmatchedMarker => {
            let Err(crate::WorldError::DistributedValidationFailed { reason }) = expected else {
                panic!("native evidence must reject the malformed unmatched committed marker");
            };
            assert!(matches!(result, Err(CommittedReceiptError::Marker(code)) if code == reason));
        }
        Case::InvalidReceiptBeforeMarker => {
            let Err(crate::WorldError::DistributedValidationFailed { reason }) = expected else {
                panic!(
                    "native evidence must reject the later malformed receipt before validating the marker"
                );
            };
            let Err(CommittedReceiptError::Native(PagedActionError::Effects(paid))) = result else {
                panic!("paid evidence must reach the native typed receipt failure first");
            };
            assert!(matches!(
                paid.world_error(),
                Some(crate::WorldError::DistributedValidationFailed { reason: actual }) if actual == &reason
            ));
        }
    }
    assert!(ctx.is_poisoned());
    assert!(matches!(
        tx.validate_guard(&tx.guard(), &live),
        Err(ExecutionError::Aborted)
    ));
    drop(ctx);
    drop(guard);
    drop(tx);
    assert_eq!(memory.used(), baseline);
    assert!(!meter.is_child_active());
}
