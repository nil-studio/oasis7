//! Latest logistics rows and the detached, paid material transfer contribution.
use super::{
    FrontData, PublishedActionResult, TickFrame,
    agents::{AgentRows, PreparedBuildActor, pay_lookup},
    build_factory::MapGrowth,
    factories::FactoryRows,
    materials::{MaterialRows, PreparedTransitMaterials},
    rule_settlement::{RuleActionOrigin, SettledRuleAction},
};
use crate::world::{
    capability_authorization_command_stage::{
        MaterialTransferEventKind,
        module_charge::{NativeActorStock, PreparedNativeActorStocks},
    },
    effect_event_stage::StageError,
    logistics::{
        material_transit_priority_for_profile,
        route_source::{Route, RouteSource},
    },
    material_transfer_admission::{self, FactoryLedgerLookup, TransferRead, TransferRequest},
    paged_actions::PagedActionError,
    paid_diagnostic,
};
use crate::{
    ActionEnvelope, ActionId, CausedBy, DomainEvent, MaterialLedgerId, MaterialTransitJobState,
    MaterialTransitPriority, RejectReason, WorldError, WorldState,
};
use oasis7_agent_api::world_resource::ResourceKind;
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};
use oasis7_world_state::{
    control_page_cbor::{
        ControlPageContext, DomainEventParts, OwnedTickDomainEvent, TickEventMeta, TickTextList,
    },
    events::LogisticsOwnerPayout,
    state::{
        CommandAgentResourceUpdate, MaterialTransferReceiptV1, TickMaterialReplayFields,
        industry_transition::material_replay::{
            DirectTransferPlan, DirectTransferReplay, MaterialReplayError, MaterialReplayRoute,
            MaterialReplaySource, TransitStartReplay, plan_direct_material_transfer,
            plan_material_transit_start,
        },
    },
};
use std::collections::{BTreeMap, BTreeSet};

type Result<T> = std::result::Result<T, PagedActionError>;
const CAPACITY: &str = "tick material transit capacity or source pool";

#[path = "paged_tick_logistics_route_availability.rs"]
mod availability;
#[path = "paged_tick_transit_completion.rs"]
mod completion;
pub(in crate::world) use completion::{NativeTransitCompletion, TransitCredit};
#[path = "paged_tick_industry_governance.rs"]
mod industry_governance;
use oasis7_world_state::state::{LogisticsRouteV1, TickIndustryEdits, TickIndustryRow};

fn invalid() -> PagedActionError {
    PagedActionError::Invalid(CAPACITY)
}

fn retain(fees: &mut Option<MemoryReservation>, mut new: MemoryReservation) {
    match fees {
        Some(fees) => fees
            .merge(&mut new)
            .expect("prequalified Tick logistics pool"),
        None => *fees = Some(new),
    }
}

pub(super) struct TransitRows<'a> {
    completion: completion::CompletionRows,
    base: &'a WorldState,
    pub(super) industry: TickIndustryEdits,
    industry_nodes: [Option<MemoryReservation>; 5],
    route_reservations: BTreeMap<String, i64>,
    route_availability: BTreeMap<String, bool>,
    completed_routes: BTreeSet<String>,
    direct_receipts: BTreeMap<ActionId, MaterialTransferReceiptV1>,
    pending: BTreeMap<ActionId, MaterialTransitJobState>,
    route_nodes: Option<MemoryReservation>,
    availability_nodes: Option<MemoryReservation>,
    completed_nodes: Option<MemoryReservation>,
    receipt_nodes: Option<MemoryReservation>,
    pending_nodes: Option<MemoryReservation>,
    owned_fields: Option<MemoryReservation>,
    pool: MemoryBudget,
}

impl<'a> TransitRows<'a> {
    pub(super) fn new(base: &'a WorldState, pool: &MemoryBudget) -> Self {
        Self {
            completion: Default::default(),
            base,
            industry: TickIndustryEdits::default(),
            industry_nodes: std::array::from_fn(|_| None),
            route_reservations: BTreeMap::new(),
            route_availability: BTreeMap::new(),
            completed_routes: BTreeSet::new(),
            direct_receipts: BTreeMap::new(),
            pending: BTreeMap::new(),
            route_nodes: None,
            availability_nodes: None,
            completed_nodes: None,
            receipt_nodes: None,
            pending_nodes: None,
            owned_fields: None,
            pool: pool.clone(),
        }
    }

    fn qualify<C: FnMut() -> bool>(&self, ctx: &mut ControlPageContext<'_, C>) -> Result<()> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, size_of::<Self>() as u64)?;
        if self
            .completion
            .fee
            .as_ref()
            .is_some_and(|f| !f.uses_budget(ctx.memory_budget()))
            || self
                .industry_nodes
                .iter()
                .flatten()
                .any(|fee| !fee.uses_budget(ctx.memory_budget()))
            || !self.pool.same_pool(ctx.memory_budget())
            || [
                &self.route_nodes,
                &self.availability_nodes,
                &self.completed_nodes,
                &self.receipt_nodes,
                &self.pending_nodes,
                &self.owned_fields,
            ]
            .into_iter()
            .flatten()
            .any(|fee| !fee.uses_budget(ctx.memory_budget()))
        {
            return Err(invalid());
        }
        Ok(())
    }

