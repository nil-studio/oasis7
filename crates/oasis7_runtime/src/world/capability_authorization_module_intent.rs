//! Paid construction of one ordinary module effect intent.
//!
//! This preserves the original module-call order: reserve the intent id and
//! construct the complete intent before capability admission, then append the
//! policy record before returning either the intent or a paid policy denial.
//! Capability and policy views are explicit call-site inputs; this helper does
//! not fall back to the Stage's base World for either view.
use super::{
    CommandControl, IndexedCommandControl, ModuleBusinessErrorParts, ModulePreparationFailure,
    PaidModuleBusinessError, TrustedCommandStage, World, construct_module_business_error,
};
use crate::world::effect_event_stage::StageError;
use crate::world::paged_actions::PagedActionError;
use crate::{CapabilityGrant, PolicySet};
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};
use oasis7_proto::memory_budget::MemoryClass;
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, ControlPageError, EffectIntentParts, EffectOriginParts,
    OwnedTickEffectIntent, PolicyDecisionRecordParts, TickEventMeta, WorldEventBodyParts,
};
use oasis7_world_state::policy::{BorrowedPolicyDecision, PolicyDecision};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::mem::size_of;

const INTENT_ID_PREFIX: &str = "intent-";
const MAX_INTENT_SEQUENCE_TEXT_BYTES: usize = 20;

fn fatal<R, W, C>(
    io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    fallback: PagedActionError,
) -> PagedActionError
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    if let Some((error, fee)) = io.take_owned_failure() {
        return StageError::PaidWorld { error, _fee: fee }.into();
    }
    if let Some(error) = io.take_failure() {
        return error.into();
    }
    fallback
}

fn funded<R, W, C, T>(
    io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    operation: impl FnOnce(&mut ControlPageContext<'_, C>) -> Result<T, ControlPageError>,
) -> Result<T, PagedActionError>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    let result = io.with_control(|_, _, _, ctx| operation(ctx));
    match io.record(result) {
        Ok(value) => Ok(value),
        Err(_) => Err(fatal(
            io,
            PagedActionError::Invalid("paid module effect intent admission failed"),
        )),
    }
}

fn poison_business_construction_failure<R, W, C>(io: &IndexedCommandControl<'_, '_, '_, R, W, C>)
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    // The paid business-error constructor returns PagedActionError so it can
    // retain its typed cause. If that admission fails, poison the transaction
    // through the same control without recording a replacement `Poisoned`
    // marker over the constructor's specific error.
    let _ = io.with_control::<()>(|_, _, _, _| {
        Err(ControlPageError::Invalid(
            "paid module business error admission failed",
        ))
    });
}

fn latch_control_mismatch<R, W, C>(
    io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    reason: &'static str,
) where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    let result = io.with_control::<()>(|_, _, _, _| Err(ControlPageError::Invalid(reason)));
    let _ = io.record(result);
}

fn business_error<R, W, C>(
    io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    parts: ModuleBusinessErrorParts<'_>,
) -> Result<PaidModuleBusinessError, PagedActionError>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    let result = io.with_io(|_, _, _, ctx| construct_module_business_error(parts, ctx));
    match result {
        Ok(owner) => Ok(owner),
        Err(error) => {
            poison_business_construction_failure(io);
            Err(fatal(io, error))
        }
    }
}

fn capability_lookup_work<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    entries: usize,
    cap_ref: &str,
) -> Result<(), ControlPageError> {
    let levels = usize::BITS as usize - entries.leading_zeros() as usize;
    let comparisons = levels
        .checked_add(1)
        .and_then(|n| n.checked_mul(12))
        .ok_or(ControlPageError::Invalid("capability lookup work"))?;
    let lookup_bytes = cap_ref
        .len()
        .checked_mul(2)
        .and_then(|n| n.checked_mul(comparisons))
        .ok_or(ControlPageError::Invalid("capability lookup bytes"))?;
    ctx.charge_work(comparisons as u64, lookup_bytes as u64)
}

