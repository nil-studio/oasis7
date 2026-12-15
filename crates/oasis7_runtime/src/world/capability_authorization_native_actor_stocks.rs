//! Funded payer stock replacement for the exact original native result.
use super::*;
use crate::world::paged_actions::commands::authorization::tick::{
    collect_data::NativeCollectDataStock, material_transit::NativeTransitTariff,
};
use crate::{ActionId, DomainEvent, WorldEvent};
use oasis7_agent_api::world_resource::{checked_resource_add_v1, checked_resource_remove_v1};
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

enum NativeStockEvent<T> {
    Power {
        units: i64,
        nonce: u64,
    },
    Contract(T),
    Market {
        kind: ResourceKind,
        amount: i64,
    },
    ResourceTransfer {
        kind: ResourceKind,
        amount: i64,
    },
    Transit {
        tariff: i64,
    },
    FactoryBuild {
        debit: i64,
        before: Option<i64>,
        after: Option<i64>,
    },
    RecipeStart {
        debit: i64,
    },
    CollectData {
        electricity_cost: i64,
        data_amount: i64,
        nonce: Option<u64>,
    },
}

struct CollectionStockFields<'a> {
    collector: &'a str,
    electricity_cost: i64,
    data_amount: i64,
    nonce: Option<u64>,
}

impl CollectionStockFields<'_> {
    fn from_event(event: &DomainEvent) -> Option<CollectionStockFields<'_>> {
        let (collector, electricity_cost, data_amount, nonce) = match event {
            DomainEvent::DataCollected {
                collector_agent_id,
                electricity_cost,
                data_amount,
            } => (collector_agent_id, *electricity_cost, *data_amount, None),
            DomainEvent::DataCollectedAuthenticated {
                collector_agent_id,
                electricity_cost,
                data_amount,
                nonce,
                ..
            } => (
                collector_agent_id,
                *electricity_cost,
                *data_amount,
                Some(*nonce),
            ),
            _ => return None,
        };
        Some(CollectionStockFields {
            collector,
            electricity_cost,
            data_amount,
            nonce,
        })
    }
}