    pub(super) fn pay_new_route<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        if !self.industry.routes.is_empty() {
            pay_lookup(self.industry.routes.len(), key, ctx)?;
        }
        Ok(())
    }
    pub(super) fn pay_new_material<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        if !self.industry.materials.is_empty() {
            pay_lookup(self.industry.materials.len(), key, ctx)?;
        }
        Ok(())
    }
    fn lookup_row(&self, key: &str) -> Option<(&String, &LogisticsRouteV1)> {
        self.industry
            .routes
            .get_key_value(key)
            .map(|(k, v)| (k, &*v.0))
            .or_else(|| self.base.logistics_routes.get_key_value(key))
    }
    pub(super) fn material_profile(&self, key: &str) -> Option<&crate::MaterialProfileV1> {
        self.industry
            .materials
            .get(key)
            .map(|v| &*v.0)
            .or_else(|| self.base.material_profiles.get(key))
    }

    pub(super) fn completed_route<C: FnMut() -> bool>(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool> {
        self.qualify(ctx)?;
        pay_lookup(self.completed_routes.len(), id, ctx)?;
        if self.completed_routes.contains(id) {
            return Ok(true);
        }
        let committed = &self.base.completed_logistics_route_ids;
        pay_lookup(committed.len(), id, ctx)?;
        Ok(committed.contains(id))
    }

    pub(super) fn has_route_availability(&self) -> bool {
        !self.route_availability.is_empty()
    }

    pub(super) fn projection_base_matches(&self, state: &WorldState) -> bool {
        std::ptr::eq(self.base, state)
    }

    pub(super) fn projection<'row, C: FnMut() -> bool>(
        &'row self,
        materials: &'row MaterialRows<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<TickMaterialReplayFields<'row>> {
        self.qualify(ctx)?;
        let (normalized_world, material_balances) = materials.transit_projection(ctx)?;
        Ok(TickMaterialReplayFields {
            industry: &self.industry,
            normalized_world,
            material_balances,
            route_reservations: &self.route_reservations,
            route_availability: &self.route_availability,
            completed_routes: &self.completed_routes,
            direct_receipts: &self.direct_receipts,
            pending_transits: &self.pending,
        })
    }
}

struct TransferView<'r, 'w, 'c, 'ctx, C> {
    logistics: &'r TransitRows<'w>,
    materials: &'r MaterialRows<'w>,
    factories: &'r FactoryRows<'w>,
    actors: &'r AgentRows<'w>,
    stock: Option<&'r BTreeMap<String, CommandAgentResourceUpdate>>,
    ctx: &'c mut ControlPageContext<'ctx, C>,
}

fn staged_stock<'a, C: FnMut() -> bool>(
    rows: &'a BTreeMap<String, CommandAgentResourceUpdate>,
    id: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<&'a CommandAgentResourceUpdate>> {
    pay_lookup(rows.len(), id, ctx)?;
    Ok(rows.get(id))
}

impl<C: FnMut() -> bool> TransferView<'_, '_, '_, '_, C> {
    fn latest_electricity(&mut self, id: &str) -> Result<i64> {
        if let Some(rows) = self.stock
            && let Some(row) = staged_stock(rows, id, self.ctx)?
        {
            self.ctx
                .charge_work(4, 2 * std::mem::size_of::<(ResourceKind, i64)>() as u64)?;
            return Ok(row.resources.get(ResourceKind::Electricity));
        }
        self.actors.build_actor_electricity(id, self.ctx)
    }
}

impl<'r, C: FnMut() -> bool> TransferRead<'r> for TransferView<'r, '_, '_, '_, C> {
    type Error = PagedActionError;

