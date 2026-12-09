//! Funded payer stock replacement for the exact original native result.
use super::*;
use crate::{ActionId, DomainEvent, WorldEvent};
use oasis7_formal_protocol::incremental_execution::PreparedGuard;
use oasis7_world_state::control_page_cbor::ControlPageContext;

/// An ordinary producer's absolute stock after its native transition.
pub(in crate::world) struct NativeActorStock<'a> {
    pub id: &'a str,
    pub stock: &'a ResourceStock,
    pub kind: ResourceKind,
    pub amount: i64,
    pub other_edit: Option<(ResourceKind, i64)>,
    pub last_active: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct NativeActorStockBefore {
    amounts: [Option<i64>; 2],
    last_active: u64,
}

fn native_actor_stock_before(
    row: &crate::state::CommandAgentResourceUpdate,
) -> NativeActorStockBefore {
    NativeActorStockBefore {
        amounts: [ResourceKind::Electricity, ResourceKind::Data]
            .map(|kind| row.resources.amounts.get(&kind).copied()),
        last_active: row.last_active,
    }
}

pub(in crate::world) struct ContractActorStockSource<'a> {
    pub action_id: ActionId,
    pub contract_id: &'a str,
    pub guard: PreparedGuard,
}

pub(in crate::world) struct PreparedNativeActorStocks {
    stage: *const (),
    action_id: ActionId,
    contract_id: String,
    guard: PreparedGuard,
    before: [Option<NativeActorStockBefore>; 2],
    prior_count: usize,
    prior_patch_bytes: usize,
    updates: [Option<(String, crate::state::CommandAgentResourceUpdate)>; 2],
    replacement: MemoryReservation,
    patch_bytes: usize,
    temporary: MemoryReservation,
}

impl PreparedNativeActorStocks {
    pub(in crate::world::capability_authorization_command_stage) fn qualify<R, W, C>(
        &self,
        stage: &TrustedCommandStage<'_>,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        action_id: ActionId,
        event: &WorldEvent,
    ) -> Result<(), PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let current = stage.indexed_state_root_fields(io)?.agent_resources;
        io.with_io(|tx, _, _, ctx| {
            tx.contribute(|tx| {
                ctx.contribute(|ctx| {
                    ctx.charge_work(9, self.contract_id.len() as u64)?;
                    tx.validate_exact_transaction_identity(&self.guard)?;
                    if self.action_id != action_id
                        || !matches!(&event.body, WorldEventBody::Domain(
                            DomainEvent::EconomicContractSettled { contract_id, .. }
                        ) if contract_id == &self.contract_id)
                    {
                        return Err(PagedActionError::Invalid(
                            "native Actor stock event source changed",
                        ));
                    }
                    if self.stage != std::ptr::from_ref(stage).cast::<()>()
                        || !self.replacement.uses_budget(ctx.memory_budget())
                        || !self.temporary.uses_budget(ctx.memory_budget())
                        || self.prior_count != current.len()
                        || self.prior_patch_bytes != stage.indexed_resource_patch_bytes
                    {
                        return Err(PagedActionError::Invalid(
                            "native Actor stock Stage changed",
                        ));
                    }
                    for (update, before) in self.updates.iter().zip(self.before) {
                        if let Some((id, _)) = update {
                            pay_native_actor_stock_lookup(current.len(), id, ctx)?;
                            let observed = current.get(id).map(native_actor_stock_before);
                            if observed != before {
                                return Err(PagedActionError::Invalid(
                                    "native Actor stock predecessor changed",
                                ));
                            }
                        }
                    }
                    Ok(())
                })
            })
        })
    }

    /// Only the typed indexed append owns this final same-Stage swap.
    pub(in crate::world::capability_authorization_command_stage) fn install(
        self,
        stage: &mut TrustedCommandStage<'_>,
    ) {
        let old = std::mem::replace(
            &mut stage
                .indexed_seed_fees
                .as_mut()
                .expect("paid native actor field")
                .resources,
            self.replacement,
        );
        for (key, update) in self.updates.into_iter().flatten() {
            stage.agent_resource_updates.insert(key, update);
        }
        stage.indexed_resource_patch_bytes = self.patch_bytes;
        drop(old);
    }
}

