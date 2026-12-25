//! Borrowed ordinary recipe admission over either the Hot or latest private rows.
use super::World;
use crate::world::{
    event_processing::{
        RecipeResourceRead,
        action_to_event_economy::{
            action_to_event_economy_support::{
                governance_tax_bps_for_material_quotes, industry_stage_label,
                material_market_quote, merge_recipe_consume_with_maintenance_sink,
                resolve_recipe_bottleneck_tags,
            },
            recipe_stage_gate_allowed,
        },
    },
    logistics::{logistics_path_id, material_transit_loss_bps_for_kind},
    product_stack_admission::known_product_stack_limit,
};
use crate::{
    Action, ActionId, DomainEvent, IndustryStage, MaterialLedgerId, MaterialMarketQuote,
    MaterialStack, RecipeProfileV1, RejectReason, WorldError, WorldEventBody,
};
use oasis7_agent_api::world_action::{OutputContainerFull, ResourceKind};
use oasis7_agent_api::world_quote::{
    BuiltinRecipePacingParams, FactoryDurabilityTier, apply_durability_power_surcharge,
    builtin_or_progression_paced_recipe_plan, canonical_recipe_batch_preset_counts,
    canonical_recipe_throughput_quantum_k, effective_batch_duration_ticks,
    factory_durability_exhausted_note, progression_mining_recipe_batch_preset_counts,
    progression_mining_recipe_throughput_quantum_k,
};
use oasis7_agent_api::{FactoryProfileV1, RecipeExecutionPlan};
use oasis7_world_state::state::{
    LogisticsPathAuthorityV1, RecipePathError, RecipePathSource,
    industry_transition::batch_durability::resolve_borrowed_recipe_pacing_params,
};

#[path = "recipe_schedule_logistics.rs"]
pub(crate) mod logistics;

#[derive(Clone, Copy)]
pub(crate) struct RecipeRequest<'a> {
    pub(crate) actor: &'a str,
    pub(crate) factory: &'a str,
    pub(crate) recipe: &'a str,
    pub(crate) plan: &'a RecipeExecutionPlan,
    pub(crate) route_ids: &'a [String],
    pub(crate) path_ids: &'a [String],
}

impl<'a> RecipeRequest<'a> {
    pub(crate) fn from_action(action: &'a Action) -> Option<Self> {
        let Action::ScheduleRecipe {
            requester_agent_id,
            factory_id,
            recipe_id,
            plan,
            logistics_route_ids,
            logistics_path_ids,
        } = action
        else {
            return None;
        };
        Some(Self {
            actor: requester_agent_id,
            factory: factory_id,
            recipe: recipe_id,
            plan,
            route_ids: logistics_route_ids,
            path_ids: logistics_path_ids,
        })
    }
}

#[derive(Clone, Copy)]
pub(crate) struct RecipeFactory<'a> {
    pub(crate) site_id: &'a str,
    pub(crate) builder: &'a str,
    pub(crate) slots: u16,
    pub(crate) durability_ppm: i64,
    pub(crate) tags: &'a [String],
    pub(crate) input: &'a MaterialLedgerId,
    pub(crate) output: &'a MaterialLedgerId,
}