    fn base_state(&self) -> &'r WorldState {
        self.logistics.base
    }

    fn charge(&mut self, visits: u64, bytes: u64) -> Result<()> {
        self.ctx.charge_work(visits, bytes)?;
        Ok(())
    }

    fn actor_exists(&mut self, id: &str) -> Result<bool> {
        self.actors.build_actor_exists(id, self.ctx)
    }

    fn electricity(&mut self, id: &str) -> Result<i64> {
        self.latest_electricity(id)
    }

    fn material(&mut self, ledger: &MaterialLedgerId, kind: &str) -> Result<i64> {
        self.materials.raw_balance(ledger, kind, self.ctx)
    }

    fn stack_limit(&mut self, kind: &str) -> Result<Option<i64>> {
        self.logistics.pay_new_material(kind, self.ctx)?;
        pay_lookup(self.logistics.profile_count(), kind, self.ctx)?;
        Ok(self
            .logistics
            .material_profile(kind)
            .map(|profile| profile.stack_limit))
    }

    fn factory_endpoint(&mut self, id: &str) -> Result<FactoryLedgerLookup<'r>> {
        if self.factories.service_retired(id, self.ctx)? {
            return Ok(FactoryLedgerLookup::Retired);
        }
        Ok(match self.factories.read(id, self.ctx)? {
            Some(read) => FactoryLedgerLookup::Active(read.factory()),
            None => FactoryLedgerLookup::Missing,
        })
    }

    fn priority(&mut self, kind: &str) -> Result<MaterialTransitPriority> {
        self.logistics.pay_new_material(kind, self.ctx)?;
        pay_lookup(self.logistics.profile_count(), kind, self.ctx)?;
        let comparisons = (kind.len() as u64).saturating_mul(8);
        self.ctx
            .charge_work(comparisons.max(1), comparisons.saturating_mul(12))?;
        Ok(material_transit_priority_for_profile(
            self.logistics.material_profile(kind),
            kind,
        ))
    }

    fn loss_bps(&mut self, kind: &str) -> Result<i64> {
        self.logistics.pay_new_material(kind, self.ctx)?;
        pay_lookup(self.logistics.profile_count(), kind, self.ctx)?;
        Ok(self.logistics.loss_bps(kind))
    }
    fn spatial_loss_bps(
        &mut self,
        b: i64,
        f: &MaterialLedgerId,
        t: &MaterialLedgerId,
        p: &crate::world::logistics::route_source::BorrowedPathPlan<'_>,
        now: WorldTime,
    ) -> Result<i64> {
        super::spatial_beacon::paid_spatial_transit_loss_bps(
            self.factories,
            b,
            f,
            t,
            p,
            now,
            self.ctx,
        )
    }

    fn pending_count(&mut self) -> Result<usize> {
        self.ctx.charge_work(2, (2 * size_of::<usize>()) as u64)?;
        self.logistics
            .base
            .pending_material_transits
            .len()
            .checked_add(self.logistics.pending.len())
            .ok_or_else(invalid)
    }
}

fn pay_id_lookup<C: FnMut() -> bool>(
    count: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    let visits = 12 * (u64::from(count.max(1).ilog2()) + 1);
    ctx.charge_work(visits, visits.saturating_mul(size_of::<ActionId>() as u64))?;
    Ok(())
}

impl<'r, C: FnMut() -> bool> MaterialReplaySource<'r> for TransferView<'r, '_, '_, '_, C> {
    type Error = PagedActionError;
    type Reservation = MemoryReservation;

    fn charge(&mut self, visits: usize, bytes: usize) -> Result<()> {
        self.ctx.charge_work(visits as u64, bytes as u64)?;
        Ok(())
    }

    fn reserve_routes(&mut self, bytes: usize) -> Result<Self::Reservation> {
        Ok(self
            .ctx
            .memory_budget()
            .reserve(bytes, MemoryClass::Ordinary)?)
    }

    fn receipt(&mut self, id: ActionId) -> Result<Option<&'r MaterialTransferReceiptV1>> {
        pay_id_lookup(self.logistics.direct_receipts.len(), self.ctx)?;
        if let Some(receipt) = self.logistics.direct_receipts.get(&id) {
            return Ok(Some(receipt));
        }
        let base = &self.logistics.base.direct_material_transfer_receipts;
        pay_id_lookup(base.len(), self.ctx)?;
        Ok(base.get(&id))
    }

    fn balance(&mut self, ledger: &MaterialLedgerId, kind: &str) -> Result<i64> {
        self.materials.build_balance(ledger, kind, self.ctx)
    }

    fn has_transit(&mut self, id: ActionId) -> Result<bool> {
        let base = self.logistics.base;
        for count in [
            self.logistics.pending.len(),
            base.pending_material_transits.len(),
            base.settled_logistics_transit_ids.len(),
        ] {
            pay_id_lookup(count, self.ctx)?;
        }
        Ok(self.logistics.pending.contains_key(&id)
            || base.pending_material_transits.contains_key(&id)
            || base.settled_logistics_transit_ids.contains(&id))
    }

    fn route(&mut self, key: &str) -> Result<Option<MaterialReplayRoute>> {
        self.logistics.pay_new_route(key, self.ctx)?;
        pay_lookup(self.logistics.route_count(), key, self.ctx)?;
        pay_lookup(self.logistics.route_reservations.len(), key, self.ctx)?;
        if self.logistics.has_route_availability() {
            pay_lookup(self.logistics.route_availability.len(), key, self.ctx)?;
        }
        Ok(self.logistics.route(key).map(|route| MaterialReplayRoute {
            available: route.available,
            capacity: route.row.capacity_units,
            reserved: route.reserved_capacity,
        }))
    }

    fn electricity(&mut self, id: &str) -> Result<Option<i64>> {
        if !self.actors.build_actor_exists(id, self.ctx)? {
            return Ok(None);
        }
        Ok(Some(self.latest_electricity(id)?))
    }
}

