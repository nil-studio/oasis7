//! One-shot host protocol tests use the actual paid reader and command context.
use super::tests::{bootstrap, limits, pages, parent, quota, work};
use super::*;
use crate::world::capability_authorization_command_stage::{
    IndexedCommandControl, PaidRawModuleOutcome, run_ordinary_raw_call, run_raw_call,
};
use crate::world::effect_event_stage::StageError;
use oasis7_wasm_abi::{
    ModuleCallErrorCode, ModuleCallFailure, ModuleCallRequest, ModuleLimits, ModuleOutput,
};
use oasis7_wasm_executor::bounded_worker::WorkerExecutionErrorV1;
use std::panic::{AssertUnwindSafe, catch_unwind};

fn request() -> ModuleCallRequest {
    ModuleCallRequest {
        module_id: "raw-command".into(),
        wasm_hash: "0".repeat(64),
        trace_id: "raw-call".into(),
        entrypoint: "reduce".into(),
        input: vec![],
        limits: ModuleLimits::unbounded(),
        wasm_bytes: Arc::from([]),
    }
}
fn wire() -> Vec<u8> {
    serde_cbor::to_vec(&ModuleOutput {
        new_state: Some(vec![7; 8192]),
        effects: vec![],
        emits: vec![],
        tick_lifecycle: None,
        output_bytes: 0,
    })
    .unwrap()
}
fn vm_failure() -> WorkerExecutionErrorV1 {
    WorkerExecutionErrorV1::Vm(ModuleCallFailure {
        module_id: "raw-command".into(),
        trace_id: "raw-call".into(),
        code: ModuleCallErrorCode::Trap,
        detail: "actual test VM failure".into(),
    })
}
#[test]
fn raw_command_sink_protocol_violations_poison_the_actual_frame() {
    let base_world = World::new();
    for mode in 0..7 {
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let p = pages(&memory);
        let owner = bootstrap(base_world.clone(), &p);
        let mut q = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
        let owner = owner
            .bootstrap_effects(&mut p.clone(), &mut ctx)
            .map_err(|(_, e)| e)
            .unwrap();
        let base = parent(owner.roots().clone());
        let fence = base.fence().unwrap();
        let tick = base.roots.simulation_tick;
        let mut tx = ExecutionTransaction::begin(base, [8; 32], &p, &memory, limits()).unwrap();
        let request = request();
        let wire = wire();
        let mut sink = p.clone();
        let result = catch_unwind(AssertUnwindSafe(|| {
            tx.contribute(|tx| {
                ctx.contribute(|ctx| {
                    let control =
                        IndexedCommandControl::new(tx, &p, &mut sink, ctx, 8192, 1 << 20)?;
                    let result = run_raw_call(
                        &control,
                        &request,
                        if mode == 4 { 1 } else { 1 << 20 },
                        &mut |output, poll, charge| {
                            match mode {
                                0 => {}
                                1 => {
                                    let _ = output.consume_output(&wire);
                                    let _ = output.consume_output(&wire);
                                }
                                2 => {
                                    let _ = output.consume_output(&[0xff]);
                                    let _ = output.consume_output(&wire);
                                }
                                3 => {
                                    let _ = output.consume_output(&wire);
                                    return Err(vm_failure());
                                }
                                4 => {
                                    assert_paged_command_raw_err(
                                        &output.consume_output(&wire),
                                        "output.consume_output(&wire)",
                                    );
                                    assert_paged_command_raw_err(
                                        &output.consume_output(&wire),
                                        "output.consume_output(&wire)",
                                    );
                                }
                                5 => {
                                    output.consume_output(&wire).unwrap();
                                    panic!("provider after output");
                                }
                                _ => {
                                    assert!(!charge(u64::MAX, 0));
                                    assert!(poll());
                                    assert!(!charge(1, 1));
                                }
                            }
                            Ok(())
                        },
                    );
                    if let Some((error, fee)) = control.take_owned_failure() {
                        return Err(PagedActionError::from(StageError::PaidWorld {
                            error,
                            _fee: fee,
                        }));
                    }
                    if let Some(error) = control.take_failure() {
                        return Err(error.into());
                    }
                    result.map_err(PagedActionError::from)
                })
            })
        }));
        if mode == 5 {
            assert_paged_command_raw_err(&result, "result");
        } else {
            let error = result.unwrap().err().expect("protocol failure accepted");
            match mode {
                4 => assert!(
                    matches!(
                        error,
                        PagedActionError::Page(ControlPageError::Value(
                            oasis7_formal_protocol::incremental_value::ValueTreeError::ResourceLimited(
                                "ModuleOutput allocation"
                            )
                        ))
                    ),
                    "repeated callback replaced first resource cause: {error:?}"
                ),
                3 => assert!(
                    matches!(error, PagedActionError::Effects(_)),
                    "mode {mode}: {error:?}"
                ),
                _ => assert!(
                    matches!(error, PagedActionError::Page(_)),
                    "mode {mode}: {error:?}"
                ),
            }
        }
        assert!(ctx.is_poisoned());
        let guard = tx.guard();
        assert_paged_command_raw_err(
            &tx.seal_with_binding(&guard, &fence, tick),
            "tx.seal_with_binding(&guard, &fence, tick)",
        );
        drop(guard);
        drop(sink);
        drop(ctx);
        drop(owner);
        drop(p);
        assert_eq!(memory.used(), 0, "mode {mode}");
    }
}

