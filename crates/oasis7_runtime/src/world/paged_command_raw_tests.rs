//! One-shot host protocol tests use the actual paid reader and command context.
use super::tests::{bootstrap, limits, pages, parent, quota, work};
use super::*;
use crate::world::capability_authorization_command_stage::{IndexedCommandControl, run_raw_call};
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
    for mode in 0..7 {
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let p = pages(&memory);
        let owner = bootstrap(World::new(), &p);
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
                                    let _ = output.consume_output(&wire);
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
            assert!(result.is_err());
        } else {
            let error = result.unwrap().err().expect("protocol failure accepted");
            match mode {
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
        assert!(tx.seal_with_binding(&guard, &fence, tick).is_err());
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
    for invalid in [false, true] {
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let p = pages(&memory);
        let owner = bootstrap(World::new(), &p);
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
    for (effects, emits, bytes, reason) in [
        (0, 0, 0, "effects exceeded"),
        (1, 0, 0, "emits exceeded"),
        (1, 1, 0, "output bytes exceeded"),
    ] {
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let p = pages(&memory);
        let owner = bootstrap(World::new(), &p);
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
        assert!(tx.seal_with_binding(&guard, &fence, tick).is_err());
        drop(guard);
        drop(error);
        drop(sink);
        drop(ctx);
        drop(owner);
        drop(p);
        assert_eq!(memory.used(), 0);
    }
}
