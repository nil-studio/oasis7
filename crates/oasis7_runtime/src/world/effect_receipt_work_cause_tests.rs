use super::*;
use std::cell::Cell;

fn candidate() -> (World, crate::EffectReceipt) {
    let mut world = world(32);
    let id = world
        .emit_effect(
            "http.request",
            serde_json::json!({"body":"original"}),
            "cap",
            EffectOrigin::System,
        )
        .unwrap();
    world.take_next_effect().unwrap();
    let receipt = crate::EffectReceipt {
        birth_era: None,
        world: None,
        intent_payload_digest: None,
        intent_id: id,
        status: "ok".into(),
        payload: serde_json::Value::String("x".repeat(8192)),
        cost_cents: None,
        signature: None,
    };
    (world, receipt)
}

// The shared concrete visitor charges payload bytes, then all cloned children.
// Exhaust exactly there, so the next JSON/root writer callback is the first
// failure, after a valid receipt has actually acquired its temporary payer.
fn before_root_bytes(receipt: &crate::EffectReceipt) -> u64 {
    let serde_json::Value::String(payload) = &receipt.payload else {
        unreachable!()
    };
    (payload.len() * 2 + receipt.intent_id.len() + receipt.status.len()) as u64
}

#[test]
fn receipt_first_cause_preserves_root_work_failure() {
    let (world, receipt) = candidate();
    let before = world.snapshot();
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let mut io = io();
    let mut limited = work();
    limited.bytes_remaining = before_root_bytes(&receipt);
    let mut ctx = ControlPageContext::new(&memory, &mut io, limited, 1000, || false).unwrap();
    let mut stage = EffectEventStage::new(&world, &mut ctx, 4).unwrap();
    let error = stage.push_receipt(&world, &receipt, &mut ctx).unwrap_err();
    assert!(
        matches!(
            error,
            StageError::Control(ControlPageError::Value(
                oasis7_formal_protocol::incremental_value::ValueTreeError::ResourceLimited(
                    "control consumer bytes"
                )
            ))
        ),
        "root work failure lost its original type: {error:?}"
    );
    drop(error);
    assert!(matches!(
        ctx.charge_work(0, 0),
        Err(ControlPageError::Poisoned)
    ));
    assert_eq!(stage.events().count(), 0);
    assert_eq!(world.snapshot(), before);
    drop(stage);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn receipt_first_cause_preserves_root_cancellation() {
    let (world, receipt) = candidate();
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let polls = Cell::new(0usize);
    let mut io_budget = io();
    let mut limited = work();
    limited.bytes_remaining = before_root_bytes(&receipt);
    {
        let mut ctx = ControlPageContext::new(&memory, &mut io_budget, limited, 1000, || {
            polls.set(polls.get() + 1);
            false
        })
        .unwrap();
        let mut stage = EffectEventStage::new(&world, &mut ctx, 4).unwrap();
        // Locate the real root callback without a test-only production hook.
        let error = stage.push_receipt(&world, &receipt, &mut ctx).unwrap_err();
        assert!(matches!(
            error,
            StageError::Control(_) | StageError::PaidWorld { .. }
        ));
    }
    assert_eq!(memory.used(), 0);
    let stop = polls.get();
    assert!(stop > 1);
    polls.set(0);
    let before = world.snapshot();
    let mut io_budget = io();
    let mut ctx = ControlPageContext::new(&memory, &mut io_budget, work(), 1000, || {
        polls.set(polls.get() + 1);
        polls.get() >= stop
    })
    .unwrap();
    let mut stage = EffectEventStage::new(&world, &mut ctx, 4).unwrap();
    let error = stage.push_receipt(&world, &receipt, &mut ctx).unwrap_err();
    assert!(
        matches!(
            error,
            StageError::Control(ControlPageError::Value(
                oasis7_formal_protocol::incremental_value::ValueTreeError::Cancelled
            ))
        ),
        "root cancellation lost its original type: {error:?}"
    );
    drop(error);
    assert!(matches!(
        ctx.charge_work(0, 0),
        Err(ControlPageError::Poisoned)
    ));
    assert_eq!(stage.events().count(), 0);
    assert_eq!(world.snapshot(), before);
    drop(stage);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}