#[test]
fn raw_command_paid_output_outlives_its_context_and_guest_shape_is_not_host() {
    let base_world = World::new();
    for invalid in [false, true] {
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let p = pages(&memory);
        let owner = bootstrap(base_world.clone(), &p);
        let mut q = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
        let owner = owner
            .bootstrap_effects(&mut p.clone(), &mut ctx)
            .map_err(|(_, e)| e)
            .unwrap();
        let mut tx = ExecutionTransaction::begin(
            parent(owner.roots().clone()),
            [8; 32],
            &p,
            &memory,
            limits(),
        )
        .unwrap();
        let mut sink = p.clone();
        let request = request();
        let bytes = if invalid { vec![0xff] } else { wire() };
        let output = tx.contribute(|tx| {
            ctx.contribute(|ctx| {
                let control = IndexedCommandControl::new(tx, &p, &mut sink, ctx, 8192, 1 << 20)?;
                let result = run_raw_call(&control, &request, 1 << 20, &mut |output, _, _| {
                    output.consume_output(&bytes).unwrap();
                    Ok(())
                });
                if let Some((error, fee)) = control.take_owned_failure() {
                    return Err(PagedActionError::from(StageError::PaidWorld {
                        error,
                        _fee: fee,
                    }));
                }
                if let Some(error) = control.take_failure() {
                    return Err(error.into());
                }
                result.map_err(PagedActionError::from)
            })
        });
        drop(sink);
        drop(ctx);
        drop(tx);
        drop(owner);
        drop(p);
        if invalid {
            assert!(matches!(&output, Err(PagedActionError::Effects(_))));
            assert!(memory.used() > 0);
        } else {
            let output = output.as_ref().unwrap();
            assert_eq!(
                output.output().new_state.as_deref(),
                Some(&vec![7; 8192][..])
            );
            assert_eq!(output.output().output_bytes, bytes.len() as u64);
            assert!(memory.used() >= 8192);
        }
        drop(output);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn raw_command_wire_limits_preserve_the_original_vm_error_priority() {
    let base_world = World::new();
    for (effects, emits, bytes, reason) in [
        (0, 0, 0, "effects exceeded"),
        (1, 0, 0, "emits exceeded"),
        (1, 1, 0, "output bytes exceeded"),
    ] {
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let p = pages(&memory);
        let owner = bootstrap(base_world.clone(), &p);
        let mut q = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
        let owner = owner
            .bootstrap_effects(&mut p.clone(), &mut ctx)
            .map_err(|(_, e)| e)
            .unwrap();
        let base = parent(owner.roots().clone());
        let fence = base.fence().unwrap();
        let tick = base.roots.simulation_tick;
        let mut tx = ExecutionTransaction::begin(base, [8; 32], &p, &memory, limits()).unwrap();
        let mut request = request();
        request.limits.max_effects = effects;
        request.limits.max_emits = emits;
        request.limits.max_output_bytes = bytes;
        let raw = serde_cbor::to_vec(&ModuleOutput {
            new_state: None,
            effects: vec![oasis7_wasm_abi::ModuleEffectIntent {
                kind: "test".into(),
                params: serde_json::Value::Null,
                cap_ref: "cap".into(),
                cap_slot: None,
            }],
            emits: vec![oasis7_wasm_abi::ModuleEmit {
                kind: "test".into(),
                payload: serde_json::Value::Null,
            }],
            tick_lifecycle: None,
            output_bytes: 0,
        })
        .unwrap();
        let mut sink = p.clone();
        let result = tx.contribute(|tx| {
            ctx.contribute(|ctx| {
                let control = IndexedCommandControl::new(tx, &p, &mut sink, ctx, 8192, 1 << 20)?;
                let result =
                    run_raw_call(&control, &request, 1 << 20, &mut |output, poll, charge| {
                        output.consume_output(&raw).unwrap();
                        assert!(!poll(), "guest limit must not become a Host cancellation");
                        assert!(
                            charge(1, 0),
                            "guest limit must leave callback completion healthy"
                        );
                        Ok(())
                    });
                if let Some((error, fee)) = control.take_owned_failure() {
                    return Err(PagedActionError::from(StageError::PaidWorld {
                        error,
                        _fee: fee,
                    }));
                }
                if let Some(error) = control.take_failure() {
                    return Err(error.into());
                }
                result.map_err(PagedActionError::from)
            })
        });
        let error = result.err().expect("over-limit VM output accepted");
        assert!(matches!(&error, PagedActionError::Effects(_)));
        assert!(format!("{error:?}").contains(reason));
        assert!(ctx.is_poisoned());
        let guard = tx.guard();
        assert_paged_command_raw_err(
            &tx.seal_with_binding(&guard, &fence, tick),
            "tx.seal_with_binding(&guard, &fence, tick)",
        );
        drop(guard);
        drop(error);
        drop(sink);
        drop(ctx);
        drop(owner);
        drop(p);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn ordinary_raw_module_calls_retain_typed_outcomes_for_the_native_suffix() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let owner = bootstrap(World::new(), &p);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let owner = owner
        .bootstrap_effects(&mut p.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &p,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = p.clone();
    let control =
        IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, 1 << 20).unwrap();
    let mut request = request();
    request.limits.max_output_bytes = 0;
    let before = memory.used();

    let output = run_ordinary_raw_call(&control, &request, 1 << 20, &mut |output, poll, _| {
        output.consume_output(&wire()).unwrap();
        assert!(!poll());
        Ok(())
    })
    .unwrap();
    let PaidRawModuleOutcome::Output(output) = output else {
        panic!("the raw call replaced the native suffix verdict");
    };
    assert_eq!(output.output().new_state.as_ref().unwrap().len(), 8192);
    assert!(memory.used() > before);
    drop(output);
    assert_eq!(memory.used(), before);

    for decode_error in [false, true] {
        let outcome = run_ordinary_raw_call(&control, &request, 1 << 20, &mut |output, _, _| {
            if decode_error {
                output.consume_output(&[0xff]).unwrap();
                Ok(())
            } else {
                Err(vm_failure())
            }
        })
        .unwrap();
        let PaidRawModuleOutcome::Vm(failure) = outcome else {
            panic!("expected a typed VM outcome");
        };
        let actual = failure.failure();
        assert_eq!(actual.module_id, request.module_id);
        assert_eq!(actual.trace_id, request.trace_id);
        let (code, detail) = if decode_error {
            (ModuleCallErrorCode::InvalidOutput, "invalid module output")
        } else {
            (ModuleCallErrorCode::Trap, "actual test VM failure")
        };
        assert_eq!(actual.code, code);
        assert_eq!(actual.detail, detail);
        assert!(memory.used() > before);
        assert!(!control.has_failure());
        drop(failure);
        assert_eq!(memory.used(), before);
    }
}

#[test]
fn raw_command_public_entry_distinguishes_host_and_same_pool_resource_failure() {
    use crate::tests::capability_command_raw_publication_transaction_regressions::indexed_command_fixture;
    use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
    use std::sync::atomic::AtomicBool;
    let base_fixture = indexed_command_fixture(4, 4);
    for resource in [false, true] {
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let p = pages(&memory);
        let (world, grant, catalog, response) = base_fixture.clone();
        let owner = bootstrap(world, &p);
        let mut q = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
        let mut owner = owner
            .bootstrap_effects(&mut p.clone(), &mut ctx)
            .map_err(|(_, e)| e)
            .unwrap();
        let original = owner.state().world.snapshot();
        let original_roots = owner.roots().clone();
        let address = std::ptr::from_ref(&*owner.state().world);
        let base = parent(owner.roots().clone());
        let fence = base.fence().unwrap();
        let tick = base.roots.simulation_tick;
        let mut tx = ExecutionTransaction::begin(base, [8; 32], &p, &memory, limits()).unwrap();
        let stop = AtomicBool::new(false);
        // The resource branch must stop before even inspecting this external
        // file as a native executable. It claims no native lease qualification.
        let input = std::fs::File::open(std::env::current_exe().unwrap()).unwrap();
        let executable = if resource {
            WorkerExecutableV1::SealedFd(&input)
        } else {
            WorkerExecutableV1::FixturePath(std::path::Path::new("/never-execute-worker"))
        };
        let error = owner
            .prepare_trusted_command_raw(
                &mut tx,
                &mut p.clone(),
                &mut ctx,
                PagedRawCommandRequest {
                    grant: &grant,
                    catalog: &catalog,
                    response: &response,
                    staged_context: None,
                    executable,
                    worker_limits: WorkerLimitsV1 {
                        address_space_bytes: 512 << 20,
                        max_request_bytes: 4 << 20,
                        max_output_bytes: 1 << 20,
                        wall_time_ms: 10_000,
                    },
                    cancelled: &stop,
                    maximum_output_owned_bytes: 1 << 20,
                },
                PagedCommandLimits {
                    maximum_grant_owned_bytes: 1 << 20,
                    maximum_effect_original_bytes: 1 << 20,
                },
            )
            .err()
            .expect("invalid raw worker returned Prepared");
        if resource {
            assert!(
                matches!(
                    &error,
                    PagedActionError::Page(ControlPageError::Value(
                        oasis7_formal_protocol::incremental_value::ValueTreeError::Memory(_)
                    ))
                ),
                "{error:?}"
            );
        } else {
            let PagedActionError::Worker(failure) = &error else {
                panic!("Host category lost: {error:?}")
            };
            assert_eq!(
                failure.failure().legacy_failure().code,
                ModuleCallErrorCode::SandboxUnavailable
            );
        }
        assert!(ctx.is_poisoned());
        let guard = tx.guard();
        assert_paged_command_raw_err(
            &tx.seal_with_binding(&guard, &fence, tick),
            "tx.seal_with_binding(&guard, &fence, tick)",
        );
        assert_eq!(std::ptr::from_ref(&*owner.state().world), address);
        assert_eq!(owner.state().world.snapshot(), original);
        assert_eq!(owner.roots(), &original_roots);
        drop(guard);
        drop(ctx);
        drop(owner);
        drop(p);
        // In particular, the Host carrier retains its own diagnostic backing
        // after the originating context and candidate preparation have exited.
        if !resource {
            assert!(memory.used() > 0);
        }
        drop(error);
        assert_eq!(memory.used(), 0);
    }
}

fn assert_paged_command_raw_err<T, E: std::fmt::Debug>(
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
