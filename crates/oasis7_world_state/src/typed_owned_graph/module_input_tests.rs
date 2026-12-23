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
        let result = {
            let limits = ModuleLimits::default();
            ctx.construct_tick_module_call_input(parts(&limits, 3, 7), n)
        };
        if available < n {
            assert_module_input_err(&result, "result");
            assert!(ctx.is_poisoned());
            assert_eq!(memory.used(), 1024);
        } else {
            let owned = result.unwrap();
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
        assert_module_input_err(
            &ctx.construct_tick_module_call_input(
                parts(&ModuleLimits::default(), 3, 7),
                if mode == 2 {
                    allocation(3, 7) - 1
                } else {
                    1 << 19
                },
            ),
            "ctx.construct_tick_module_call_input( parts(&ModuleLimits::default(),...",
        );
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), before);
    }
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let before = memory.used();
    assert_module_input_err(
        &std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _owned = ctx
                .construct_tick_module_call_input(parts(&ModuleLimits::default(), 3, 7), 1 << 19)
                .unwrap();
            panic!("drop actual paid ABI input");
        })),
        "std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| { let _owned...",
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
            assert_module_input_err(&result, "result");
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

#[test]
fn self_described_writer_unsized_data_matches_original_and_retains_output_after_source_drop() {
    // UTF-8 text length two, plus the original canonical CBOR self-describe tag.
    // This literal is independent of the shared writer and of a policy schema.
    let expected = [0xd9, 0xd9, 0xf7, 0x62, 0xc3, 0xa9];
    assert_eq!(crate::util::to_canonical_cbor(&"é").unwrap(), expected);
    for maximum in [0, expected.len() - 1, expected.len()] {
        let memory = MemoryBudget::new(1 << 24, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        // The fixture's source is admitted independently, before construction.
        // The encoding API itself confers no source-funding qualification.
        let source_fee = memory
            .reserve(size_of::<String>() + 2, MemoryClass::Ordinary)
            .unwrap();
        let source = source_fee.retain(String::from("é"));
        let before = memory.used();
        let result = ctx.self_described_canonical_bytes(source.as_str(), maximum);
        if maximum < expected.len() {
            assert_module_input_err(&result, "result");
            assert!(ctx.is_poisoned());
            assert_eq!(memory.used(), before);
            drop(source);
            drop(ctx);
            assert_eq!(memory.used(), 0);
        } else {
            let bytes = result.unwrap();
            assert_eq!(bytes.as_slice(), expected);
            // The existing raw API remains tag-free through the same kernel.
            let raw = ctx.canonical_bytes(source.as_str(), 3).unwrap();
            assert_eq!(raw.as_slice(), [0x62, 0xc3, 0xa9]);
            drop(raw);
            drop(source);
            drop(ctx);
            assert_eq!(memory.used(), size_of::<Vec<u8>>() + expected.len());
            assert_eq!(bytes.as_slice(), expected);
            drop(bytes);
            assert_eq!(memory.used(), 0);
        }
    }
}

fn context_allocation(index: usize) -> usize {
    allocation(index, 0) - size_of::<ModuleCallInput>() + size_of::<ModuleContext>()
}
#[test]
fn context_first_build_is_real_before_payload_and_moves_into_identical_input() {
    let memory = MemoryBudget::new(1 << 24, 0).unwrap();
    let mut io = quota();
    let mut budget = work();
    budget.visits_remaining = 1_000_000;
    let mut ctx = ControlPageContext::new(&memory, &mut io, budget, 100_000, || false).unwrap();
    let limits = ModuleLimits::default();
    let before = memory.used();
    for index in 0..4 {
        for mask in [0, 7] {
            let input_parts = parts(&limits, index, mask);
            let context = ctx
                .construct_tick_module_context(input_parts.ctx, context_allocation(index))
                .unwrap();
            assert_eq!(memory.used(), before + context_allocation(index));
            assert_eq!(context.context(), &oracle(&limits, index, mask).ctx);
            let original_trace = context.context().trace_id.as_ptr();
            let input = ctx
                .complete_tick_module_call_input(
                    context,
                    input_parts.event,
                    input_parts.action,
                    input_parts.state,
                    allocation(index, mask),
                )
                .unwrap();
            assert_eq!(memory.used(), before + allocation(index, mask));
            assert_eq!(input.input().ctx.trace_id.as_ptr(), original_trace);
            let expected = oracle(&limits, index, mask);
            assert_eq!(input.input(), &expected);
            let bytes = ctx.encode_tick_module_call_input(&input, 1 << 19).unwrap();
            assert_eq!(
                bytes.as_slice(),
                crate::util::to_canonical_cbor(&expected).unwrap()
            );
            drop(bytes);
            drop(input);
            assert_eq!(memory.used(), before);
        }
    }
}
#[test]
fn context_completion_extra_budget_zero_n_minus_one_n_and_owner_drop() {
    let context_n = context_allocation(3);
    let full_n = allocation(3, 7);
    let extra = full_n - context_n;
    for available in [0, extra - 1, extra] {
        let memory = MemoryBudget::new(1024 + context_n + available, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        let limits = ModuleLimits::default();
        let input_parts = parts(&limits, 3, 7);
        let context = ctx
            .construct_tick_module_context(input_parts.ctx, context_n)
            .unwrap();
        assert_eq!(memory.used(), 1024 + context_n);
        let result = ctx.complete_tick_module_call_input(
            context,
            input_parts.event,
            input_parts.action,
            input_parts.state,
            full_n,
        );
        if available < extra {
            assert_module_input_err(&result, "result");
            assert!(ctx.is_poisoned());
            assert_eq!(memory.used(), 1024);
        } else {
            let input = result.unwrap();
            drop(ctx);
            assert_eq!(memory.used(), full_n);
            assert_eq!(input.input(), &oracle(&limits, 3, 7));
            drop(input);
            assert_eq!(memory.used(), 0);
        }
    }
}
#[test]
fn context_completion_rejects_foreign_pool_before_payload_copy() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let foreign = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut other_io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let mut other =
        ControlPageContext::new(&foreign, &mut other_io, work(), 100_000, || false).unwrap();
    let context = ctx
        .construct_tick_module_context(
            parts(&ModuleLimits::default(), 3, 0).ctx,
            context_allocation(3),
        )
        .unwrap();
    assert_module_input_err(
        &other.complete_tick_module_call_input(
            context,
            Some(&[1]),
            Some(&[2]),
            Some(&[3]),
            1 << 19,
        ),
        "other .complete_tick_module_call_input(context, Some(&[1]), Some(&[2]...",
    );
    assert!(other.is_poisoned());
    assert!(!ctx.is_poisoned());
    assert_eq!(memory.used(), 1024);
    assert_eq!(foreign.used(), 1024);
}
#[test]
fn context_completion_final_maximum_cancellation_and_panic_release_graph() {
    for cancelled in [false, true] {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let flag = std::rc::Rc::new(std::cell::Cell::new(false));
        let callback_flag = flag.clone();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, move || {
            callback_flag.get()
        })
        .unwrap();
        // This callback captures an Rc; the control context retains that
        // capture in addition to its fixed baseline reservation.
        let baseline = 1024 + size_of::<std::rc::Rc<std::cell::Cell<bool>>>();
        assert_eq!(memory.used(), baseline);
        let context = ctx
            .construct_tick_module_context(
                parts(&ModuleLimits::default(), 3, 0).ctx,
                context_allocation(3),
            )
            .unwrap();
        flag.set(cancelled);
        assert_module_input_err(
            &ctx.complete_tick_module_call_input(
                context,
                Some(&[1, 2]),
                Some(&[3, 4, 5]),
                Some(&[6, 7, 8, 9]),
                if cancelled {
                    allocation(3, 7)
                } else {
                    allocation(3, 7) - 1
                },
            ),
            "ctx.complete_tick_module_call_input( context, Some(&[1, 2]), Some(&[3...",
        );
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), baseline);
    }
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    assert_module_input_err(
        &std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let context = ctx
                .construct_tick_module_context(
                    parts(&ModuleLimits::default(), 3, 0).ctx,
                    context_allocation(3),
                )
                .unwrap();
            let _input = ctx
                .complete_tick_module_call_input(
                    context,
                    Some(&[1, 2]),
                    Some(&[3, 4, 5]),
                    Some(&[6, 7, 8, 9]),
                    allocation(3, 7),
                )
                .unwrap();
            assert_eq!(memory.used(), 1024 + allocation(3, 7));
            panic!("drop moved context input");
        })),
        "std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| { let contex...",
    );
    assert_eq!(memory.used(), 1024);
}

fn assert_module_input_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