pub(in crate::world) struct PreparedNativeActorStocks {
    stage: *const (),
    action_id: ActionId,
    event: NativeStockEvent<String>,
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
                    let first_actor = || self.updates[0].as_ref().map_or("", |(key, _)| key);
                    let (event_key, visits, bytes) = match &self.event {
                        NativeStockEvent::Market { .. } => (
                            "",
                            16,
                            self.updates.iter().flatten().map(|(k, _)| k.len()).sum(),
                        ),
                        NativeStockEvent::Contract(id) => (id.as_str(), 9, id.len()),
                        NativeStockEvent::ResourceTransfer { .. } => ("", 13, 0),
                        NativeStockEvent::Transit { .. } => {
                            (first_actor(), 11, first_actor().len())
                        }
                        NativeStockEvent::Power { .. }
                        | NativeStockEvent::FactoryBuild { .. }
                        | NativeStockEvent::RecipeStart { .. }
                        | NativeStockEvent::CollectData { .. } => {
                            let actor = first_actor();
                            (
                                actor,
                                15,
                                add(mul_action(actor.len(), 2)?, 4 * size_of::<i64>())?,
                            )
                        }
                    };
                    ctx.charge_work(visits, bytes as u64)?;
                    tx.validate_exact_transaction_identity(&self.guard)?;
                    let correct_event = match (&self.event, &event.body) {
                        (
                            NativeStockEvent::Power { units, nonce },
                            WorldEventBody::Domain(DomainEvent::PowerRedeemed {
                                target_agent_id,
                                granted_power_units,
                                nonce: n,
                                ..
                            }),
                        ) => {
                            event_key == target_agent_id
                                && units == granted_power_units
                                && nonce == n
                        }
                        (
                            NativeStockEvent::Market { kind, amount },
                            WorldEventBody::Domain(body),
                        ) => market_stock_fields(body).is_some_and(|(from, to, k, n)| {
                            first_actor() == from
                                && self.updates[1].as_ref().map(|(key, _)| key.as_str()) == to
                                && k == *kind
                                && n == *amount
                        }),
                        (
                            NativeStockEvent::Contract(_),
                            WorldEventBody::Domain(DomainEvent::EconomicContractSettled {
                                contract_id,
                                ..
                            }),
                        ) => contract_id == event_key,
                        (
                            NativeStockEvent::Transit { tariff },
                            WorldEventBody::Domain(DomainEvent::MaterialTransitStarted {
                                job_id,
                                requester_agent_id,
                                tariff_electricity_total,
                                ..
                            }),
                        ) => {
                            *job_id == action_id
                                && tariff_electricity_total == tariff
                                && requester_agent_id == event_key
                        }
                        (
                            NativeStockEvent::ResourceTransfer { kind, amount },
                            WorldEventBody::Domain(DomainEvent::ResourceTransferred {
                                from_agent_id,
                                to_agent_id,
                                kind: actual_kind,
                                amount: actual_amount,
                            }),
                        ) => {
                            let from = self.updates[0].as_ref().map_or("", |(key, _)| key);
                            let to = self.updates[1].as_ref().map_or(from, |(key, _)| key);
                            let bytes = add(from.len(), to.len())?;
                            ctx.charge_work(2, mul_action(bytes, 2)? as u64)?;
                            from_agent_id == from
                                && to_agent_id == to
                                && actual_kind == kind
                                && actual_amount == amount
                        }
                        (
                            NativeStockEvent::FactoryBuild {
                                debit,
                                before,
                                after,
                            },
                            WorldEventBody::Domain(DomainEvent::FactoryBuildStarted {
                                job_id,
                                builder_agent_id,
                                construction_power_obligation: Some(power),
                                ..
                            }),
                        ) => {
                            *job_id == action_id
                                && builder_agent_id == event_key
                                && power.payer_agent_id == event_key
                                && power.electricity_amount == *debit
                                && power.electricity_before == *before
                                && power.electricity_after == *after
                        }
                        (
                            NativeStockEvent::RecipeStart { debit },
                            WorldEventBody::Domain(DomainEvent::RecipeStarted {
                                job_id,
                                requester_agent_id,
                                power_owner_agent_id: Some(payer),
                                power_required,
                                emergency_power_obligation: None,
                                ..
                            }),
                        ) => {
                            *job_id == action_id
                                && payer == event_key
                                && requester_agent_id == event_key
                                && power_required == debit
                        }
                        (
                            NativeStockEvent::CollectData {
                                electricity_cost,
                                data_amount,
                                nonce,
                            },
                            WorldEventBody::Domain(body),
                        ) => CollectionStockFields::from_event(body).is_some_and(|value| {
                            value.collector == event_key
                                && value.electricity_cost == *electricity_cost
                                && value.data_amount == *data_amount
                                && value.nonce == *nonce
                        }),
                        _ => false,
                    };
                    if self.action_id != action_id || !correct_event {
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
        self.prepare_stock_event(
            source.action_id,
            source.guard,
            NativeStockEvent::Contract(source.contract_id),
            stocks,
            maximum,
            ctx,
        )
    }

    pub(in crate::world) fn prepare_native_transit_stock<C: FnMut() -> bool>(
        &self,
        guard: PreparedGuard,
        tariff: NativeTransitTariff<'_>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedNativeActorStocks, PagedActionError> {
        let (input, stock) = tariff.into_stage_input();
        ctx.charge_work(3, input.actor.len() as u64)?;
        if input.tariff <= 0 || stock.kind != ResourceKind::Electricity || stock.id != input.actor {
            return Err(PagedActionError::Invalid(
                "native Transit Actor stock source",
            ));
        }
        self.prepare_stock_event(
            input.job_id,
            guard,
            NativeStockEvent::Transit {
                tariff: input.tariff,
            },
            [Some(stock), None],
            maximum,
            ctx,
        )
    }

