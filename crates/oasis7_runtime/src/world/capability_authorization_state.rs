//! Durable state accounting for the v2 trusted authorization lane.
//!
//! This module owns the budget transitions and deterministic authorization
//! root.  The command executor remains in `capability_authorization`; these
//! helpers are kept separate so persistence and accounting changes have one
//! focused implementation surface.

use oasis7_wasm_abi::canonical_hash;
use serde::Serialize;

use super::super::WorldError;
use super::super::capability_authorization::{
    CapabilityAuthorizationAuditReceipt, CapabilityAuthorizationNonceRecord,
    CapabilityBudgetAccount, CapabilityEffectReceiptLink, CapabilityInvocationContext,
    CapabilityRevocationState,
};
use super::World;
use super::capability_authorization::deny;

impl World {
    pub(super) fn refresh_capability_authorization_root(&mut self) -> Result<(), WorldError> {
        self.capability_authorization_root = self.compute_capability_authorization_root()?;
        Ok(())
    }

    pub(super) fn verify_capability_authorization_root(&self) -> Result<(), WorldError> {
        let expected = self.compute_capability_authorization_root()?;
        if self.capability_authorization_root != expected {
            return Err(deny(
                "capability authorization root does not match durable state",
            ));
        }
        Ok(())
    }

    pub(super) fn compute_capability_authorization_root(&self) -> Result<String, WorldError> {
        self.compute_capability_authorization_root_with_projection(
            &self.capability_grants_v2,
            &self.capability_revocation_state,
            &self.capability_invocation_contexts,
            &self.capability_budget_accounts,
        )
    }

    pub(super) fn compute_capability_authorization_root_with_projection(
        &self,
        capability_grants_v2: &std::collections::BTreeMap<String, serde_json::Value>,
        capability_revocation_state: &CapabilityRevocationState,
        capability_invocation_contexts: &std::collections::BTreeMap<
            String,
            CapabilityInvocationContext,
        >,
        capability_budget_accounts: &std::collections::BTreeMap<String, CapabilityBudgetAccount>,
    ) -> Result<String, WorldError> {
        self.compute_capability_authorization_root_with_full_projection(
            capability_grants_v2,
            capability_revocation_state,
            capability_invocation_contexts,
            capability_budget_accounts,
            &self.capability_nonce_records,
            &self.capability_authorization_receipts,
            &self.capability_effect_receipt_links,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Authorization root inputs are independent durable projection components and remain explicit for deterministic hashing."
    )]
    pub(super) fn compute_capability_authorization_root_with_full_projection(
        &self,
        capability_grants_v2: &std::collections::BTreeMap<String, serde_json::Value>,
        capability_revocation_state: &CapabilityRevocationState,
        capability_invocation_contexts: &std::collections::BTreeMap<
            String,
            CapabilityInvocationContext,
        >,
        capability_budget_accounts: &std::collections::BTreeMap<String, CapabilityBudgetAccount>,
        capability_nonce_records: &std::collections::BTreeMap<
            String,
            CapabilityAuthorizationNonceRecord,
        >,
        capability_authorization_receipts: &std::collections::BTreeMap<
            String,
            CapabilityAuthorizationAuditReceipt,
        >,
        capability_effect_receipt_links: &std::collections::BTreeMap<
            String,
            CapabilityEffectReceiptLink,
        >,
    ) -> Result<String, WorldError> {
        if let Some(index) = &capability_revocation_state.task_terminals_v2 {
            index.validate().map_err(deny)?;
        }
        if !capability_revocation_state.session_delegations.is_empty() {
            capability_revocation_state
                .session_delegations
                .validate(super::session_delegation::wire_id(self)?)
                .map_err(|reason| deny(&reason))?;
        }
        // Correlation results share the durable snapshot/journal container,
        // but are not permissions. Their bytes remain committed by the full
        // execution snapshot and journal; recording an outcome must not revoke
        // an otherwise unchanged provider capability context.
        let mut authority = capability_revocation_state.clone();
        authority.world_service_results.clear();
        canonical_hash(&CapabilityAuthorizationRootBody {
            grants: capability_grants_v2,
            revocation: &authority,
            invocation_contexts: capability_invocation_contexts,
            budget_accounts: capability_budget_accounts,
            nonce_records: capability_nonce_records,
            receipts: capability_authorization_receipts,
            effect_receipt_links: capability_effect_receipt_links,
        })
        .map_err(|error| deny(format!("authorization root: {error}")))
    }

