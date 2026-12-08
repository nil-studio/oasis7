use super::*;
use crate::governance::{Proposal, ProposalStatus};
use crate::manifest::{Manifest, ManifestPatch, ManifestPatchOp};
use oasis7_proto::memory_budget::MemoryBudget;

fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 100000,
        bytes_remaining: 1 << 20,
        max_depth: 64,
        max_map_keys: 1024,
        max_key_bytes: 1 << 16,
    }
}
fn quota() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 100000,
        read_bytes_remaining: 1 << 20,
        write_bytes_remaining: 1 << 20,
    }
}
fn proposal() -> Proposal {
    Proposal {
        id: 19,
        author: "author".into(),
        base_manifest_hash: "base".into(),
        manifest: Manifest {
            version: 7,
            content: serde_json::Value::Null,
        },
        patch: None,
        queued_at_tick: Some(11),
        not_before_tick: Some(12),
        activate_epoch: Some(3),
        timelock_ticks: 1,
        status: ProposalStatus::Proposed,
    }
}

#[test]
fn proposal_clone_exact_budget_and_source_drop_keep_all_queue_fields() {
    let n = size_of::<Proposal>() + "author".len() + "base".len();
    for available in [0, n - 1, n] {
        let memory = MemoryBudget::new(1024 + available, 0).unwrap();
        let mut q = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 100000, || false).unwrap();
        let mut source = proposal();
        source.author.reserve(4096);
        let result = ctx.clone_tick_proposal_graph(&source, n);
        if available < n {
            assert!(result.is_err());
            assert!(ctx.is_poisoned());
            assert_eq!(memory.used(), 1024);
        } else {
            let owned = result.unwrap();
            assert_eq!(owned.value(), &proposal());
            drop(source);
            drop(ctx);
            assert_eq!(memory.used(), n);
            drop(owned);
            assert_eq!(memory.used(), 0);
        }
    }
}

#[test]
fn proposal_parts_preserve_patch_manifest_and_every_status() {
    let memory = MemoryBudget::new(4 << 20, 0).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 100000, || false).unwrap();
    for status in [
        ProposalStatus::Proposed,
        ProposalStatus::Shadowed {
            manifest_hash: "shadow".into(),
        },
        ProposalStatus::Approved {
            manifest_hash: "approved".into(),
            approver: "voter".into(),
        },
        ProposalStatus::Rejected {
            reason: "原始拒绝".into(),
        },
        ProposalStatus::Applied {
            manifest_hash: "applied".into(),
        },
    ] {
        let mut source = proposal();
        source.status = status;
        source.manifest.content = serde_json::json!({"nested":["original",true,17]});
        source.patch = Some(ManifestPatch {
            base_manifest_hash: "patch-base".into(),
            ops: vec![
                ManifestPatchOp::Set {
                    path: vec!["settings".into(), "unicode".into()],
                    value: serde_json::json!({"value": "原始"}),
                },
                ManifestPatchOp::Remove {
                    path: vec!["old".into()],
                },
            ],
            new_version: Some(8),
        });
        let owned = ctx
            .construct_tick_proposal(ProposalParts::borrow_fields(&source), 1 << 19)
            .unwrap();
        assert_eq!(owned.value(), &source);
        assert!(owned.uses_budget(&memory));
        ctx.visit_tick_proposal_drop_source(owned.value(), 0)
            .unwrap();
        drop(owned);
        assert_eq!(memory.used(), 1024);
    }
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn proposal_transfer_rejects_foreign_and_occupied_slots_then_keeps_real_fee() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let foreign = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 100000, || false).unwrap();
    let source = proposal();
    let mut slot = None;
    let mut wrong = foreign.reserve(0, MemoryClass::Ordinary).unwrap();
    let owned = ctx.clone_tick_proposal_graph(&source, 1 << 19).unwrap();
    assert!(owned.prepare_into_slot(&mut slot, &mut wrong).is_err());
    assert!(slot.is_none());
    assert_eq!(memory.used(), 1024);
    let mut fee = memory.reserve(0, MemoryClass::Ordinary).unwrap();
    slot = Some(proposal());
    let owned = ctx.clone_tick_proposal_graph(&source, 1 << 19).unwrap();
    assert!(owned.prepare_into_slot(&mut slot, &mut fee).is_err());
    assert_eq!(slot.as_ref(), Some(&source));
    assert_eq!(memory.used(), 1024);
    drop(slot.take());
    let owned = ctx.clone_tick_proposal_graph(&source, 1 << 19).unwrap();
    owned.prepare_into_slot(&mut slot, &mut fee).unwrap();
    drop(source);
    drop(ctx);
    assert_eq!(slot.as_ref(), Some(&proposal()));
    assert_eq!(
        memory.used(),
        size_of::<Proposal>() + "author".len() + "base".len()
    );
    drop(slot);
    drop(fee);
    assert_eq!(memory.used(), 0);
}