    // dark: #8600
    pub(in crate::world) fn prepare_native_power_stock<C: FnMut() -> bool>(
        &self,
        input:crate::world::paged_actions::commands::authorization::tick::resource_transfer::NativeResourceTransferStock<'_>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedNativeActorStocks, PagedActionError> {
        let (id, guard, event, stocks) = input.into_stage_input();
        let DomainEvent::PowerRedeemed {
            target_agent_id,
            granted_power_units,
            nonce,
            ..
        } = event
        else {
            return Err(PagedActionError::Invalid("power stock event"));
        };
        ctx.charge_work(4, target_agent_id.len() as u64)?;
        if stocks[1].is_some()
            || !stocks[0]
                .as_ref()
                .is_some_and(|s| s.id == target_agent_id && s.kind == ResourceKind::Electricity)
        {
            return Err(PagedActionError::Invalid("power stock target"));
        }
        self.prepare_stock_event(
            id,
            guard,
            NativeStockEvent::Power {
                units: *granted_power_units,
                nonce: *nonce,
            },
            stocks,
            maximum,
            ctx,
        )
    }
    pub(in crate::world) fn prepare_native_market_stocks<C: FnMut() -> bool>(
        &self,
        input:crate::world::paged_actions::commands::authorization::tick::resource_transfer::NativeResourceTransferStock<'_>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedNativeActorStocks, PagedActionError> {
        let (id, guard, event, stocks) = input.into_stage_input();
        ctx.charge_work(4, 0)?;
        let (_, _, kind, amount) =
            market_stock_fields(event).ok_or(PagedActionError::Invalid("market stock event"))?;
        self.prepare_stock_event(
            id,
            guard,
            NativeStockEvent::Market { kind, amount },
            stocks,
            maximum,
            ctx,
        )
    }
    pub(in crate::world) fn prepare_native_resource_transfer_stocks<C: FnMut() -> bool>(
        &self,
        input: crate::world::paged_actions::commands::authorization::tick::resource_transfer::NativeResourceTransferStock<'_>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedNativeActorStocks, PagedActionError> {
        let (action_id, guard, body, stocks) = input.into_stage_input();
        ctx.charge_work(4, 0)?;
        let DomainEvent::ResourceTransferred {
            from_agent_id,
            to_agent_id,
            kind,
            amount,
        } = body
        else {
            return Err(PagedActionError::Invalid(
                "native resource transfer stock body",
            ));
        };
        let bytes = add(from_agent_id.len(), to_agent_id.len())?;
        ctx.charge_work(3, mul_action(bytes, 2)? as u64)?;
        let Some(from) = stocks[0].as_ref() else {
            return Err(PagedActionError::Invalid(
                "native resource transfer sender stock",
            ));
        };
        let target = stocks[1].as_ref();
        if *amount <= 0
            || from.id != from_agent_id
            || from.kind != *kind
            || target.map_or(from.id != to_agent_id, |to| {
                to.id != to_agent_id || to.kind != *kind
            })
        {
            return Err(PagedActionError::Invalid(
                "native resource transfer stock source",
            ));
        }
        self.prepare_stock_event(
            action_id,
            guard,
            NativeStockEvent::ResourceTransfer {
                kind: *kind,
                amount: *amount,
            },
            stocks,
            maximum,
            ctx,
        )
    }

    // dark: #8600
    pub(in crate::world) fn prepare_native_industry_stock<C: FnMut() -> bool>(
        &self,
        guard: PreparedGuard,
        event: &DomainEvent,
        available: i64,
        stock: NativeActorStock<'_>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedNativeActorStocks, PagedActionError> {
        let wrong = || PagedActionError::Invalid("native industrial Actor stock source");
        ctx.charge_work(
            8,
            add(mul_action(stock.id.len(), 2)?, 4 * size_of::<i64>())? as u64,
        )?;
        let (action_id, debit, kind) = match event {
            DomainEvent::FactoryBuildStarted {
                job_id,
                builder_agent_id,
                construction_power_obligation: Some(power),
                ..
            } if builder_agent_id == stock.id && power.payer_agent_id == stock.id => {
                if power
                    .electricity_before
                    .is_some_and(|before| before != available)
                    || power
                        .electricity_after
                        .is_some_and(|after| after != stock.amount)
                {
                    return Err(wrong());
                }
                (
                    *job_id,
                    power.electricity_amount,
                    NativeStockEvent::FactoryBuild {
                        debit: power.electricity_amount,
                        before: power.electricity_before,
                        after: power.electricity_after,
                    },
                )
            }
            DomainEvent::RecipeStarted {
                job_id,
                requester_agent_id,
                power_owner_agent_id: Some(payer),
                power_required,
                emergency_power_obligation: None,
                ..
            } if payer == stock.id && requester_agent_id == stock.id => (
                *job_id,
                *power_required,
                NativeStockEvent::RecipeStart {
                    debit: *power_required,
                },
            ),
            _ => return Err(wrong()),
        };
        if stock.kind != ResourceKind::Electricity
            || debit < 0
            || available < debit
            || available.checked_sub(debit) != Some(stock.amount)
        {
            return Err(wrong());
        }
        pay_native_actor_stock_lookup(self.agent_resource_updates.len(), stock.id, ctx)?;
        if let Some(row) = self.agent_resource_updates.get(stock.id) {
            ctx.charge_work(4, (2 * size_of::<(ResourceKind, i64)>()) as u64)?;
            if row.resources.get(ResourceKind::Electricity) != available {
                return Err(wrong());
            }
        }
        self.prepare_stock_event(action_id, guard, kind, [Some(stock), None], maximum, ctx)
    }

