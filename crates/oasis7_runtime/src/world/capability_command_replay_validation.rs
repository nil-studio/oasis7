//! Original raw CommandCommitted checks, separate from map allocation/install.
//! This borrowed input is not a live-command preflight or a recovery authority.
use super::*;
use oasis7_wasm_abi::{CapabilityPresenter, CapabilitySubject};
use serde_json::Value;

pub(in crate::world) trait RawJson {
    fn value(&self) -> &Value;
}
impl RawJson for Value {
    fn value(&self) -> &Value {
        self
    }
}
pub(in crate::world) trait RawHash {
    fn text(&self) -> &str;
}
impl RawHash for String {
    fn text(&self) -> &str {
        self
    }
}

/// Operations of the original retained-event validator. Both implementations
/// execute this one set of business checks; neither is a live catalog check.
pub(in crate::world) trait RawCommandWork {
    type Error;
    type Json: RawJson;
    type Hash: RawHash;
    fn read_input(&mut self, input: &RawCommandCommit<'_>) -> Result<(), Self::Error>;
    fn read_context(&mut self, value: &CapabilityInvocationContext) -> Result<(), Self::Error>;
    fn lookup(&mut self, count: usize, key: &str) -> Result<(), Self::Error>;
    fn denied(&mut self, reason: &'static str) -> Self::Error;
    fn grant_body(&mut self, value: &CapabilityGrantV2, time: WorldTime)
    -> Result<(), Self::Error>;
    fn authority(&mut self, world: &World, value: &CapabilityGrantV2) -> Result<(), Self::Error>;
    fn budget_account(&mut self, value: &CapabilityBudgetAccount) -> Result<(), Self::Error>;
    fn hash<T: Serialize>(
        &mut self,
        value: &T,
        label: &'static str,
    ) -> Result<Self::Hash, Self::Error>;
    fn budget_key(&mut self, value: &CapabilityBudgetAccount) -> Result<Self::Hash, Self::Error>;
    fn nonce_key(
        &mut self,
        grant: &CapabilityGrantV2,
        nonce: &str,
    ) -> Result<Self::Hash, Self::Error>;
    fn context_key(&mut self, grant: &str, nonce: &str) -> Result<Self::Hash, Self::Error>;
    fn presenter(&mut self, value: &CapabilityPresenter) -> Result<Self::Json, Self::Error>;
    fn subject(&mut self, value: &CapabilitySubject) -> Result<Self::Json, Self::Error>;
    fn audience(&mut self, value: &CapabilityAudience) -> Result<Self::Json, Self::Error>;
    fn grant(&mut self, value: &CapabilityGrantV2) -> Result<Self::Json, Self::Error>;
    fn subject_matches(
        &mut self,
        left: &Value,
        right: &CapabilitySubject,
    ) -> Result<bool, Self::Error> {
        let right = self.subject(right)?;
        self.json_eq(left, right.value())
    }
    fn audience_matches(
        &mut self,
        left: &Value,
        right: &CapabilityAudience,
    ) -> Result<bool, Self::Error> {
        let right = self.audience(right)?;
        self.json_eq(left, right.value())
    }
    fn json_eq(&mut self, left: &Value, right: &Value) -> Result<bool, Self::Error>;
    fn manifest_hash(
        &mut self,
        world: &World,
        grant: &CapabilityGrantV2,
    ) -> Result<Self::Hash, Self::Error>;
    fn state_hash(&mut self, world: &World) -> Result<Self::Hash, Self::Error>;
    fn link_binding(
        &mut self,
        id: &str,
        link: &CapabilityEffectReceiptLink,
        receipt: &str,
    ) -> Result<(), Self::Error>;
    fn durable(&mut self, world: &World, id: &str) -> Result<bool, Self::Error>;
    fn link_unchanged(
        &mut self,
        world: &World,
        id: &str,
        link: &CapabilityEffectReceiptLink,
    ) -> Result<bool, Self::Error>;
}
pub(in crate::world) struct Hot;
impl RawCommandWork for Hot {
    type Error = WorldError;
    type Json = Value;
    type Hash = String;
    fn read_input(&mut self, _: &RawCommandCommit<'_>) -> Result<(), WorldError> {
        Ok(())
    }
    fn read_context(&mut self, _: &CapabilityInvocationContext) -> Result<(), WorldError> {
        Ok(())
    }
    fn lookup(&mut self, _: usize, _: &str) -> Result<(), WorldError> {
        Ok(())
    }
    fn denied(&mut self, reason: &'static str) -> WorldError {
        deny(reason)
    }
    fn grant_body(&mut self, grant: &CapabilityGrantV2, time: WorldTime) -> Result<(), WorldError> {
        validate_grant_body(grant, time)
    }
    fn authority(&mut self, world: &World, grant: &CapabilityGrantV2) -> Result<(), WorldError> {
        world.verify_issuer(grant)?;
        world.verify_live_revocation(grant)?;
        world.verify_parent_chain(grant)
    }
    fn budget_account(&mut self, value: &CapabilityBudgetAccount) -> Result<(), WorldError> {
        validate_budget_account(value)
    }
    fn hash<T: Serialize>(&mut self, value: &T, label: &'static str) -> Result<String, WorldError> {
        canonical_hash(value).map_err(|e| deny(format!("{label}: {e}")))
    }
    fn budget_key(&mut self, value: &CapabilityBudgetAccount) -> Result<String, WorldError> {
        capability_budget_key(&value.subject, &value.grant_id)
    }
    fn nonce_key(&mut self, grant: &CapabilityGrantV2, nonce: &str) -> Result<String, WorldError> {
        authorization_nonce_key(grant, nonce)
    }
    fn context_key(&mut self, grant: &str, nonce: &str) -> Result<String, WorldError> {
        capability_invocation_context_key_for_values(grant, nonce)
    }
    fn presenter(&mut self, value: &CapabilityPresenter) -> Result<Value, WorldError> {
        Ok(serde_json::to_value(value)?)
    }
    fn subject(&mut self, value: &CapabilitySubject) -> Result<Value, WorldError> {
        Ok(serde_json::to_value(value)?)
    }
    fn audience(&mut self, value: &CapabilityAudience) -> Result<Value, WorldError> {
        Ok(serde_json::to_value(value)?)
    }
    fn grant(&mut self, value: &CapabilityGrantV2) -> Result<Value, WorldError> {
        Ok(serde_json::to_value(value)?)
    }
    fn json_eq(&mut self, left: &Value, right: &Value) -> Result<bool, WorldError> {
        Ok(left == right)
    }
    fn manifest_hash(
        &mut self,
        world: &World,
        grant: &CapabilityGrantV2,
    ) -> Result<String, WorldError> {
        if grant.audience.target_kind == "module_instance" {
            let target_id = grant
                .audience
                .target_id
                .as_deref()
                .ok_or_else(|| deny("module-instance audience target id is required"))?;
            let instance = world
                .state
                .module_instances
                .get(target_id)
                .filter(|instance| {
                    instance.active
                        && instance.instance_id == target_id
                        && instance.module_id == grant.scope.module_id
                        && instance.module_version == grant.scope.module_version
                })
                .ok_or_else(|| deny("capability command receipt module instance is missing"))?;
            let record = world
                .module_registry
                .records
                .values()
                .find(|record| {
                    record.manifest.module_id == instance.module_id
                        && record.manifest.version == instance.module_version
                        && record.manifest.wasm_hash == instance.wasm_hash
                })
                .ok_or_else(|| deny("capability command receipt module record is missing"))?;
            return self.hash(&record.manifest, "capability command receipt manifest hash");
        }
        let manifest = world
            .active_module_manifest(grant.scope.module_id.as_str())
            .map_err(|error| {
                deny(format!(
                    "capability command receipt module is missing: {error:?}"
                ))
            })?;
        self.hash(manifest, "capability command receipt manifest hash")
    }
    fn state_hash(&mut self, world: &World) -> Result<String, WorldError> {
        self.hash(&world.state, "capability command receipt state hash")
    }
    fn link_binding(
        &mut self,
        _: &str,
        _: &CapabilityEffectReceiptLink,
        _: &str,
    ) -> Result<(), WorldError> {
        Ok(())
    }
    fn durable(&mut self, world: &World, id: &str) -> Result<bool, WorldError> {
        Ok(world
            .pending_effects
            .iter()
            .any(|intent| intent.identity_key() == id)
            || world.inflight_effects.contains_key(id))
    }
    fn link_unchanged(
        &mut self,
        world: &World,
        id: &str,
        link: &CapabilityEffectReceiptLink,
    ) -> Result<bool, WorldError> {
        Ok(world
            .capability_effect_receipt_links
            .get(id)
            .is_none_or(|old| old == link))
    }
}

#[path = "capability_command_replay_indexed.rs"]
mod indexed;
pub(in crate::world) use indexed::Indexed;

#[derive(Clone, Copy)]
pub(in crate::world) struct RawCommandCommit<'a> {
    pub(in crate::world) event: &'a CapabilityAuthorizationEvent,
    pub(in crate::world) budget_key: &'a str,
    pub(in crate::world) budget_before_remaining_units: i64,
    pub(in crate::world) budget_before_spent_units: i64,
    pub(in crate::world) state_hash_before: &'a str,
    pub(in crate::world) receipt_hash: &'a str,
    pub(in crate::world) budget_account: &'a CapabilityBudgetAccount,
    pub(in crate::world) grant: &'a CapabilityGrantV2,
    pub(in crate::world) nonce_key: &'a str,
    pub(in crate::world) nonce_record: &'a CapabilityAuthorizationNonceRecord,
    pub(in crate::world) receipt: &'a CapabilityAuthorizationAuditReceipt,
    pub(in crate::world) effect_receipt_links: &'a BTreeMap<String, CapabilityEffectReceiptLink>,
    pub(in crate::world) time: WorldTime,
}

pub(super) fn validate(world: &World, input: &RawCommandCommit<'_>) -> Result<Value, WorldError> {
    validate_with(world, input, &mut Hot)
}

pub(super) fn validate_with<K: RawCommandWork>(
    world: &World,
    input: &RawCommandCommit<'_>,
    ops: &mut K,
) -> Result<K::Json, K::Error> {
    ops.read_input(input)?;
    let RawCommandCommit {
        event: _,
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
        time,
    } = *input;
    ops.grant_body(grant, time)?;
    ops.authority(world, grant)?;
    ops.budget_account(budget_account)?;
    if state_hash_before != receipt.state_hash_before
        || !is_sha256_hex(receipt_hash)
        || ops.hash(receipt, "authorization receipt hash")?.text() != receipt_hash
    {
        return Err(ops.denied("capability authorization receipt integrity check failed"));
    }
    if ops.budget_key(budget_account)?.text() != budget_key
        || budget_account.subject != grant.subject
        || budget_account.grant_id != grant.grant_id
        || budget_before_remaining_units < 0
        || budget_before_spent_units < 0
        || budget_account.reserved_units != 0
    {
        return Err(ops.denied("capability command budget binding is invalid"));
    }
    if receipt.budget_before != budget_before_remaining_units
        || receipt.budget_after != Some(budget_account.remaining_units)
        || budget_account.spent_units < budget_before_spent_units
        || budget_account.remaining_units
            != budget_before_remaining_units
                .saturating_sub(budget_account.spent_units - budget_before_spent_units)
    {
        return Err(ops.denied("capability command budget transition is invalid"));
    }
    ops.lookup(world.capability_budget_accounts.len(), budget_key)?;
    if let Some(existing) = world.capability_budget_accounts.get(budget_key)
        && existing != budget_account
        && (existing.remaining_units != budget_before_remaining_units
            || existing.reserved_units != 0
            || existing.spent_units != budget_before_spent_units)
    {
        return Err(ops.denied("capability command budget predecessor is invalid"));
    }
    let response_nonce =
        validate_committed_capability_nonce_and_key(ops, grant, nonce_key, nonce_record, receipt)?;
    let context_key = ops.context_key(grant.grant_id.as_str(), response_nonce)?;
    ops.lookup(
        world.capability_invocation_contexts.len(),
        context_key.text(),
    )?;
    ops.lookup(world.capability_invocation_contexts.len(), &grant.grant_id)?;
    let context = world
        .capability_invocation_contexts
        .get(context_key.text())
        .or_else(|| world.capability_invocation_contexts.get(&grant.grant_id))
        .ok_or_else(|| ops.denied("capability command invocation context is missing"))?;
    validate_capability_context_receipt_and_finality_binding(
        ops,
        world,
        grant,
        nonce_key,
        response_nonce,
        context,
        receipt,
        |ops| ops.state_hash(world),
    )?;
    // Sandbox output events are journaled between the preflight head and the
    // authorization commit, so the current tail is not necessarily the
    // receipt's `world_head_before`.  Validate ordering and bind the after
    // head to the event id allocated for this commit in both live and replay
    // paths.
    let current_head = world
        .journal
        .events
        .last()
        .map(|event| event.id)
        .unwrap_or(0);
    if receipt.world_head_before > current_head
        || receipt.world_head_after != Some(world.next_event_id)
        || receipt.world_head_before >= world.next_event_id
    {
        return Err(ops.denied("capability command receipt journal head binding is invalid"));
    }
    let encoded = ops.grant(grant)?;
    ops.lookup(world.capability_grants_v2.len(), &grant.grant_id)?;
    if let Some(existing) = world.capability_grants_v2.get(&grant.grant_id)
        && !ops.json_eq(existing, encoded.value())?
    {
        return Err(ops.denied("immutable grant body changed"));
    }

    ops.lookup(world.capability_nonce_records.len(), nonce_key)?;
    if let Some(existing) = world.capability_nonce_records.get(nonce_key)
        && existing != nonce_record
    {
        return Err(ops.denied("capability nonce journal record changed"));
    }

    ops.lookup(
        world.capability_authorization_receipts.len(),
        &receipt.receipt_id,
    )?;
    if let Some(existing) = world
        .capability_authorization_receipts
        .get(&receipt.receipt_id)
        && existing != receipt
    {
        return Err(ops.denied("capability authorization receipt changed"));
    }

    ops.lookup(world.capability_budget_accounts.len(), budget_key)?;
    if let Some(existing) = world.capability_budget_accounts.get(budget_key)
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
        let effect_is_durable = ops.durable(world, intent_id)?;
        if !effect_is_durable {
            return Err(
                ops.denied("capability authorization-linked effect is missing from durable queues")
            );
        }
        if !ops.link_unchanged(world, intent_id, link)? {
            return Err(ops.denied("capability effect receipt link changed"));
        }
    }
    Ok(encoded)
}