pub(crate) trait RecipeRead<'a>: RecipePathSource<'a> {
    fn charge(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error> {
        self.charge_work(visits, bytes)
    }
    fn actor_exists(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn has_unbuilt_pioneer_lease(&mut self, id: &str) -> Result<bool, Self::Error> {
        let _ = id;
        Ok(false)
    }
    fn factory(&mut self, id: &str) -> Result<Option<RecipeFactory<'a>>, Self::Error>;
    fn factory_profile(&mut self, id: &str) -> Result<Option<&'a FactoryProfileV1>, Self::Error>;
    fn pending_jobs(&mut self, id: &str) -> Result<usize, Self::Error>;
    fn validator(&mut self, kind: &str) -> Result<Option<(&'a str, &'a str)>, Self::Error>;
    fn stage(&mut self) -> Result<IndustryStage, Self::Error>;
    fn profile(&mut self, id: &str) -> Result<Option<&'a RecipeProfileV1>, Self::Error>;
    fn route(&mut self, id: &str) -> Result<Option<(&'a MaterialLedgerId, &'a str)>, Self::Error>;
    fn completed_route(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn balance(&mut self, ledger: &MaterialLedgerId, kind: &str) -> Result<i64, Self::Error>;
    fn electricity(&mut self, actor: &str) -> Result<i64, Self::Error>;
    fn market_loss_bps(&mut self, kind: &str) -> Result<i64, Self::Error>;
    fn market_tax_bps(&mut self) -> Result<u16, Self::Error>;
    fn product_stage(&mut self, id: &str) -> Result<Option<(&'a str, &'a str)>, Self::Error>;
    fn scale_mining_output(
        &mut self,
        _s: &str,
        _r: &str,
        _k: &str,
        a: i64,
    ) -> Result<i64, Self::Error> {
        Ok(a)
    }
    fn output_container_capacity(
        &mut self,
        factory_id: &str,
        site_id: &str,
        recipe_id: &str,
        produce: &[MaterialStack],
        byproducts: &[MaterialStack],
    ) -> Result<Result<(), Box<OutputContainerFull>>, Self::Error>;
}

pub(crate) enum GateRejection<'a> {
    MissingActor,
    PioneerLeaseEscrow,
    MissingFactory,
    DifferentBuilder(&'a str),
    DurabilityExhausted,
    Busy {
        jobs: usize,
        slots: u16,
    },
    Planner(&'a str),
    InvalidStack(&'static str),
    EmptyBatches,
    EmptyProduction,
    OutputLimit {
        label: &'static str,
        kind: &'a str,
        amount: i64,
        limit: i64,
    },
    RecipeStage {
        required: &'a str,
        actual: IndustryStage,
    },
    FactoryTags {
        preferred: &'a [String],
        installed: &'a [String],
    },
    ProductStage {
        product: &'a str,
        required: &'a str,
        actual: IndustryStage,
    },
    OutputContainer(Box<OutputContainerFull>),
}

impl<'reason> GateRejection<'reason> {
    fn hot_reason(self, request: RecipeRequest<'_>) -> RejectReason {
        match self {
            Self::MissingActor => RejectReason::AgentNotFound {
                agent_id: request.actor.into(),
            },
            Self::MissingFactory => RejectReason::FactoryNotFound {
                factory_id: request.factory.into(),
            },
            Self::Busy { jobs, slots } => RejectReason::FactoryBusy {
                factory_id: request.factory.into(),
                active_jobs: jobs,
                recipe_slots: slots,
            },
            other => RejectReason::RuleDenied {
                notes: vec![other.note(request).to_string()],
            },
        }
    }

    pub(crate) fn note<'request>(
        &self,
        request: RecipeRequest<'request>,
    ) -> GateNote<'_, 'reason, 'request> {
        GateNote(self, request)
    }
}

pub(crate) struct GateNote<'borrow, 'reason, 'request>(
    &'borrow GateRejection<'reason>,
    RecipeRequest<'request>,
);

impl std::fmt::Display for GateNote<'_, '_, '_> {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use GateRejection::*;
        let (reason, request) = (self.0, self.1);
        match reason {
            PioneerLeaseEscrow => {
                out.write_str("pioneer_lease_escrow_requires_starter_factory_built")
            }
            DifferentBuilder(builder) => write!(
                out,
                "schedule recipe requester is not factory builder: factory_id={} requester={} builder={builder}",
                request.factory, request.actor,
            ),
            DurabilityExhausted => {
                out.write_str(&factory_durability_exhausted_note(request.factory))
            }
            Planner(reason) => write!(out, "recipe plan rejected: {reason}"),
            InvalidStack(label) => write!(
                out,
                "recipe plan {label} stack must have non-empty kind and amount > 0"
            ),
            EmptyBatches => out.write_str("recipe accepted_batches must be > 0"),
            EmptyProduction => {
                out.write_str("recipe plan must produce at least one positive material output")
            }
            OutputLimit {
                label,
                kind,
                amount,
                limit,
            } => write!(
                out,
                "recipe {label} stack limit exceeded: kind={kind} amount={amount} limit={limit}; reduce batches and request a new quote",
            ),
            RecipeStage { required, actual } => write!(
                out,
                "recipe stage gate denied: recipe={} required_stage={required} current_stage={}",
                request.recipe,
                industry_stage_label(*actual),
            ),
            FactoryTags {
                preferred,
                installed,
            } => write!(
                out,
                "recipe preferred_factory_tags mismatch: recipe={} preferred={preferred:?} factory_tags={installed:?}",
                request.recipe,
            ),
            ProductStage {
                product,
                required,
                actual,
            } => write!(
                out,
                "product unlock_stage denied: product={product} required_stage={required} current_stage={}",
                industry_stage_label(*actual),
            ),
            OutputContainer(full) => out.write_str(&full.encode_rule_note()),
            MissingActor | MissingFactory | Busy { .. } => Err(std::fmt::Error),
        }
    }
}

