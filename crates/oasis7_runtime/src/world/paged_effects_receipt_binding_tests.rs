use super::*;
use crate::world::paged_actions::tests::{quota as io_quota, work as allowance};
use oasis7_formal_protocol::{
    controlled_authority::formal::FormalWorldIdentityV1, incremental_value::ValueTreeError,
};
use oasis7_proto::memory_budget::MemoryBudget;
fn input() -> (World, crate::EffectIntent, crate::EffectReceipt) {
    (
        World::new(),
        crate::EffectIntent {
            intent_id: "original".into(),
            birth_era: Some(1),
            kind: "test".into(),
            params: serde_json::Value::Null,
            cap_ref: "cap".into(),
            origin: crate::EffectOrigin::System,
        },
        crate::EffectReceipt {
            intent_id: "original".into(),
            birth_era: Some(1),
            world: Some(FormalWorldIdentityV1 {
                world_id: "long-world".repeat(1024),
                chain_id: "chain".into(),
                genesis_digest: "genesis".into(),
            }),
            intent_payload_digest: Some("digest".into()),
            status: "ok".into(),
            payload: serde_json::Value::Null,
            cost_cents: None,
            signature: None,
        },
    )
}
#[test]
fn receipt_binding_scope_comparison_is_admitted_before_structural_rejection() {
    let (world, intent, receipt) = input();
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut quota = io_quota();
    let mut work = allowance();
    // Enough for the old constant denial/error path, insufficient for the
    // actual long scope operands. Without the pre-Eq admission this returns
    // PaidWorld instead of the resource cause asserted below.
    work.bytes_remaining = 64;
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work, 100, || false).unwrap();
    let error = validate_binding(&world, &intent, &receipt, &mut ctx).unwrap_err();
    assert!(
        matches!(
            &error,
            PagedActionError::Page(ControlPageError::Value(ValueTreeError::ResourceLimited(
                "control consumer bytes"
            )))
        ),
        "{error:?}"
    );
    assert!(ctx.is_poisoned());
    drop(error);
    drop(ctx);
    assert_eq!(memory.used(), 0);
    let mut quota = io_quota();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, allowance(), 100, || false).unwrap();
    let error = validate_binding(&world, &intent, &receipt, &mut ctx).unwrap_err();
    assert!(
        matches!(&error,PagedActionError::Effects(PagedEffectFailure(StageError::PaidWorld{
        error:WorldError::ResourceBalanceInvalid{reason},..
    })) if reason=="effect receipt world/birth/payload binding")
    );
    let expected = match &error {
        PagedActionError::Effects(PagedEffectFailure(StageError::PaidWorld {
            error: WorldError::ResourceBalanceInvalid { reason },
            _fee,
        })) => {
            assert!(_fee.bytes() >= std::mem::size_of::<WorldError>() + reason.len());
            _fee.bytes()
        }
        _ => unreachable!(),
    };
    drop(ctx);
    assert_eq!(memory.used(), expected);
    drop(error);
    assert_eq!(memory.used(), 0);
}
#[test]
fn receipt_binding_legacy_none_keeps_its_original_zero_byte_path() {
    let (world, mut intent, mut receipt) = input();
    intent.birth_era = None;
    receipt.birth_era = None;
    receipt.world = None;
    receipt.intent_payload_digest = None;
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut quota = io_quota();
    let mut work = allowance();
    work.bytes_remaining = 0;
    work.visits_remaining = 0;
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work, 100, || false).unwrap();
    validate_binding(&world, &intent, &receipt, &mut ctx).unwrap();
    assert!(!ctx.is_poisoned());
    drop(ctx);
    assert_eq!(memory.used(), 0);
}
