//! Native ScheduleRecipe admission against the same rows used by paid replay.
use super::super::module_read_view::paid_module_record_key;
use super::*;
use crate::world::{
    event_processing::action_to_event_economy::action_to_event_economy_support::governance_tax_bps_for_material_quotes,
    logistics::route_source::RouteSource,
    recipe_schedule_admission::{RecipeFactory, RecipeRead},
};
use crate::{IndustryStage, RecipeProfileV1};
use oasis7_wasm_abi::FactoryProfileV1;

impl<'rows, C: FnMut() -> bool> RecipeRead<'rows> for Replay<'rows, '_, '_, '_, C> {
    fn actor_exists(&mut self, id: &str) -> Result<bool> {
        self.payer_exists(id)
    }

    fn factory(&mut self, id: &str) -> Result<Option<RecipeFactory<'rows>>> {
        Ok(self.factories.read(id, self.ctx)?.map(|read| {
            let row = read.factory();
            RecipeFactory {
                site_id: &row.site_id,
                builder: &row.builder_agent_id,
                slots: self
                    .factories
                    .base
                    .state
                    .effective_factory_concurrent_job_slots_for_base(id, row.spec.recipe_slots),
                durability_ppm: read.durability_ppm(),
                tags: &row.spec.tags,
                input: &row.input_ledger,
                output: &row.output_ledger,
            }
        }))
    }

    fn factory_profile(&mut self, id: &str) -> Result<Option<&'rows FactoryProfileV1>> {
        let profiles = &self.factories.base.state.factory_profiles;
        pay_lookup(profiles.len(), id, self.ctx)?;
        let changes = &self.transit.industry.factories;
        if !changes.is_empty() {
            pay_lookup(changes.len(), id, self.ctx)?;
        }
        Ok(changes
            .get(id)
            .map(|row| &*row.0)
            .or_else(|| profiles.get(id)))
    }

    fn pending_jobs(&mut self, id: &str) -> Result<usize> {
        self.pending_factory_jobs(id)
    }

    fn validator(&mut self, kind: &str) -> Result<Option<(&'rows str, &'rows str)>> {
        let Some((module, version)) = self.modules.product_validator(kind, self.ctx)? else {
            return Ok(None);
        };
        let key = paid_module_record_key(module, version, self.maximum, self.ctx)?;
        let Some(record) = self.modules.record(key.as_str(), self.ctx)? else {
            let (reason, fee) = paid_diagnostic::prepare(
                format_args!("module record missing {}", key.as_str()),
                size_of::<WorldError>(),
                self.maximum,
                "tick recipe active validator",
                self.ctx,
            )?;
            return Err(StageError::PaidWorld {
                error: WorldError::ModuleChangeInvalid { reason },
                _fee: fee,
            }
            .into());
        };
        Ok(Some((module, &record.manifest.wasm_hash)))
    }

    fn stage(&mut self) -> Result<IndustryStage> {
        self.ctx
            .charge_work(1, size_of::<Option<(IndustryStage, WorldTime)>>() as u64)?;
        Ok(self.factories.industry_stage())
    }

    fn profile(&mut self, id: &str) -> Result<Option<&'rows RecipeProfileV1>> {
        let profiles = &self.factories.base.state.recipe_profiles;
        pay_lookup(profiles.len(), id, self.ctx)?;
        let changes = &self.transit.industry.recipes;
        if !changes.is_empty() {
            pay_lookup(changes.len(), id, self.ctx)?;
        }
        Ok(changes
            .get(id)
            .map(|row| &*row.0)
            .or_else(|| profiles.get(id)))
    }

    fn route(&mut self, id: &str) -> Result<Option<(&'rows MaterialLedgerId, &'rows str)>> {
        self.transit.pay_new_route(id, self.ctx)?;
        pay_lookup(self.transit.route_count(), id, self.ctx)?;
        Ok(self
            .transit
            .route(id)
            .map(|route| (&route.row.to_ledger, route.row.kind.as_str())))
    }

    fn completed_route(&mut self, id: &str) -> Result<bool> {
        self.transit.completed_route(id, self.ctx)
    }

    fn balance(&mut self, ledger: &MaterialLedgerId, kind: &str) -> Result<i64> {
        self.materials.raw_balance(ledger, kind, self.ctx)
    }

    fn electricity(&mut self, actor: &str) -> Result<i64> {
        let value = self
            .agents
            .industry_electricity(self.stock, actor, self.ctx)?;
        Ok(match self.preview {
            Some((requester, minimum)) if requester == actor => value.max(minimum),
            _ => value,
        })
    }

    fn market_loss_bps(&mut self, kind: &str) -> Result<i64> {
        let state = &self.factories.base.state;
        pay_lookup(state.material_profiles.len(), kind, self.ctx)?;
        self.transit.pay_new_material(kind, self.ctx)?;
        Ok(self.transit.loss_bps(kind))
    }

    fn market_tax_bps(&mut self) -> Result<u16> {
        self.ctx.charge_work(1, (2 * size_of::<u16>()) as u64)?;
        Ok(governance_tax_bps_for_material_quotes(self.policy))
    }

    fn product_stage(&mut self, id: &str) -> Result<Option<(&'rows str, &'rows str)>> {
        let profiles = &self.factories.base.state.product_profiles;
        pay_lookup(profiles.len(), id, self.ctx)?;
        let changes = &self.transit.industry.products;
        if !changes.is_empty() {
            pay_lookup(changes.len(), id, self.ctx)?;
        }
        Ok(changes
            .get(id)
            .map(|row| &*row.0)
            .or_else(|| profiles.get(id))
            .map(|profile| (profile.product_id.as_str(), profile.unlock_stage.as_str())))
    }

    fn scale_mining_output(
        &mut self,
        site_id: &str,
        recipe_id: &str,
        kind: &str,
        amount: i64,
    ) -> Result<i64> {
        self.scale_mining_amount(site_id, recipe_id, kind, amount)
    }

    fn output_container_capacity(
        &mut self,
        factory_id: &str,
        _site_id: &str,
        _recipe_id: &str,
        _produce: &[MaterialStack],
        _byproducts: &[MaterialStack],
    ) -> Result<std::result::Result<(), Box<oasis7_agent_api::world_action::OutputContainerFull>>>
    {
        let state = &self.factories.base.state;
        if state
            .module_states
            .contains_key(oasis7_agent_api::world_action::M4_CAPABILITY_BACKPRESSURE_STATE_KEY)
        {
            pay_lookup(
                state.module_states.len(),
                oasis7_agent_api::world_action::M4_CAPABILITY_BACKPRESSURE_STATE_KEY,
                self.ctx,
            )?;
            if state.has_factory_output_container_spec(factory_id) {
                return Err(PagedActionError::Unsupported(
                    "configured output container admission requires hot admission",
                ));
            }
        }
        Ok(Ok(()))
    }
}