struct RouteWrite {
    id: String,
    capacity: i64,
    is_new: bool,
    fee: MemoryReservation,
}

struct PreparedRoutes {
    changes: Vec<RouteWrite>,
    growth: MapGrowth,
    _scratch: MemoryReservation,
}

impl PreparedRoutes {
    fn prepare<'id, C: FnMut() -> bool, I: Iterator<Item = (&'id str, i64)>>(
        rows: &TransitRows<'_>,
        updates: impl Fn() -> I,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self> {
        let len = updates().count();
        let bytes = len
            .checked_mul(size_of::<RouteWrite>())
            .ok_or_else(invalid)?;
        ctx.charge_work(len as u64, bytes as u64)?;
        let scratch = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let mut changes = Vec::with_capacity(len);
        let mut count = rows.route_reservations.len();
        for (id, capacity) in updates() {
            pay_lookup(rows.route_reservations.len(), id, ctx)?;
            let is_new = !rows.route_reservations.contains_key(id);
            count = count.checked_add(usize::from(is_new)).ok_or_else(invalid)?;
            ctx.charge_work(1, id.len() as u64)?;
            let fee = ctx
                .memory_budget()
                .reserve(id.len(), MemoryClass::Ordinary)?;
            changes.push(RouteWrite {
                id: id.to_owned(),
                capacity,
                is_new,
                fee,
            });
        }
        for change in &changes {
            pay_lookup(count, &change.id, ctx)?;
        }
        let growth = MapGrowth::prepare::<String, i64, _>(count, rows.route_nodes.as_ref(), ctx)?;
        Ok(Self {
            changes,
            growth,
            _scratch: scratch,
        })
    }

    fn apply(self, rows: &mut TransitRows<'_>) {
        self.growth.apply(&mut rows.route_nodes);
        for RouteWrite {
            id,
            capacity,
            is_new,
            fee,
        } in self.changes
        {
            if is_new {
                rows.route_reservations.insert(id, capacity);
                retain(&mut rows.owned_fields, fee);
            } else {
                *rows
                    .route_reservations
                    .get_mut(&id)
                    .expect("staged route update") = capacity;
                drop(id);
                drop(fee);
            }
        }
    }
}

struct NewRow<T> {
    value: T,
    fee: MemoryReservation,
    growth: MapGrowth,
}

struct TransferWrites {
    materials: PreparedTransitMaterials,
    actor: Option<PreparedBuildActor>,
    tariff_electricity: Option<i64>,
    routes: Option<PreparedRoutes>,
    completed: Option<NewRow<String>>,
    receipt: Option<NewRow<MaterialTransferReceiptV1>>,
    pending: Option<NewRow<MaterialTransitJobState>>,
}

/// One tariff amount derived from the real paid native replay predecessor.
pub(in crate::world) struct NativeTransitTariff<'a> {
    original: TransitStartReplay<'a>,
    stock: NativeActorStock<'a>,
}

impl<'a> NativeTransitTariff<'a> {
    pub(in crate::world) fn into_stage_input(
        self,
    ) -> (TransitStartReplay<'a>, NativeActorStock<'a>) {
        (self.original, self.stock)
    }
}

impl TransferWrites {
    fn apply(
        self,
        materials: &mut MaterialRows<'_>,
        actors: &mut AgentRows<'_>,
        rows: &mut TransitRows<'_>,
    ) {
        self.materials.apply(materials);
        if let Some(actor) = self.actor {
            actor.apply(actors);
        }
        if let Some(routes) = self.routes {
            routes.apply(rows);
        }
        if let Some(NewRow { value, fee, growth }) = self.completed {
            growth.apply(&mut rows.completed_nodes);
            rows.completed_routes.insert(value);
            retain(&mut rows.owned_fields, fee);
        }
        if let Some(NewRow { value, fee, growth }) = self.receipt {
            growth.apply(&mut rows.receipt_nodes);
            rows.direct_receipts.insert(value.transfer_id, value);
            retain(&mut rows.owned_fields, fee);
        }
        if let Some(NewRow { value, fee, growth }) = self.pending {
            growth.apply(&mut rows.pending_nodes);
            rows.pending.insert(value.job_id, value);
            retain(&mut rows.owned_fields, fee);
        }
    }
}

