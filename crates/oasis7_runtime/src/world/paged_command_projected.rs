//! The original projected-commit checks shared by Hot and the paid Cold frame.
//! No proposal, root or DATA predicate here grants execution or recovery rights.
use super::*;
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use crate::world::capability_authorization_events::{
    HotRawCommandWork, IndexedRawCommandWork, RawCommandWork, RawHash, RawJson,
};
use crate::world::paged_actions::{PagedActionError, commands::authorization};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};

pub(in crate::world) struct ProjectedCommandInput<'a, 'world> {
    pub budget_key: &'a str,
    pub budget_before: i64,
    pub budget_before_spent: i64,
    pub receipt: &'a CapabilityAuthorizationAuditReceipt,
    pub budget_account: &'a CapabilityBudgetAccount,
    pub grant: &'a CapabilityGrantV2,
    pub nonce_key: &'a str,
    pub nonce_record: &'a CapabilityAuthorizationNonceRecord,
    pub effect_receipt_links: &'a BTreeMap<String, CapabilityEffectReceiptLink>,
    pub staged: &'a TrustedCommandStage<'world>,
    pub staged_context: Option<(&'a str, &'a oasis7_agent_api::CapabilityInvocationContext)>,
}
fn presenter_matches<K: RawCommandWork>(
    ops: &mut K,
    presenter: &oasis7_wasm_abi::CapabilityPresenter,
    expected: Option<&serde_json::Value>,
) -> Result<bool, K::Error> {
    let value = ops.presenter(presenter)?;
    ops.json_eq(value.value(), expected.unwrap_or(&serde_json::Value::Null))
}
pub(super) fn validate_hot(
    world: &World,
    input: &ProjectedCommandInput<'_, '_>,
) -> Result<(), WorldError> {
    validate(
        world,
        &authorization::read_view::CommandReadView::base(world),
        input,
        &mut HotRawCommandWork,
        |stage| stage.state_hash(),
        |_, id| input.staged.effect_is_durable(id),
    )
}
impl World {
    pub(in crate::world) fn validate_indexed_projected_command_commit<R, W, C>(
        &self,
        control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        input: &ProjectedCommandInput<'_, '_>,
        maximum_original: usize,
    ) -> Result<(), PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.validate_indexed_projected_command_in_view(
            &authorization::read_view::CommandReadView::base(self),
            control,
            input,
            maximum_original,
        )
    }
    pub(in crate::world) fn validate_indexed_projected_command_in_view<R, W, C>(
        &self,
        view: &authorization::read_view::CommandReadView<'_>,
        control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        input: &ProjectedCommandInput<'_, '_>,
        maximum_original: usize,
    ) -> Result<(), PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        // Meter the actual borrowed fields before the original comparisons.
        // The returned heap estimates are not allocations or clone credit.
        control.with_io(|_, _, _, ctx| {
            for _ in 0..3 {
                let _ = authorization::command_grant_allocation(input.grant, 4, ctx)?;
                let _ = authorization::command_audit_allocation(input.receipt, 4, ctx)?;
                let _ = authorization::command_budget_allocation(input.budget_account, 4, ctx)?;
                let _ = authorization::command_nonce_allocation(input.nonce_record, 4, ctx)?;
                ctx.charge_work(
                    2,
                    input
                        .budget_key
                        .len()
                        .checked_add(input.nonce_key.len())
                        .ok_or(PagedActionError::Invalid("projected command width"))?
                        as u64,
                )?;
            }
            ctx.charge_work(128, 0)?;
            Ok::<_, PagedActionError>(())
        })?;
        let mut ops = IndexedRawCommandWork::new(control, maximum_original)?;
        validate(
            self,
            view,
            input,
            &mut ops,
            |stage| {
                stage
                    .indexed_state_hash(control)
                    .map_err(PagedActionError::from)
            },
            |ops, id| ops.durable(self, id),
        )
    }
}
fn validate<K: RawCommandWork>(
    world: &World,
    view: &authorization::read_view::CommandReadView<'_>,
    input: &ProjectedCommandInput<'_, '_>,
    ops: &mut K,
    mut state_hash: impl FnMut(&TrustedCommandStage<'_>) -> Result<K::Hash, K::Error>,
    mut durable: impl FnMut(&mut K, &str) -> Result<bool, K::Error>,
) -> Result<(), K::Error> {
    let ProjectedCommandInput {
        budget_key,
        budget_before,
        budget_before_spent,
        receipt,
        budget_account,
        grant,
        nonce_key,
        nonce_record,
        effect_receipt_links,
        staged,
        staged_context,
    } = *input;
    ops.budget_account(budget_account)?;
    if budget_account.reserved_units != 0
        || ops.budget_key(budget_account)?.text() != budget_key
        || budget_account.subject != grant.subject
        || budget_account.grant_id != grant.grant_id
        || budget_before < 0
        || budget_before_spent < 0
    {
        return Err(ops.denied("capability command budget binding is invalid"));
    }
    if receipt.budget_before != budget_before
        || receipt.budget_after != Some(budget_account.remaining_units)
        || budget_account.spent_units < budget_before_spent
        || budget_account.remaining_units
            != budget_before.saturating_sub(budget_account.spent_units - budget_before_spent)
    {
        return Err(ops.denied("capability command budget transition is invalid"));
    }
    for count in view.budget_reads().into_iter().flatten() {
        ops.lookup(count, budget_key)?;
    }
    if let Some(existing) = view.budget(budget_key)
        && existing != budget_account
        && (existing.remaining_units != budget_before
            || existing.reserved_units != 0
            || existing.spent_units != budget_before_spent)
    {
        return Err(ops.denied("capability command budget predecessor is invalid"));
    }
    if nonce_record.state != "committed"
        || nonce_record.request_hash.trim().is_empty()
        || nonce_record.outcome_hash.trim().is_empty()
        || nonce_record.committed_receipt_id.as_deref() != Some(receipt.receipt_id.as_str())
        || nonce_record.request_hash != receipt.canonical_request_hash
        || nonce_record.outcome_hash != receipt.canonical_result_hash
    {
        return Err(ops.denied("capability command nonce journal record is invalid"));
    }
    let response_nonce = receipt
        .response_nonce
        .as_deref()
        .ok_or_else(|| ops.denied("capability command receipt nonce is required"))?;
    if ops.nonce_key(grant, response_nonce)?.text() != nonce_key {
        return Err(ops.denied("capability command nonce key is not canonical"));
    }
    let context_key = ops.context_key(grant.grant_id.as_str(), response_nonce)?;
    for count in view.context_reads().into_iter().flatten() {
        ops.lookup(count, context_key.text())?;
        ops.lookup(count, &grant.grant_id)?;
    }
    let context = view
        .context(context_key.text())
        .or_else(|| {
            staged_context
                .filter(|(k, _)| *k == context_key.text())
                .map(|(_, c)| c)
        })
        .or_else(|| view.context(&grant.grant_id))
        .ok_or_else(|| ops.denied("capability command invocation context is missing"))?;
    ops.read_context(context)?;
    if context.grant_id != grant.grant_id
        || context.subject != grant.subject
        || context.audience != grant.audience
        || context.module_id != grant.scope.module_id
        || context.module_version != grant.scope.module_version
        || context.response_nonce != response_nonce
        || !presenter_matches(ops, &context.presenter, receipt.presenter.as_ref())?
        || context.catalog_snapshot_id.as_str()
            != receipt.catalog_snapshot_id.as_deref().unwrap_or_default()
    {
        return Err(ops.denied("capability command receipt invocation context binding is invalid"));
    }
    let is_hash =
        |value: &str| value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit());
    if receipt.grant_id.as_deref() != Some(grant.grant_id.as_str())
        || receipt.authorization_nonce_key_hash.as_deref() != Some(nonce_key)
        || receipt.decision != "accepted"
        || receipt.receipt_id.trim().is_empty()
        || receipt.canonical_request_hash.trim().is_empty()
        || receipt.canonical_result_hash.trim().is_empty()
        || !ops.subject_matches(&receipt.subject, &grant.subject)?
        || !ops.audience_matches(&receipt.audience, &grant.audience)?
        || receipt.presenter.is_none()
        || receipt.scope_hash != ops.hash(&grant.scope, "scope hash")?.text()
        || receipt.module_id.as_deref() != Some(grant.scope.module_id.as_str())
        || receipt.module_version.as_deref() != Some(grant.scope.module_version.as_str())
        || receipt
            .catalog_snapshot_id
            .as_deref()
            .is_none_or(str::is_empty)
        || receipt.state_hash_before.trim().is_empty()
        || receipt
            .state_hash_after
            .as_deref()
            .is_none_or(str::is_empty)
        || !is_hash(receipt.state_hash_before.as_str())
        || !is_hash(receipt.state_hash_after.as_deref().unwrap_or_default())
        || !is_hash(receipt.canonical_request_hash.as_str())
        || !is_hash(receipt.canonical_result_hash.as_str())
    {
        return Err(ops.denied("capability command receipt journal binding is invalid"));
    }
    ops.lookup(
        world.capability_revocation_state.authority_records.len(),
        &grant.issuer.issuer_id,
    )?;
    let authority = world
        .capability_revocation_state
        .authority_records
        .get(&grant.issuer.issuer_id)
        .ok_or_else(|| ops.denied("capability command receipt issuer authority is missing"))?;
    if receipt.branch_id != authority.branch_id
        || receipt.finality_epoch != authority.finality_epoch
        || receipt.finality_status != "verified"
        || receipt.finality_block_hash.as_deref() != Some(authority.finality_block_hash.as_str())
    {
        return Err(ops.denied("capability command receipt finality binding is invalid"));
    }
    let manifest_hash = ops.manifest_hash(world, grant.scope.module_id.as_str())?;
    let state_hash_after = state_hash(staged)?;
    if receipt.manifest_hash.as_deref() != Some(manifest_hash.text())
        || receipt.state_hash_after.as_deref() != Some(state_hash_after.text())
    {
        return Err(ops.denied("capability command receipt state or manifest hash is invalid"));
    }
    if receipt.world_head_before > staged.current_head()
        || receipt.world_head_after != Some(staged.next_event_id())
        || receipt.world_head_before >= staged.next_event_id()
    {
        return Err(ops.denied("capability command receipt journal head binding is invalid"));
    }
    let encoded_grant = ops.grant(grant)?;
    for count in view.grant_reads().into_iter().flatten() {
        ops.lookup(count, &grant.grant_id)?;
    }
    if let Some(existing) = view.grant(&grant.grant_id)
        && !ops.json_eq(existing, encoded_grant.value())?
    {
        return Err(ops.denied("immutable grant body changed"));
    }
    for count in view.nonce_reads().into_iter().flatten() {
        ops.lookup(count, nonce_key)?;
    }
    if let Some(existing) = view.nonce(nonce_key)
        && existing != nonce_record
    {
        return Err(ops.denied("capability nonce journal record changed"));
    }
    for count in view.audit_reads().into_iter().flatten() {
        ops.lookup(count, &receipt.receipt_id)?;
    }
    if let Some(existing) = view.audit(&receipt.receipt_id)
        && existing != receipt
    {
        return Err(ops.denied("capability authorization receipt changed"));
    }
    for count in view.budget_reads().into_iter().flatten() {
        ops.lookup(count, budget_key)?;
    }
    if let Some(existing) = view.budget(budget_key)
        && (existing.remaining_units < budget_account.remaining_units
            || existing.spent_units > budget_account.spent_units)
    {
        return Err(ops.denied("capability budget journal transition regressed"));
    }
    for (intent_id, link) in effect_receipt_links {
        ops.link_binding(intent_id, link, &receipt.receipt_id)?;
        if intent_id.trim().is_empty() || link.authorization_receipt_id != receipt.receipt_id {
            return Err(ops.denied("capability effect receipt journal binding is invalid"));
        }
        let effect_is_durable = durable(ops, intent_id)?;
        if !effect_is_durable {
            return Err(
                ops.denied("capability authorization-linked effect is missing from durable queues")
            );
        }
        if !ops.link_unchanged(world, intent_id, link)? {
            return Err(ops.denied("capability effect receipt link changed"));
        }
    }
    Ok(())
}
