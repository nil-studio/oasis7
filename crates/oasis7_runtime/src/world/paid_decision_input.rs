//! Construct a bounded Pure/Domain input on the continuing control page.
//! The caller owns the authenticated artifact, limits and trace. No lookup
//! or authority to activate a version is implied by matching a module ID.
use super::*;
use oasis7_proto::memory_budget::ReservedValue;
use oasis7_wasm_abi::{ModuleCallCaller, ModuleCallOrigin, ModuleContext};
use serde::Serialize;

const MAX_INPUT: usize = 65_536;

// The ordinary ABI omits absent state and event. Borrow the paid action
// directly and compare the complete wire against ModuleCallInput in tests.
#[derive(Serialize)]
struct Envelope<'a> {
    ctx: ModuleContext,
    action: &'a [u8],
}

pub(super) fn prepare<D: SystemDecision, C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    template: &ModuleCallRequest,
    decision: &D,
    stop: &AtomicBool,
) -> Result<ReservedValue<ModuleCallRequest>, Failure> {
    check(stop)?;
    let fixed = size_of::<ModuleCallRequest>()
        .checked_add(size_of::<Envelope<'_>>())
        .and_then(|n| n.checked_add(size_of::<D::Input>()))
        .ok_or(Failure::Invalid)?;
    let mut bytes = fixed;
    let fields = [
        template.module_id.as_str(),
        template.trace_id.as_str(),
        template.wasm_hash.as_str(),
        template.entrypoint.as_str(),
        D::MODULE,
        template.trace_id.as_str(),
        D::VERSION,
        D::ORIGIN,
        D::ORIGIN,
        "wasm-1",
        "system",
        "decision_v1",
        "pure",
        "domain",
    ];
    for text in fields {
        bytes = bytes.checked_add(text.len()).ok_or(Failure::Invalid)?;
    }
    ctx.charge_work(fields.len() as u64, bytes as u64)?;
    if template.module_id != D::MODULE
        || template.entrypoint != "call"
        || !template.input.is_empty()
        || template.wasm_bytes.is_empty()
        || template.trace_id.is_empty()
    {
        return Err(Failure::Invalid);
    }
    ctx.qualify_owned_control_allocations()?;
    let mut metadata = ctx.reserve_ordinary(bytes)?;
    check(stop)?;
    let action = ctx.canonical_bytes(&decision.input(), MAX_INPUT)?;
    check(stop)?;
    let envelope = Envelope {
        ctx: ModuleContext {
            v: "wasm-1".into(),
            module_id: D::MODULE.into(),
            trace_id: template.trace_id.clone(),
            time: decision.time(),
            origin: ModuleCallOrigin {
                kind: "system".into(),
                id: D::ORIGIN.into(),
            },
            caller: ModuleCallCaller::System {
                system_id: D::ORIGIN.into(),
            },
            limits: template.limits.clone(),
            stage: Some("decision_v1".into()),
            module_version: Some(D::VERSION.into()),
            module_kind: Some("pure".into()),
            module_role: Some("domain".into()),
            journal_height: None,
            world_config_hash: None,
            manifest_hash: None,
        },
        action: &action,
    };
    let encoded = ctx.canonical_bytes(&envelope, MAX_INPUT)?;
    drop(envelope);
    drop(action);
    check(stop)?;
    // ReservedValue cannot transfer its Vec. Pay the exact destination
    // before copying and retain it through worker delivery and consumption.
    ctx.charge_work(1, encoded.len() as u64)?;
    let mut input_fee = ctx.reserve_ordinary(encoded.len())?;
    metadata
        .merge(&mut input_fee)
        .map_err(|_| Failure::Invalid)?;
    check(stop)?;
    let mut input = Vec::new();
    input
        .try_reserve_exact(encoded.len())
        .map_err(|_| Failure::Invalid)?;
    input.extend_from_slice(&encoded);
    let request = ModuleCallRequest {
        module_id: template.module_id.clone(),
        wasm_hash: template.wasm_hash.clone(),
        trace_id: template.trace_id.clone(),
        entrypoint: template.entrypoint.clone(),
        input,
        limits: template.limits.clone(),
        wasm_bytes: template.wasm_bytes.clone(),
    };
    check(stop)?;
    Ok(metadata.retain(request))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::decision_guest;
    use crate::world::paged_actions::tests::{quota, work};
    use oasis7_proto::memory_budget::MemoryBudget;
    use oasis7_wasm_abi::{ModuleLimits, ModuleOutput};

    struct Row<'a>(&'a [u8]);

    impl<'a> SystemDecision for Row<'a> {
        const MODULE: &'static str = "fixture.system";
        const VERSION: &'static str = "0.1.0";
        const ORIGIN: &'static str = "fixture-origin";
        type Input = &'a [u8];
        type Output = ();

        fn time(&self) -> u64 {
            42
        }

        fn input(&self) -> Self::Input {
            self.0
        }

        fn accept(self, _: &ModuleOutput) -> Option<()> {
            None
        }
    }

    fn template() -> ModuleCallRequest {
        ModuleCallRequest {
            module_id: Row::MODULE.into(),
            wasm_hash: "f".repeat(64),
            trace_id: "trace".into(),
            entrypoint: "call".into(),
            input: Vec::new(),
            limits: ModuleLimits::default(),
            wasm_bytes: vec![1, 2, 3].into(),
        }
    }

    #[test]
    fn paid_input_matches_the_ordinary_wire_and_keeps_its_pool() {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        let baseline = memory.used();
        let stop = AtomicBool::new(false);
        let req = template();
        for data in [&[][..], &[0, 23, 24, 255][..], &[255; 256][..]] {
            let row = Row(data);
            let action = row.input();
            let expected = decision_guest::encode(&req, Row::VERSION, Row::ORIGIN, 42, &action);
            let paid = prepare(&mut ctx, &req, &row, &stop).unwrap();
            assert_eq!(paid.input, expected);
            assert!(std::sync::Arc::ptr_eq(&paid.wasm_bytes, &req.wasm_bytes));
            assert!(paid.uses_budget(&memory));
            assert!(paid.reserved_bytes() > paid.input.len());
            assert_eq!(memory.used(), baseline + paid.reserved_bytes());
            drop(paid);
            assert_eq!(memory.used(), baseline);
        }
    }

    #[test]
    fn input_preparation_does_not_escape_an_exhausted_pool() {
        let limit = 1 << 20;
        let memory = MemoryBudget::new(limit, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        let baseline = memory.used();
        let held = memory
            .reserve(limit - baseline, MemoryClass::Ordinary)
            .unwrap();
        let stop = AtomicBool::new(false);
        let result = prepare(&mut ctx, &template(), &Row(&[1]), &stop);
        assert!(matches!(
            result,
            Err(Failure::Budget(PaidRuleBudgetError::Control(_)))
        ));
        assert_eq!(memory.used(), limit);
        drop(held);
        assert_eq!(memory.used(), baseline);
    }

    #[test]
    fn rejects_wrong_binding_external_input_cancellation_and_oversize() {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        let baseline = memory.used();
        let stop = AtomicBool::new(false);
        let row = Row(&[1]);
        let mut req = template();
        req.module_id.push('x');
        assert!(matches!(
            prepare(&mut ctx, &req, &row, &stop),
            Err(Failure::Invalid)
        ));
        let mut req = template();
        req.input.push(0);
        assert!(matches!(
            prepare(&mut ctx, &req, &row, &stop),
            Err(Failure::Invalid)
        ));
        let req = template();
        stop.store(true, Ordering::Release);
        let cancelled = prepare(&mut ctx, &req, &row, &stop);
        let Err(Failure::Budget(PaidRuleBudgetError::Logical(kind))) = cancelled else {
            panic!("expected cancellation");
        };
        assert_eq!(kind, PortError::Cancelled);
        stop.store(false, Ordering::Release);
        assert!(prepare(&mut ctx, &req, &row, &stop).is_ok());
        assert_eq!(memory.used(), baseline);
        // The action fits, but its encoded bytes expand in the envelope.
        let large = vec![0; MAX_INPUT - 16];
        let result = prepare(&mut ctx, &req, &Row(&large), &stop);
        assert!(matches!(
            result,
            Err(Failure::Budget(PaidRuleBudgetError::Control(_)))
        ));
        assert_eq!(memory.used(), baseline);
        assert!(ctx.is_poisoned());
    }
}