pub(crate) struct RecipeGate<'a> {
    pub(crate) factory: RecipeFactory<'a>,
    pub(crate) profile: Option<&'a RecipeProfileV1>,
    pub(crate) factory_profile: Option<&'a FactoryProfileV1>,
}

fn preferred_tags_match<'a, R: RecipeRead<'a>>(
    preferred: &[String],
    installed: &[String],
    read: &mut R,
) -> Result<bool, R::Error> {
    if preferred.is_empty() {
        return Ok(true);
    }
    for want in preferred {
        read.charge(1, want.len() as u64)?;
        let want = want.trim();
        if want.is_empty() {
            continue;
        }
        for have in installed {
            read.charge(1, have.len() as u64)?;
            if want.eq_ignore_ascii_case(have.trim()) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

pub(crate) fn gate<'a, R: RecipeRead<'a>>(
    request: RecipeRequest<'a>,
    read: &mut R,
) -> Result<Result<RecipeGate<'a>, GateRejection<'a>>, R::Error> {
    use GateRejection::*;
    let plan = request.plan;
    if !read.actor_exists(request.actor)? {
        return Ok(Err(MissingActor));
    }
    if read.has_unbuilt_pioneer_lease(request.actor)? {
        return Ok(Err(PioneerLeaseEscrow));
    }
    let Some(factory) = read.factory(request.factory)? else {
        return Ok(Err(MissingFactory));
    };
    read.charge(1, factory.builder.len().max(request.actor.len()) as u64)?;
    if factory.builder != request.actor {
        return Ok(Err(DifferentBuilder(factory.builder)));
    }
    let durability_tier = FactoryDurabilityTier::classify(factory.durability_ppm);
    if durability_tier == FactoryDurabilityTier::Exhausted {
        return Ok(Err(DurabilityExhausted));
    }
    let effective_slots = match durability_tier {
        FactoryDurabilityTier::Normal | FactoryDurabilityTier::MildDegradation => factory.slots,
        FactoryDurabilityTier::CriticalWear => factory.slots.min(1),
        FactoryDurabilityTier::Exhausted => 0,
    };
    let jobs = read.pending_jobs(request.factory)?;
    if jobs >= usize::from(effective_slots) {
        return Ok(Err(Busy {
            jobs,
            slots: effective_slots,
        }));
    }
    if let Some(reason) = &plan.reject_reason {
        return Ok(Err(Planner(reason)));
    }
    for (label, stacks) in [
        ("consume", plan.consume.as_slice()),
        ("produce", plan.produce.as_slice()),
        ("byproduct", plan.byproducts.as_slice()),
    ] {
        for stack in stacks {
            read.charge(1, stack.kind.len() as u64)?;
            if stack.kind.trim().is_empty() || stack.amount <= 0 {
                return Ok(Err(InvalidStack(label)));
            }
        }
    }
    if plan.accepted_batches == 0 {
        return Ok(Err(EmptyBatches));
    }
    if plan.produce.is_empty() {
        return Ok(Err(EmptyProduction));
    }
    let mut has_positive_produce = false;
    for (label, stacks) in [("produce", &plan.produce), ("byproduct", &plan.byproducts)] {
        for stack in stacks {
            let effective_amount = if label == "produce" {
                let scaled = read.scale_mining_output(
                    factory.site_id,
                    request.recipe,
                    &stack.kind,
                    stack.amount,
                )?;
                has_positive_produce |= scaled > 0;
                scaled
            } else {
                stack.amount
            };
            if effective_amount <= 0 {
                continue;
            }
            if let Some((module, digest)) = read.validator(&stack.kind)? {
                let bytes = stack
                    .kind
                    .len()
                    .saturating_add(module.len())
                    .saturating_add(digest.len());
                read.charge(8, (bytes as u64).saturating_mul(8))?;
                if let Some(limit) = known_product_stack_limit(&stack.kind, module, digest)
                    && effective_amount > limit
                {
                    return Ok(Err(OutputLimit {
                        label,
                        kind: &stack.kind,
                        amount: effective_amount,
                        limit,
                    }));
                }
            }
        }
    }
    if !has_positive_produce {
        return Ok(Err(EmptyProduction));
    }
    let actual = read.stage()?;
    let profile = read.profile(request.recipe)?;
    let factory_profile = read.factory_profile(request.factory)?;
    for tags in [
        profile.map_or(&[][..], |p| p.bottleneck_tags.as_slice()),
        profile.map_or(&[][..], |p| p.preferred_factory_tags.as_slice()),
        factory_profile.map_or(&[][..], |p| p.tags.as_slice()),
        factory.tags,
    ] {
        for tag in tags {
            read.charge(1, tag.len() as u64)?;
        }
    }
    if let Some(profile) = profile {
        read.charge(1, profile.stage_gate.len() as u64)?;
        if !recipe_stage_gate_allowed(actual, &profile.stage_gate) {
            return Ok(Err(RecipeStage {
                required: &profile.stage_gate,
                actual,
            }));
        }
        if !preferred_tags_match(&profile.preferred_factory_tags, factory.tags, read)? {
            return Ok(Err(FactoryTags {
                preferred: &profile.preferred_factory_tags,
                installed: factory.tags,
            }));
        }
    }
    for stack in &plan.produce {
        let Some((product, required)) = read.product_stage(&stack.kind)? else {
            continue;
        };
        read.charge(1, required.len() as u64)?;
        if !recipe_stage_gate_allowed(actual, required) {
            return Ok(Err(ProductStage {
                product,
                required,
                actual,
            }));
        }
    }
    if let Err(full) = read.output_container_capacity(
        request.factory,
        factory.site_id,
        request.recipe,
        &plan.produce,
        &plan.byproducts,
    )? {
        return Ok(Err(OutputContainer(full)));
    }
    Ok(Ok(RecipeGate {
        factory,
        profile,
        factory_profile,
    }))
}

/// Computes the frozen `(power_required, duration_ticks)` for an admitted recipe start,
/// shared identically between Hot and incremental Paged-Tick execution.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RecipeScheduleOrigin {
    pub(crate) is_emergency_power: bool,
    pub(crate) from_module_resolution: bool,
}

pub(crate) fn effective_execution_terms(
    request: RecipeRequest<'_>,
    gate: &RecipeGate<'_>,
    origin: RecipeScheduleOrigin,
) -> (i64, u32) {
    let plan = request.plan;
    let pacing = resolve_borrowed_recipe_pacing_params(
        request.recipe,
        gate.profile,
        gate.factory_profile,
        gate.factory.tags,
        gate.factory.durability_ppm,
    );
    let tier = FactoryDurabilityTier::classify(pacing.durability_ppm);
    let already_canonical_paced_plan = !origin.from_module_resolution && {
        let world_paced =
            builtin_or_progression_paced_recipe_plan(request.recipe, plan.accepted_batches, pacing);
        let preset_paced = canonical_recipe_batch_preset_counts(request.recipe)
            .or_else(|| progression_mining_recipe_batch_preset_counts(request.recipe))
            .filter(|counts| counts.contains(&plan.accepted_batches))
            .and_then(|_| {
                let quantum = pacing
                    .throughput_quantum_k
                    .or_else(|| canonical_recipe_throughput_quantum_k(request.recipe))
                    .or_else(|| progression_mining_recipe_throughput_quantum_k(request.recipe))?;
                builtin_or_progression_paced_recipe_plan(
                    request.recipe,
                    plan.accepted_batches,
                    BuiltinRecipePacingParams {
                        throughput_quantum_k: Some(quantum),
                        ..pacing
                    },
                )
            });
        world_paced.as_ref() == Some(plan) || preset_paced.as_ref() == Some(plan)
    };
    let power_required = if origin.is_emergency_power
        || plan.power_required < 0
        || tier == FactoryDurabilityTier::Normal
        || already_canonical_paced_plan
    {
        plan.power_required
    } else {
        apply_durability_power_surcharge(plan.power_required, pacing.degraded_power_surcharge_bps)
            .unwrap_or(i64::MAX)
    };
    let base_duration = plan.duration_ticks.max(1);
    let duration_ticks = match pacing.throughput_quantum_k {
        Some(k) => effective_batch_duration_ticks(plan.accepted_batches, k)
            .map_or(base_duration, |paced| base_duration.max(paced)),
        None => base_duration,
    };
    (power_required, duration_ticks)
}

pub(crate) fn ledger_bytes(ledger: &MaterialLedgerId) -> u64 {
    match ledger {
        MaterialLedgerId::World => 0,
        MaterialLedgerId::Agent(id)
        | MaterialLedgerId::Site(id)
        | MaterialLedgerId::Factory(id) => id.len() as u64,
    }
}

pub(crate) enum ResourceRejection<'a> {
    InvalidConsume(&'a MaterialStack),
    ShortMaterial {
        kind: &'a str,
        requested: i64,
        available: i64,
    },
    NegativePower,
    ShortPower {
        actor: &'a str,
        requested: i64,
        available: i64,
    },
}

impl ResourceRejection<'_> {
    fn hot_reason(self) -> RejectReason {
        match self {
            Self::InvalidConsume(stack) => RejectReason::RuleDenied {
                notes: vec![format!(
                    "recipe consume must be positive and named: {}={}",
                    stack.kind, stack.amount
                )],
            },
            Self::ShortMaterial {
                kind,
                requested,
                available,
            } => RejectReason::InsufficientMaterial {
                material_kind: kind.into(),
                requested,
                available,
            },
            Self::NegativePower => RejectReason::RuleDenied {
                notes: vec!["recipe power_required must be >= 0".into()],
            },
            Self::ShortPower {
                actor,
                requested,
                available,
            } => RejectReason::InsufficientResource {
                agent_id: actor.into(),
                kind: ResourceKind::Electricity,
                requested,
                available,
            },
        }
    }
}

pub(crate) fn resources<'plan, 'state: 'plan, R: RecipeRead<'state>>(
    factory: RecipeFactory<'state>,
    ordered_unique_consume: &'plan [MaterialStack],
    power: i64,
    read: &mut R,
) -> Result<Result<(), ResourceRejection<'plan>>, R::Error> {
    use ResourceRejection::*;
    // The maintenance merge emits unique raw keys in sorted order. Validate
    // the entire canonical stack before performing its first balance check.
    for stack in ordered_unique_consume {
        read.charge(1, stack.kind.len() as u64)?;
        if stack.kind.trim().is_empty() || stack.amount <= 0 {
            return Ok(Err(InvalidConsume(stack)));
        }
    }
    for stack in ordered_unique_consume {
        let available = read.balance(factory.input, &stack.kind)?;
        if available < stack.amount {
            return Ok(Err(ShortMaterial {
                kind: &stack.kind,
                requested: stack.amount,
                available,
            }));
        }
    }
    if power < 0 {
        return Ok(Err(NegativePower));
    }
    let available = read.electricity(factory.builder)?;
    if available < power {
        return Ok(Err(ShortPower {
            actor: factory.builder,
            requested: power,
            available,
        }));
    }
    Ok(Ok(()))
}