    pub(in crate::world) fn prepare_native_collect_data_stock<C: FnMut() -> bool>(
        &self,
        source: NativeCollectDataStock<'_>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedNativeActorStocks, PagedActionError> {
        let (guard, action_id, event, stock, [electricity_before, data_before]) =
            source.into_stage_input();
        let wrong = || PagedActionError::Invalid("native CollectData Actor stock source");
        ctx.charge_work(
            12,
            add(mul_action(stock.id.len(), 2)?, 6 * size_of::<i64>())? as u64,
        )?;
        let fields = CollectionStockFields::from_event(event).ok_or_else(wrong)?;
        let Some((ResourceKind::Data, data_after)) = stock.other_edit else {
            return Err(wrong());
        };
        if fields.collector != stock.id
            || stock.kind != ResourceKind::Electricity
            || fields.electricity_cost <= 0
            || fields.data_amount <= 0
            || fields.nonce == Some(0)
            || checked_resource_remove_v1(
                ResourceKind::Electricity,
                electricity_before,
                fields.electricity_cost,
            )
            .ok()
                != Some(stock.amount)
            || checked_resource_add_v1(ResourceKind::Data, data_before, fields.data_amount).ok()
                != Some(data_after)
        {
            return Err(wrong());
        }
        pay_native_actor_stock_lookup(self.agent_resource_updates.len(), stock.id, ctx)?;
        if let Some(current) = self.agent_resource_updates.get(stock.id) {
            ctx.charge_work(8, (4 * size_of::<(ResourceKind, i64)>()) as u64)?;
            if current.resources.get(ResourceKind::Electricity) != electricity_before
                || current.resources.get(ResourceKind::Data) != data_before
            {
                return Err(wrong());
            }
        }
        self.prepare_stock_event(
            action_id,
            guard,
            NativeStockEvent::CollectData {
                electricity_cost: fields.electricity_cost,
                data_amount: fields.data_amount,
                nonce: fields.nonce,
            },
            [Some(stock), None],
            maximum,
            ctx,
        )
    }