impl World {
    /// Original retained-event validation against the same cold prefix. It
    /// returns only the paid proposed JSON, not an install or seal permission.
    pub(in crate::world) fn validate_indexed_raw_command<R, W, C>(
        &self,
        event: &CapabilityAuthorizationEvent,
        time: WorldTime,
        control: &crate::world::capability_authorization_command_stage::IndexedCommandControl<
            '_,
            '_,
            '_,
            R,
            W,
            C,
        >,
        maximum_owned: usize,
    ) -> Result<
        crate::world::paged_actions::commands::authorization::PaidCommandJson,
        crate::world::paged_actions::PagedActionError,
    >
    where
        R: oasis7_formal_protocol::incremental_state::MerkleNodeReader
            + oasis7_formal_protocol::incremental_value::ValueNodeReader,
        W: oasis7_formal_protocol::incremental_value::ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let result = (|| {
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
            } = event
            else {
                return Err(crate::world::paged_actions::PagedActionError::Invalid(
                    "raw command event kind",
                ));
            };
            let input = RawCommandCommit {
                event,
                budget_key,
                budget_before_remaining_units: *budget_before_remaining_units,
                budget_before_spent_units: *budget_before_spent_units,
                state_hash_before,
                receipt_hash,
                budget_account,
                grant,
                nonce_key,
                nonce_record,
                receipt,
                effect_receipt_links,
                time,
            };
            let mut ops = indexed::Indexed::new(control, maximum_owned)?;
            validate_with(self, &input, &mut ops)
        })();
        if result.is_err() {
            // Even if a caller swallows the original owned error, this actual
            // prefix/context cannot produce a seal. Return the real first
            // error, not this fixed no-allocation latch marker.
            let _: Result<(), oasis7_world_state::control_page_cbor::ControlPageError> = control
                .with_control(|_, _, _, _| {
                    Err(
                        oasis7_world_state::control_page_cbor::ControlPageError::Invalid(
                            "raw command validation failed",
                        ),
                    )
                });
        }
        result
    }
}