use crate::world::event_processing::action_to_event_economy::action_to_event_economy_support::resolve_recipe_bottleneck_tags;
use crate::world::recipe_schedule_admission::{
    self, GateRejection, RecipeRequest, ResourceRejection,
};
use crate::{ActionEnvelope, MaterialStack};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_proto::memory_budget::requested_btree_bytes;
use oasis7_world_state::{
    control_page_cbor::{DomainEventParts, OwnedTickDomainEvent, RejectReasonParts, TickTextList},
    state::RecipePathError,
};

pub(super) fn reject<C: FnMut() -> bool>(
    id: ActionId,
    note: impl std::fmt::Display,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent> {
    let (note, _fee) = paid_diagnostic::prepare(
        format_args!("{note}"),
        0,
        maximum,
        "tick recipe rejection",
        ctx,
    )?;
    rejection(
        id,
        RejectReasonParts::RuleDenied {
            notes: TickTextList::Texts(&[&note]),
        },
        maximum,
        ctx,
    )
}

fn rejection<C: FnMut() -> bool>(
    action_id: ActionId,
    reason: RejectReasonParts<'_>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent> {
    Ok(ctx.construct_tick_domain_event_body(
        DomainEventParts::ActionRejected { action_id, reason },
        maximum,
    )?)
}

fn gate_rejection<C: FnMut() -> bool>(
    id: ActionId,
    request: RecipeRequest<'_>,
    denied: GateRejection<'_>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent> {
    let reason = match denied {
        GateRejection::MissingActor => RejectReasonParts::AgentNotFound {
            agent_id: request.actor,
        },
        GateRejection::MissingFactory => RejectReasonParts::FactoryNotFound {
            factory_id: request.factory,
        },
        GateRejection::Busy { jobs, slots } => RejectReasonParts::FactoryBusy {
            factory_id: request.factory,
            active_jobs: jobs,
            recipe_slots: slots,
        },
        other => return reject(id, other.note(request), maximum, ctx),
    };
    rejection(id, reason, maximum, ctx)
}

fn resource_rejection<C: FnMut() -> bool>(
    id: ActionId,
    denied: ResourceRejection<'_>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent> {
    let reason = match denied {
        ResourceRejection::InvalidConsume(stack) => {
            return reject(
                id,
                format_args!(
                    "recipe consume must be positive and named: {}={}",
                    stack.kind, stack.amount
                ),
                maximum,
                ctx,
            );
        }
        ResourceRejection::NegativePower => {
            return reject(id, "recipe power_required must be >= 0", maximum, ctx);
        }
        ResourceRejection::ShortMaterial {
            kind,
            requested,
            available,
        } => RejectReasonParts::InsufficientMaterial {
            material_kind: kind,
            requested,
            available,
        },
        ResourceRejection::ShortPower {
            actor,
            requested,
            available,
        } => RejectReasonParts::InsufficientResource {
            agent_id: actor,
            kind: &ResourceKind::Electricity,
            requested,
            available,
        },
    };
    rejection(id, reason, maximum, ctx)
}

fn reserve_assembly<T, V, C: FnMut() -> bool>(
    count: usize,
    text: usize,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<MemoryReservation> {
    let nodes = requested_btree_bytes::<String, V>(count).ok_or_else(invalid)?;
    let array = count.checked_mul(size_of::<T>()).ok_or_else(invalid)?;
    let bytes = text
        .checked_add(nodes)
        .and_then(|size| size.checked_add(array))
        .ok_or_else(invalid)?;
    if bytes > maximum {
        return Err(invalid());
    }
    let visits = (count as u64).saturating_mul(12 * (u64::from(count.max(1).ilog2()) + 1));
    ctx.charge_work(
        visits,
        (bytes as u64).saturating_mul(12 * (u64::from(count.max(1).ilog2()) + 1)),
    )?;
    Ok(ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?)
}

fn assembly<C: FnMut() -> bool>(
    world: &crate::world::World,
    transit: &TransitRows<'_>,
    consume_input: &[MaterialStack],
    produce_input: &[MaterialStack],
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(Vec<MaterialStack>, MemoryReservation)> {
    let mut count = 0_usize;
    let mut text = 0_usize;
    let mut add = |stack: &MaterialStack, ctx: &mut ControlPageContext<'_, C>| -> Result<()> {
        ctx.charge_work(1, stack.kind.len() as u64)?;
        count = count.checked_add(1).ok_or_else(invalid)?;
        text = text.checked_add(stack.kind.len()).ok_or_else(invalid)?;
        Ok(())
    };
    for stack in consume_input {
        add(stack, ctx)?;
    }
    let changes = &transit.industry.products;
    let product = |key: &str| {
        changes
            .get(key)
            .map(|row| &*row.0)
            .or_else(|| world.product_profile(key))
    };
    for stack in produce_input {
        if !changes.is_empty() {
            pay_lookup(changes.len(), &stack.kind, ctx)?;
            pay_lookup(changes.len(), &stack.kind, ctx)?;
        }
        pay_lookup(world.state.product_profiles.len(), &stack.kind, ctx)?;
        pay_lookup(world.state.product_profiles.len(), &stack.kind, ctx)?;
        if let Some(profile) = product(&stack.kind) {
            for sink in &profile.maintenance_sink {
                ctx.charge_work(1, 0)?;
                if sink.amount > 0 {
                    add(sink, ctx)?;
                }
            }
        }
    }
    let fee = reserve_assembly::<MaterialStack, i64, _>(count, text, maximum, ctx)?;
    let rows = oasis7_world_state::state::apply_domain_event_industry_helpers::recipe_consume_with_product_lookup(
        consume_input,
        produce_input,
        product,
    );
    Ok((rows, fee))
}

fn tags<C: FnMut() -> bool>(
    profile: Option<&RecipeProfileV1>,
    consume: &[MaterialStack],
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(Vec<String>, MemoryReservation)> {
    let values = profile
        .map(|profile| profile.bottleneck_tags.as_slice())
        .unwrap_or_default();
    let mut text = 0_usize;
    for key in values
        .iter()
        .map(String::as_str)
        .chain(consume.iter().map(|stack| stack.kind.as_str()))
    {
        ctx.charge_work(1, key.len() as u64)?;
        text = text.checked_add(key.len()).ok_or_else(invalid)?;
    }
    let count = values
        .len()
        .checked_add(consume.len())
        .ok_or_else(invalid)?;
    let reserve = reserve_assembly::<String, (), _>(count, text, maximum, ctx)?;
    Ok((resolve_recipe_bottleneck_tags(profile, consume), reserve))
}

pub(super) fn event<'a, C: FnMut() -> bool>(
    front: &'a ActionEnvelope,
    request: RecipeRequest<'a>,
    now: WorldTime,
    from_module_resolution: bool,
    maximum: usize,
    read: &mut Replay<'a, '_, '_, '_, C>,
) -> Result<OwnedTickDomainEvent> {
    let world = read.factories.base;
    {
        let reserved = read
            .organization
            .reserved_slots(request.factory, read.ctx)?;
        if reserved > 0 {
            let jobs = read.pending_factory_jobs(request.factory)?;
            if RecipeRead::factory(read, request.factory)?
                .is_none_or(|row| jobs.saturating_add(reserved) >= row.slots as usize)
            {
                return reject(
                    front.id,
                    "factory_capacity_reserved_by_agent_order",
                    maximum,
                    read.ctx,
                );
            }
        }
    }
    let gate = match recipe_schedule_admission::gate(request, read)? {
        Ok(gate) => gate,
        Err(reason) => return gate_rejection(front.id, request, reason, maximum, read.ctx),
    };
    let plan = request.plan;
    let is_emergency_power = matches!(front.action, crate::Action::ScheduleEssentialRecipe { .. });
    let (power_required, duration_ticks) = recipe_schedule_admission::effective_execution_terms(
        request,
        &gate,
        recipe_schedule_admission::RecipeScheduleOrigin {
            is_emergency_power,
            from_module_resolution,
        },
    );
    let mut scaled_produce = None;
    let mut _scaled_produce_fee = None;
    if world.state.has_spatial_beacon_registry()
        && plan.produce.iter().any(|s| {
            super::super::spatial_beacon::is_mining_scalable(request.recipe, &s.kind, s.amount)
        })
    {
        let mut produce_text = 0_usize;
        for stack in &plan.produce {
            read.ctx.charge_work(1, stack.kind.len() as u64)?;
            produce_text = produce_text
                .checked_add(stack.kind.len())
                .ok_or_else(invalid)?;
        }
        _scaled_produce_fee = Some(reserve_assembly::<MaterialStack, (), _>(
            plan.produce.len(),
            produce_text,
            maximum,
            read.ctx,
        )?);
        let mut rows = Vec::with_capacity(plan.produce.len());
        for stack in &plan.produce {
            let scaled = read.scale_mining_amount(
                gate.factory.site_id,
                request.recipe,
                &stack.kind,
                stack.amount,
            )?;
            if scaled > 0 {
                rows.push(MaterialStack::new(&stack.kind, scaled));
            }
        }
        scaled_produce = Some(rows);
    }
    let effective_produce: &Vec<MaterialStack> = scaled_produce.as_ref().unwrap_or(&plan.produce);
    let (consume, _consume_fee) = assembly(
        world,
        read.transit,
        &plan.consume,
        effective_produce,
        maximum,
        read.ctx,
    )?;
    let bindings = match recipe_schedule_admission::logistics::bindings(
        request,
        gate.factory.input,
        &consume,
        read,
    )? {
        Ok(bound) => bound,
        Err(reason) => return reject(front.id, reason, maximum, read.ctx),
    };
    match bindings.verify(gate.factory.input, &consume, read) {
        Ok(()) => {}
        Err(RecipePathError::Rejected(reason)) => {
            return reject(front.id, reason, maximum, read.ctx);
        }
        Err(RecipePathError::Source(error)) => return Err(error),
        Err(RecipePathError::Capacity) => return Err(invalid()),
    }
    if let Err(reason) =
        recipe_schedule_admission::resources(gate.factory, &consume, power_required, read)?
    {
        return resource_rejection(front.id, reason, maximum, read.ctx);
    }
    let quotes = recipe_schedule_admission::market_quotes(gate.factory, &consume, read)?;
    let (tags, _tags_fee) = tags(gate.profile, &consume, maximum, read.ctx)?;
    Ok(read.ctx.construct_tick_domain_event_body(
        DomainEventParts::RecipeStarted {
            emergency_power_obligation: match &front.action {
                crate::Action::ScheduleEssentialRecipe { obligation_id, .. } => {
                    Some(obligation_id.as_str())
                }
                _ => None,
            },
            committed_recipe_origin: &front.committed_recipe_origin,
            job_id: front.id,
            requester_agent_id: request.actor,
            factory_id: request.factory,
            recipe_id: request.recipe,
            accepted_batches: plan.accepted_batches,
            consume: &consume,
            produce: effective_produce,
            byproducts: &plan.byproducts,
            power_required,
            power_owner_agent_id: Some(gate.factory.builder),
            duration_ticks,
            consume_ledger: gate.factory.input,
            output_ledger: gate.factory.output,
            bottleneck_tags: TickTextList::Strings(&tags),
            market_quotes: &quotes.rows,
            logistics_route_ids: TickTextList::Strings(&bindings.routes),
            logistics_path_ids: TickTextList::Strings(&bindings.paths),
            ready_at: now.saturating_add(u64::from(duration_ticks)),
        },
        maximum,
    )?)
}

impl<C: FnMut() -> bool> Replay<'_, '_, '_, '_, C> {
    fn scale_mining_amount(
        &mut self,
        site_id: &str,
        recipe_id: &str,
        kind: &str,
        nominal: i64,
    ) -> Result<i64> {
        if !super::super::spatial_beacon::is_mining_scalable(recipe_id, kind, nominal) {
            return Ok(nominal);
        }
        if self.spatial_mining.is_none() {
            self.spatial_mining = Some(
                super::super::spatial_beacon::BudgetedSpatialPhysics::decode_from_state(
                    &self.factories.base.state,
                    false,
                    self.maximum,
                    self.ctx,
                )?,
            );
        }
        match self.spatial_mining.as_ref().and_then(Option::as_ref) {
            Some(phys) => phys.scale_mining(site_id, recipe_id, kind, nominal, self.ctx),
            None => Ok(nominal),
        }
    }
}
