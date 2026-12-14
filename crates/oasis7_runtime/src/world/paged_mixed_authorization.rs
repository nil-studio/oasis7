//! One final map skeleton and audit-field ledger for the mixed prefix.
use super::read_view::{CommandAuthorizationUpdates, FinalAuthorizationUpdates};
use super::*;
use crate::world::paged_actions::effects::{
    PreparedAuditBatch, ReadyAuditBatch, ReadyMixedReceiptChanges, ReceiptFrameState,
};

pub(super) struct MixedAuthorizationInput {
    pub(super) updates: CommandAuthorizationUpdates,
    pub(super) root: Option<OwnedRoot>,
    pub(super) closures: Option<ReceiptFrameState>,
}
#[derive(Default)]
struct Fields {
    safe_alternatives: Option<PreparedMap<Value>>,
    grants: Option<PreparedMap<Value>>,
    nonces: Option<PreparedMap<CapabilityAuthorizationNonceRecord>>,
    budgets: Option<PreparedMap<CapabilityBudgetAccount>>,
    audits: Option<PreparedMap<CapabilityAuthorizationAuditReceipt>>,
    contexts: Option<PreparedMap<CapabilityInvocationContext>>,
    closures: Option<ReadyMixedReceiptChanges>,
    root: Option<OwnedRoot>,
}
// This partial constructor itself owns all graphs ahead of the fee partitions.
// An error after any successful partition still drops graphs before funders.
struct Preparing {
    fields: Fields,
    pending_closures: Option<ReceiptFrameState>,
    batch: Option<PreparedAuditBatch>,
}
pub(super) struct ReadyMixedAuthorization {
    fields: Fields,
    batch: Option<ReadyAuditBatch>,
}
struct AuditKeys<'a> {
    keys: Vec<&'a str>,
    _fee: MemoryReservation,
}
fn union_audit_keys<'a, C: FnMut() -> bool>(
    audits: Option<&'a mut PreparedMap<CapabilityAuthorizationAuditReceipt>>,
    audit_count: usize,
    closures: Option<&'a ReceiptFrameState>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<AuditKeys<'a>, PagedActionError> {
    let right = closures.map(|c| c.closures(ctx)).transpose()?;
    let count = add(
        audit_count,
        right.as_ref().map_or(0, ExactSizeIterator::len),
    )?;
    let fee = ctx.memory_budget().reserve(
        add(size_of::<Vec<&str>>(), mul(count, size_of::<&str>())?)?,
        MemoryClass::Ordinary,
    )?;
    let mut keys = Vec::with_capacity(count);
    if keys.capacity() != count {
        return Err(PagedActionError::Invalid("mixed audit key capacity"));
    }
    let mut left = audits
        .into_iter()
        .flat_map(|m| m.updates_mut().map(|u| u.key.as_str()))
        .peekable();
    let mut right = right
        .into_iter()
        .flatten()
        .map(|c| c.receipt_id.as_str())
        .peekable();
    loop {
        ctx.charge_work(2, 0)?;
        let next = match (left.peek().copied(), right.peek().copied()) {
            (None, None) => break,
            (Some(_), None) => left.next(),
            (None, Some(_)) => right.next(),
            (Some(a), Some(b)) => {
                ctx.charge_work(1, add(a.len(), b.len())? as u64)?;
                match a.cmp(b) {
                    std::cmp::Ordering::Less => left.next(),
                    std::cmp::Ordering::Greater => right.next(),
                    std::cmp::Ordering::Equal => {
                        right.next();
                        left.next()
                    }
                }
            }
        }
        .expect("mixed audit merge entry");
        if keys.len() == count {
            return Err(PagedActionError::Invalid("mixed audit key count"));
        }
        keys.push(next);
    }
    Ok(AuditKeys { keys, _fee: fee })
}
fn prepare_map<V, C: FnMut() -> bool>(
    base: &BTreeMap<String, V>,
    updates: Option<Updates<V>>,
    empty: fn() -> V,
    previous: &MapAllocations,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<PreparedMap<V>>, PagedActionError> {
    updates
        .map(|values| PreparedMap::prepare_many(base, values, empty, previous, ctx))
        .transpose()
}
impl ReadyMixedAuthorization {
    pub(super) fn prepare<C: FnMut() -> bool>(
        world: &World,
        previous: &CommandAllocations,
        receipts: &ReceiptAllocations,
        input: MixedAuthorizationInput,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, PagedActionError> {
        let MixedAuthorizationInput {
            updates,
            root,
            closures,
        } = input;
        let audit_bound = add(
            world.capability_authorization_receipts.len(),
            updates.audits.len(),
        )?;
        let FinalAuthorizationUpdates {
            safe_alternatives,
            grants,
            nonces,
            budgets,
            audits,
            contexts,
            audit_count,
        } = updates.into_updates(ctx)?;
        let mut out = Preparing {
            fields: Fields {
                root,
                ..Fields::default()
            },
            pending_closures: closures,
            batch: None,
        };
        out.fields.safe_alternatives = prepare_map(
            &world.capability_revocation_state.safe_alternatives,
            safe_alternatives,
            || Value::Null,
            &previous.safe_alternatives,
            ctx,
        )?;
        out.fields.grants = prepare_map(
            &world.capability_grants_v2,
            grants,
            || Value::Null,
            &previous.grants,
            ctx,
        )?;
        out.fields.nonces = prepare_map(
            &world.capability_nonce_records,
            nonces,
            empty_nonce,
            &previous.nonces,
            ctx,
        )?;
        out.fields.budgets = prepare_map(
            &world.capability_budget_accounts,
            budgets,
            empty_budget,
            &previous.budgets,
            ctx,
        )?;
        out.fields.audits = prepare_map(
            &world.capability_authorization_receipts,
            audits,
            empty_audit,
            &previous.audits,
            ctx,
        )?;
        out.fields.contexts = prepare_map(
            &world.capability_invocation_contexts,
            contexts,
            empty_context,
            &previous.contexts,
            ctx,
        )?;
        {
            let keys = union_audit_keys(
                out.fields.audits.as_mut(),
                audit_count,
                out.pending_closures.as_ref(),
                ctx,
            )?;
            if !keys.keys.is_empty() {
                out.batch = Some(PreparedAuditBatch::prepare(
                    receipts,
                    keys.keys.iter().copied(),
                    ctx,
                )?);
            }
        }
        if let Some(batch) = out.batch.as_mut() {
            if let Some(map) = out.fields.audits.as_mut() {
                ctx.charge_work(add(audit_count, 1)? as u64, 0)?;
                for update in map.updates_mut() {
                    let bytes = audit_data_bytes(&update.value, ctx)?;
                    batch.partition(&update.key, &mut update.fee, bytes, ctx)?;
                }
            }
            if let Some(closures) = out.pending_closures.take() {
                out.fields.closures = Some(closures.prepare_mixed(audit_bound, batch, ctx)?);
            }
            batch.finish(ctx)?;
        }
        let Preparing {
            fields,
            pending_closures,
            batch,
        } = out;
        drop(pending_closures);
        Ok(Self {
            fields,
            batch: batch.map(PreparedAuditBatch::into_ready),
        })
    }
    pub(super) fn install(
        self,
        world: &mut World,
        previous: &mut CommandAllocations,
        receipts: &mut ReceiptAllocations,
    ) {
        let Fields {
            safe_alternatives,
            grants,
            nonces,
            budgets,
            audits,
            contexts,
            closures,
            root,
        } = self.fields;
        if let Some(map) = safe_alternatives {
            map.install(
                &mut world.capability_revocation_state.safe_alternatives,
                &mut previous.safe_alternatives,
            );
        }
        if let Some(map) = grants {
            map.install(&mut world.capability_grants_v2, &mut previous.grants);
        }
        if let Some(map) = nonces {
            map.install(&mut world.capability_nonce_records, &mut previous.nonces);
        }
        if let Some(map) = budgets {
            map.install(&mut world.capability_budget_accounts, &mut previous.budgets);
        }
        if let Some(map) = audits {
            map.install(
                &mut world.capability_authorization_receipts,
                &mut previous.audits,
            );
        }
        if let Some(map) = contexts {
            map.install(
                &mut world.capability_invocation_contexts,
                &mut previous.contexts,
            );
        }
        if let Some(closures) = closures {
            closures.install(world);
        }
        if let Some(batch) = self.batch {
            batch.install(receipts);
        }
        if let Some(OwnedRoot { value, fee }) = root {
            drop(std::mem::replace(
                &mut world.capability_authorization_root,
                value,
            ));
            receipts.replace_root_fee(fee);
        }
    }
}
