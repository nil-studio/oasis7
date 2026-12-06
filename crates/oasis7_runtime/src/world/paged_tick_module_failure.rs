//! Fund the original VM verdict without passing it through the fatal latch.
use crate::world::capability_authorization_command_stage::ModuleVmFailureView;
use crate::world::paged_actions::PagedActionError;
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_wasm_abi::{ModuleCallErrorCode, ModuleCallFailure};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use std::fmt;

pub(super) struct PaidModuleDiagnostic {
    value: ModuleCallFailure,
    // The complete diagnostic value must drop before its fee.
    _fee: MemoryReservation,
}
impl ModuleVmFailureView for PaidModuleDiagnostic {
    fn failure(&self) -> &ModuleCallFailure {
        &self.value
    }
}

struct DiagnosticWriter<'a, 'io, C> {
    ctx: &'a mut ControlPageContext<'io, C>,
    value: Option<String>,
    length: usize,
    maximum: usize,
    first: Option<ControlPageError>,
}
impl<C: FnMut() -> bool> fmt::Write for DiagnosticWriter<'_, '_, C> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if self.first.is_some() {
            return Err(fmt::Error);
        }
        let result = self.ctx.charge_work(1, text.len() as u64).and_then(|()| {
            let next = self
                .length
                .checked_add(text.len())
                .ok_or(ControlPageError::Invalid("module diagnostic length"))?;
            if next > self.maximum {
                return Err(ControlPageError::Invalid("module diagnostic changed"));
            }
            if let Some(value) = &mut self.value {
                // The complete destination capacity was admitted before this
                // pass. This writer never grows the allocation.
                value.push_str(text);
            }
            self.length = next;
            Ok(())
        });
        if let Err(error) = result {
            self.first = Some(error);
            return Err(fmt::Error);
        }
        Ok(())
    }
}

/// The shared interpreter supplies only original, borrowed diagnostic fields.
/// A VM verdict is returned as successful DATA; only budget, work, cancellation
/// or an inconsistent formatter fails the context contribution.
/// The invocation producer must separately admit traversal of its actual
/// formatting sources, including Debug escaping before the first writer call.
/// This writer's work covers output visits and copies, not that source scan.
pub(super) fn construct_vm_failure<C: FnMut() -> bool>(
    module_id: &str,
    trace_id: &str,
    code: ModuleCallErrorCode,
    detail: fmt::Arguments<'_>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<PaidModuleDiagnostic, PagedActionError> {
    ctx.contribute(|ctx| {
        ctx.qualify_owned_control_allocations()?;
        let length = {
            let mut counter = DiagnosticWriter {
                ctx,
                value: None,
                length: 0,
                maximum: usize::MAX,
                first: None,
            };
            let result = fmt::write(&mut counter, detail);
            if let Some(error) = counter.first {
                return Err(error.into());
            }
            result.map_err(|_| PagedActionError::Invalid("module diagnostic format"))?;
            counter.length
        };
        let identity = module_id
            .len()
            .checked_add(trace_id.len())
            .ok_or(PagedActionError::Invalid("module diagnostic identity"))?;
        ctx.charge_work(2, identity as u64)?;
        let allocation = std::mem::size_of::<ModuleCallFailure>()
            .checked_add(identity)
            .and_then(|n| n.checked_add(length))
            .ok_or(PagedActionError::Invalid("module diagnostic allocation"))?;
        let fee = ctx
            .memory_budget()
            .reserve(allocation, MemoryClass::Ordinary)?;
        let detail = {
            let mut writer = DiagnosticWriter {
                ctx,
                value: Some(String::with_capacity(length)),
                length: 0,
                maximum: length,
                first: None,
            };
            let result = fmt::write(&mut writer, detail);
            if let Some(error) = writer.first {
                return Err(error.into());
            }
            result.map_err(|_| PagedActionError::Invalid("module diagnostic format"))?;
            if writer.length != length {
                return Err(PagedActionError::Invalid("module diagnostic changed"));
            }
            writer.value.expect("funded diagnostic output")
        };
        Ok(PaidModuleDiagnostic {
            value: ModuleCallFailure {
                module_id: module_id.to_owned(),
                trace_id: trace_id.to_owned(),
                code,
                detail,
            },
            _fee: fee,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::paged_actions::tests::{quota, work};
    use oasis7_proto::memory_budget::MemoryBudget;

    #[test]
    fn vm_diagnostic_is_funded_data_and_does_not_poison_the_tick() {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        let before = memory.used();
        let failure = construct_vm_failure(
            "module",
            "trace",
            ModuleCallErrorCode::PolicyDenied,
            format_args!("pure policy hook {} rejected {:?}", "原始", "line\n"),
            &mut ctx,
        )
        .unwrap();
        assert_eq!(
            failure.failure().detail,
            "pure policy hook 原始 rejected \"line\\n\""
        );
        assert!(!ctx.is_poisoned());
        ctx.contribute(|_| Ok::<_, ControlPageError>(())).unwrap();
        drop(ctx);
        assert!(memory.used() > 0);
        drop(failure);
        assert_eq!(memory.used(), 0);
        assert!(before > 0);
    }

    #[test]
    fn vm_diagnostic_zero_n_minus_one_n_and_work_failures_keep_the_fatal_boundary() {
        let n = std::mem::size_of::<ModuleCallFailure>() + "m".len() + "t".len() + "detail".len();
        for allowance in [0, n - 1, n] {
            let memory = MemoryBudget::new(1024 + allowance, 0).unwrap();
            let mut io = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
            let result = construct_vm_failure(
                "m",
                "t",
                ModuleCallErrorCode::Trap,
                format_args!("detail"),
                &mut ctx,
            );
            assert_eq!(result.is_ok(), allowance == n);
            assert_eq!(ctx.is_poisoned(), allowance < n);
            drop(result);
            drop(ctx);
            assert_eq!(memory.used(), 0);
        }
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let mut exhausted = work();
        exhausted.visits_remaining = 0;
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, exhausted, 100_000, || false).unwrap();
        assert!(
            construct_vm_failure(
                "m",
                "t",
                ModuleCallErrorCode::Trap,
                format_args!("detail"),
                &mut ctx
            )
            .is_err()
        );
        assert!(ctx.is_poisoned());
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }

    #[test]
    fn changing_or_panicking_diagnostic_cannot_grow_unfunded_or_reuse_the_context() {
        struct Changing {
            calls: std::cell::Cell<usize>,
            panic: bool,
        }
        impl fmt::Display for Changing {
            fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                let call = self.calls.get();
                self.calls.set(call + 1);
                if call == 0 {
                    return out.write_str("x");
                }
                assert!(!self.panic, "second diagnostic pass");
                out.write_str("longer")
            }
        }
        for panic in [false, true] {
            let memory = MemoryBudget::new(1 << 20, 0).unwrap();
            let mut io = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
            let before = memory.used();
            let source = Changing {
                calls: std::cell::Cell::new(0),
                panic,
            };
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                construct_vm_failure(
                    "m",
                    "t",
                    ModuleCallErrorCode::Trap,
                    format_args!("{source}"),
                    &mut ctx,
                )
            }));
            if panic {
                assert!(result.is_err());
            } else {
                assert!(result.unwrap().is_err());
            }
            assert!(ctx.is_poisoned());
            assert_eq!(memory.used(), before);
            assert!(ctx.contribute(|_| Ok::<_, ControlPageError>(())).is_err());
            drop(ctx);
            assert_eq!(memory.used(), 0);
        }
    }
}