fn decide_policy<'a, C: FnMut() -> bool>(
    policies: &'a PolicySet,
    intent: &crate::EffectIntent,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<BorrowedPolicyDecision<'a>, ControlPageError> {
    for rule in &policies.rules {
        let bytes = rule
            .when
            .effect_kind
            .as_ref()
            .map_or(0, String::len)
            .checked_add(rule.when.cap_name.as_ref().map_or(0, String::len))
            .and_then(|n| n.checked_add(intent.kind.len()))
            .and_then(|n| n.checked_add(intent.cap_ref.len()))
            .ok_or(ControlPageError::Invalid("policy work size"))?;
        ctx.charge_work(1, bytes as u64)?;
        if rule.when.matches(intent) {
            return Ok(match &rule.decision {
                PolicyDecision::Allow => BorrowedPolicyDecision::Allow,
                PolicyDecision::Deny { reason } => BorrowedPolicyDecision::Deny(reason),
            });
        }
    }
    Ok(BorrowedPolicyDecision::Deny("default_deny"))
}

fn own_policy_decision<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    view: BorrowedPolicyDecision<'_>,
) -> Result<oasis7_proto::memory_budget::ReservedValue<PolicyDecision>, ControlPageError> {
    let reason_bytes = match view {
        BorrowedPolicyDecision::Allow => 0,
        BorrowedPolicyDecision::Deny(reason) => reason.len(),
    };
    ctx.charge_work(1, reason_bytes as u64)?;
    let bytes = size_of::<PolicyDecision>()
        .checked_add(reason_bytes)
        .ok_or(ControlPageError::Invalid("policy decision allocation"))?;
    let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    let decision = match view {
        BorrowedPolicyDecision::Allow => PolicyDecision::Allow,
        BorrowedPolicyDecision::Deny(reason) => PolicyDecision::Deny {
            reason: reason.to_owned(),
        },
    };
    Ok(fee.retain(decision))
}