    fn prepare_stock_event<C: FnMut() -> bool>(
        &self,
        action_id: ActionId,
        guard: PreparedGuard,
        event: NativeStockEvent<&str>,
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
        let collects_data = matches!(&event, NativeStockEvent::CollectData { .. });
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
                !std::ptr::eq(&row.resources, source.stock)
                    || (!collects_data && source.other_edit.is_some())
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
        let event_bytes = match &event {
            NativeStockEvent::Contract(id) => id.len(),
            NativeStockEvent::Market { .. } => 0,
            NativeStockEvent::ResourceTransfer { .. }
            | NativeStockEvent::Transit { .. }
            | NativeStockEvent::Power { .. }
            | NativeStockEvent::FactoryBuild { .. }
            | NativeStockEvent::RecipeStart { .. }
            | NativeStockEvent::CollectData { .. } => 0,
        };
        ctx.charge_work(1, event_bytes as u64)?;
        let temporary_bytes = add(size_of::<PreparedNativeActorStocks>(), event_bytes)?;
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
                // A checked grant can partially offset legacy negative electricity.
                // Only PowerRead::redeem and its verified predecessor permit that.
                if matches!(&event, NativeStockEvent::Power { .. }) && source.amount < 0 {
                    resources
                        .amounts
                        .insert(ResourceKind::Electricity, source.amount);
                } else {
                    resources
                        .set(source.kind, source.amount)
                        .map_err(|_| PagedActionError::Invalid("native Actor resource amount"))?;
                }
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
            action_id,
            event: match event {
                NativeStockEvent::Power { units, nonce } => {
                    NativeStockEvent::Power { units, nonce }
                }
                NativeStockEvent::Contract(id) => NativeStockEvent::Contract(id.to_owned()),
                NativeStockEvent::Market { kind, amount } => {
                    NativeStockEvent::Market { kind, amount }
                }
                NativeStockEvent::Transit { tariff } => NativeStockEvent::Transit { tariff },
                NativeStockEvent::ResourceTransfer { kind, amount } => {
                    NativeStockEvent::ResourceTransfer { kind, amount }
                }
                NativeStockEvent::FactoryBuild {
                    debit,
                    before,
                    after,
                } => NativeStockEvent::FactoryBuild {
                    debit,
                    before,
                    after,
                },
                NativeStockEvent::RecipeStart { debit } => NativeStockEvent::RecipeStart { debit },
                NativeStockEvent::CollectData {
                    electricity_cost,
                    data_amount,
                    nonce,
                } => NativeStockEvent::CollectData {
                    electricity_cost,
                    data_amount,
                    nonce,
                },
            },
            guard,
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

/// One participant is prepared and installed inside the typed journal callback.
/// Zero deltas must preserve missing resource keys, including on a second settlement.
pub(in crate::world) struct PreparedWarStock {
    key: String,
    update: crate::state::CommandAgentResourceUpdate,
    replacement: MemoryReservation,
    patch_bytes: usize,
    _temporary: MemoryReservation,
}

impl PreparedWarStock {
    pub(in crate::world::capability_authorization_command_stage) fn install(
        self,
        stage: &mut TrustedCommandStage<'_>,
    ) {
        let old = std::mem::replace(
            &mut stage
                .indexed_seed_fees
                .as_mut()
                .expect("paid war participant")
                .resources,
            self.replacement,
        );
        stage.agent_resource_updates.insert(self.key, self.update);
        stage.indexed_resource_patch_bytes = self.patch_bytes;
        drop(old);
    }
}

impl TrustedCommandStage<'_> {
    pub(in crate::world) fn prepare_war_stock<C: FnMut() -> bool>(
        &self,
        id: &str,
        stock: &ResourceStock,
        edits: [Option<(ResourceKind, i64)>; 2],
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedWarStock, PagedActionError> {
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
            return Err(PagedActionError::Invalid("war participant stock pool"));
        }

        pay_native_actor_stock_lookup(self.agent_resource_updates.len(), id, ctx)?;
        let current = self.agent_resource_updates.get(id);
        if current.is_some_and(|row| !std::ptr::eq(&row.resources, stock)) {
            return Err(PagedActionError::Invalid("war participant stock source"));
        }
        let count = add(
            self.agent_resource_updates.len(),
            usize::from(current.is_none()),
        )?;
        let patch_bytes =
            next_resource_patch_bytes(self.indexed_resource_patch_bytes, current.is_some(), id)
                .map_err(PagedActionError::World)?;
        let bytes = add(
            tree::<String, crate::state::CommandAgentResourceUpdate>(count)?,
            add(patch_bytes, tree::<ResourceKind, i64>(2)?)?,
        )?;
        let temporary = size_of::<PreparedWarStock>();
        if add(bytes, temporary)? > maximum {
            return Err(PagedActionError::Invalid("war participant stock bound"));
        }
        ctx.charge_work(
            128,
            add(
                id.len(),
                mul_action(stock.amounts.len(), size_of::<(ResourceKind, i64)>())?,
            )? as u64,
        )?;
        let replacement = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let fee = ctx
            .memory_budget()
            .reserve(temporary, MemoryClass::Ordinary)?;
        let mut resources = stock.clone();
        for (kind, amount) in edits.into_iter().flatten() {
            resources
                .set(kind, amount)
                .map_err(|_| PagedActionError::Invalid("war participant balance"))?;
        }
        Ok(PreparedWarStock {
            key: id.to_owned(),
            update: crate::state::CommandAgentResourceUpdate {
                resources,
                last_active: self.now,
            },
            replacement,
            patch_bytes,
            _temporary: fee,
        })
    }
}

fn market_stock_fields(event: &DomainEvent) -> Option<(&str, Option<&str>, ResourceKind, i64)> {
    match event {
        DomainEvent::ModuleArtifactDeployed {
            publisher_agent_id: actor,
            fee_kind,
            fee_amount,
            ..
        }
        | DomainEvent::ModuleArtifactListed {
            seller_agent_id: actor,
            fee_kind,
            fee_amount,
            ..
        }
        | DomainEvent::ModuleArtifactDelisted {
            seller_agent_id: actor,
            fee_kind,
            fee_amount,
            ..
        }
        | DomainEvent::ModuleArtifactDestroyed {
            owner_agent_id: actor,
            fee_kind,
            fee_amount,
            ..
        } => Some((actor, None, *fee_kind, *fee_amount)),
        DomainEvent::ModuleArtifactSaleCompleted {
            buyer_agent_id,
            seller_agent_id,
            price_kind,
            price_amount,
            ..
        } => Some((
            buyer_agent_id,
            Some(seller_agent_id),
            *price_kind,
            *price_amount,
        )),
        _ => None,
    }
}

impl TrustedCommandStage<'_> {
    pub(in crate::world) fn apply_completion_credit<C: FnMut() -> bool>(
        &mut self,
        credit:crate::world::paged_actions::commands::authorization::tick::material_transit::TransitCredit<'_>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        let (paid, amount) = credit.into_stage_input();
        pay_native_actor_stock_lookup(self.agent_resource_updates.len(), paid.id, ctx)?;
        let current = self.agent_resource_updates.get(paid.id);
        let stock = current.map_or(paid.stock, |r| &r.resources);
        let before = current.map_or(paid.amount, |r| r.resources.get(ResourceKind::Electricity));
        let after = match checked_resource_add_v1(ResourceKind::Electricity, before, amount) {
            Ok(after) => after,
            Err(error) => {
                let (reason, fee) = crate::world::paid_diagnostic::prepare(
                    format_args!("logistics tariff credit failed: {error:?}"),
                    size_of::<crate::WorldError>(),
                    maximum,
                    "transit credit",
                    ctx,
                )?;
                return Err(crate::world::effect_event_stage::StageError::PaidWorld {
                    error: crate::WorldError::ResourceBalanceInvalid { reason },
                    _fee: fee,
                }
                .into());
            }
        };
        let data = if current.is_none() {
            paid.other_edit
        } else {
            None
        };
        let mut prepared = self.prepare_war_stock(
            paid.id,
            stock,
            [Some((ResourceKind::Electricity, after)), data],
            maximum,
            ctx,
        )?;
        prepared.update.last_active = current.map_or(paid.last_active, |r| r.last_active);
        prepared.install(self);
        Ok(())
    }
}

