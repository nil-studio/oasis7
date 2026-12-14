//! Borrowed latest-value overlays for the existing seven-field encoder.
use super::*;
use crate::capability_authorization::{
    CapabilityAuthorizationAuditReceipt, CapabilityAuthorizationNonceRecord,
    CapabilityBudgetAccount, CapabilityInvocationContext,
};

/// DATA proposals only. Each slice is strictly sorted by `str::Ord` with unique
/// keys. The caller resolves operation order to latest values before borrowing
/// them here and retains their allocation fees throughout this call.
///
/// A closure overrides only the first/committed receipt fields of the selected
/// audit (proposal before base). It does not prove authorization or an ACK.
pub struct MixedCommandAuthorizationOverlay<'a> {
    pub safe_alternatives: &'a [(&'a str, &'a serde_json::Value)],
    pub grants: &'a [(&'a str, &'a serde_json::Value)],
    pub nonces: &'a [(&'a str, &'a CapabilityAuthorizationNonceRecord)],
    pub budgets: &'a [(&'a str, &'a CapabilityBudgetAccount)],
    pub audits: &'a [(&'a str, &'a CapabilityAuthorizationAuditReceipt)],
    pub contexts: &'a [(&'a str, &'a CapabilityInvocationContext)],
}

/// Hash the actual transaction's Links and the borrowed latest authorization
/// values through the original encoder. Closures must also be strictly sorted
/// by their outer audit map key, and must name a base or proposed audit.
pub fn indexed_mixed_authorization_root<R, C>(
    tx: &ExecutionTransaction<'_, R>,
    source: &R,
    ctx: &mut ControlPageContext<'_, C>,
    view: &AuthorizationRootCommitmentView<'_>,
    overlay: &MixedCommandAuthorizationOverlay<'_>,
    closures: &[&ReceiptClosure],
    maximum: usize,
) -> Result<[u8; 32]>
where
    R: MerkleNodeReader + ValueNodeReader,
    C: FnMut() -> bool,
{
    indexed_authorization_root(
        tx,
        source,
        ctx,
        view,
        AuthorizationPatches {
            closures,
            command: None,
            mixed: Some(overlay),
        },
        None,
        maximum,
    )
}

fn sorted<'a, C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    keys: impl ExactSizeIterator<Item = &'a str>,
) -> Result<()> {
    ctx.charge_work(add(keys.len(), 1)? as u64, 0)?;
    let mut previous: Option<&str> = None;
    for key in keys {
        ctx.check()?;
        if let Some(previous) = previous {
            ctx.charge_work(1, add(previous.len(), key.len())? as u64)?;
            if previous >= key {
                return Err(bad("mixed authorization key order"));
            }
        }
        previous = Some(key);
    }
    Ok(())
}

// The canonical encoder replays Serialize once per key, plus collection.
// Prepay all borrowed-map traversal, count/lookup comparisons and terminal
// iterator steps before any of those Serialize calls. No key or value is cloned.
fn map_work<T, C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    base: &BTreeMap<String, T>,
    updates: &[(&str, &T)],
    closures: &[&ReceiptClosure],
) -> Result<()> {
    sorted(ctx, updates.iter().map(|(key, _)| *key))?;
    if updates.is_empty() && closures.is_empty() {
        return Ok(());
    }
    let n = base.len();
    let m = updates.len();
    let c = closures.len();
    let height = usize::BITS as usize - n.max(1).leading_zeros() as usize;
    ctx.charge_work(add(add(n, height)?, 1)? as u64, 0)?;
    let base_bytes = text_lengths(ctx, base.keys().map(String::as_str))?;
    let update_bytes = text_lengths(ctx, updates.iter().map(|(key, _)| *key))?;
    let closure_bytes = text_lengths(ctx, closures.iter().map(|c| c.receipt_id.as_str()))?;
    let entries = add(n, m)?;
    let passes = add(entries, 3)?;
    // One complete BTree iterator walk includes node transitions and its final
    // next; a base probe additionally compares each visited key. The count and
    // addition loops each probe base once per update. The replacement loop
    // walks base and searches the slice (next + Eq per candidate). Receipts
    // additionally searches closures for each emitted base/proposed entry.
    let base_walk = add(add(mul(n, 2)?, mul(height, 2)?)?, 1)?;
    let base_probe = add(base_walk, n)?;
    let update_scan = add(mul(m, 2)?, 1)?;
    let closure_scan = add(mul(c, 2)?, 1)?;
    let count_and_add = mul(add(add(m, 1)?, mul(m, base_probe)?)?, 2)?;
    let replace = add(base_walk, mul(n, update_scan)?)?;
    let closure_lookup = mul(entries, closure_scan)?;
    let visits = add(add(count_and_add, replace)?, closure_lookup)?;
    // Binding validation runs once, outside all canonical replays: each
    // closure searches proposed audit keys, then (if absent) base keys.
    let validation = add(add(c, 1)?, mul(c, add(update_scan, base_probe)?)?)?;
    // Each of the count, replacement and addition walks compares a base key
    // with a proposed key. Closure lookup compares each emitted key with each
    // closure id; binding validation can compare the same pairs once more.
    let update_pairs = add(mul(base_bytes, m)?, mul(update_bytes, n)?)?;
    let closure_pairs = add(
        mul(add(base_bytes, update_bytes)?, c)?,
        mul(closure_bytes, entries)?,
    )?;
    let bytes = add(
        mul(add(mul(update_pairs, 3)?, closure_pairs)?, passes)?,
        closure_pairs,
    )?;
    ctx.charge_work(add(mul(visits, passes)?, validation)? as u64, bytes as u64)
}

