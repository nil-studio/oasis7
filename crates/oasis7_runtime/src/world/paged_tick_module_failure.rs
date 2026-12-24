//! Fund the original VM verdict without passing it through the fatal latch.
use crate::world::capability_authorization_command_stage::{
    ModuleBusinessFailureView, ModuleVmFailureView,
};
use crate::world::paged_actions::PagedActionError;
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_wasm_abi::{ModuleCallErrorCode, ModuleCallFailure};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use std::fmt;

pub(in crate::world) struct PaidModuleDiagnostic {
    value: ModuleCallFailure,
    // The complete diagnostic value must drop before its fee.
    _fee: MemoryReservation,
}
impl ModuleVmFailureView for PaidModuleDiagnostic {
    fn failure(&self) -> &ModuleCallFailure {
        &self.value
    }
}

/// Retain the genuine provider or consumer diagnostic owner without copying
/// its strings or separating the value from its reservation.
pub(in crate::world) enum PaidModuleVm {
    Raw(crate::world::capability_authorization_command_stage::PaidRawModuleFailure),
    Diagnostic(PaidModuleDiagnostic),
}
impl ModuleVmFailureView for PaidModuleVm {
    fn failure(&self) -> &ModuleCallFailure {
        match self {
            Self::Raw(value) => value.failure(),
            Self::Diagnostic(value) => value.failure(),
        }
    }
}

#[derive(Debug)]
pub(in crate::world) struct PaidModuleBusinessError {
    value: crate::WorldError,
    _fee: MemoryReservation,
}
impl ModuleBusinessFailureView for PaidModuleBusinessError {
    fn world_error(&self) -> &crate::WorldError {
        &self.value
    }
}
impl PaidModuleBusinessError {
    pub(super) fn module_change_invalid(reason: String, fee: MemoryReservation) -> Self {
        Self {
            value: crate::WorldError::ModuleChangeInvalid { reason },
            _fee: fee,
        }
    }

    /// Move the funded original error into a fatal caller boundary without cloning.
    /// The caller must still poison its actual transaction/context at that boundary.
    pub(in crate::world) fn into_fatal(self) -> PagedActionError {
        let Self { value, _fee } = self;
        crate::world::effect_event_stage::StageError::PaidWorld { error: value, _fee }.into()
    }

    /// Admit both original Debug source scans before the VM diagnostic writer.
    pub(in crate::world) fn admit_debug<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        ctx.contribute(|ctx| {
            let text_bytes = match &self.value {
                crate::WorldError::Serde(text)
                | crate::WorldError::ModuleChangeInvalid { reason: text }
                | crate::WorldError::CapabilityMissing { cap_ref: text }
                | crate::WorldError::CapabilityExpired { cap_ref: text } => text.len(),
                crate::WorldError::CapabilityNotAllowed { cap_ref, kind } => cap_ref
                    .len()
                    .checked_add(kind.len())
                    .ok_or(PagedActionError::Invalid("module error debug length"))?,
                crate::WorldError::PolicyDenied { intent_id, reason } => intent_id
                    .len()
                    .checked_add(reason.len())
                    .ok_or(PagedActionError::Invalid("module error debug length"))?,
                _ => return Err(PagedActionError::Invalid("module business error variant")),
            };
            let bytes = text_bytes
                .checked_mul(20)
                .ok_or(PagedActionError::Invalid("hash error debug work"))?;
            ctx.charge_work(2, bytes as u64)?;
            Ok(())
        })
    }
}

/// Closed original business errors. No arbitrary WorldError graph can be
/// adopted after construction, and no variant changes the fatal latch.
pub(in crate::world) enum ModuleBusinessErrorParts<'a> {
    ModuleChangeInvalid {
        prefix: &'static str,
        value: &'a str,
    },
    CapabilityMissing {
        cap_ref: &'a str,
    },
    CapabilityExpired {
        cap_ref: &'a str,
    },
    CapabilityNotAllowed {
        cap_ref: &'a str,
        kind: &'a str,
    },
    PolicyDenied {
        intent_id: &'a str,
        reason: &'a str,
    },
}

