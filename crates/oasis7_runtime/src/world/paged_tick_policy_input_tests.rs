use super::*;
use crate::world::World;
use crate::world::module_runtime::prepare_legacy_policy_hook_input;
use crate::world::paged_actions::tests::{quota, work};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{ModuleKind, ModuleLimits, ModuleRole};

fn manifest() -> ModuleManifest {
    ModuleManifest {
        module_id: "policy".into(),
        name: "Policy".into(),
        version: "version-原始".into(),
        kind: ModuleKind::Pure,
        role: ModuleRole::Rule,
        wasm_hash: "hash".into(),
        interface_version: "wasm-1".into(),
        exports: vec!["run".into()],
        subscriptions: vec![],
        required_caps: vec![],
        abi_contract: Default::default(),
        artifact_identity: None,
        limits: ModuleLimits::default(),
    }
}
fn request<'a>(
    manifest: &'a ModuleManifest,
    effect: &'a ModuleEffectIntent,
) -> PolicyHookInput<'a> {
    PolicyHookInput {
        module_id: "source-原始",
        trace_id: "trace-\n",
        policy_module_id: "policy",
        manifest,
        effect,
        resolved_cap_ref: "resolved",
    }
}
fn context(world: &World) -> PolicyInputContext<'_> {
    PolicyInputContext {
        world_manifest: &world.manifest,
        time: world.state.time,
        journal_height: world.journal.events.len() as u64,
    }
}
fn effect(params: serde_json::Value) -> ModuleEffectIntent {
    ModuleEffectIntent {
        kind: "effect-原始".into(),
        params,
        cap_ref: "unresolved".into(),
        cap_slot: Some("slot".into()),
    }
}

#[test]
fn paid_policy_input_matches_real_legacy_trace_and_complete_envelope_bytes() {
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let mut io = quota();
    let mut allowance = work();
    allowance.visits_remaining = 1_000_000;
    let mut ctx = ControlPageContext::new(&memory, &mut io, allowance, 100_000, || false).unwrap();
    let mut world = World::new();
    world.state.time = 29;
    world.manifest.content = serde_json::json!({"escaped":"原始\n\""});
    let manifest = manifest();
    for params in [
        serde_json::Value::Null,
        serde_json::json!({"unicode":"原始\n\"", "nested":[1,true,{"2":2,"10":10}]}),
        serde_json::json!({"large":"q".repeat(8193)}),
    ] {
        let effect = effect(params);
        let expected = prepare_legacy_policy_hook_input(
            &mut world,
            "source-原始",
            "trace-\n",
            "policy",
            &manifest,
            &effect,
            "resolved",
        )
        .unwrap_or_else(|_| panic!("original policy input"));
        let before = memory.used();
        let prepared = prepare_policy_hook_input(
            context(&world),
            request(&manifest, &effect),
            1 << 20,
            &mut ctx,
        )
        .unwrap_or_else(|_| panic!("paid policy input"));
        assert_eq!(prepared.trace.text(), expected.trace.text());
        assert_eq!(prepared.input.as_slice(), expected.input.as_slice());
        assert_eq!(&prepared.input[..3], &[0xd9, 0xd9, 0xf7]);
        let fee = size_of::<String>()
            + prepared.trace.text().len()
            + size_of::<Vec<u8>>()
            + prepared.input.len();
        assert_eq!(memory.used(), before + fee);
        assert!(!ctx.is_poisoned());
        drop(prepared);
        assert_eq!(memory.used(), before);
    }
}

