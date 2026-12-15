//! Borrowed command-prefix reads. This view owns no World or authorization graph.
use super::*;
use oasis7_formal_protocol::{
    incremental_execution::ExecutionTransaction, incremental_state::MerkleNodeReader,
    incremental_value::ValueNodeReader,
};
use oasis7_world_state::commitment_envelope::AuthorizationRootCommitmentView;
use oasis7_world_state::control_page_cbor::{
    MixedCommandAuthorizationOverlay, ReceiptClosure, StageS1AuthorizationOverlay,
    indexed_effect_authorization_root, indexed_mixed_authorization_root,
    indexed_stage_s1_authorization_root,
};
use oasis7_world_state::session_delegation::SessionAuthorityPrefix;

/// A borrowed DATA prefix of the private mixed frame, not an execution fact.
#[derive(Clone, Copy)]
pub(in crate::world) struct CommandPrefix<'a> {
    pub(in crate::world) updates: &'a CommandAuthorizationUpdates,
    pub(in crate::world) root: &'a str,
    pub(in crate::world) closures: &'a [&'a ReceiptClosure],
}
/// Latest accepted replacements belong to the paid frame. A missing replacement
/// always falls through to the unique owner's unchanged base value.
pub(in crate::world) struct CommandReadView<'a> {
    pub(in crate::world) base: &'a World,
    pub(super) updates: Option<&'a CommandAuthorizationUpdates>,
    pub(in crate::world) head: u64,
    pub(in crate::world) expected_root: &'a str,
    pub(in crate::world) closures: &'a [&'a ReceiptClosure],
    pub(in crate::world) stage:
        Option<&'a crate::world::capability_authorization_command_stage::TrustedCommandStage<'a>>,
}
#[derive(Default)]
pub(in crate::world) struct CommandAuthorizationUpdates {
    pub(super) grants: BTreeMap<String, Update<Value>>,
    pub(super) nonces: BTreeMap<String, Update<CapabilityAuthorizationNonceRecord>>,
    pub(super) budgets: BTreeMap<String, Update<CapabilityBudgetAccount>>,
    pub(super) audits: BTreeMap<String, Update<CapabilityAuthorizationAuditReceipt>>,
    pub(super) contexts: BTreeMap<String, Update<CapabilityInvocationContext>>,
    pub(super) safe_alternatives: BTreeMap<String, Update<Value>>,
    structure: [LatestMapFee; 6],
}
pub(super) struct FinalAuthorizationUpdates {
    pub(super) safe_alternatives: Option<Updates<Value>>,
    pub(super) grants: Option<Updates<Value>>,
    pub(super) nonces: Option<Updates<CapabilityAuthorizationNonceRecord>>,
    pub(super) budgets: Option<Updates<CapabilityBudgetAccount>>,
    pub(super) audits: Option<Updates<CapabilityAuthorizationAuditReceipt>>,
    pub(super) contexts: Option<Updates<CapabilityInvocationContext>>,
    pub(super) audit_count: usize,
}
fn final_updates<V, C: FnMut() -> bool>(
    map: BTreeMap<String, Update<V>>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<Updates<V>>, PagedActionError> {
    let count = map.len();
    let height = (usize::BITS - count.max(1).leading_zeros()) as usize;
    ctx.charge_work(add(add(mul(count, 2)?, height)?, 1)? as u64, 0)?;
    if count == 0 {
        return Ok(None);
    }
    let mut result = Updates::new(count, ctx)?;
    for (key, mut value) in map {
        if !value.key.is_empty() {
            return Err(PagedActionError::Invalid("mixed latest key carrier"));
        }
        value.key = key;
        result.push(value)?;
    }
    Ok(Some(result))
}
#[derive(Default)]
pub(super) struct LatestMapFee {
    bytes: usize,
    fee: Option<MemoryReservation>,
}
impl LatestMapFee {
    pub(super) fn uses_budget(&self, memory: &oasis7_proto::memory_budget::MemoryBudget) -> bool {
        match &self.fee {
            Some(fee) => fee.uses_budget(memory) && fee.bytes() >= self.bytes,
            None => self.bytes == 0,
        }
    }
}
impl CommandAuthorizationUpdates {
    pub(super) fn replace_safe<C: FnMut() -> bool>(
        &mut self,
        row: Update<Value>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        latest(
            &mut self.safe_alternatives,
            &mut self.structure[5],
            row,
            ctx,
        )
    }
    pub(super) fn into_updates<C: FnMut() -> bool>(
        mut self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<FinalAuthorizationUpdates, PagedActionError> {
        let audit_count = self.audits.len();
        // Keep self.structure alive while each real source tree is consumed.
        // On any error, remaining maps drop before these node reservations.
        let grants = final_updates(std::mem::take(&mut self.grants), ctx)?;
        let nonces = final_updates(std::mem::take(&mut self.nonces), ctx)?;
        let budgets = final_updates(std::mem::take(&mut self.budgets), ctx)?;
        let audits = final_updates(std::mem::take(&mut self.audits), ctx)?;
        let contexts = final_updates(std::mem::take(&mut self.contexts), ctx)?;
        let safe_alternatives = final_updates(std::mem::take(&mut self.safe_alternatives), ctx)?;
        Ok(FinalAuthorizationUpdates {
            safe_alternatives,
            grants,
            nonces,
            budgets,
            audits,
            contexts,
            audit_count,
        })
    }
    pub(super) fn merge<C: FnMut() -> bool>(
        &mut self,
        values: CommandAuthorizationValues,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        let CommandAuthorizationValues {
            grant,
            nonce,
            budget,
            audit,
            context,
        } = values;
        latest(&mut self.grants, &mut self.structure[0], grant, ctx)?;
        latest(&mut self.nonces, &mut self.structure[1], nonce, ctx)?;
        latest(&mut self.budgets, &mut self.structure[2], budget, ctx)?;
        latest(&mut self.audits, &mut self.structure[3], audit, ctx)?;
        if let Some(context) = context {
            latest(&mut self.contexts, &mut self.structure[4], context, ctx)?;
        }
        Ok(())
    }
}
pub(super) fn latest<V, C: FnMut() -> bool>(
    target: &mut BTreeMap<String, Update<V>>,
    retained: &mut LatestMapFee,
    mut update: Update<V>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), PagedActionError> {
    ctx.qualify_owned_control_allocations()?;
    if !update.fee.uses_budget(ctx.memory_budget())
        || !update._key_fee.uses_budget(ctx.memory_budget())
    {
        return Err(PagedActionError::Invalid("mixed authorization update pool"));
    }
    let comparisons = tree_comparisons(add(target.len(), 1)?, 3)?;
    ctx.charge_work(
        comparisons as u64,
        mul(mul(comparisons, update.key.len())?, 2)? as u64,
    )?;
    let count = add(target.len(), usize::from(!target.contains_key(&update.key)))?;
    let bytes = requested_btree_bytes::<String, Update<V>>(count)
        .ok_or(PagedActionError::Invalid("mixed authorization tree"))?;
    if bytes > retained.bytes {
        let mut added = ctx
            .memory_budget()
            .reserve(bytes - retained.bytes, MemoryClass::Ordinary)?;
        if let Some(fee) = &mut retained.fee {
            fee.merge(&mut added).map_err(PagedActionError::Invalid)?;
        } else {
            retained.fee = Some(added);
        }
        retained.bytes = bytes;
    }
    // std insert retains an old key. Remove the old physical entry first so
    // its key and V die before the associated fee; the incoming paid key is
    // then the one actually owned by the latest map.
    drop(target.remove_entry(&update.key));
    let key = std::mem::take(&mut update.key);
    target.insert(key, update);
    Ok(())
}
struct BorrowedUpdates<'a, V> {
    values: Vec<(&'a str, &'a V)>,
    _fee: MemoryReservation,
}
fn borrowed_updates<'a, V, C: FnMut() -> bool>(
    map: &'a BTreeMap<String, Update<V>>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<BorrowedUpdates<'a, V>, PagedActionError> {
    let count = map.len();
    let height = (usize::BITS - count.max(1).leading_zeros()) as usize;
    ctx.charge_work(add(add(mul(count, 2)?, height)?, 1)? as u64, 0)?;
    let bytes = add(
        size_of::<Vec<(&str, &V)>>(),
        mul(count, size_of::<(&str, &V)>())?,
    )?;
    let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    let mut values = Vec::with_capacity(count);
    if values.capacity() != count {
        return Err(PagedActionError::Invalid(
            "mixed authorization references capacity",
        ));
    }
    for (key, update) in map {
        values.push((key.as_str(), &update.value));
    }
    Ok(BorrowedUpdates { values, _fee: fee })
}
impl<'a> CommandReadView<'a> {
    pub(in crate::world) fn base(base: &'a World) -> Self {
        Self {
            base,
            updates: None,
            stage: None,
            head: base.journal.events.last().map_or(0, |event| event.id),
            expected_root: &base.capability_authorization_root,
            closures: &[],
        }
    }
    pub(in crate::world) fn staged(
        base: &'a World,
        stage: Option<
            &'a crate::world::capability_authorization_command_stage::TrustedCommandStage<'a>,
        >,
        prefix: Option<CommandPrefix<'a>>,
    ) -> Self {
        Self {
            base,
            updates: prefix.map(|p| p.updates),
            expected_root: prefix.map_or(&base.capability_authorization_root, |p| p.root),
            closures: prefix.map_or(&[], |p| p.closures),
            head: stage.map_or_else(
                || base.journal.events.last().map_or(0, |event| event.id),
                |stage| stage.current_head(),
            ),
            stage,
        }
    }
    pub(in crate::world) fn root<R: MerkleNodeReader + ValueNodeReader, C: FnMut() -> bool>(
        &self,
        tx: &ExecutionTransaction<'_, R>,
        source: &R,
        ctx: &mut ControlPageContext<'_, C>,
        maximum: usize,
    ) -> Result<[u8; 32], PagedActionError> {
        self.root_with_session_prefix(tx, source, ctx, None, maximum)
    }

    pub(super) fn root_with_session_prefix<'b, R, C>(
        &'b self,
        tx: &ExecutionTransaction<'_, R>,
        source: &R,
        ctx: &mut ControlPageContext<'_, C>,
        sessions: Option<&SessionAuthorityPrefix<'b, 'b>>,
        maximum: usize,
    ) -> Result<[u8; 32], PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        C: FnMut() -> bool,
    {
        let base = self.base;
        let view = AuthorizationRootCommitmentView {
            grants: &base.capability_grants_v2,
            revocation: &base.capability_revocation_state,
            invocation_contexts: &base.capability_invocation_contexts,
            budget_accounts: &base.capability_budget_accounts,
            nonce_records: &base.capability_nonce_records,
            receipts: &base.capability_authorization_receipts,
            effect_receipt_links: &base.capability_effect_receipt_links,
        };
        let Some(updates) = self.updates else {
            if let Some(sessions) = sessions {
                return Ok(indexed_stage_s1_authorization_root(
                    tx,
                    source,
                    ctx,
                    &view,
                    &StageS1AuthorizationOverlay {
                        session_prefix: sessions,
                        commands: None,
                        closures: self.closures,
                    },
                    maximum,
                )?);
            }
            return Ok(indexed_effect_authorization_root(
                tx,
                source,
                ctx,
                &view,
                self.closures,
                maximum,
            )?);
        };
        let grants = borrowed_updates(&updates.grants, ctx)?;
        let nonces = borrowed_updates(&updates.nonces, ctx)?;
        let budgets = borrowed_updates(&updates.budgets, ctx)?;
        let audits = borrowed_updates(&updates.audits, ctx)?;
        let contexts = borrowed_updates(&updates.contexts, ctx)?;
        let safe = borrowed_updates(&updates.safe_alternatives, ctx)?;
        let overlay = MixedCommandAuthorizationOverlay {
            safe_alternatives: &safe.values,
            grants: &grants.values,
            nonces: &nonces.values,
            budgets: &budgets.values,
            audits: &audits.values,
            contexts: &contexts.values,
        };
        if let Some(sessions) = sessions {
            return Ok(indexed_stage_s1_authorization_root(
                tx,
                source,
                ctx,
                &view,
                &StageS1AuthorizationOverlay {
                    session_prefix: sessions,
                    commands: Some(&overlay),
                    closures: self.closures,
                },
                maximum,
            )?);
        }
        Ok(indexed_mixed_authorization_root(
            tx,
            source,
            ctx,
            &view,
            &overlay,
            self.closures,
            maximum,
        )?)
    }
    pub(in crate::world) fn nonce(&self, key: &str) -> Option<&CapabilityAuthorizationNonceRecord> {
        self.updates
            .and_then(|u| u.nonces.get(key))
            .map(|v| &v.value)
            .or_else(|| self.base.capability_nonce_records.get(key))
    }
    pub(in crate::world) fn audit(
        &self,
        key: &str,
    ) -> Option<&CapabilityAuthorizationAuditReceipt> {
        self.updates
            .and_then(|u| u.audits.get(key))
            .map(|v| &v.value)
            .or_else(|| self.base.capability_authorization_receipts.get(key))
    }
    pub(in crate::world) fn paid_closure<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&ReceiptClosure>, PagedActionError> {
        let comparisons = tree_comparisons(self.closures.len(), 1)?;
        ctx.charge_work(
            comparisons as u64,
            mul(mul(comparisons, key.len())?, 2)? as u64,
        )?;
        Ok(self
            .closures
            .binary_search_by(|c| c.receipt_id.as_str().cmp(key))
            .ok()
            .map(|i| self.closures[i]))
    }
    pub(in crate::world) fn paid_audit<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&CapabilityAuthorizationAuditReceipt>, PagedActionError> {
        for count in self.audit_reads().into_iter().flatten() {
            let comparisons = tree_comparisons(count, 1)?;
            ctx.charge_work(
                comparisons as u64,
                mul(mul(comparisons, key.len())?, 2)? as u64,
            )?;
        }
        Ok(self.audit(key))
    }
    pub(in crate::world) fn budget(&self, key: &str) -> Option<&CapabilityBudgetAccount> {
        self.updates
            .and_then(|u| u.budgets.get(key))
            .map(|v| &v.value)
            .or_else(|| self.base.capability_budget_accounts.get(key))
    }
    pub(in crate::world) fn context(&self, key: &str) -> Option<&CapabilityInvocationContext> {
        self.updates
            .and_then(|u| u.contexts.get(key))
            .map(|v| &v.value)
            .or_else(|| self.base.capability_invocation_contexts.get(key))
    }
    pub(in crate::world) fn grant(&self, key: &str) -> Option<&Value> {
        self.updates
            .and_then(|u| u.grants.get(key))
            .map(|v| &v.value)
            .or_else(|| self.base.capability_grants_v2.get(key))
    }
    // Each layer is a separate actual BTree search. Callers charge each
    // layer before using a getter; log(base + updates) is not a bound on both.
    pub(in crate::world) fn grant_reads(&self) -> [Option<usize>; 2] {
        [
            Some(self.base.capability_grants_v2.len()),
            self.updates.map(|u| u.grants.len()),
        ]
    }
    pub(in crate::world) fn nonce_reads(&self) -> [Option<usize>; 2] {
        [
            Some(self.base.capability_nonce_records.len()),
            self.updates.map(|u| u.nonces.len()),
        ]
    }
    pub(in crate::world) fn audit_reads(&self) -> [Option<usize>; 2] {
        [
            Some(self.base.capability_authorization_receipts.len()),
            self.updates.map(|u| u.audits.len()),
        ]
    }
    pub(in crate::world) fn budget_reads(&self) -> [Option<usize>; 2] {
        [
            Some(self.base.capability_budget_accounts.len()),
            self.updates.map(|u| u.budgets.len()),
        ]
    }
    pub(in crate::world) fn context_reads(&self) -> [Option<usize>; 2] {
        [
            Some(self.base.capability_invocation_contexts.len()),
            self.updates.map(|u| u.contexts.len()),
        ]
    }
}
