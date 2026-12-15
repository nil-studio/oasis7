//! One retained ordinary charge for the activation plan and its owned fields.
use super::*;
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use oasis7_wasm_abi::rule_plan::decode_rule_plan_with_admission_v1;

pub(super) fn decode<C: FnMut() -> bool>(
    body: &[u8],
    bounds: RuleWireBoundsV1,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<RulePlanV1>> {
    ctx.contribute(|ctx| {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, body.len() as u64)?;
        let mut fee = ctx
            .memory_budget()
            .reserve(size_of::<RulePlanV1>(), MemoryClass::Ordinary)?;
        let mut stopped = None;
        let plan = decode_rule_plan_with_admission_v1(body, bounds, |bytes| {
            let result: Result<()> = (|| {
                ctx.charge_work(1, bytes as u64)?;
                if bytes == 0 {
                    return Ok(());
                }
                let mut next = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
                fee.merge(&mut next).map_err(Invalid)
            })();
            stopped = result.err();
            stopped.is_none()
        });
        // ABI Bounds includes a host refusal. Preserve the original control
        // error; a malformed plan must never mask cancellation or exhaustion.
        if let Some(error) = stopped {
            return Err(error);
        }
        Ok(fee.retain(plan.map_err(|_| Invalid("unsupported rule plan body"))?))
    })
}
