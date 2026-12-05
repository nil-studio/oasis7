//! Paid concrete authorization-map preparation for the sole command owner.
//! A prepared key skeleton is not an authorization verdict or a durable ACK.
#[path = "paged_command_authority.rs"]
pub(in crate::world) mod authority;
#[path = "paged_command_event_memory.rs"]
mod event_memory;
#[path = "paged_command_json.rs"]
mod json;
#[path = "paged_command_payload.rs"]
mod payload;
use crate::world::World;
use crate::world::paged_actions::effects::{PreparedAuditData, ReceiptAllocations};
pub(in crate::world) use event_memory::command_event_allocation;
pub(in crate::world) use json::{
    PaidCommandJson, audience as command_audience_json, grant as command_grant_json,
    presenter as command_presenter_json, subject as command_subject_json,
};
use oasis7_agent_api::CapabilityInvocationContext;
use oasis7_world_state::capability_authorization::{
    CapabilityAuthorizationAuditReceipt, CapabilityAuthorizationNonceRecord,
    CapabilityBudgetAccount,
};
use serde_json::Value;

/// One actual proposed authorization replacement, retaining all old map values
/// in World until the outer Ready boundary. Each skeleton owns only its keys.
pub(in crate::world) struct PreparedCommandAuthorization {
    grants: PreparedMap<Value>,
    nonces: PreparedMap<CapabilityAuthorizationNonceRecord>,
    budgets: PreparedMap<CapabilityBudgetAccount>,
    audits: PreparedAuditMap,
    context: Option<PreparedMap<CapabilityInvocationContext>>,
    root: Option<OwnedRoot>,
}
#[derive(Default)]
pub(in crate::world) struct CommandAllocations {
    grants: MapAllocations,
    nonces: MapAllocations,
    budgets: MapAllocations,
    audits: MapAllocations,
    contexts: MapAllocations,
}
struct PreparedAuditMap {
    map: PreparedMap<CapabilityAuthorizationAuditReceipt>,
    data: PreparedAuditData,
}
impl PreparedAuditMap {
    fn proposal(&self) -> (&str, &CapabilityAuthorizationAuditReceipt) {
        self.map.proposal()
    }
    fn install(
        self,
        target: &mut BTreeMap<String, CapabilityAuthorizationAuditReceipt>,
        previous: &mut MapAllocations,
        receipts: &mut ReceiptAllocations,
    ) {
        self.map.install(target, previous);
        self.data.install(receipts);
    }
}
struct OwnedRoot {
    value: String,
    fee: MemoryReservation,
}
use crate::world::paged_actions::PagedActionError;
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, requested_btree_bytes};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use std::{collections::BTreeMap, mem::size_of};

