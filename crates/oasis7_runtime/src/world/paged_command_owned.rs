//! Concrete command constructors. A builder must outlive every child it emits
//! until finish transfers those children and their fee into one opaque owner.
use super::{Admitted, event_memory, json};
use crate::world::{
    capability_authorization_command_stage::TrustedCommandStage, paged_actions::PagedActionError,
};
use crate::{
    CapabilityAuthorizationAuditReceipt as Audit, CapabilityAuthorizationEvent,
    CapabilityAuthorizationNonceRecord, CapabilityBudgetAccount, CapabilityEffectReceiptLink,
    WorldError,
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, requested_btree_bytes};
use oasis7_wasm_abi::{
    CapabilityAudience, CapabilityGrantV2, CapabilityPresenter, CapabilitySubject,
};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use std::{collections::BTreeMap, mem::size_of};
type Result<T> = std::result::Result<T, PagedActionError>;

struct Credit {
    fee: MemoryReservation,
}
impl Credit {
    fn new<C: FnMut() -> bool>(bytes: usize, ctx: &mut ControlPageContext<'_, C>) -> Result<Self> {
        ctx.qualify_owned_control_allocations()?;
        Ok(Self {
            fee: ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?,
        })
    }
    fn pay<C: FnMut() -> bool>(
        &mut self,
        bytes: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        let mut fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        self.fee.merge(&mut fee).map_err(PagedActionError::Invalid)
    }
    fn text<C: FnMut() -> bool>(
        &mut self,
        text: &str,
        depth: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<String> {
        ctx.charge_work_at_depth(1, text.len() as u64, depth)?;
        self.pay(text.len(), ctx)?;
        Ok(text.to_owned())
    }
    fn json(&mut self, mut value: json::PaidCommandJson) -> Result<serde_json::Value> {
        self.fee
            .merge(&mut value.fee)
            .map_err(PagedActionError::Invalid)?;
        Ok(std::mem::take(&mut value.value))
    }
}
pub(super) struct AuditBuilder {
    credit: Credit,
}
impl AuditBuilder {
    pub(super) fn new<C: FnMut() -> bool>(ctx: &mut ControlPageContext<'_, C>) -> Result<Self> {
        Ok(Self {
            credit: Credit::new(size_of::<Audit>(), ctx)?,
        })
    }
    pub(super) fn text<C: FnMut() -> bool>(
        &mut self,
        value: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<String> {
        self.credit.text(value, 1, ctx)
    }
    pub(super) fn optional_text<C: FnMut() -> bool>(
        &mut self,
        value: Option<&str>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<String>> {
        match value {
            Some(value) => self.text(value, ctx).map(Some),
            None => {
                ctx.charge_work_at_depth(1, 0, 1)?;
                Ok(None)
            }
        }
    }
    pub(super) fn subject_json<C: FnMut() -> bool>(
        &mut self,
        value: &CapabilitySubject,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<serde_json::Value> {
        self.credit.json(json::subject_at_depth(value, 1, ctx)?)
    }
    pub(super) fn presenter_json<C: FnMut() -> bool>(
        &mut self,
        value: &CapabilityPresenter,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<serde_json::Value> {
        self.credit.json(json::presenter_at_depth(value, 1, ctx)?)
    }
    pub(super) fn audience_json<C: FnMut() -> bool>(
        &mut self,
        value: &CapabilityAudience,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<serde_json::Value> {
        self.credit.json(json::audience_at_depth(value, 1, ctx)?)
    }
    pub(super) fn finish(self, audit: Audit) -> Admitted<Audit> {
        Admitted::new(audit, self.credit.fee)
    }
}
pub(super) struct AuthorizationEventBuilder {
    credit: Credit,
}
impl AuthorizationEventBuilder {
    pub(super) fn new<C: FnMut() -> bool>(ctx: &mut ControlPageContext<'_, C>) -> Result<Self> {
        Ok(Self {
            credit: Credit::new(size_of::<CapabilityAuthorizationEvent>(), ctx)?,
        })
    }
    pub(super) fn text<C: FnMut() -> bool>(
        &mut self,
        value: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<String> {
        self.credit.text(value, 4, ctx)
    }
    pub(super) fn grant<C: FnMut() -> bool>(
        &mut self,
        value: &CapabilityGrantV2,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<CapabilityGrantV2> {
        let bytes = event_memory::grant(value, 4, ctx)?;
        self.credit.pay(bytes, ctx)?;
        Ok(value.clone())
    }
    pub(super) fn audit<C: FnMut() -> bool>(
        &mut self,
        value: &Audit,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Audit> {
        let bytes = event_memory::audit(value, 4, ctx)?;
        self.credit.pay(bytes, ctx)?;
        Ok(value.clone())
    }
    pub(super) fn budget<C: FnMut() -> bool>(
        &mut self,
        value: &CapabilityBudgetAccount,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<CapabilityBudgetAccount> {
        let bytes = event_memory::budget(value, 4, ctx)?;
        self.credit.pay(bytes, ctx)?;
        Ok(value.clone())
    }
    pub(super) fn nonce<C: FnMut() -> bool>(
        &mut self,
        value: &CapabilityAuthorizationNonceRecord,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<CapabilityAuthorizationNonceRecord> {
        let bytes = event_memory::nonce(value, 4, ctx)?;
        self.credit.pay(bytes, ctx)?;
        Ok(value.clone())
    }
    pub(super) fn context<C: FnMut() -> bool>(
        &mut self,
        value: &oasis7_agent_api::CapabilityInvocationContext,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<oasis7_agent_api::CapabilityInvocationContext> {
        let bytes = event_memory::context(value, 4, ctx)?;
        self.credit.pay(bytes, ctx)?;
        Ok(value.clone())
    }
    pub(super) fn links<C: FnMut() -> bool>(
        &mut self,
        value: &BTreeMap<String, CapabilityEffectReceiptLink>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<BTreeMap<String, CapabilityEffectReceiptLink>> {
        ctx.charge_work_at_depth(value.len() as u64, 0, 4)?;
        let mut bytes = requested_btree_bytes::<String, CapabilityEffectReceiptLink>(value.len())
            .ok_or(PagedActionError::Invalid("command links allocation"))?;
        for (
            key,
            CapabilityEffectReceiptLink {
                authorization_receipt_id,
            },
        ) in value
        {
            ctx.charge_work_at_depth(1, key.len() as u64, 5)?;
            ctx.charge_work_at_depth(1, authorization_receipt_id.len() as u64, 6)?;
            bytes = bytes
                .checked_add(key.len())
                .and_then(|n| n.checked_add(authorization_receipt_id.len()))
                .ok_or(PagedActionError::Invalid("command links allocation"))?;
        }
        self.credit.pay(bytes, ctx)?;
        Ok(value.clone())
    }
    pub(super) fn finish(self, value: CapabilityAuthorizationEvent) -> PaidAuthorizationEvent {
        PaidAuthorizationEvent {
            value: Some(value),
            fee: self.credit.fee,
        }
    }
}
pub(super) struct PaidAuthorizationEvent {
    value: Option<CapabilityAuthorizationEvent>,
    fee: MemoryReservation,
}
impl PaidAuthorizationEvent {
    pub(super) fn value(&self) -> &CapabilityAuthorizationEvent {
        self.value.as_ref().expect("paid authorization event")
    }

    pub(super) fn append(
        mut self,
        stage: &mut TrustedCommandStage<'_>,
    ) -> std::result::Result<u64, WorldError> {
        stage.merge_indexed_authorization_fee(&mut self.fee)?;
        stage.append_event(crate::WorldEventBody::CapabilityAuthorization(
            self.value.take().expect("paid authorization event"),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::capability_command_raw_publication_transaction_regressions::captured_command;
    use oasis7_formal_protocol::incremental_value::ValueIoBudget;
    use oasis7_proto::memory_budget::MemoryBudget;
    use oasis7_wasm_abi::CanonicalCborWorkV1;
    fn work() -> CanonicalCborWorkV1 {
        CanonicalCborWorkV1 {
            visits_remaining: 100_000_000,
            bytes_remaining: 1 << 36,
            max_depth: 64,
            max_map_keys: 4096,
            max_key_bytes: 1 << 20,
        }
    }
    fn quota() -> ValueIoBudget {
        ValueIoBudget {
            nodes_remaining: 10_000_000,
            read_bytes_remaining: 1 << 34,
            write_bytes_remaining: 1 << 34,
        }
    }
    #[test]
    fn owned_authorization_builder_copies_the_real_command_event_and_releases_partial_graphs() {
        let (_, original) = captured_command();
        let CapabilityAuthorizationEvent::CommandCommitted {
            budget_key,
            budget_before_remaining_units,
            budget_before_spent_units,
            state_hash_before,
            receipt_hash,
            budget_account,
            grant,
            nonce_key,
            nonce_record,
            receipt,
            effect_receipt_links,
        } = &original
        else {
            panic!("real command event");
        };
        let memory = MemoryBudget::new(32 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let baseline = memory.used();
        let mut builder = AuthorizationEventBuilder::new(&mut ctx).unwrap();
        let copy = CapabilityAuthorizationEvent::CommandCommitted {
            budget_key: builder.text(budget_key, &mut ctx).unwrap(),
            budget_before_remaining_units: *budget_before_remaining_units,
            budget_before_spent_units: *budget_before_spent_units,
            state_hash_before: builder.text(state_hash_before, &mut ctx).unwrap(),
            receipt_hash: builder.text(receipt_hash, &mut ctx).unwrap(),
            budget_account: builder.budget(budget_account, &mut ctx).unwrap(),
            grant: builder.grant(grant, &mut ctx).unwrap(),
            nonce_key: builder.text(nonce_key, &mut ctx).unwrap(),
            nonce_record: builder.nonce(nonce_record, &mut ctx).unwrap(),
            receipt: builder.audit(receipt, &mut ctx).unwrap(),
            effect_receipt_links: builder.links(effect_receipt_links, &mut ctx).unwrap(),
        };
        let paid = builder.finish(copy);
        assert_eq!(paid.value.as_ref().unwrap(), &original);
        assert!(memory.used() > size_of::<CapabilityAuthorizationEvent>());
        drop(paid);
        assert_eq!(memory.used(), baseline);
        let mut builder = AuthorizationEventBuilder::new(&mut ctx).unwrap();
        let grant_copy = builder.grant(grant, &mut ctx).unwrap();
        let held = memory.used();
        assert!(held > size_of::<CapabilityAuthorizationEvent>());
        drop(grant_copy);
        drop(builder);
        assert_eq!(memory.used(), baseline);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
    #[test]
    fn owned_audit_json_transfers_credit_and_rejects_depth_before_value_construction() {
        let (_, original) = captured_command();
        let CapabilityAuthorizationEvent::CommandCommitted { grant, .. } = original else {
            panic!("real command event");
        };
        let memory = MemoryBudget::new(32 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let baseline = memory.used();
        let mut builder = AuditBuilder::new(&mut ctx).unwrap();
        let text = builder.text(&"retained".repeat(1024), &mut ctx).unwrap();
        let subject = builder.subject_json(&grant.subject, &mut ctx).unwrap();
        let audience = builder.audience_json(&grant.audience, &mut ctx).unwrap();
        assert_eq!(subject, serde_json::to_value(&grant.subject).unwrap());
        assert_eq!(audience, serde_json::to_value(&grant.audience).unwrap());
        assert!(memory.used() >= size_of::<Audit>() + text.len());
        drop((text, subject, audience));
        drop(builder);
        assert_eq!(memory.used(), baseline);
        drop(ctx);
        assert_eq!(memory.used(), 0);
        let mut io = quota();
        let mut low = work();
        low.max_depth = 1;
        let mut ctx = ControlPageContext::new(&memory, &mut io, low, 1_000_000, || false).unwrap();
        let mut builder = AuditBuilder::new(&mut ctx).unwrap();
        let baseline = memory.used();
        assert!(builder.subject_json(&grant.subject, &mut ctx).is_err());
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), baseline);
        drop(builder);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}