impl TrustedCommandStage<'_> {
    pub(in crate::world) fn supply_power<C: FnMut() -> bool>(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<i64>, PagedActionError> {
        pay_native_actor_stock_lookup(self.agent_resource_updates.len(), id, ctx)?;
        ctx.charge_work(4, 64)?;
        Ok(self
            .agent_resource_updates
            .get(id)
            .map(|row| row.resources.get(ResourceKind::Electricity)))
    }

    /// Keep non-power balances and passive activity from the current Stage.
    pub(in crate::world) fn apply_supply_power<C: FnMut() -> bool>(
        &mut self,
        source: NativeActorStock<'_>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        pay_native_actor_stock_lookup(self.agent_resource_updates.len(), source.id, ctx)?;
        let current = self.agent_resource_updates.get(source.id);
        let stock = current.map_or(source.stock, |row| &row.resources);
        let data = if current.is_none() {
            source.other_edit
        } else {
            None
        };
        let mut write = self.prepare_war_stock(
            source.id,
            stock,
            [Some((ResourceKind::Electricity, source.amount)), data],
            maximum,
            ctx,
        )?;
        write.update.last_active = current.map_or(source.last_active, |row| {
            row.last_active.max(source.last_active)
        });
        write.install(self);
        Ok(())
    }
}