impl super::receipt_validation::ReceiptCommitWork for Hot {
    fn receipt_nonempty(&mut self, value: &str) -> Result<bool, WorldError> {
        Ok(!value.trim().is_empty())
    }
    fn receipt_link_matches(
        &mut self,
        world: &World,
        identity: &str,
        audit: &str,
    ) -> Result<Option<bool>, WorldError> {
        Ok(world
            .capability_effect_receipt_links
            .get(identity)
            .map(|link| link.authorization_receipt_id == audit))
    }
    fn receipt_already_committed(
        &mut self,
        world: &World,
        audit: &str,
        effect: &str,
    ) -> Result<bool, WorldError> {
        Ok(world
            .capability_authorization_receipts
            .get(audit)
            .is_some_and(|row| {
                row.committed_effect_receipt_ids.contains(effect)
                    || row.committed_effect_receipt_id.as_deref() == Some(effect)
            }))
    }
    fn receipt_audit_exists(&mut self, world: &World, audit: &str) -> Result<bool, WorldError> {
        Ok(world.capability_authorization_receipts.contains_key(audit))
    }
}
pub(super) fn validate_recorded_receipt(
    world: &World,
    identity: &str,
    audit: &str,
    effect: &str,
) -> Result<bool, WorldError> {
    super::receipt_validation::validate(world, identity, audit, effect, &mut Hot)
}