fn add(a: usize, b: usize) -> Result<usize, PagedActionError> {
    a.checked_add(b)
        .ok_or(PagedActionError::Invalid("command allocation overflow"))
}
fn mul(a: usize, b: usize) -> Result<usize, PagedActionError> {
    a.checked_mul(b)
        .ok_or(PagedActionError::Invalid("command allocation overflow"))
}
/// Ordered alongside the actual World map. None denotes pre-existing Hot data,
/// never an assertion that new values require no charge.
#[derive(Default)]
pub(super) struct MapAllocations {
    values: Vec<Option<MemoryReservation>>,
    values_fee: Option<MemoryReservation>,
    structure_fee: Option<MemoryReservation>,
}
/// The new V must already have its complete dynamic graph admitted. Its key is
/// admitted independently as part of the exact key/node skeleton below.
pub(super) struct Admitted<V> {
    value: V,
    fee: MemoryReservation,
}
pub(super) struct Update<V> {
    key: String,
    value: V,
    fee: MemoryReservation,
    _key_fee: MemoryReservation,
}
impl<V> Admitted<V> {
    pub(super) fn new(value: V, fee: MemoryReservation) -> Self {
        Self { value, fee }
    }
}
impl<V> Update<V> {
    pub(super) fn new<C: FnMut() -> bool>(
        key: &str,
        admitted: Admitted<V>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, PagedActionError> {
        ctx.qualify_owned_control_allocations()?;
        if !admitted.fee.uses_budget(ctx.memory_budget()) {
            return Err(PagedActionError::Invalid("command value fee pool"));
        }
        ctx.charge_work(1, key.len() as u64)?;
        let key_fee = ctx
            .memory_budget()
            .reserve(key.len(), MemoryClass::Ordinary)?;
        let key = key.to_owned();
        Ok(Self {
            key,
            value: admitted.value,
            fee: admitted.fee,
            _key_fee: key_fee,
        })
    }
}
// Qualified std BTree nodes have at most 11 keys; every non-leaf has at
// least two children. bit_length(count) therefore bounds visited levels.
fn tree_comparisons(count: usize, calls: usize) -> Result<usize, PagedActionError> {
    let depth = (usize::BITS - count.max(1).leading_zeros()) as usize;
    mul(mul(11, depth)?, calls)
}
pub(super) struct PreparedMap<V> {
    skeleton: BTreeMap<String, V>,
    old_positions: Vec<usize>,
    values: Vec<Option<MemoryReservation>>,
    update: Option<Update<V>>,
    update_position: usize,
    structure_fee: MemoryReservation,
    values_fee: MemoryReservation,
    _positions_fee: MemoryReservation,
}
impl<V> PreparedMap<V> {
    fn proposal(&self) -> (&str, &V) {
        let update = self.update.as_ref().expect("prepared command proposal");
        (&update.key, &update.value)
    }
    pub(super) fn prepare<C: FnMut() -> bool>(
        base: &BTreeMap<String, V>,
        update: Update<V>,
        empty: fn() -> V,
        previous: &MapAllocations,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, PagedActionError> {
        ctx.qualify_owned_control_allocations()?;
        if (!previous.values.is_empty() && previous.values.len() != base.len())
            || !update.fee.uses_budget(ctx.memory_budget())
        {
            return Err(PagedActionError::Invalid("command allocation ledger"));
        }
        // Admission precedes the actual key walk and every std insertion/Eq.
        ctx.charge_work(base.len() as u64, 0)?;
        let mut key_bytes = 0;
        let mut longest = update.key.len();
        for key in base.keys() {
            ctx.charge_work(1, key.len() as u64)?;
            key_bytes = add(key_bytes, key.len())?;
            longest = longest.max(key.len());
        }
        let n = add(base.len(), 1)?;
        let comparisons = add(tree_comparisons(n, add(n, 1)?)?, mul(base.len(), 2)?)?;
        ctx.charge_work(
            comparisons as u64,
            mul(comparisons, mul(longest, 2)?)? as u64,
        )?;
        let exists = base.contains_key(&update.key);
        let count = add(base.len(), usize::from(!exists))?;
        if !exists {
            key_bytes = add(key_bytes, update.key.len())?;
        }
        let nodes = requested_btree_bytes::<String, V>(count)
            .ok_or(PagedActionError::Invalid("command tree allocation"))?;
        let structure_fee = ctx
            .memory_budget()
            .reserve(add(nodes, key_bytes)?, MemoryClass::Ordinary)?;
        let values_fee = ctx.memory_budget().reserve(
            mul(count, size_of::<Option<MemoryReservation>>())?,
            MemoryClass::Ordinary,
        )?;
        let positions_fee = ctx
            .memory_budget()
            .reserve(mul(base.len(), size_of::<usize>())?, MemoryClass::Ordinary)?;
        let mut skeleton = BTreeMap::new();
        let mut old_positions = Vec::with_capacity(base.len());
        let mut values = Vec::with_capacity(count);
        if old_positions.capacity() != base.len() || values.capacity() != count {
            return Err(PagedActionError::Invalid("command Vec allocation"));
        }
        values.resize_with(count, || None);
        // Empty constructors below own no heap. Only old keys are copied;
        // JSON/subject/audit values stay in the original World until install.
        for key in base.keys() {
            skeleton.insert(key.clone(), empty());
        }
        if !exists {
            skeleton.insert(update.key.clone(), empty());
        }
        let mut update_position = 0;
        let mut position = 0;
        for key in base.keys() {
            if !exists && key > &update.key {
                old_positions.push(position + 1);
            } else {
                old_positions.push(position);
            }
            if key < &update.key {
                update_position += 1;
            }
            position += 1;
        }
        // Prepay installation's key lookups before exposing Ready. Old keys
        // and the one update are all known, so no post-install accounting is used.
        let install_comparisons = add(tree_comparisons(count, add(base.len(), 1)?)?, base.len())?;
        ctx.charge_work(
            install_comparisons as u64,
            mul(install_comparisons, mul(longest, 2)?)? as u64,
        )?;
        Ok(Self {
            skeleton,
            old_positions,
            values,
            update: Some(update),
            update_position,
            structure_fee,
            values_fee,
            _positions_fee: positions_fee,
        })
    }
    pub(super) fn install(
        mut self,
        target: &mut BTreeMap<String, V>,
        previous: &mut MapAllocations,
    ) {
        let update = self.update.take().expect("prepared command update");
        let mut old_fees = std::mem::take(&mut previous.values).into_iter();
        for ((key, value), &position) in std::mem::take(target).into_iter().zip(&self.old_positions)
        {
            let fee = old_fees.next().flatten();
            if key == update.key {
                // The actual overwritten value is destroyed before its fee.
                drop(value);
                drop(fee);
            } else {
                *self.skeleton.get_mut(&key).expect("prepared old key") = value;
                self.values[position] = fee;
            }
            drop(key);
        }
        drop(old_fees);
        *self
            .skeleton
            .get_mut(&update.key)
            .expect("prepared new key") = update.value;
        self.values[self.update_position] = Some(update.fee);
        *target = self.skeleton;
        // The old map and old fee-vector allocations are already destroyed.
        previous.values = self.values;
        previous.values_fee = Some(self.values_fee);
        previous.structure_fee = Some(self.structure_fee);
    }
}

/// Every field is constructed only after its own admission; unlike the base
/// World these new values may never detach from their corresponding charge.
pub(in crate::world) struct CommandAuthorizationValues {
    grant: Update<Value>,
    nonce: Update<CapabilityAuthorizationNonceRecord>,
    budget: Update<CapabilityBudgetAccount>,
    audit: Update<CapabilityAuthorizationAuditReceipt>,
    context: Option<Update<CapabilityInvocationContext>>,
}
pub(in crate::world) struct ReadyCommandAuthorization {
    prepared: PreparedCommandAuthorization,
    root: OwnedRoot,
}
impl PreparedCommandAuthorization {
    pub(in crate::world) fn prepare<C: FnMut() -> bool>(
        world: &World,
        values: CommandAuthorizationValues,
        previous: &CommandAllocations,
        receipts: &ReceiptAllocations,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, PagedActionError> {
        let audit_bytes = audit_data_bytes(&values.audit.value, ctx)?;
        let data = PreparedAuditData::prepare(&values.audit.key, audit_bytes, receipts, ctx)?;
        let mut audits = PreparedAuditMap {
            map: PreparedMap::prepare(
                &world.capability_authorization_receipts,
                values.audit,
                empty_audit,
                &previous.audits,
                ctx,
            )?,
            data,
        };
        audits.data.partition(
            &mut audits.map.update.as_mut().expect("prepared audit").fee,
            audit_bytes,
        )?;
        Ok(Self {
            grants: PreparedMap::prepare(
                &world.capability_grants_v2,
                values.grant,
                || Value::Null,
                &previous.grants,
                ctx,
            )?,
            nonces: PreparedMap::prepare(
                &world.capability_nonce_records,
                values.nonce,
                empty_nonce,
                &previous.nonces,
                ctx,
            )?,
            budgets: PreparedMap::prepare(
                &world.capability_budget_accounts,
                values.budget,
                empty_budget,
                &previous.budgets,
                ctx,
            )?,
            audits,
            root: None,
            context: match values.context {
                Some(update) => Some(PreparedMap::prepare(
                    &world.capability_invocation_contexts,
                    update,
                    empty_context,
                    &previous.contexts,
                    ctx,
                )?),
                None => None,
            },
        })
    }
    /// All key positions, map nodes and value/fee slots were admitted together.
    /// The actual owner guards separately bind this proposal to its World.
    pub(in crate::world) fn into_ready(
        mut self,
    ) -> Result<ReadyCommandAuthorization, PagedActionError> {
        let root = self
            .root
            .take()
            .ok_or(PagedActionError::Invalid("command root not prepared"))?;
        Ok(ReadyCommandAuthorization {
            prepared: self,
            root,
        })
    }
    pub(in crate::world) fn root<R, W, C>(
        &mut self,
        world: &World,
        control: &crate::world::capability_authorization_command_stage::IndexedCommandControl<
            '_,
            '_,
            '_,
            R,
            W,
            C,
        >,
        maximum_original: usize,
    ) -> Result<&str, PagedActionError>
    where
        R: oasis7_formal_protocol::incremental_state::MerkleNodeReader
            + oasis7_formal_protocol::incremental_value::ValueNodeReader,
        W: oasis7_formal_protocol::incremental_value::ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let root = control.with_io(|tx, source, _, ctx| {
            use oasis7_world_state::{
                commitment_envelope::AuthorizationRootCommitmentView,
                control_page_cbor::{
                    CommandAuthorizationOverlay, indexed_command_authorization_root,
                },
            };
            let view = AuthorizationRootCommitmentView {
                grants: &world.capability_grants_v2,
                revocation: &world.capability_revocation_state,
                invocation_contexts: &world.capability_invocation_contexts,
                budget_accounts: &world.capability_budget_accounts,
                nonce_records: &world.capability_nonce_records,
                receipts: &world.capability_authorization_receipts,
                effect_receipt_links: &world.capability_effect_receipt_links,
            };
            let overlay = CommandAuthorizationOverlay {
                grant: self.grants.proposal(),
                nonce: self.nonces.proposal(),
                budget: self.budgets.proposal(),
                audit: self.audits.proposal(),
                context: self.context.as_ref().map(PreparedMap::proposal),
            };
            let digest = indexed_command_authorization_root(
                tx,
                source,
                ctx,
                &view,
                &overlay,
                maximum_original,
            )?;
            ctx.charge_work(1, 32)?;
            let fee = ctx
                .memory_budget()
                .reserve(add(size_of::<String>(), 64)?, MemoryClass::Ordinary)?;
            Ok::<_, PagedActionError>(OwnedRoot {
                value: hex::encode(digest),
                fee,
            })
        })?;
        self.root = Some(root);
        Ok(&self.root.as_ref().expect("assigned command root").value)
    }
}
impl ReadyCommandAuthorization {
    pub(in crate::world) fn install(
        self,
        world: &mut World,
        previous: &mut CommandAllocations,
        receipts: &mut ReceiptAllocations,
    ) {
        let PreparedCommandAuthorization {
            grants,
            nonces,
            budgets,
            audits,
            context,
            root: _,
        } = self.prepared;
        grants.install(&mut world.capability_grants_v2, &mut previous.grants);
        nonces.install(&mut world.capability_nonce_records, &mut previous.nonces);
        budgets.install(&mut world.capability_budget_accounts, &mut previous.budgets);
        audits.install(
            &mut world.capability_authorization_receipts,
            &mut previous.audits,
            receipts,
        );
        if let Some(context) = context {
            context.install(
                &mut world.capability_invocation_contexts,
                &mut previous.contexts,
            );
        }
        drop(std::mem::replace(
            &mut world.capability_authorization_root,
            self.root.value,
        ));
        receipts.replace_root_fee(self.root.fee);
    }
}
fn empty_nonce() -> CapabilityAuthorizationNonceRecord {
    CapabilityAuthorizationNonceRecord {
        request_hash: String::new(),
        outcome_hash: String::new(),
        committed_receipt_id: None,
        state: String::new(),
    }
}
fn empty_subject() -> oasis7_wasm_abi::CapabilitySubject {
    oasis7_wasm_abi::CapabilitySubject::System {
        system_id: String::new(),
        epoch: 0,
    }
}
fn empty_budget() -> CapabilityBudgetAccount {
    CapabilityBudgetAccount {
        subject: empty_subject(),
        grant_id: String::new(),
        remaining_units: 0,
        reserved_units: 0,
        spent_units: 0,
    }
}
fn empty_context() -> CapabilityInvocationContext {
    CapabilityInvocationContext {
        grant_id: String::new(),
        subject: empty_subject(),
        presenter: oasis7_wasm_abi::CapabilityPresenter {
            presenter_id: String::new(),
            presenter_kind: String::new(),
            session_id: None,
            attestation_ref: None,
        },
        audience: oasis7_wasm_abi::CapabilityAudience {
            world_id: String::new(),
            branch_id: String::new(),
            finality_epoch: 0,
            target_kind: String::new(),
            target_id: None,
        },
        catalog_snapshot_id: String::new(),
        module_id: String::new(),
        module_version: String::new(),
        response_nonce: String::new(),
    }
}
fn empty_audit() -> CapabilityAuthorizationAuditReceipt {
    CapabilityAuthorizationAuditReceipt {
        receipt_id: String::new(),
        root_receipt_id: None,
        grant_id: None,
        subject: Value::Null,
        presenter: None,
        audience: Value::Null,
        scope_hash: String::new(),
        module_id: None,
        module_version: None,
        manifest_hash: None,
        catalog_snapshot_id: None,
        response_nonce: None,
        authorization_nonce_key_hash: None,
        decision: String::new(),
        denial_code: None,
        budget_before: 0,
        budget_after: None,
        world_head_before: 0,
        world_head_after: None,
        branch_id: String::new(),
        finality_epoch: 0,
        finality_block_hash: None,
        finality_status: String::new(),
        state_hash_before: String::new(),
        state_hash_after: None,
        committed_effect_receipt_id: None,
        committed_effect_receipt_ids: std::collections::BTreeSet::new(),
        canonical_request_hash: String::new(),
        canonical_result_hash: String::new(),
    }
}

#[cfg(test)]
#[path = "paged_command_authorization_tests.rs"]
mod tests;

fn audit_data_bytes<C: FnMut() -> bool>(
    audit: &CapabilityAuthorizationAuditReceipt,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<usize, PagedActionError> {
    ctx.charge_work(audit.committed_effect_receipt_ids.len() as u64, 0)?;
    let mut bytes = requested_btree_bytes::<String, ()>(audit.committed_effect_receipt_ids.len())
        .ok_or(PagedActionError::Invalid("audit Set allocation"))?;
    bytes = add(
        bytes,
        audit
            .committed_effect_receipt_id
            .as_ref()
            .map_or(0, String::capacity),
    )?;
    for id in &audit.committed_effect_receipt_ids {
        bytes = add(bytes, id.capacity())?;
    }
    Ok(bytes)
}

pub(in crate::world) struct IndexedCommandRequest<'a> {
    pub(in crate::world) grant: &'a oasis7_wasm_abi::CapabilityGrantV2,
    pub(in crate::world) catalog: &'a oasis7_wasm_abi::CapabilityCatalogSnapshot,
    pub(in crate::world) response: &'a oasis7_wasm_abi::AgentCommandResponse,
    pub(in crate::world) sandbox: &'a mut dyn oasis7_wasm_abi::ModuleSandbox,
    pub(in crate::world) staged_context: Option<&'a (String, CapabilityInvocationContext)>,
}
