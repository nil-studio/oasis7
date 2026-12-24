//! Paid preparation and publication of the original ordinary-Tick prologue.
//!
//! The body builder alone grants no phase authority. A fresh indexed Tick
//! must publish all originals before routing any of them, as in Hot.
use super::factories::{BorrowedTickFactories, FactoryRows};
use super::rule_frame::TickRulePrefix;
use super::{PagedActionWorld, TickFrame};
use crate::World;
use crate::world::capability_authorization_command_stage::{
    IndexedCommandControl, RawCommandWorker, event_route::EventRouteFailure,
};
use crate::world::economy::factory_depreciation::{self, FactoryDepreciationMeter};
use crate::world::industrial_control::{IndustrialIdentityMeter, IndustrialIdentityWorkMeter};
use crate::world::paged_actions::PagedActionError;
use oasis7_formal_protocol::incremental_execution::PreparedGuard;
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, requested_btree_bytes};
use oasis7_world_state::WorldState;
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, DomainEventParts, OwnedTickDomainEvent, OwnedTickEvent,
};
use oasis7_world_state::state::TickFactoryFields;
use oasis7_world_state::util::{JsonHashWorkErrorV1, hash_json_with_work_v1};
use oasis7_world_state::world_rules::{
    AgentIndustrialOrderV1, AgentIndustrialPhaseV1, AgentManufacturingQuoteDigestView,
    BuiltinFactorySpecAllocationProfile, IndustrialEligibilityMeter, IndustrialOrderMeter,
    builtin_factory_spec_allocation_profile, factory_module_spec_matches_with_work,
    order_production_eligibility_with_meter,
};
use serde::Serialize;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::mem::size_of;

fn invalid() -> PagedActionError {
    PagedActionError::Invalid("tick factory depreciation allocation")
}

fn checked_u64(value: usize) -> Result<u64, PagedActionError> {
    u64::try_from(value).map_err(|_| invalid())
}

fn error_phase_bytes() -> Result<usize, PagedActionError> {
    size_of::<Box<str>>()
        .max(size_of::<std::io::Error>())
        .checked_add(3 * size_of::<usize>())
        .and_then(|n| n.checked_add(size_of::<serde_json::Error>()))
        .ok_or_else(invalid)
}

/// An ordered set of complete DATA bodies. Vector backing remains charged
/// until every retained body and the iterator backing have been dropped.
pub(super) struct PreparedFactoryDepreciationBatch {
    bodies: Vec<OwnedTickDomainEvent>,
    _fee: MemoryReservation,
}

impl PreparedFactoryDepreciationBatch {
    fn new<C: FnMut() -> bool>(
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, PagedActionError> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, size_of::<Self>() as u64)?;
        let fee = ctx
            .memory_budget()
            .reserve(size_of::<Self>(), MemoryClass::Ordinary)?;
        Ok(Self {
            bodies: Vec::new(),
            _fee: fee,
        })
    }

    fn push<C: FnMut() -> bool>(
        &mut self,
        body: OwnedTickDomainEvent,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        if self.bodies.len() == self.bodies.capacity() {
            self.grow(ctx)?;
        }
        ctx.charge_work(1, size_of::<OwnedTickDomainEvent>() as u64)?;
        self.bodies.push(body);
        Ok(())
    }

    fn prepay_drop<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        let bytes = self
            .bodies
            .capacity()
            .checked_mul(size_of::<OwnedTickDomainEvent>())
            .ok_or(PagedActionError::Invalid("tick depreciation drop bytes"))?;
        ctx.charge_work(
            checked_u64(self.bodies.len().saturating_add(1))?,
            checked_u64(bytes)?,
        )?;
        Ok(())
    }

    fn grow<C: FnMut() -> bool>(
        &mut self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        let old_capacity = self.bodies.capacity();
        let new_capacity = if old_capacity == 0 {
            1
        } else {
            old_capacity
                .checked_mul(2)
                .ok_or(PagedActionError::Invalid(
                    "tick depreciation vector capacity",
                ))?
        };
        let new_bytes = new_capacity
            .checked_mul(size_of::<OwnedTickDomainEvent>())
            .ok_or(PagedActionError::Invalid("tick depreciation vector bytes"))?;
        ctx.charge_work(1, checked_u64(new_bytes)?)?;
        let mut fee = ctx
            .memory_budget()
            .reserve(new_bytes, MemoryClass::Ordinary)?;
        self._fee
            .merge(&mut fee)
            .map_err(PagedActionError::Invalid)?;

        let mut next = Vec::with_capacity(new_capacity);
        if next.capacity() != new_capacity {
            return Err(PagedActionError::Invalid(
                "tick depreciation vector capacity",
            ));
        }
        next.append(&mut self.bodies);
        let old = std::mem::replace(&mut self.bodies, next);
        drop(old);

        let old_bytes = old_capacity
            .checked_mul(size_of::<OwnedTickDomainEvent>())
            .ok_or(PagedActionError::Invalid(
                "tick depreciation old vector bytes",
            ))?;
        if old_bytes != 0 {
            let old_fee = self
                ._fee
                .split(old_bytes)
                .map_err(PagedActionError::Invalid)?;
            drop(old_fee);
        }
        Ok(())
    }

    /// The consumer takes every body in order. On error, remaining owners and
    /// iterator backing die before the aggregate vector reservation.
    pub(super) fn consume_all(
        self,
        mut consume: impl FnMut(OwnedTickDomainEvent) -> Result<(), PagedActionError>,
    ) -> Result<(), PagedActionError> {
        let Self { bodies, _fee } = self;
        for body in bodies {
            consume(body)?;
        }
        drop(_fee);
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.bodies.len()
    }
}