pub(in crate::world) fn validate_committed_capability_nonce_and_key<'a, K: RawCommandWork>(
    ops: &mut K,
    grant: &CapabilityGrantV2,
    nonce_key: &str,
    nonce_record: &CapabilityAuthorizationNonceRecord,
    receipt: &'a CapabilityAuthorizationAuditReceipt,
) -> Result<&'a str, K::Error> {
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
    Ok(response_nonce)
}

#[allow(clippy::too_many_arguments)]
pub(in crate::world) fn validate_capability_context_receipt_and_finality_binding<
    K: RawCommandWork,
    H: RawHash,
>(
    ops: &mut K,
    world: &World,
    grant: &CapabilityGrantV2,
    nonce_key: &str,
    response_nonce: &str,
    context: &CapabilityInvocationContext,
    receipt: &CapabilityAuthorizationAuditReceipt,
    compute_expected_state_hash_after: impl FnOnce(&mut K) -> Result<H, K::Error>,
) -> Result<(), K::Error> {
    ops.read_context(context)?;
    let context_presenter = ops.presenter(&context.presenter)?;
    if context.grant_id != grant.grant_id
        || context.subject != grant.subject
        || context.audience != grant.audience
        || context.module_id != grant.scope.module_id
        || context.module_version != grant.scope.module_version
        || context.response_nonce != response_nonce
        || !ops.json_eq(
            context_presenter.value(),
            receipt.presenter.as_ref().unwrap_or(&Value::Null),
        )?
        || context.catalog_snapshot_id != receipt.catalog_snapshot_id.as_deref().unwrap_or_default()
    {
        return Err(ops.denied("capability command receipt invocation context binding is invalid"));
    }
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
        || !is_sha256_hex(receipt.state_hash_before.as_str())
        || !is_sha256_hex(receipt.state_hash_after.as_deref().unwrap_or_default())
        || !is_sha256_hex(receipt.canonical_request_hash.as_str())
        || !is_sha256_hex(receipt.canonical_result_hash.as_str())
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
    let manifest_hash = ops.manifest_hash(world, grant)?;
    if receipt.manifest_hash.as_deref() != Some(manifest_hash.text())
        || receipt.state_hash_after.as_deref()
            != Some(compute_expected_state_hash_after(ops)?.text())
    {
        return Err(ops.denied("capability command receipt state or manifest hash is invalid"));
    }
    Ok(())
}