pub(in crate::world) fn construct_module_business_error<C: FnMut() -> bool>(
    parts: ModuleBusinessErrorParts<'_>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<PaidModuleBusinessError, PagedActionError> {
    ctx.contribute(|ctx| {
        ctx.qualify_owned_control_allocations()?;
        let (first, second) = match &parts {
            ModuleBusinessErrorParts::ModuleChangeInvalid { prefix, value } => (*prefix, *value),
            ModuleBusinessErrorParts::CapabilityMissing { cap_ref }
            | ModuleBusinessErrorParts::CapabilityExpired { cap_ref } => (*cap_ref, ""),
            ModuleBusinessErrorParts::CapabilityNotAllowed { cap_ref, kind } => (*cap_ref, *kind),
            ModuleBusinessErrorParts::PolicyDenied { intent_id, reason } => (*intent_id, *reason),
        };
        let length = first
            .len()
            .checked_add(second.len())
            .ok_or(PagedActionError::Invalid("module business error length"))?;
        ctx.charge_work(3, length as u64)?;
        let bytes = std::mem::size_of::<crate::WorldError>()
            .checked_add(length)
            .ok_or(PagedActionError::Invalid(
                "module business error allocation",
            ))?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let value = match parts {
            ModuleBusinessErrorParts::ModuleChangeInvalid { prefix, value } => {
                let mut reason = String::with_capacity(length);
                if reason.capacity() != length {
                    return Err(PagedActionError::Invalid("module business error capacity"));
                }
                reason.push_str(prefix);
                reason.push_str(value);
                crate::WorldError::ModuleChangeInvalid { reason }
            }
            ModuleBusinessErrorParts::CapabilityMissing { cap_ref } => {
                crate::WorldError::CapabilityMissing {
                    cap_ref: cap_ref.to_owned(),
                }
            }
            ModuleBusinessErrorParts::CapabilityExpired { cap_ref } => {
                crate::WorldError::CapabilityExpired {
                    cap_ref: cap_ref.to_owned(),
                }
            }
            ModuleBusinessErrorParts::CapabilityNotAllowed { cap_ref, kind } => {
                crate::WorldError::CapabilityNotAllowed {
                    cap_ref: cap_ref.to_owned(),
                    kind: kind.to_owned(),
                }
            }
            ModuleBusinessErrorParts::PolicyDenied { intent_id, reason } => {
                crate::WorldError::PolicyDenied {
                    intent_id: intent_id.to_owned(),
                    reason: reason.to_owned(),
                }
            }
        };
        let error = PaidModuleBusinessError { value, _fee: fee };
        error.admit_debug(ctx)?;
        Ok(error)
    })
}