pub(super) fn prepare<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    view: &AuthorizationRootCommitmentView<'_>,
    updates: &MixedCommandAuthorizationOverlay<'_>,
    closures: &[&ReceiptClosure],
) -> Result<()> {
    let retained = &view.revocation.safe_alternatives;
    let safe = updates.safe_alternatives;
    map_work(ctx, retained, safe, &[])?;
    // Only terminal replacements are possible. Never introduce a new
    // authorization while serializing a business outcome.
    for &(key, _) in safe {
        let probes = 12 * (usize::BITS - retained.len().max(1).leading_zeros()) as usize;
        ctx.charge_work(probes as u64, mul(probes, key.len())? as u64)?;
        if !retained.contains_key(key) {
            return Err(bad("unbound SafeAlternative terminal"));
        }
    }
    map_work(ctx, view.grants, updates.grants, &[])?;
    map_work(ctx, view.nonce_records, updates.nonces, &[])?;
    map_work(ctx, view.budget_accounts, updates.budgets, &[])?;
    map_work(ctx, view.invocation_contexts, updates.contexts, &[])?;
    map_work(ctx, view.receipts, updates.audits, closures)?;
    sorted(ctx, closures.iter().map(|c| c.receipt_id.as_str()))?;
    // Validation uses the same prepaid borrowed comparisons as serialization.
    for closure in closures {
        if !updates
            .audits
            .iter()
            .any(|(key, _)| *key == closure.receipt_id)
            && !view.receipts.keys().any(|key| *key == closure.receipt_id)
        {
            return Err(bad("mixed receipt overlay identity"));
        }
    }
    Ok(())
}

pub(super) struct SelectedMap<'a, T> {
    pub(super) base: &'a BTreeMap<String, T>,
    pub(super) update: Option<(&'a str, &'a T)>,
    pub(super) updates: Option<&'a [(&'a str, &'a T)]>,
}
impl<T: Serialize> Serialize for SelectedMap<'_, T> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        let Some(updates) = self.updates else {
            return UpdatedMap {
                base: self.base,
                update: self.update,
            }
            .serialize(serializer);
        };
        if updates.is_empty() {
            return self.base.serialize(serializer);
        }
        serialize_updates(self.base, updates, serializer, |map, key, value| {
            map.serialize_entry(key, value)
        })
    }
}

fn serialize_updates<T, S: serde::Serializer>(
    base: &BTreeMap<String, T>,
    updates: &[(&str, &T)],
    serializer: S,
    mut entry: impl FnMut(&mut S::SerializeMap, &str, &T) -> std::result::Result<(), S::Error>,
) -> std::result::Result<S::Ok, S::Error> {
    let added = updates
        .iter()
        .filter(|(key, _)| !base.keys().any(|k| k == key))
        .count();
    let len = base
        .len()
        .checked_add(added)
        .ok_or_else(|| S::Error::custom("mixed map length"))?;
    let mut map = serializer.serialize_map(Some(len))?;
    for (key, value) in base {
        entry(
            &mut map,
            key,
            updates
                .iter()
                .find(|(k, _)| *k == key)
                .map_or(value, |(_, v)| *v),
        )?;
    }
    for (key, value) in updates {
        if !base.keys().any(|k| k == key) {
            entry(&mut map, key, value)?;
        }
    }
    map.end()
}

pub(super) struct Receipts<'a> {
    pub(super) base: &'a BTreeMap<String, CapabilityAuthorizationAuditReceipt>,
    pub(super) updates: &'a [(&'a str, &'a CapabilityAuthorizationAuditReceipt)],
    pub(super) closures: &'a [&'a ReceiptClosure],
}
impl Serialize for Receipts<'_> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        if self.updates.is_empty() && self.closures.is_empty() {
            return self.base.serialize(serializer);
        }
        serialize_updates(self.base, self.updates, serializer, |map, key, value| {
            if let Some(closure) = self.closures.iter().find(|c| c.receipt_id == key) {
                map.serialize_entry(
                    key,
                    &ReceiptProjection {
                        base: value,
                        closure,
                    },
                )
            } else {
                map.serialize_entry(key, value)
            }
        })
    }
}