    pub(super) fn compute_capability_authorization_root_with_effect_receipt_commit(
        &self,
        audit_map_key: &str,
        authorization_receipt: &CapabilityAuthorizationAuditReceipt,
        intent_id: &str,
    ) -> Result<String, WorldError> {
        let mut receipts = self.capability_authorization_receipts.clone();
        receipts.insert(
            // Replay resolves this same link key; the record's inner id is
            // preserved instead of being used to silently insert another row.
            audit_map_key.to_owned(),
            authorization_receipt.clone(),
        );
        let mut effect_receipt_links = self.capability_effect_receipt_links.clone();
        effect_receipt_links.remove(intent_id);
        self.compute_capability_authorization_root_with_full_projection(
            &self.capability_grants_v2,
            &self.capability_revocation_state,
            &self.capability_invocation_contexts,
            &self.capability_budget_accounts,
            &self.capability_nonce_records,
            &receipts,
            &effect_receipt_links,
        )
    }
}

#[derive(Serialize)]
struct CapabilityAuthorizationRootBody<'a> {
    grants: &'a std::collections::BTreeMap<String, serde_json::Value>,
    revocation: &'a CapabilityRevocationState,
    invocation_contexts: &'a std::collections::BTreeMap<String, CapabilityInvocationContext>,
    budget_accounts: &'a std::collections::BTreeMap<String, CapabilityBudgetAccount>,
    nonce_records: &'a std::collections::BTreeMap<String, CapabilityAuthorizationNonceRecord>,
    receipts: &'a std::collections::BTreeMap<String, CapabilityAuthorizationAuditReceipt>,
    effect_receipt_links: &'a std::collections::BTreeMap<String, CapabilityEffectReceiptLink>,
}

#[derive(Serialize)]
struct CapabilityBudgetKey<'a> {
    subject: &'a oasis7_wasm_abi::CapabilitySubject,
    grant_id: &'a str,
}

/// The exact original borrowed key grammar; validation stays at the caller's
/// original point, and whitespace is not silently normalized for hashing.
pub(in crate::world) fn capability_budget_key_input<'a>(
    subject: &'a oasis7_wasm_abi::CapabilitySubject,
    grant_id: &'a str,
) -> impl Serialize + 'a {
    CapabilityBudgetKey { subject, grant_id }
}

pub(super) fn capability_budget_key(
    subject: &oasis7_wasm_abi::CapabilitySubject,
    grant_id: &str,
) -> Result<String, WorldError> {
    if grant_id.trim().is_empty() {
        return Err(deny("capability budget grant id is required"));
    }
    canonical_hash(&capability_budget_key_input(subject, grant_id))
        .map_err(|error| deny(format!("capability budget key: {error}")))
}

pub(super) fn validate_budget_account(account: &CapabilityBudgetAccount) -> Result<(), WorldError> {
    if account.grant_id.trim().is_empty() {
        return Err(deny("capability budget grant id is required"));
    }
    account
        .subject
        .validate()
        .map_err(|error| deny(format!("capability budget subject: {error}")))?;
    if account.remaining_units < 0 || account.reserved_units < 0 || account.spent_units < 0 {
        return Err(deny("capability budget values must be non-negative"));
    }
    Ok(())
}

fn budget_units_for_bytes(bytes: u64) -> Result<i64, WorldError> {
    if bytes == 0 {
        return Ok(0);
    }
    let rounded = bytes
        .checked_add(1_023)
        .ok_or_else(|| deny("capability budget byte cost overflow"))?
        / 1_024;
    i64::try_from(rounded).map_err(|_| deny("capability budget byte cost is too large"))
}

pub(super) fn budget_reservation_units(
    payload_len: usize,
    limits: &oasis7_wasm_abi::ModuleLimits,
) -> Result<i64, WorldError> {
    let payload_units = budget_units_for_bytes(
        u64::try_from(payload_len).map_err(|_| deny("capability payload length is too large"))?,
    )?;
    let output_units = budget_units_for_bytes(limits.max_output_bytes)?;
    let effects = i64::from(limits.max_effects)
        .checked_mul(2)
        .ok_or_else(|| deny("capability budget effect cost overflow"))?;
    let emits = i64::from(limits.max_emits);
    payload_units
        .checked_add(output_units)
        .and_then(|value| value.checked_add(effects))
        .and_then(|value| value.checked_add(emits))
        .ok_or_else(|| deny("capability budget reservation overflow"))
}

pub(super) fn capability_actual_units(
    payload_len: usize,
    output: &oasis7_wasm_abi::ModuleOutput,
) -> Result<i64, WorldError> {
    let payload_units = budget_units_for_bytes(
        u64::try_from(payload_len).map_err(|_| deny("capability payload length is too large"))?,
    )?;
    let output_units = budget_units_for_bytes(output.output_bytes)?;
    let effects = i64::try_from(output.effects.len())
        .map_err(|_| deny("capability budget effect count is too large"))?
        .checked_mul(2)
        .ok_or_else(|| deny("capability budget effect cost overflow"))?;
    let emits = i64::try_from(output.emits.len())
        .map_err(|_| deny("capability budget emit count is too large"))?;
    payload_units
        .checked_add(output_units)
        .and_then(|value| value.checked_add(effects))
        .and_then(|value| value.checked_add(emits))
        .ok_or_else(|| deny("capability budget actual cost overflow"))
}