pub(crate) struct MarketQuotes<R> {
    pub(crate) rows: Vec<MaterialMarketQuote>,
    _fee: R,
}

pub(crate) fn market_quotes<'a, R: RecipeRead<'a>>(
    factory: RecipeFactory<'a>,
    ordered_unique_consume: &[MaterialStack],
    read: &mut R,
) -> Result<MarketQuotes<R::Reservation>, R::Error> {
    let mut bytes = ordered_unique_consume
        .len()
        .saturating_mul(size_of::<MaterialMarketQuote>());
    for stack in ordered_unique_consume {
        read.charge(1, stack.kind.len() as u64)?;
        bytes = bytes.saturating_add(stack.kind.len());
    }
    let fee = read.reserve(bytes)?;
    let mut rows = Vec::with_capacity(ordered_unique_consume.len());
    if !ordered_unique_consume.is_empty() {
        let tax_bps = read.market_tax_bps()?;
        for stack in ordered_unique_consume {
            let loss_bps = read.market_loss_bps(&stack.kind)?;
            let local = read.balance(factory.input, &stack.kind)?.max(0);
            let world = read.balance(&MaterialLedgerId::World, &stack.kind)?.max(0);
            rows.push(material_market_quote(
                stack.kind.clone(),
                stack.amount,
                local,
                world,
                loss_bps,
                tax_bps,
            ));
        }
    }
    Ok(MarketQuotes { rows, _fee: fee })
}