fn compare_rows<C: FnMut() -> bool>(
    left: &TickFactoryFields<'_>,
    right: &TickFactoryFields<'_>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Ordering, PagedActionError> {
    let embedded_bytes = left
        .factory
        .factory_id
        .len()
        .checked_add(right.factory.factory_id.len())
        .ok_or(PagedActionError::Invalid("tick factory sort bytes"))?;
    ctx.charge_work(1, checked_u64(embedded_bytes)?)?;
    let embedded = left.factory.factory_id.cmp(&right.factory.factory_id);
    if embedded != Ordering::Equal {
        return Ok(embedded);
    }
    let outer_bytes = left
        .id
        .len()
        .checked_add(right.id.len())
        .ok_or(PagedActionError::Invalid("tick factory sort bytes"))?;
    ctx.charge_work(1, checked_u64(outer_bytes)?)?;
    Ok(left.id.cmp(right.id))
}

fn sift_down<C: FnMut() -> bool>(
    rows: &mut [TickFactoryFields<'_>],
    mut root: usize,
    end: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), PagedActionError> {
    loop {
        let child = root
            .checked_mul(2)
            .and_then(|n| n.checked_add(1))
            .ok_or(PagedActionError::Invalid("tick factory sort index"))?;
        if child >= end {
            return Ok(());
        }
        let right_child = child
            .checked_add(1)
            .ok_or(PagedActionError::Invalid("tick factory sort index"))?;
        let mut largest = child;
        if right_child < end
            && compare_rows(&rows[child], &rows[right_child], ctx)? == Ordering::Less
        {
            largest = right_child;
        }
        if compare_rows(&rows[root], &rows[largest], ctx)? != Ordering::Less {
            return Ok(());
        }
        ctx.charge_work(1, size_of::<TickFactoryFields<'_>>() as u64)?;
        rows.swap(root, largest);
        root = largest;
    }
}

/// In-place heapsort avoids hidden scratch allocation. Comparing `(embedded
/// factory_id, outer map key)` reproduces Hot's stable embedded-ID sort because
/// the projection starts in outer BTreeMap order.
fn sort_factories<C: FnMut() -> bool>(
    projected: &mut BorrowedTickFactories<'_>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), PagedActionError> {
    let rows = &mut projected.rows;
    let len = rows.len();
    ctx.charge_work(
        checked_u64(
            len.checked_mul(2)
                .and_then(|n| n.checked_add(1))
                .ok_or_else(invalid)?,
        )?,
        0,
    )?;
    for root in (0..len / 2).rev() {
        sift_down(rows, root, len, ctx)?;
    }
    for end in (1..len).rev() {
        ctx.charge_work(1, size_of::<TickFactoryFields<'_>>() as u64)?;
        rows.swap(0, end);
        sift_down(rows, 0, end, ctx)?;
    }
    Ok(())
}

fn add_pending_workload<'a, C: FnMut() -> bool>(
    jobs: &mut ActiveJobs<'a>,
    maximum_entries: usize,
    state: &'a WorldState,
    recipes: &'a super::recipe_rows::RecipeRows,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), PagedActionError> {
    let len = state
        .pending_recipe_jobs
        .len()
        .checked_add(recipes.pending_len())
        .ok_or_else(invalid)?;
    let height = (usize::BITS - len.max(1).leading_zeros()) as usize;
    let walk_visits = len
        .checked_mul(2)
        .and_then(|n| n.checked_add(height.checked_mul(2)?))
        .and_then(|n| n.checked_add(1))
        .ok_or_else(invalid)?;
    ctx.charge_work(checked_u64(walk_visits)?, 0)?;
    for job in state
        .pending_recipe_jobs
        .values()
        .chain(recipes.pending_jobs())
    {
        ctx.charge_work(1, checked_u64(job.factory_id.len())?)?;
        jobs.add(job.factory_id.as_str(), maximum_entries, ctx)?;
    }
    Ok(())
}

fn eligible_manufacturing_order<'world, C: FnMut() -> bool>(
    world: &'world World,
    factories: &FactoryRows<'world>,
    order: &AgentIndustrialOrderV1,
    now: u64,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<bool, PagedActionError> {
    let mut meter = PaidIndustrialMeter {
        world,
        factories,
        ctx,
    };
    match order.validate_with_meter(&mut meter) {
        Ok(Ok(())) => {}
        Ok(Err(_)) | Err(IndustrialMeterError::Codec) => return Ok(false),
        Err(IndustrialMeterError::Fatal(error)) => return Err(error),
    }
    if !meter
        .world_binding(order.quote.world_binding.as_deref())
        .map_err(|error| match error {
            IndustrialMeterError::Fatal(error) => error,
            IndustrialMeterError::Codec => invalid(),
        })?
    {
        return Ok(false);
    }
    if world
        .industrial_owner_identity_conflicts_with_meter(
            &order.owner_id,
            &order.quote.owner_player_id,
            &mut meter,
        )
        .map_err(|error| match error {
            IndustrialMeterError::Fatal(error) => error,
            IndustrialMeterError::Codec => invalid(),
        })?
    {
        return Ok(false);
    }

    meter.work(1, 0).map_err(|error| match error {
        IndustrialMeterError::Fatal(error) => error,
        IndustrialMeterError::Codec => invalid(),
    })?;
    if order
        .production_deadline()
        .is_some_and(|deadline| now >= deadline)
    {
        return Ok(false);
    }
    match order_production_eligibility_with_meter(&world.state, order, &mut meter) {
        Ok(Ok(())) => Ok(true),
        Ok(Err(_)) | Err(IndustrialMeterError::Codec) => Ok(false),
        Err(IndustrialMeterError::Fatal(error)) => Err(error),
    }
}

fn add_manufacturing_workload<'a, C: FnMut() -> bool>(
    world: &'a World,
    factories: &FactoryRows<'a>,
    jobs: &mut ActiveJobs<'a>,
    maximum_entries: usize,
    now: u64,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), PagedActionError> {
    let Some(rules) = &world.state.world_rules else {
        return Ok(());
    };
    let len = rules.agent_orders.len();
    let height = (usize::BITS - len.max(1).leading_zeros()) as usize;
    let walk_visits = len
        .checked_mul(2)
        .and_then(|n| n.checked_add(height.checked_mul(2)?))
        .and_then(|n| n.checked_add(1))
        .ok_or_else(invalid)?;
    ctx.charge_work(checked_u64(walk_visits)?, 0)?;
    for order in rules.agent_orders.values() {
        // The Hot filter checks phase before invoking any blocker. Keep that
        // short-circuit and the complete ordered validator for Producing rows.
        ctx.charge_work(1, 0)?;
        if order.phase != AgentIndustrialPhaseV1::Producing {
            continue;
        }
        if eligible_manufacturing_order(world, factories, order, now, ctx)? {
            jobs.add(order.factory_id.as_str(), maximum_entries, ctx)?;
        }
    }
    Ok(())
}

fn prepare_batch<'a, C: FnMut() -> bool>(
    world: &'a World,
    factories: &FactoryRows<'a>,
    now: u64,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<PreparedFactoryDepreciationBatch, PagedActionError> {
    ctx.qualify_owned_control_allocations()?;
    ctx.charge_work(1, 0)?;
    let mut projected = factories.projection(ctx)?;
    sort_factories(&mut projected, ctx)?;

    ctx.charge_work(1, 0)?;
    let pending_count = world
        .state
        .pending_recipe_jobs
        .len()
        .checked_add(factories.recipes.pending_len())
        .ok_or_else(invalid)?;
    ctx.charge_work(1, 0)?;
    let order_count = world
        .state
        .world_rules
        .as_ref()
        .map_or(0, |rules| rules.agent_orders.len());
    let maximum_entries = pending_count
        .checked_add(order_count)
        .ok_or(PagedActionError::Invalid("tick workload entries"))?;
    let mut jobs = ActiveJobs::new(maximum_entries, ctx)?;
    add_pending_workload(
        &mut jobs,
        maximum_entries,
        &world.state,
        &factories.recipes,
        ctx,
    )?;
    add_manufacturing_workload(world, factories, &mut jobs, maximum_entries, now, ctx)?;

    let spatial = super::spatial_beacon::BudgetedSpatialPhysics::decode_from_state(
        &world.state,
        true,
        maximum,
        ctx,
    )?;
    let mut batch = PreparedFactoryDepreciationBatch::new(ctx)?;
    ctx.charge_work(checked_u64(projected.rows.len().saturating_add(1))?, 0)?;
    for row in &projected.rows {
        let change = {
            let mut meter = PaidDepreciationMeter {
                spatial: spatial.as_ref(),
                jobs: &jobs,
                ctx,
            };
            factory_depreciation::for_factory_with_metered_durability(
                row.factory,
                row.durability_ppm,
                now,
                &mut meter,
            )?
        };
        if let Some(change) = change {
            let body = ctx.construct_tick_domain_event_body(
                DomainEventParts::FactoryDurabilityChanged {
                    factory_id: change.factory_id,
                    previous_durability_ppm: change.previous_durability_ppm,
                    durability_ppm: change.durability_ppm,
                    reason: change.reason,
                },
                maximum,
            )?;
            batch.push(body, ctx)?;
        }
    }
    // The borrowed projection and workload tree are no longer needed. Their
    // source map and source values remain owned by the World throughout.
    drop(spatial);
    jobs.prepay_drop(ctx)?;
    drop(jobs);
    ctx.charge_work(
        checked_u64(projected.rows.len().saturating_add(1))?,
        checked_u64(
            projected
                .rows
                .capacity()
                .saturating_mul(size_of::<TickFactoryFields<'_>>()),
        )?,
    )?;
    drop(projected);
    batch.prepay_drop(ctx)?;
    Ok(batch)
}

/// Metered active-job collector over [`ControlPageContext`] for `factory-wear`
/// rule-plan shadow freezing (#9175), preserving identical work and memory
/// accounting to [`prepare_batch`]'s `add_pending_workload` and
/// `add_manufacturing_workload`.
#[allow(dead_code)] // keep(dead_code): invoked by Linux wasmtime PagedFactoryWearRulePort cutover
pub(in crate::world) fn collect_paid_active_jobs_by_embedded_factory_id<'a, C: FnMut() -> bool>(
    world: &'a World,
    factories: &FactoryRows<'a>,
    now: u64,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(BTreeMap<String, i64>, MemoryReservation), PagedActionError> {
    ctx.qualify_owned_control_allocations()?;
    ctx.charge_work(2, 0)?;
    let pending_count = world
        .state
        .pending_recipe_jobs
        .len()
        .checked_add(factories.recipes.pending_len())
        .ok_or_else(invalid)?;
    let order_count = world
        .state
        .world_rules
        .as_ref()
        .map_or(0, |rules| rules.agent_orders.len());
    let maximum_entries = pending_count
        .checked_add(order_count)
        .ok_or(PagedActionError::Invalid("tick workload entries"))?;
    let mut jobs = ActiveJobs::new(maximum_entries, ctx)?;
    add_pending_workload(
        &mut jobs,
        maximum_entries,
        &world.state,
        &factories.recipes,
        ctx,
    )?;
    add_manufacturing_workload(world, factories, &mut jobs, maximum_entries, now, ctx)?;

    let string_bytes = jobs
        .counts
        .keys()
        .try_fold(0usize, |acc, k| acc.checked_add(k.len()))
        .ok_or_else(invalid)?;
    let node_bytes = if jobs.counts.is_empty() {
        0
    } else {
        requested_btree_bytes::<String, i64>(jobs.counts.len()).ok_or_else(invalid)?
    };
    let owned_bytes = size_of::<BTreeMap<String, i64>>()
        .checked_add(node_bytes)
        .and_then(|n| n.checked_add(string_bytes))
        .ok_or_else(invalid)?;
    ctx.charge_work(
        checked_u64(jobs.counts.len().saturating_add(1))?,
        checked_u64(owned_bytes)?,
    )?;
    let owned_fee = ctx
        .memory_budget()
        .reserve(owned_bytes, MemoryClass::Ordinary)?;
    let mut owned = BTreeMap::new();
    for (&factory_id, &count) in &jobs.counts {
        owned.insert(factory_id.to_owned(), count);
    }
    jobs.prepay_drop(ctx)?;
    drop(jobs);
    Ok((owned, owned_fee))
}

/// Provenance for the indexed journal port: only the paid prologue constructs it.
// dark: #8600
pub(in crate::world) struct NativeFactoryDepreciationEvent(OwnedTickEvent);

impl NativeFactoryDepreciationEvent {
    pub(in crate::world) fn into_owned(self) -> OwnedTickEvent {
        self.0
    }
}

/// Match the two existing Hot entrypoints; only `step_inner` omits the route.
// dark: #8600
pub(super) enum FactoryDepreciationRoute<'a, 'worker> {
    Plain,
    WithModules(&'a mut RawCommandWorker<'worker>),
}

/// Move-only continuation, not a Ready result or an authority receipt. Its
/// constructor cannot take a caller-supplied Frame or phase flag. No FIFO
/// entry is removed by constructing it, including when there is no wear.
// dark: #8600
pub(super) struct TickBeforeFifo<'frame, 'io, 'parent, 'ctx, R: MerkleNodeReader, W, C> {
    frame: TickFrame<'frame, 'io, 'parent, 'ctx, R, W, C>,
    with_modules: bool,
    guard: PreparedGuard,
}

impl<'frame, 'io, 'parent, 'ctx, R: MerkleNodeReader, W, C>
    TickBeforeFifo<'frame, 'io, 'parent, 'ctx, R, W, C>
{
    // The future ordinary FIFO consumes this once; the Frame is never cloned.
    pub(super) fn into_tick(self) -> TickFrame<'frame, 'io, 'parent, 'ctx, R, W, C> {
        self.frame
    }
}

impl<'frame, 'io, 'parent, 'ctx, R, W, C> TickFrame<'frame, 'io, 'parent, 'ctx, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Begin the existing fresh owner and finish the entire prologue before
    /// handing it to a future FIFO. Any failure drops the private Frame, and
    /// a second begin on this transaction cannot claim its event counter.
    // dark: #8600
    pub(super) fn begin_before_fifo(
        owner: &'frame PagedActionWorld<R>,
        control: &'frame IndexedCommandControl<'io, 'parent, 'ctx, R, W, C>,
        route: FactoryDepreciationRoute<'_, '_>,
        maximum: usize,
    ) -> Result<TickBeforeFifo<'frame, 'io, 'parent, 'ctx, R, W, C>, EventRouteFailure> {
        let result = Self::prepare_before_fifo(owner, control, route, maximum);
        if result.is_err() {
            // Preserve the first returned paid error, but poison the enclosing
            // transaction even if the failure occurred between paid operations.
            let failed = || {
                oasis7_world_state::control_page_cbor::ControlPageError::Invalid(
                    "ordinary depreciation prologue aborted",
                )
            };
            control.with_io(|tx, _, _, ctx| {
                let _ = tx.contribute::<(), _>(|_| Err(failed()));
                let _ = ctx.contribute::<(), _>(|_| Err(failed()));
            });
        }
        result
    }

    fn prepare_before_fifo(
        owner: &'frame PagedActionWorld<R>,
        control: &'frame IndexedCommandControl<'io, 'parent, 'ctx, R, W, C>,
        route: FactoryDepreciationRoute<'_, '_>,
        maximum: usize,
    ) -> Result<TickBeforeFifo<'frame, 'io, 'parent, 'ctx, R, W, C>, EventRouteFailure> {
        Self::begin(owner, control)?.depreciate_before_fifo(route, maximum)
    }

    pub(super) fn depreciate_native_v0_before_fifo(
        self,
        route: FactoryDepreciationRoute<'_, '_>,
        maximum: usize,
    ) -> Result<TickBeforeFifo<'frame, 'io, 'parent, 'ctx, R, W, C>, EventRouteFailure> {
        let mut frame = self;
        let start = frame
            .commands
            .stage
            .as_ref()
            .map_or(0, |s| s.private_event_count());
        let batch = frame.prepare_factory_depreciation_batch(maximum)?;
        batch.consume_all(|body| frame.publish_depreciation(body, maximum))?;

        let with_modules = matches!(&route, FactoryDepreciationRoute::WithModules(_));
        if let FactoryDepreciationRoute::WithModules(worker) = route {
            // Authority entries, if present, precede depreciation and are not its inputs.
            // Freeze the end now so subscriber output cannot become another
            // prologue input. The same Stage shadows successive routes.
            let end = frame
                .commands
                .stage
                .as_ref()
                .map_or(0, |stage| stage.private_event_count());
            let base = frame.base;
            let reducer_rows = &base.state.module_states;
            let read_reducer = |key: &str, ctx: &mut ControlPageContext<'_, C>| {
                super::agents::pay_lookup(reducer_rows.len(), key, ctx)?;
                Ok(reducer_rows.get(key).map(Vec::as_slice))
            };
            for index in start..end {
                frame.run_private_post_event(
                    index,
                    None,
                    TickRulePrefix {
                        treasury: &base.state.resources,
                        read_reducer_state: &read_reducer,
                    },
                    worker,
                    maximum,
                )?;
            }
        }

        // The existing continuing context polls on both sides. An empty
        // prologue goes through the same last check, not an inferred phase.
        frame.finish_before_fifo(with_modules).map_err(Into::into)
    }

    pub(super) fn finish_before_fifo(
        self,
        with_modules: bool,
    ) -> Result<TickBeforeFifo<'frame, 'io, 'parent, 'ctx, R, W, C>, PagedActionError> {
        let control = self.control;
        self.contribute(|ctx| Ok(ctx.charge_work(1, 0)?))?;
        let guard = control.with_io(|tx, _, _, _| tx.guard());
        Ok(TickBeforeFifo {
            frame: self,
            with_modules,
            guard,
        })
    }

    pub(super) fn publish_depreciation(
        &mut self,
        body: OwnedTickDomainEvent,
        maximum: usize,
    ) -> Result<(), PagedActionError> {
        self.ensure_tick_journal_stage()?;
        let control = self.control;
        // Hold the one Stage locally while the typed port applies the paid
        // field contribution after journal capacity admission.
        let mut stage = self.commands.stage.take().expect("admitted Tick journal");
        let result = (|| {
            let event = control.with_control(|_, _, _, ctx| {
                ctx.wrap_tick_domain_event(stage.module_event_metadata(), body, maximum)
            })?;
            stage.append_indexed_factory_depreciation(
                control,
                NativeFactoryDepreciationEvent(event),
                |stage, body| {
                    self.contribute_factory_depreciation_fields_with_stage(
                        Some(stage),
                        body,
                        maximum,
                    )
                    .map(|_| ())
                },
            )
        })();
        self.commands.stage = Some(stage);
        result
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Prepare the complete original depreciation body batch without
    /// publishing any member or routing any subscriber.
    pub(super) fn prepare_factory_depreciation_batch(
        &self,
        maximum: usize,
    ) -> Result<PreparedFactoryDepreciationBatch, PagedActionError> {
        let world = self.agents.projection_base();
        self.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, 0)?;
            if !self.factories.projection_base_matches(&world.state) {
                return Err(PagedActionError::Invalid(
                    "tick factory depreciation source",
                ));
            }
            prepare_batch(world, &self.factories, self.clock.time(), maximum, ctx)
        })
    }
}

#[path = "paged_tick_factory_depreciation_power.rs"]
mod depreciation_power;

#[path = "paged_tick_native_build_fifo.rs"]
pub(super) mod native_build_fifo;

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_tick_factory_depreciation_tests.rs"]
mod tests;

#[path = "paged_tick_factory_depreciation_meter.rs"]
mod depreciation_meter;
pub(super) use depreciation_meter::order_identity_conflict;
use depreciation_meter::{
    ActiveJobs, IndustrialMeterError, PaidDepreciationMeter, PaidIndustrialMeter,
};