/// Preserve the original `From<serde_json::Error>` display-to-String wrapper.
/// The opaque source retains its original ErrorImpl throughout both passes.
pub(in crate::world) fn construct_hash_business_error<C: FnMut() -> bool>(
    source: &super::manifest_hash::PaidManifestHashCodec,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<PaidModuleBusinessError, PagedActionError> {
    ctx.contribute(|ctx| {
        ctx.qualify_owned_control_allocations()?;
        // The two closed manifest serializers cannot produce Message or a
        // custom IO payload. Fixed ErrorCode text plus two usize coordinates
        // fits 128 + 2*20 + 32 bytes, for each original Display pass.
        ctx.charge_work(2, 2 * (128 + 2 * 20 + 32))?;
        let length = measure_text(format_args!("{}", source.error()), ctx)?;
        let bytes = std::mem::size_of::<crate::WorldError>()
            .checked_add(length)
            .ok_or(PagedActionError::Invalid("hash business error allocation"))?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let text = render_text(format_args!("{}", source.error()), length, ctx)?;
        Ok(PaidModuleBusinessError {
            value: crate::WorldError::Serde(text),
            _fee: fee,
        })
    })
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

fn measure_text<C: FnMut() -> bool>(
    detail: fmt::Arguments<'_>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<usize, PagedActionError> {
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
    Ok(counter.length)
}

// The concrete caller holds its complete root/text reservation before rendering.
fn render_text<C: FnMut() -> bool>(
    detail: fmt::Arguments<'_>,
    length: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<String, PagedActionError> {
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
    Ok(writer.value.expect("funded diagnostic output"))
}

/// The shared interpreter supplies only original, borrowed diagnostic fields.
/// A VM verdict is returned as successful DATA; only budget, work, cancellation
/// or an inconsistent formatter fails the context contribution.
/// The invocation producer must separately admit traversal of its actual
/// formatting sources, including Debug escaping before the first writer call.
/// This writer's work covers output visits and copies, not that source scan.
pub(in crate::world) fn construct_vm_failure<C: FnMut() -> bool>(
    module_id: &str,
    trace_id: &str,
    code: ModuleCallErrorCode,
    detail: fmt::Arguments<'_>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<PaidModuleDiagnostic, PagedActionError> {
    ctx.contribute(|ctx| {
        ctx.qualify_owned_control_allocations()?;
        let length = measure_text(detail, ctx)?;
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
        let detail = render_text(detail, length, ctx)?;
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

#[cfg(all(test, feature = "test_tier_full"))]
mod tests {
    use super::*;
    use crate::world::paged_actions::tests::{quota, work};
    use oasis7_proto::memory_budget::MemoryBudget;

    fn business_case(
        index: usize,
    ) -> (ModuleBusinessErrorParts<'static>, crate::WorldError, usize) {
        let first = "cap-原始\n";
        let second = "effect-\t";
        match index {
            0 => (
                ModuleBusinessErrorParts::ModuleChangeInvalid {
                    prefix: "module not active ",
                    value: first,
                },
                crate::WorldError::ModuleChangeInvalid {
                    reason: format!("module not active {first}"),
                },
                "module not active ".len() + first.len(),
            ),
            1 => (
                ModuleBusinessErrorParts::CapabilityMissing { cap_ref: first },
                crate::WorldError::CapabilityMissing {
                    cap_ref: first.to_owned(),
                },
                first.len(),
            ),
            2 => (
                ModuleBusinessErrorParts::CapabilityExpired { cap_ref: first },
                crate::WorldError::CapabilityExpired {
                    cap_ref: first.to_owned(),
                },
                first.len(),
            ),
            3 => (
                ModuleBusinessErrorParts::CapabilityNotAllowed {
                    cap_ref: first,
                    kind: second,
                },
                crate::WorldError::CapabilityNotAllowed {
                    cap_ref: first.to_owned(),
                    kind: second.to_owned(),
                },
                first.len() + second.len(),
            ),
            4 => (
                ModuleBusinessErrorParts::PolicyDenied {
                    intent_id: first,
                    reason: second,
                },
                crate::WorldError::PolicyDenied {
                    intent_id: first.to_owned(),
                    reason: second.to_owned(),
                },
                first.len() + second.len(),
            ),
            _ => unreachable!(),
        }
    }

    #[test]
    fn closed_module_business_errors_match_original_variants_at_zero_n_minus_one_n() {
        for index in 0..5 {
            for admitted in [0, 1, 2] {
                let (parts, expected, strings) = business_case(index);
                let n = std::mem::size_of::<crate::WorldError>() + strings;
                let available = match admitted {
                    0 => 0,
                    1 => n - 1,
                    _ => n,
                };
                let memory = MemoryBudget::new(1024 + available, 0).unwrap();
                let mut io = quota();
                let mut ctx =
                    ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
                let result = construct_module_business_error(parts, &mut ctx);
                if available < n {
                    assert!(result.is_err());
                    assert!(ctx.is_poisoned());
                    assert_eq!(memory.used(), 1024);
                } else {
                    let error = result.unwrap();
                    assert_eq!(
                        format!("{:?}", error.world_error()),
                        format!("{expected:?}")
                    );
                    assert!(!ctx.is_poisoned());
                    drop(ctx);
                    assert_eq!(memory.used(), n);
                    drop(error);
                    assert_eq!(memory.used(), 0);
                }
            }
        }
    }

    #[test]
    fn module_business_debug_is_admitted_before_original_vm_wrapper_without_poison() {
        for index in 0..5 {
            let (parts, original, _) = business_case(index);
            let memory = MemoryBudget::new(1 << 20, 0).unwrap();
            let mut io = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
            let error = construct_module_business_error(parts, &mut ctx).unwrap();
            let diagnostic = construct_vm_failure(
                "module",
                "trace",
                ModuleCallErrorCode::PolicyDenied,
                format_args!("module preparation rejected: {:?}", error.world_error()),
                &mut ctx,
            )
            .unwrap();
            assert_eq!(
                diagnostic.failure().detail,
                format!("module preparation rejected: {original:?}")
            );
            assert!(!ctx.is_poisoned());
            drop(error);
            drop(ctx);
            assert_eq!(
                memory.used(),
                std::mem::size_of::<ModuleCallFailure>()
                    + "module".len()
                    + "trace".len()
                    + diagnostic.failure().detail.len()
            );
            drop(diagnostic);
            assert_eq!(memory.used(), 0);
        }
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let mut allowance = work();
        allowance.visits_remaining = 0;
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, allowance, 100_000, || false).unwrap();
        assert!(construct_module_business_error(business_case(0).0, &mut ctx).is_err());
        assert!(ctx.is_poisoned());
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }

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