impl TrustedCommandStage<'_> {
    /// Construct, authorize, and audit one ordinary module effect intent.
    ///
    /// `capabilities` and `policies` are the caller's explicit latest views.
    /// Intent sequence allocation and the complete owned intent precede all
    /// capability checks, matching the historical module-call builder. A
    /// policy decision is appended as DATA before a denied Business result is
    /// returned. This method never queues an effect.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::world) fn build_paid_module_effect_intent<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        capabilities: &BTreeMap<String, CapabilityGrant>,
        policies: &PolicySet,
        module_id: &str,
        kind: &str,
        params: &serde_json::Value,
        cap_ref: &str,
        maximum_intent_bytes: usize,
        maximum_event_bytes: usize,
    ) -> Result<
        OwnedTickEffectIntent,
        ModulePreparationFailure<PaidModuleBusinessError, PagedActionError>,
    >
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let mismatch = match self.control {
            CommandControl::Indexed(actual)
                if std::ptr::addr_eq(actual, io as &dyn super::CommandEffectBackend) =>
            {
                None
            }
            CommandControl::Indexed(_) => Some("ordinary module intent Stage control mismatch"),
            CommandControl::Hot(_) => Some("ordinary module intent Stage is not indexed"),
        };
        if let Some(reason) = mismatch {
            latch_control_mismatch(io, reason);
            return Err(ModulePreparationFailure::Fatal(fatal(
                io,
                PagedActionError::Invalid(reason),
            )));
        }

        // Preserve the source order: birth era is read before advancing the
        // rolling allocator, then the ID and complete intent are paid before
        // capability lookup can return a Business failure.
        let birth_era = self.next_effect_birth_era();
        let allocated = self.allocate_next_intent_seq();
        let maximum_id_bytes = INTENT_ID_PREFIX.len() + MAX_INTENT_SEQUENCE_TEXT_BYTES;
        let intent_id = funded(io, |ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, maximum_id_bytes as u64)?;
            let bytes = size_of::<String>()
                .checked_add(maximum_id_bytes)
                .ok_or(ControlPageError::Invalid("module intent id allocation"))?;
            let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
            let mut text = String::with_capacity(maximum_id_bytes);
            if text.capacity() != maximum_id_bytes {
                return Err(ControlPageError::Invalid(
                    "module intent id capacity changed",
                ));
            }
            text.push_str(INTENT_ID_PREFIX);
            write!(&mut text, "{allocated}")
                .map_err(|_| ControlPageError::Invalid("module intent id format"))?;
            Ok(fee.retain(text))
        })
        .map_err(ModulePreparationFailure::Fatal)?;

        let intent = funded(io, |ctx| {
            ctx.construct_tick_effect_intent(
                EffectIntentParts {
                    birth_era: &birth_era,
                    intent_id: intent_id.as_str(),
                    kind,
                    params,
                    cap_ref,
                    origin: EffectOriginParts::Module { module_id },
                },
                maximum_intent_bytes,
            )
        })
        .map_err(ModulePreparationFailure::Fatal)?;
        drop(intent_id);

        funded(io, |ctx| {
            capability_lookup_work(ctx, capabilities.len(), cap_ref)
        })
        .map_err(ModulePreparationFailure::Fatal)?;
        let Some(grant) = capabilities.get(cap_ref) else {
            let error = business_error(io, ModuleBusinessErrorParts::CapabilityMissing { cap_ref })
                .map_err(ModulePreparationFailure::Fatal)?;
            return Err(ModulePreparationFailure::Business(error));
        };
        if grant.is_expired(self.now) {
            let error = business_error(io, ModuleBusinessErrorParts::CapabilityExpired { cap_ref })
                .map_err(ModulePreparationFailure::Fatal)?;
            return Err(ModulePreparationFailure::Business(error));
        }

        let allowed = funded(io, |ctx| {
            for allowed in &grant.effect_kinds {
                let bytes = allowed
                    .len()
                    .checked_add(kind.len())
                    .ok_or(ControlPageError::Invalid("capability work size"))?;
                ctx.charge_work(1, bytes as u64)?;
            }
            Ok(grant.allows(kind))
        })
        .map_err(ModulePreparationFailure::Fatal)?;
        if !allowed {
            let error = business_error(
                io,
                ModuleBusinessErrorParts::CapabilityNotAllowed { cap_ref, kind },
            )
            .map_err(ModulePreparationFailure::Fatal)?;
            return Err(ModulePreparationFailure::Business(error));
        }

        let decision = funded(io, |ctx| decide_policy(policies, intent.intent(), ctx))
            .map_err(ModulePreparationFailure::Fatal)?;
        let owned_decision = funded(io, |ctx| own_policy_decision(ctx, decision))
            .map_err(ModulePreparationFailure::Fatal)?;
        let origin_kind = crate::OriginKind::from_origin(&intent.intent().origin);
        let (event_id, _, _) =
            World::preview_next_event_id(self.next_event_id, self.next_event_id_era);
        let now = self.now;
        let policy_event = funded(io, |ctx| {
            ctx.construct_tick_event_parts(
                TickEventMeta {
                    id: event_id,
                    time: now,
                    caused_by: None,
                },
                WorldEventBodyParts::PolicyDecisionRecorded(PolicyDecisionRecordParts {
                    intent_id: &intent.intent().intent_id,
                    decision: &owned_decision,
                    effect_kind: &intent.intent().kind,
                    cap_ref: &intent.intent().cap_ref,
                    origin_kind: &origin_kind,
                }),
                maximum_event_bytes,
            )
        })
        .map_err(ModulePreparationFailure::Fatal)?;
        self.append_indexed_module_event(io, policy_event)
            .map_err(ModulePreparationFailure::Fatal)?;

        match decision {
            BorrowedPolicyDecision::Allow => Ok(intent),
            BorrowedPolicyDecision::Deny(reason) => {
                let error = business_error(
                    io,
                    ModuleBusinessErrorParts::PolicyDenied {
                        intent_id: &intent.intent().intent_id,
                        reason,
                    },
                )
                .map_err(ModulePreparationFailure::Fatal)?;
                Err(ModulePreparationFailure::Business(error))
            }
        }
    }
}

#[cfg(test)]
#[path = "capability_authorization_module_intent_tests.rs"]
mod tests;