#[test]
fn paid_policy_input_retains_only_returned_owners_after_context_and_sources_drop() {
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let world = World::new();
    let manifest = manifest();
    let mut text = String::with_capacity(64 << 10);
    text.push_str("short");
    let effect = effect(serde_json::Value::String(text));
    let prepared = prepare_policy_hook_input(
        context(&world),
        request(&manifest, &effect),
        1 << 20,
        &mut ctx,
    )
    .unwrap_or_else(|_| panic!("paid capacity source"));
    let expected_fee = size_of::<String>()
        + prepared.trace.text().len()
        + size_of::<Vec<u8>>()
        + prepared.input.len();
    drop(effect);
    drop(manifest);
    drop(world);
    drop(ctx);
    assert_eq!(memory.used(), expected_fee);
    assert!(prepared.trace.text().starts_with("policy-"));
    let decoded: oasis7_wasm_abi::ModuleCallInput =
        serde_cbor::from_slice(&prepared.input).unwrap();
    assert_eq!(decoded.ctx.origin.kind, "module_policy");
    assert!(decoded.event.is_none() && decoded.state.is_none());
    drop(decoded);
    drop(prepared);
    assert_eq!(memory.used(), 0);
}

#[test]
fn paid_policy_input_memory_work_cancel_and_late_output_bound_are_fatal() {
    for mode in 0..4 {
        let cancelled = std::cell::Cell::new(false);
        let cancel = || cancelled.get();
        let context_bytes = 1024 + std::mem::size_of_val(&cancel);
        let memory =
            MemoryBudget::new(if mode == 0 { context_bytes } else { 16 << 20 }, 0).unwrap();
        let mut io = quota();
        let mut allowance = work();
        if mode == 1 {
            allowance.visits_remaining = 0;
        }
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, allowance, 100_000, cancel).unwrap();
        cancelled.set(mode == 2);
        let mut world = World::new();
        let manifest = manifest();
        let effect = effect(if mode == 3 {
            serde_json::Value::String("x".repeat(8193))
        } else {
            serde_json::Value::Null
        });
        let maximum = if mode == 3 { 12 << 10 } else { 1 << 20 };
        if mode == 3 {
            // Calibrate against the actual original producer, not a reported
            // stage flag: the action fits, but its byte-vector representation
            // in the complete self-described envelope expands past maximum.
            let original = prepare_legacy_policy_hook_input(
                &mut world,
                "source-原始",
                "trace-\n",
                "policy",
                &manifest,
                &effect,
                "resolved",
            )
            .unwrap_or_else(|_| panic!("original large policy input"));
            let decoded: oasis7_wasm_abi::ModuleCallInput =
                serde_cbor::from_slice(&original.input).unwrap();
            assert!(decoded.action.as_ref().unwrap().len() < maximum);
            assert!(original.input.len() > maximum);
        }
        let before = memory.used();
        let result = prepare_policy_hook_input(
            context(&world),
            request(&manifest, &effect),
            maximum,
            &mut ctx,
        );
        if mode == 3 {
            assert!(matches!(
                &result,
                Err(ModuleCallFailureForTarget::Fatal(PagedActionError::Page(
                    oasis7_world_state::control_page_cbor::ControlPageError::Value(
                        oasis7_formal_protocol::incremental_value::ValueTreeError::ResourceLimited(
                            "canonical output bound"
                        )
                    )
                )))
            ));
        } else {
            assert!(matches!(result, Err(ModuleCallFailureForTarget::Fatal(_))));
        }
        assert!(ctx.is_poisoned());
        drop(result);
        assert_eq!(memory.used(), before);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn paid_policy_trace_exact_n_and_panic_release_values_before_reservations() {
    let n = size_of::<String>() + "policy-source-policy".len();
    for available in [0, n - 1, n] {
        let memory = MemoryBudget::new(1024 + available, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        let result = ctx.contribute(|ctx| trace("source", "policy", ctx));
        assert_eq!(result.is_ok(), available == n);
        drop(result);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let before = memory.used();
    let world = World::new();
    let manifest = manifest();
    let effect = effect(serde_json::Value::Null);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _prepared = prepare_policy_hook_input(
            context(&world),
            request(&manifest, &effect),
            1 << 20,
            &mut ctx,
        )
        .unwrap_or_else(|_| panic!("paid policy input"));
        panic!("drop actual policy owners");
    }));
    assert!(result.is_err());
    assert_eq!(memory.used(), before);
}