struct Hot<'a>(&'a World, Option<RecipeResourceRead<'a>>);

impl<'a> RecipePathSource<'a> for Hot<'a> {
    type Error = WorldError;
    type Reservation = ();

    fn charge_work(&mut self, _: u64, _: u64) -> Result<(), Self::Error> {
        Ok(())
    }
    fn reserve(&mut self, _: usize) -> Result<(), Self::Error> {
        Ok(())
    }
    fn path(&mut self, id: &str) -> Result<Option<&'a LogisticsPathAuthorityV1>, Self::Error> {
        Ok(self.0.state.completed_logistics_paths.get(id))
    }
}

impl<'a> RecipeRead<'a> for Hot<'a> {
    fn actor_exists(&mut self, id: &str) -> Result<bool, Self::Error> {
        Ok(self.0.state.agents.contains_key(id))
    }
    fn has_unbuilt_pioneer_lease(&mut self, id: &str) -> Result<bool, Self::Error> {
        Ok(self.0.state.has_unbuilt_pioneer_lease(id))
    }
    fn factory(&mut self, id: &str) -> Result<Option<RecipeFactory<'a>>, Self::Error> {
        Ok(self.0.state.factories.get(id).map(|factory| RecipeFactory {
            site_id: &factory.site_id,
            builder: &factory.builder_agent_id,
            slots: self.0.state.effective_factory_concurrent_job_slots(id),
            durability_ppm: factory.durability_ppm,
            tags: &factory.spec.tags,
            input: &factory.input_ledger,
            output: &factory.output_ledger,
        }))
    }
    fn factory_profile(&mut self, id: &str) -> Result<Option<&'a FactoryProfileV1>, Self::Error> {
        Ok(self.0.state.factory_profiles.get(id))
    }
    fn pending_jobs(&mut self, id: &str) -> Result<usize, Self::Error> {
        Ok(self
            .0
            .state
            .pending_recipe_jobs
            .values()
            .filter(|job| job.factory_id == id)
            .count())
    }
    fn validator(&mut self, kind: &str) -> Result<Option<(&'a str, &'a str)>, Self::Error> {
        let Some(module) = self.0.resolve_product_module_for_stack_ref(kind) else {
            return Ok(None);
        };
        let manifest = self.0.active_module_manifest(module)?;
        Ok(Some((module, manifest.wasm_hash.as_str())))
    }
    fn stage(&mut self) -> Result<IndustryStage, Self::Error> {
        Ok(self.0.state.industry_progress.stage)
    }
    fn profile(&mut self, id: &str) -> Result<Option<&'a RecipeProfileV1>, Self::Error> {
        Ok(self.0.recipe_profile(id))
    }
    fn route(&mut self, id: &str) -> Result<Option<(&'a MaterialLedgerId, &'a str)>, Self::Error> {
        Ok(self
            .0
            .state
            .logistics_routes
            .get(id)
            .map(|route| (&route.to_ledger, route.kind.as_str())))
    }
    fn completed_route(&mut self, id: &str) -> Result<bool, Self::Error> {
        Ok(self.0.state.completed_logistics_route_ids.contains(id))
    }
    fn balance(&mut self, ledger: &MaterialLedgerId, kind: &str) -> Result<i64, Self::Error> {
        Ok(self.0.ledger_material_balance(ledger, kind))
    }
    fn electricity(&mut self, actor: &str) -> Result<i64, Self::Error> {
        Ok(self.0.state.agents.get(actor).map_or(0, |cell| {
            self.1
                .filter(|preview| preview.agent_id == actor)
                .map_or(&cell.state.resources, |preview| preview.resources)
                .get(ResourceKind::Electricity)
        }))
    }
    fn market_loss_bps(&mut self, kind: &str) -> Result<i64, Self::Error> {
        Ok(material_transit_loss_bps_for_kind(self.0, kind))
    }
    fn market_tax_bps(&mut self) -> Result<u16, Self::Error> {
        Ok(governance_tax_bps_for_material_quotes(
            &self.0.state.gameplay_policy,
        ))
    }
    fn product_stage(&mut self, id: &str) -> Result<Option<(&'a str, &'a str)>, Self::Error> {
        Ok(self
            .0
            .product_profile(id)
            .map(|profile| (profile.product_id.as_str(), profile.unlock_stage.as_str())))
    }
    fn scale_mining_output(
        &mut self,
        s: &str,
        r: &str,
        k: &str,
        a: i64,
    ) -> Result<i64, Self::Error> {
        Ok(self.0.state.scale_site_mining_output_amount(s, r, k, a))
    }
    fn output_container_capacity(
        &mut self,
        factory_id: &str,
        site_id: &str,
        recipe_id: &str,
        produce: &[MaterialStack],
        byproducts: &[MaterialStack],
    ) -> Result<Result<(), Box<OutputContainerFull>>, Self::Error> {
        if !self.0.state.has_factory_output_container_spec(factory_id) {
            return Ok(Ok(()));
        }
        let scaled = self.0.state.has_spatial_beacon_registry().then(|| {
            self.0
                .evaluate_site_mining_recipe_output(site_id, recipe_id, produce)
        });
        let eff = scaled.as_deref().unwrap_or(produce);
        Ok(self
            .0
            .state
            .check_factory_output_container_capacity(factory_id, eff, byproducts))
    }
}

