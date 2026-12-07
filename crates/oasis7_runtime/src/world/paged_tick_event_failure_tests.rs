//! Real funded child graphs and the independently admitted boxed root.
use super::*;
use crate::world::paged_actions::tests::{quota, work};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use oasis7_wasm_abi::{ModuleCallErrorCode, ModuleCallFailure};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use std::{cell::Cell, mem::size_of};

fn children(memory: &MemoryBudget) -> (PaidModuleVm, OwnedTickEvent, ModuleCallFailure) {
    let mut q = quota();
    let mut ctx = ControlPageContext::new(memory, &mut q, work(), 1_000_000, || false).unwrap();
    let diagnostic = module_failure::construct_vm_failure(
        "module-原始",
        "trace",
        ModuleCallErrorCode::Trap,
        format_args!("original detail"),
        &mut ctx,
    )
    .unwrap();
    let expected = diagnostic.failure().clone();
    let audit = ctx
        .construct_tick_event_parts(
            TickEventMeta {
                id: 17,
                time: 23,
                caused_by: None,
            },
            WorldEventBodyParts::ModuleCallFailed(ModuleCallFailureParts::borrow_fields(&expected)),
            1 << 20,
        )
        .unwrap();
    (PaidModuleVm::Diagnostic(diagnostic), audit, expected)
}

#[test]
fn boxed_vm_root_zero_n_minus_one_n_is_admitted_before_allocation_and_retains_children() {
    let n = size_of::<PaidEventRouteVmFailure>();
    for available in [0, n - 1, n] {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let (error, audit, expected) = children(&memory);
        let child_bytes = memory.used();
        assert!(child_bytes > 0);
        let mut q = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
        // Fill only after the real Context and both actual child graphs exist.
        let filler = memory
            .reserve((1 << 20) - memory.used() - available, MemoryClass::Ordinary)
            .unwrap();
        let mut result = None;
        let allocations = super::super::agents::count_native_install_allocations(|| {
            result = Some(pack_vm_failure(error, audit, n, &mut ctx));
        });
        let result = result.expect("constructor called");
        if available < n {
            assert_eq!(
                allocations, 0,
                "failed admission must precede Box allocation"
            );
            assert!(matches!(
                result.err().expect("root memory failure"),
                PagedActionError::Execution(
                    oasis7_formal_protocol::incremental_execution::ExecutionError::Memory(_)
                )
            ));
            assert!(ctx.is_poisoned());
            // Both complete child owners were dropped on the failed call.
            assert_eq!(memory.used(), (1 << 20) - available - child_bytes);
        } else {
            assert_eq!(allocations, 1, "one actual failure Box");
            let failure = result.ok().expect("exact root funding");
            assert_eq!(failure.reserved_bytes(), n);
            assert_eq!(failure.error.failure(), &expected);
            assert_eq!(failure.audit.value().id, 17);
            assert_eq!(failure.audit.value().time, 23);
            assert_eq!(failure.audit.value().caused_by, None);
            assert_eq!(
                failure.audit.value().body,
                crate::WorldEventBody::ModuleCallFailed(expected)
            );
            assert!(!ctx.is_poisoned());
            drop(ctx);
            drop(filler);
            assert_eq!(memory.used(), child_bytes + n);
            drop(failure); // Box and its two graph owners precede the root reservation.
            assert_eq!(memory.used(), 0);
            continue;
        }
        drop(ctx);
        drop(filler);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn boxed_vm_root_maximum_work_and_cancel_fail_before_allocation_and_release_original_graphs() {
    for mode in 0..3 {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let (error, audit, _) = children(&memory);
        let mut q = quota();
        let mut allowance = work();
        if mode == 1 {
            allowance.visits_remaining = 0;
        }
        let cancelled = Cell::new(false);
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, allowance, 1_000_000, || cancelled.get())
                .unwrap();
        let baseline = memory.used();
        if mode == 2 {
            cancelled.set(true);
        }
        let maximum = if mode == 0 {
            size_of::<PaidEventRouteVmFailure>() - 1
        } else {
            usize::MAX
        };
        let mut result = None;
        assert_eq!(
            super::super::agents::count_native_install_allocations(|| {
                result = Some(pack_vm_failure(error, audit, maximum, &mut ctx));
            }),
            0
        );
        let error = result
            .expect("constructor called")
            .err()
            .expect("typed fatal");
        match mode {
            0 => assert!(matches!(
                error,
                PagedActionError::Invalid("event failure root maximum")
            )),
            1 => assert!(matches!(
                error,
                PagedActionError::Page(ControlPageError::Value(
                    oasis7_formal_protocol::incremental_value::ValueTreeError::ResourceLimited(_)
                ))
            )),
            _ => assert!(matches!(
                error,
                PagedActionError::Page(ControlPageError::Value(
                    oasis7_formal_protocol::incremental_value::ValueTreeError::Cancelled
                ))
            )),
        }
        assert!(ctx.is_poisoned());
        assert!(
            memory.used() < baseline,
            "original child graphs have physically dropped"
        );
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}
