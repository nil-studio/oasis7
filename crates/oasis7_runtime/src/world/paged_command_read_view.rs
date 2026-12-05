//! Borrowed command-prefix reads. This view owns no World or authorization graph.
use super::*;

/// Latest accepted replacements belong to the paid frame. A missing replacement
/// always falls through to the unique owner's unchanged base value.
pub(in crate::world) struct CommandReadView<'a> {
    pub(in crate::world) base: &'a World,
    pub(super) updates: Option<&'a CommandAuthorizationUpdates>,
    pub(in crate::world) head: u64,
    pub(in crate::world) stage:
        Option<&'a crate::world::capability_authorization_command_stage::TrustedCommandStage<'a>>,
}
#[derive(Default)]
pub(super) struct CommandAuthorizationUpdates {
    pub(super) grants: BTreeMap<String, Admitted<Value>>,
    pub(super) nonces: BTreeMap<String, Admitted<CapabilityAuthorizationNonceRecord>>,
    pub(super) budgets: BTreeMap<String, Admitted<CapabilityBudgetAccount>>,
    pub(super) audits: BTreeMap<String, Admitted<CapabilityAuthorizationAuditReceipt>>,
    pub(super) contexts: BTreeMap<String, Admitted<CapabilityInvocationContext>>,
}
impl<'a> CommandReadView<'a> {
    pub(in crate::world) fn base(base: &'a World) -> Self {
        Self {
            base,
            updates: None,
            stage: None,
            head: base.journal.events.last().map_or(0, |event| event.id),
        }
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