fn owned_fee<C: FnMut() -> bool>(
    [actor, kind]: [&str; 2],
    [from, to]: [&MaterialLedgerId; 2],
    optional: [Option<&str>; 2],
    route_ids: &[String],
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<MemoryReservation> {
    let ledger_bytes = material_transfer_admission::ledger_text(from)
        .saturating_add(material_transfer_admission::ledger_text(to));
    let mut bytes = usize::try_from(ledger_bytes).map_err(|_| invalid())?;
    let route_nodes = route_ids
        .len()
        .checked_mul(size_of::<String>())
        .ok_or_else(invalid)?;
    bytes = bytes.checked_add(route_nodes).ok_or_else(invalid)?;
    for part in [Some(actor), Some(kind)]
        .into_iter()
        .chain(optional)
        .flatten()
        .chain(route_ids.iter().map(String::as_str))
    {
        ctx.charge_work(1, part.len() as u64)?;
        bytes = bytes.checked_add(part.len()).ok_or_else(invalid)?;
    }
    ctx.charge_work(2, ledger_bytes.saturating_add(route_nodes as u64))?;
    if bytes > maximum {
        return Err(invalid());
    }
    Ok(ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?)
}

fn replay_error<C: FnMut() -> bool>(
    error: MaterialReplayError<'_, PagedActionError>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<PagedActionError> {
    match error {
        MaterialReplayError::Source(error) => Ok(error),
        MaterialReplayError::Capacity => Ok(invalid()),
        MaterialReplayError::Rejected(reason) => {
            let (reason, fee) = paid_diagnostic::prepare(
                format_args!("{reason}"),
                size_of::<WorldError>(),
                maximum,
                CAPACITY,
                ctx,
            )?;
            Ok(StageError::PaidWorld {
                error: WorldError::ResourceBalanceInvalid { reason },
                _fee: fee,
            }
            .into())
        }
    }
}

fn prepare_direct<C: FnMut() -> bool>(
    input: DirectTransferReplay<'_>,
    now: u64,
    maximum: usize,
    mut view: TransferView<'_, '_, '_, '_, C>,
) -> Result<TransferWrites> {
    let plan = match plan_direct_material_transfer(&mut view, input) {
        Ok(plan) => plan,
        Err(error) => return Err(replay_error(error, maximum, view.ctx)?),
    };
    let DirectTransferPlan::Apply {
        source,
        destination,
    } = plan
    else {
        return Ok(TransferWrites {
            materials: view
                .materials
                .prepare_transit_materials([None, None], view.ctx)?,
            actor: None,
            tariff_electricity: None,
            routes: None,
            completed: None,
            receipt: None,
            pending: None,
        });
    };
    let materials = view.materials.prepare_transit_materials(
        [
            (input.from != input.to).then_some((input.from, input.kind, source)),
            Some((input.to, input.kind, destination)),
        ],
        view.ctx,
    )?;
    let actor = view
        .actors
        .prepare_build_actor(input.actor, None, now, view.ctx)?;
    let rows = view.logistics;
    let completed = if let Some(id) = input
        .route_id
        .filter(|id| !oasis7_agent_api::world_action::is_colocated_handoff_provenance_tag(id))
    {
        pay_lookup(rows.completed_routes.len(), id, view.ctx)?;
        if rows.completed_routes.contains(id) {
            None
        } else {
            let count = rows
                .completed_routes
                .len()
                .checked_add(1)
                .ok_or_else(invalid)?;
            pay_lookup(count, id, view.ctx)?;
            let growth = MapGrowth::prepare::<String, (), _>(
                count,
                rows.completed_nodes.as_ref(),
                view.ctx,
            )?;
            view.ctx.charge_work(1, id.len() as u64)?;
            let fee = view
                .ctx
                .memory_budget()
                .reserve(id.len(), MemoryClass::Ordinary)?;
            Some(NewRow {
                value: id.to_string(),
                fee,
                growth,
            })
        }
    } else {
        None
    };
    let receipt = if input.transfer_id.is_some() {
        let count = rows
            .direct_receipts
            .len()
            .checked_add(1)
            .ok_or_else(invalid)?;
        pay_id_lookup(count, view.ctx)?;
        let growth = MapGrowth::prepare::<ActionId, MaterialTransferReceiptV1, _>(
            count,
            rows.receipt_nodes.as_ref(),
            view.ctx,
        )?;
        let fee = owned_fee(
            [input.actor, input.kind],
            [input.from, input.to],
            [input.route_id, None],
            &[],
            maximum,
            view.ctx,
        )?;
        Some(NewRow {
            value: input.receipt().expect("identified transfer"),
            fee,
            growth,
        })
    } else {
        None
    };
    Ok(TransferWrites {
        materials,
        actor: Some(actor),
        tariff_electricity: None,
        routes: None,
        completed,
        receipt,
        pending: None,
    })
}

fn prepare_started<C: FnMut() -> bool>(
    input: TransitStartReplay<'_>,
    now: u64,
    maximum: usize,
    mut view: TransferView<'_, '_, '_, '_, C>,
) -> Result<TransferWrites> {
    let plan = match plan_material_transit_start(&mut view, input, false) {
        Ok(plan) => plan,
        Err(error) => return Err(replay_error(error, maximum, view.ctx)?),
    };
    let materials = view.materials.prepare_transit_materials(
        [
            plan.source.map(|balance| (input.from, input.kind, balance)),
            None,
        ],
        view.ctx,
    )?;
    let rows = view.logistics;
    let routes = PreparedRoutes::prepare(rows, || plan.route_updates(), view.ctx)?;
    let actor = if plan.touch_actor {
        Some(
            view.actors
                .prepare_build_actor(input.actor, plan.electricity, now, view.ctx)?,
        )
    } else {
        None
    };
    let count = rows.pending.len().checked_add(1).ok_or_else(invalid)?;
    pay_id_lookup(count, view.ctx)?;
    let growth = MapGrowth::prepare::<ActionId, MaterialTransitJobState, _>(
        count,
        rows.pending_nodes.as_ref(),
        view.ctx,
    )?;
    let fee = owned_fee(
        [input.actor, input.kind],
        [input.from, input.to],
        [input.route_id, input.path_id],
        input.route_ids,
        maximum,
        view.ctx,
    )?;
    Ok(TransferWrites {
        materials,
        actor,
        tariff_electricity: plan.electricity,
        routes: Some(routes),
        completed: None,
        receipt: None,
        pending: Some(NewRow {
            value: input.pending(),
            fee,
            growth,
        }),
    })
}

fn reroute_body<C: FnMut() -> bool>(
    request: &TransferRequest<'_>,
    event: &DomainEvent,
    rows: &TransitRows<'_>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<OwnedTickDomainEvent>> {
    let Some(transfer) =
        TransitStartReplay::from_event(event).filter(|start| start.reroute_count != 0)
    else {
        return Ok(None);
    };
    let mut original_ids = [""; 8];
    let original_refs = if request.path.route_ids.is_empty() {
        if let Some(id) = request.path.legacy_id {
            original_ids[0] = id;
        }
        &original_ids[..usize::from(request.path.legacy_id.is_some())]
    } else {
        for (slot, id) in original_ids.iter_mut().zip(request.path.route_ids) {
            *slot = id;
        }
        &original_ids[..request.path.route_ids.len()]
    };
    let mut digest = [0; 64];
    let original_path_id = if original_refs.is_empty() {
        None
    } else {
        material_transfer_admission::paid_path_id(original_refs, &mut digest, ctx)?;
        Some(std::str::from_utf8(&digest).map_err(|_| invalid())?)
    };

    let mut owners = [("", 0_i64); 8];
    let mut len = 0;
    for id in transfer.route_ids {
        pay_lookup(rows.route_count(), id, ctx)?;
        rows.pay_new_route(id, ctx)?;
        let Some((_, route)) = rows.lookup_row(id) else {
            continue;
        };
        let amount = route
            .tariff_electricity_per_unit
            .saturating_mul(transfer.amount)
            .max(0);
        if amount == 0 {
            continue;
        }
        let owner = route.owner_agent_id.as_str();
        let mut existing = None;
        for (index, (key, _)) in owners[..len].iter().enumerate() {
            ctx.charge_work(1, (key.len() as u64).saturating_add(owner.len() as u64))?;
            if *key == owner {
                existing = Some(index);
                break;
            }
        }
        if let Some(index) = existing {
            owners[index].1 = owners[index].1.saturating_add(amount);
        } else {
            owners[len] = (owner, amount);
            len += 1;
        }
    }
    let owners = &mut owners[..len];
    let names = owners.iter().try_fold(0_usize, |total, (id, _)| {
        total.checked_add(id.len()).ok_or_else(invalid)
    })?;
    let visits = (len as u64).saturating_mul(len as u64).max(1);
    ctx.charge_work(visits, visits.saturating_mul(names as u64))?;
    owners.sort_unstable_by_key(|(id, _)| *id);
    let payout_bytes = len
        .checked_mul(size_of::<LogisticsOwnerPayout>())
        .and_then(|bytes| bytes.checked_add(names))
        .ok_or_else(invalid)?;
    let payout_fee = ctx
        .memory_budget()
        .reserve(payout_bytes, MemoryClass::Ordinary)?;
    let mut payouts = Vec::with_capacity(len);
    for (id, amount) in owners {
        payouts.push(LogisticsOwnerPayout {
            owner_agent_id: id.to_string(),
            electricity: *amount,
        });
    }
    let output = ctx.construct_tick_domain_event_body(
        DomainEventParts::LogisticsPathRerouted {
            requester_agent_id: transfer.actor,
            job_id: transfer.job_id,
            original_path_id,
            original_route_ids: TickTextList::Texts(original_refs),
            effective_path_id: transfer.path_id,
            effective_route_ids: TickTextList::Strings(transfer.route_ids),
            reason: "requested_path_unavailable_or_capacity_conflicted",
            reroute_count: transfer.reroute_count,
            tariff_electricity_total: transfer.tariff,
            owner_payouts: &payouts,
            governance_tax_electricity: 0,
        },
        maximum,
    )?;
    drop(payouts);
    drop(payout_fee);
    Ok(Some(output))
}

pub(super) struct TransferBodies {
    pub(super) event: OwnedTickDomainEvent,
    pub(super) reroute: Option<OwnedTickDomainEvent>,
}

pub(super) struct PublishedMaterialTransfer<'front> {
    pub(super) result: PublishedActionResult,
    pub(super) reroute: Option<PublishedActionResult>,
    pub(super) origin: RuleActionOrigin<'front>,
}

