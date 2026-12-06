use super::*;
use oasis7_wasm_abi::{
    ModuleCallCaller, ModuleCallInput, ModuleCallOrigin, ModuleContext, ModuleLimits,
};

fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 100_000,
        bytes_remaining: 1 << 24,
        max_depth: 64,
        max_map_keys: 1024,
        max_key_bytes: 1 << 16,
    }
}
fn quota() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 100_000,
        read_bytes_remaining: 1 << 24,
        write_bytes_remaining: 1 << 24,
    }
}
fn caller(index: usize) -> ModuleCallCallerParts<'static> {
    match index {
        0 => ModuleCallCallerParts::LegacyUnspecified,
        1 => ModuleCallCallerParts::System {
            system_id: "system",
        },
        2 => ModuleCallCallerParts::Agent { agent_id: "agent" },
        3 => ModuleCallCallerParts::Module {
            module_id: "module",
        },
        _ => panic!("caller index"),
    }
}
fn parts<'a>(limits: &'a ModuleLimits, index: usize, mask: usize) -> ModuleCallInputParts<'a> {
    ModuleCallInputParts {
        ctx: ModuleContextParts {
            v: "wasm-1",
            module_id: "policy",
            trace_id: "trace",
            time: 9,
            origin: ModuleCallOriginParts {
                kind: "module_policy",
                id: "source-trace",
            },
            caller: caller(index),
            limits,
            stage: Some("module_policy"),
            world_config_hash: Some("world-hash"),
            manifest_hash: Some("manifest-hash"),
            journal_height: &Some(17),
            module_version: Some("v1"),
            module_kind: Some("Pure"),
            module_role: Some("Rule"),
        },
        event: (mask & 1 != 0).then_some(&[1, 2][..]),
        action: (mask & 2 != 0).then_some(&[3, 4, 5][..]),
        state: (mask & 4 != 0).then_some(&[6, 7, 8, 9][..]),
    }
}
fn oracle(limits: &ModuleLimits, index: usize, mask: usize) -> ModuleCallInput {
    ModuleCallInput {
        ctx: ModuleContext {
            v: "wasm-1".into(),
            module_id: "policy".into(),
            trace_id: "trace".into(),
            time: 9,
            origin: ModuleCallOrigin {
                kind: "module_policy".into(),
                id: "source-trace".into(),
            },
            caller: match index {
                0 => ModuleCallCaller::LegacyUnspecified,
                1 => ModuleCallCaller::System {
                    system_id: "system".into(),
                },
                2 => ModuleCallCaller::Agent {
                    agent_id: "agent".into(),
                },
                3 => ModuleCallCaller::Module {
                    module_id: "module".into(),
                },
                _ => panic!("caller index"),
            },
            limits: limits.clone(),
            stage: Some("module_policy".into()),
            world_config_hash: Some("world-hash".into()),
            manifest_hash: Some("manifest-hash".into()),
            journal_height: Some(17),
            module_version: Some("v1".into()),
            module_kind: Some("Pure".into()),
            module_role: Some("Rule".into()),
        },
        event: (mask & 1 != 0).then(|| vec![1, 2]),
        action: (mask & 2 != 0).then(|| vec![3, 4, 5]),
        state: (mask & 4 != 0).then(|| vec![6, 7, 8, 9]),
    }
}
fn allocation(index: usize, mask: usize) -> usize {
    // An independent literal oracle: one inline ABI input, exactly these text
    // bytes, caller identity, and each optional payload. No inline child twice.
    size_of::<ModuleCallInput>()
        + [
            "wasm-1",
            "policy",
            "trace",
            "module_policy",
            "source-trace",
            "module_policy",
            "world-hash",
            "manifest-hash",
            "v1",
            "Pure",
            "Rule",
        ]
        .iter()
        .map(|s| s.len())
        .sum::<usize>()
        + [0, 6, 5, 6][index]
        + if mask & 1 != 0 { 2 } else { 0 }
        + if mask & 2 != 0 { 3 } else { 0 }
        + if mask & 4 != 0 { 4 } else { 0 }
}
#[test]
fn complete_call_input_all_callers_and_optional_bytes_match_original_abi_cbor() {
    let memory = MemoryBudget::new(1 << 24, 0).unwrap();
    let mut io = quota();
    // All 32 original-wire comparisons share one continuous context, including
    // both canonical passes and their map-sort work for every sample.
    let mut matrix_work = work();
    matrix_work.visits_remaining = 1_000_000;
    let mut ctx =
        ControlPageContext::new(&memory, &mut io, matrix_work, 100_000, || false).unwrap();
    let limits = ModuleLimits::default();
    let before = memory.used();
    for index in 0..4 {
        for mask in 0..8 {
            let expected = oracle(&limits, index, mask);
            let owned = ctx
                .construct_tick_module_call_input(
                    parts(&limits, index, mask),
                    allocation(index, mask),
                )
                .unwrap();
            assert_eq!(owned.input(), &expected);
            assert_eq!(memory.used(), before + allocation(index, mask));
            let bytes = ctx
                .encode_tick_module_call_input(&owned, 1 << 20)
                .unwrap_or_else(|error| panic!("caller={index} bytes_mask={mask}: {error:?}"));
            assert_eq!(
                bytes.as_slice(),
                crate::util::to_canonical_cbor(&expected).unwrap()
            );
            drop(bytes);
            drop(owned);
            assert_eq!(memory.used(), before);
        }
    }
}
#[test]
fn call_input_budget_zero_n_minus_one_n_and_owned_lifetime() {
    let n = allocation(3, 7);
    for available in [0, n - 1, n] {
        let memory = MemoryBudget::new(1024 + available, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        let limits = ModuleLimits::default();
        let result = ctx.construct_tick_module_call_input(parts(&limits, 3, 7), n);
        if available < n {
            assert!(result.is_err());
            assert!(ctx.is_poisoned());
            assert_eq!(memory.used(), 1024);
        } else {
            let owned = result.unwrap();
            drop(limits);
            drop(ctx);
            assert_eq!(owned.input(), &oracle(&ModuleLimits::default(), 3, 7));
            assert_eq!(memory.used(), n);
            drop(owned);
            assert_eq!(memory.used(), 0);
        }
    }
}
#[test]
fn call_input_optional_text_none_and_empty_payload_remain_distinct() {
    // This bank compares the original wire through the canonical serializer's
    // paid scratch allocator. Constructor exact-N coverage is separate above.
    let memory = MemoryBudget::new(1 << 24, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let limits = ModuleLimits::default();
    let mut input = parts(&limits, 0, 0);
    input.ctx.stage = None;
    input.ctx.world_config_hash = None;
    input.ctx.manifest_hash = None;
    input.ctx.module_version = None;
    input.ctx.module_kind = None;
    input.ctx.module_role = None;
    input.ctx.journal_height = &None;
    input.action = Some(&[]);
    let owned = ctx
        .construct_tick_module_call_input(input, 1 << 19)
        .unwrap();
    let mut expected = oracle(&limits, 0, 0);
    expected.ctx.stage = None;
    expected.ctx.world_config_hash = None;
    expected.ctx.manifest_hash = None;
    expected.ctx.module_version = None;
    expected.ctx.module_kind = None;
    expected.ctx.module_role = None;
    expected.ctx.journal_height = None;
    expected.action = Some(vec![]);
    let bytes = ctx.encode_tick_module_call_input(&owned, 1 << 19).unwrap();
    assert_eq!(
        bytes.as_slice(),
        crate::util::to_canonical_cbor(&expected).unwrap()
    );
}
#[test]
fn call_input_work_cancel_maximum_and_unwind_keep_original_pool_accounted() {
    for mode in 0..3 {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let mut work = work();
        if mode == 0 {
            work.visits_remaining = 0;
        }
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work, 100_000, move || mode == 1).unwrap();
        let before = memory.used();
        assert!(
            ctx.construct_tick_module_call_input(
                parts(&ModuleLimits::default(), 3, 7),
                if mode == 2 {
                    allocation(3, 7) - 1
                } else {
                    1 << 19
                }
            )
            .is_err()
        );
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), before);
    }
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let before = memory.used();
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _owned = ctx
                .construct_tick_module_call_input(parts(&ModuleLimits::default(), 3, 7), 1 << 19)
                .unwrap();
            panic!("drop actual paid ABI input");
        }))
        .is_err()
    );
    assert_eq!(memory.used(), before);
}

#[test]
fn module_input_encoding_maximum_includes_original_self_describe_tag() {
    let expected = crate::util::to_canonical_cbor(&oracle(&ModuleLimits::default(), 3, 7)).unwrap();
    assert_eq!(&expected[..3], &[0xd9, 0xd9, 0xf7]);
    for maximum in [0, expected.len() - 1, expected.len()] {
        let memory = MemoryBudget::new(1 << 24, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        let input = ctx
            .construct_tick_module_call_input(
                parts(&ModuleLimits::default(), 3, 7),
                allocation(3, 7),
            )
            .unwrap();
        let before = memory.used();
        let result = ctx.encode_tick_module_call_input(&input, maximum);
        if maximum < expected.len() {
            assert!(result.is_err());
            assert!(ctx.is_poisoned());
            assert_eq!(memory.used(), before);
        } else {
            let bytes = result.unwrap();
            assert_eq!(bytes.as_slice(), expected.as_slice());
            assert_eq!(
                memory.used(),
                before + size_of::<Vec<u8>>() + expected.len()
            );
            drop(bytes);
            assert_eq!(memory.used(), before);
        }
    }
}