pub(crate) fn schedule_hot(
    world: &World,
    action_id: ActionId,
    action: &Action,
    recipe_resources: Option<RecipeResourceRead<'_>>,
    from_module_resolution: bool,
) -> Result<WorldEventBody, WorldError> {
    let request = RecipeRequest::from_action(action).expect("matched ScheduleRecipe action");
    let mut read = Hot(world, recipe_resources);
    let gate = match gate(request, &mut read)? {
        Ok(gate) => gate,
        Err(reason) => {
            return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                action_id,
                reason: reason.hot_reason(request),
            }));
        }
    };
    let factory = gate.factory;
    let recipe_profile = gate.profile;
    let RecipeRequest {
        actor: requester_agent_id,
        factory: factory_id,
        recipe: recipe_id,
        plan,
        ..
    } = request;
    let (power_required, duration_ticks) = effective_execution_terms(
        request,
        &gate,
        RecipeScheduleOrigin {
            is_emergency_power: recipe_resources.is_some(),
            from_module_resolution,
        },
    );
    let effective_produce = if world.state.has_spatial_beacon_registry()
        && plan.produce.iter().any(|s| {
            s.amount > 0
                && (crate::WorldState::is_site_mining_ore_kind(&s.kind)
                    || recipe_id.contains("miner.extract_"))
        }) {
        world.evaluate_site_mining_recipe_output(factory.site_id, recipe_id, &plan.produce)
    } else {
        plan.produce.clone()
    };
    let effective_consume =
        merge_recipe_consume_with_maintenance_sink(world, &plan.consume, &effective_produce);
    // Both direct and module-backed new submissions are
    // site-bound. Historical RecipeStarted events remain
    // reducer-compatible through their persisted ledgers.
    let consume_ledger = factory.input;
    let bound = match logistics::bindings(request, consume_ledger, &effective_consume, &mut read)? {
        Ok(bound) => bound,
        Err(reason) => return Ok(reject_rule(action_id, reason)),
    };
    match bound.verify(consume_ledger, &effective_consume, &mut read) {
        Ok(()) => {}
        Err(RecipePathError::Source(error)) => return Err(error),
        Err(RecipePathError::Capacity) => {
            return Ok(reject_rule(
                action_id,
                "recipe path allocation capacity overflow",
            ));
        }
        Err(RecipePathError::Rejected(reason)) => return Ok(reject_rule(action_id, reason)),
    }
    if let Err(reason) = resources(factory, &effective_consume, power_required, &mut read)? {
        return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
            action_id,
            reason: reason.hot_reason(),
        }));
    }
    let quotes = market_quotes(factory, &effective_consume, &mut read)?;
    let bottleneck_tags = resolve_recipe_bottleneck_tags(recipe_profile, &effective_consume);
    // The selected ledger is always the preferred site in ordinary admission.
    let ready_at = world.state.time.saturating_add(duration_ticks as u64);
    Ok(WorldEventBody::Domain(DomainEvent::RecipeStarted {
        emergency_power_obligation: None,
        committed_recipe_origin: None,
        job_id: action_id,
        requester_agent_id: requester_agent_id.to_owned(),
        factory_id: factory_id.to_owned(),
        recipe_id: recipe_id.to_owned(),
        accepted_batches: plan.accepted_batches,
        consume: effective_consume,
        produce: effective_produce,
        byproducts: plan.byproducts.clone(),
        power_required,
        power_owner_agent_id: Some(factory.builder.to_owned()),
        duration_ticks,
        consume_ledger: consume_ledger.clone(),
        output_ledger: factory.output.clone(),
        bottleneck_tags,
        market_quotes: quotes.rows,
        logistics_route_ids: bound.routes,
        logistics_path_ids: bound.paths,
        ready_at,
    }))
}

fn reject_rule(action_id: ActionId, note: impl std::fmt::Display) -> WorldEventBody {
    WorldEventBody::Domain(DomainEvent::ActionRejected {
        action_id,
        reason: RejectReason::RuleDenied {
            notes: vec![note.to_string()],
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_world_state::world::pure_helpers::recipe_preferred_tags_compatible;

    #[test]
    fn borrowed_factory_tags_keep_the_original_any_normalized_match() {
        let world = World::new();
        let mut hot = Hot(&world, None);
        for (preferred, installed) in [
            (vec![], vec!["irrelevant"]),
            (vec![" ", "\t"], vec![" "]),
            (vec!["wrong", " CORE "], vec!["core"]),
            (vec!["wrong", " core "], vec!["engine"]),
            (vec!["Ü"], vec!["ü"]),
        ] {
            let preferred = preferred.into_iter().map(str::to_owned).collect::<Vec<_>>();
            let installed = installed.into_iter().map(str::to_owned).collect::<Vec<_>>();
            assert_eq!(
                preferred_tags_match(&preferred, &installed, &mut hot).unwrap(),
                recipe_preferred_tags_compatible(&preferred, &installed),
            );
        }
    }
}