pub(super) struct MaterialTransferRejection<'a> {
    front: &'a FrontData,
    reason: &'a RejectReason,
}

impl<'a> MaterialTransferRejection<'a> {
    pub(super) fn reason_for(&self, front: &FrontData) -> Option<&'a RejectReason> {
        std::ptr::eq(self.front, front).then_some(self.reason)
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    // dark: #8600
    pub(super) fn contribute_material_transfer(
        &mut self,
        front: &FrontData,
        maximum: usize,
        admit: impl FnOnce(&TransferBodies, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Option<TransferBodies>> {
        self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            if !front.original.uses_budget(ctx.memory_budget()) {
                return Err(invalid());
            }
            Ok(())
        })?;
        let prepared = self.prepare_material_transfer(&front.original, None, maximum, admit)?;
        let Some((bodies, writes)) = prepared else {
            return Ok(None);
        };
        if let Some(writes) = writes {
            writes.apply(&mut self.materials, &mut self.agents, &mut self.transit);
        }
        Ok(Some(bodies))
    }

    // dark: #8600
    pub(super) fn publish_material_transfer<'front>(
        &mut self,
        front: &FrontData,
        settled: SettledRuleAction<'front>,
        maximum: usize,
    ) -> Result<Option<PublishedMaterialTransfer<'front>>> {
        let selected = self.admitted_rule_action(front, &settled)?;
        let stock = self
            .commands
            .stage
            .as_ref()
            .map(|stage| stage.indexed_state_root_fields(self.control))
            .transpose()?
            .map(|fields| fields.agent_resources);
        let Some((bodies, writes)) =
            self.prepare_material_transfer(selected, stock, maximum, |_, _| Ok(true))?
        else {
            return Ok(None);
        };
        if let Some(accepted) = self.prepare_front_accepted(front, maximum)? {
            self.publish_action_outcome(front, accepted, maximum)?;
        }
        self.ensure_tick_journal_stage()?;
        let action_id = front.original.id;
        let TransferBodies { event, reroute } = bodies;
        let Some(writes) = writes else {
            let rejection = self.contribute(|ctx| {
                ctx.charge_work(3, 0)?;
                let DomainEvent::ActionRejected {
                    action_id: original,
                    reason,
                } = event.value()
                else {
                    return Err(invalid());
                };
                if *original != action_id || reroute.is_some() {
                    return Err(invalid());
                }
                Ok(MaterialTransferRejection { front, reason })
            })?;
            let outcome = self.prepare_material_transfer_rejected(front, &rejection, maximum)?;
            drop(event);
            let index = self
                .commands
                .stage
                .as_ref()
                .expect("admitted material transfer stage")
                .private_event_count();
            let id = self.publish_action_outcome(front, outcome, maximum)?;
            return Ok(Some(PublishedMaterialTransfer {
                result: PublishedActionResult { id, index },
                reroute: None,
                origin: settled.into_origin(),
            }));
        };

        let result = self.append_material_transfer_event(
            action_id,
            event,
            MaterialTransferEventKind::Result,
            Some(writes),
            maximum,
        )?;
        let reroute = reroute
            .map(|event| {
                self.append_material_transfer_event(
                    action_id,
                    event,
                    MaterialTransferEventKind::Reroute,
                    None,
                    maximum,
                )
            })
            .transpose()?;
        Ok(Some(PublishedMaterialTransfer {
            result,
            reroute,
            origin: settled.into_origin(),
        }))
    }

    fn append_material_transfer_event(
        &mut self,
        action_id: ActionId,
        event: OwnedTickDomainEvent,
        kind: MaterialTransferEventKind,
        writes: Option<TransferWrites>,
        maximum: usize,
    ) -> Result<PublishedActionResult> {
        let stocks = writes
            .as_ref()
            .and_then(|writes| writes.tariff_electricity)
            .map(|electricity| self.prepare_material_tariff(event.value(), electricity, maximum))
            .transpose()?;
        let control = self.control;
        let stage = self
            .commands
            .stage
            .as_mut()
            .expect("admitted material transfer stage");
        let index = stage.private_event_count();
        let cause = CausedBy::Action(action_id);
        let meta = TickEventMeta {
            caused_by: Some(&cause),
            ..stage.module_event_metadata()
        };
        let event = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.wrap_tick_domain_event(meta, event, maximum)
                    .map_err(PagedActionError::from)
            })
        })?;
        let materials = &mut self.materials;
        let agents = &mut self.agents;
        let transit = &mut self.transit;
        let id = stage.append_indexed_material_transfer_using(
            control,
            action_id,
            event,
            kind,
            stocks,
            |body| {
                if let Some(writes) = writes {
                    writes.apply(materials, agents, transit);
                }
                control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| agents.route_mailbox_data(body, maximum, ctx))
                })
            },
        )?;
        Ok(PublishedActionResult { id, index })
    }

    fn prepare_material_tariff(
        &self,
        event: &DomainEvent,
        electricity: i64,
        maximum: usize,
    ) -> Result<PreparedNativeActorStocks> {
        let stage = self
            .commands
            .stage
            .as_ref()
            .expect("admitted material transfer Stage");
        let rows = stage
            .indexed_state_root_fields(self.control)?
            .agent_resources;
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|tx| {
                ctx.contribute(|ctx| {
                    ctx.charge_work(4, size_of::<TransitStartReplay<'_>>() as u64)?;
                    let original = TransitStartReplay::from_event(event).ok_or_else(invalid)?;
                    let id = original.actor;
                    let (stock, data, before) = if let Some(current) = staged_stock(rows, id, ctx)?
                    {
                        ctx.charge_work(4, 2 * size_of::<(ResourceKind, i64)>() as u64)?;
                        (
                            &current.resources,
                            None,
                            current.resources.get(ResourceKind::Electricity),
                        )
                    } else {
                        let stock = self.agents.resources(id, ctx)?.ok_or_else(invalid)?;
                        let data = self
                            .agents
                            .actor_stock_override(id, ResourceKind::Data, ctx)?;
                        (stock, data, self.agents.build_actor_electricity(id, ctx)?)
                    };
                    if before.checked_sub(original.tariff) != Some(electricity) {
                        return Err(invalid());
                    }
                    stage.prepare_native_transit_stock(
                        tx.guard(),
                        NativeTransitTariff {
                            original,
                            stock: NativeActorStock {
                                id,
                                stock,
                                kind: ResourceKind::Electricity,
                                amount: electricity,
                                other_edit: data.map(|data| (ResourceKind::Data, data)),
                                last_active: self.clock.time(),
                            },
                        },
                        maximum,
                        ctx,
                    )
                })
            })
        })
    }

    fn prepare_material_transfer(
        &self,
        envelope: &ActionEnvelope,
        stock: Option<&BTreeMap<String, CommandAgentResourceUpdate>>,
        maximum: usize,
        admit: impl FnOnce(&TransferBodies, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Option<(TransferBodies, Option<TransferWrites>)>> {
        let now = self.clock.time();
        self.contribute(|ctx| {
            ctx.charge_work(1, size_of::<ActionEnvelope>() as u64)?;
            let Some(request) = TransferRequest::from_action(envelope.id, &envelope.action) else {
                return Ok(None);
            };
            self.transit.qualify(ctx)?;
            let mut view = TransferView {
                logistics: &self.transit,
                materials: &self.materials,
                factories: &self.factories,
                actors: &self.agents,
                stock,
                ctx,
            };
            let admission =
                material_transfer_admission::decide(&request, now, &self.transit, &mut view)?;
            let event =
                material_transfer_admission::paid_event(&request, admission, maximum, view.ctx)?;
            let reroute = reroute_body(&request, event.value(), view.logistics, maximum, view.ctx)?;
            let writes = if let Some(direct) = DirectTransferReplay::from_event(event.value()) {
                Some(prepare_direct(direct, now, maximum, view)?)
            } else if let Some(start) = TransitStartReplay::from_event(event.value()) {
                Some(prepare_started(start, now, maximum, view)?)
            } else {
                None
            };
            let bodies = TransferBodies { event, reroute };
            Ok(admit(&bodies, ctx)?.then_some((bodies, writes)))
        })
    }
    // dark: #9840
    pub(in super::super) fn apply_recorded_direct_material_transfer(
        &mut self,
        event: &DomainEvent,
        maximum: usize,
    ) -> Result<()> {
        let now = self.clock.time();
        let st = self.commands.stage.as_ref();
        let stock = st
            .map(|s| s.indexed_state_root_fields(self.control))
            .transpose()?
            .map(|f| f.agent_resources);
        let writes = self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    self.transit.qualify(ctx)?;
                    let d = DirectTransferReplay::from_event(event).ok_or_else(invalid)?;
                    prepare_direct(
                        d,
                        now,
                        maximum,
                        TransferView {
                            logistics: &self.transit,
                            materials: &self.materials,
                            factories: &self.factories,
                            actors: &self.agents,
                            stock,
                            ctx,
                        },
                    )
                })
            })
        })?;
        writes.apply(&mut self.materials, &mut self.agents, &mut self.transit);
        let agents = &mut self.agents;
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| agents.route_mailbox_data(event, maximum, ctx))
        })
    }
}

#[cfg(test)]
#[path = "paged_tick_material_transit_tests.rs"]
pub(super) mod tests;