fn pay_native_actor_stock_lookup<C: FnMut() -> bool>(
    count: usize,
    key: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), PagedActionError> {
    let height = (usize::BITS - count.saturating_add(2).leading_zeros()) as usize;
    let probes = mul_action(height + 2, 36)?;
    ctx.charge_work(
        (probes + 6) as u64,
        add(
            mul_action(mul_action(probes, key.len())?, 2)?,
            size_of::<NativeActorStockBefore>(),
        )? as u64,
    )?;
    Ok(())
}

impl TrustedCommandStage<'_> {
    pub(in crate::world) fn prepare_native_actor_stocks<C: FnMut() -> bool>(
        &self,
        source: ContractActorStockSource<'_>,
        stocks: [Option<NativeActorStock<'_>>; 2],
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedNativeActorStocks, PagedActionError> {
        ctx.qualify_owned_control_allocations()?;
        if !matches!(self.control, CommandControl::Indexed(_))
            || !self
                .indexed_seed_fees
                .as_ref()
                .is_some_and(|fees| fees.resources.uses_budget(ctx.memory_budget()))
            || !self
                .indexed_allocations
                .as_ref()
                .is_some_and(|fee| fee.uses_budget(ctx.memory_budget()))
        {
            return Err(PagedActionError::Invalid("native Actor stock pool"));
        }
        if let [Some(first), Some(second)] = &stocks {
            ctx.charge_work(1, first.id.len().min(second.id.len()) as u64)?;
            if first.id == second.id {
                return Err(PagedActionError::Invalid("duplicate native Actor stock"));
            }
        }
        let prior_count = self.agent_resource_updates.len();
        let prior_patch_bytes = self.indexed_resource_patch_bytes;
        let mut count = prior_count;
        let mut patch_bytes = prior_patch_bytes;
        let mut before = [None, None];
        for (source, previous) in stocks.iter().zip(&mut before) {
            let Some(source) = source else {
                continue;
            };
            pay_native_actor_stock_lookup(prior_count, source.id, ctx)?;
            let current = self.agent_resource_updates.get(source.id);
            if current.is_some_and(|row| {
                !std::ptr::eq(&row.resources, source.stock) || source.other_edit.is_some()
            }) {
                return Err(PagedActionError::Invalid(
                    "native Actor stock source mismatch",
                ));
            }
            *previous = current.map(native_actor_stock_before);
            let present = current.is_some();
            count = add(count, usize::from(!present))?;
            patch_bytes = next_resource_patch_bytes(patch_bytes, present, source.id)
                .map_err(PagedActionError::World)?;
            ctx.charge_work(
                128,
                add(
                    source.id.len(),
                    mul_action(source.stock.amounts.len(), size_of::<(ResourceKind, i64)>())?,
                )? as u64,
            )?;
        }
        let bytes = add(
            tree::<String, crate::state::CommandAgentResourceUpdate>(count)?,
            add(patch_bytes, tree::<ResourceKind, i64>(2)?)?,
        )?;
        ctx.charge_work(1, source.contract_id.len() as u64)?;
        let temporary_bytes = add(
            size_of::<PreparedNativeActorStocks>(),
            source.contract_id.len(),
        )?;
        if add(bytes, temporary_bytes)? > maximum {
            return Err(PagedActionError::Invalid("native Actor stock field bound"));
        }
        let replacement = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let temporary = ctx
            .memory_budget()
            .reserve(temporary_bytes, MemoryClass::Ordinary)?;
        let mut updates = [None, None];
        for (source, slot) in stocks.into_iter().zip(&mut updates) {
            if let Some(source) = source {
                let mut resources = source.stock.clone();
                resources
                    .set(source.kind, source.amount)
                    .map_err(|_| PagedActionError::Invalid("native Actor resource amount"))?;
                if let Some((kind, amount)) = source.other_edit {
                    resources.set(kind, amount).map_err(|_| {
                        PagedActionError::Invalid("native Actor other resource amount")
                    })?;
                }
                *slot = Some((
                    source.id.to_owned(),
                    crate::state::CommandAgentResourceUpdate {
                        resources,
                        last_active: source.last_active,
                    },
                ));
            }
        }
        Ok(PreparedNativeActorStocks {
            stage: std::ptr::from_ref(self).cast::<()>(),
            action_id: source.action_id,
            contract_id: source.contract_id.to_owned(),
            guard: source.guard,
            before,
            prior_count,
            prior_patch_bytes,
            updates,
            replacement,
            patch_bytes,
            temporary,
        })
    }
}
