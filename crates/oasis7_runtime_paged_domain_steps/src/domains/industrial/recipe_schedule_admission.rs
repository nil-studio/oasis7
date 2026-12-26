//! Borrowed ordinary recipe admission over either the Hot or latest private rows.
use crate::world::{
    event_processing::action_to_event_economy::{
        action_to_event_economy_support::{industry_stage_label, material_market_quote},
        recipe_stage_gate_allowed,
    },
    product_stack_admission::known_product_stack_limit,
};
use crate::{
    Action, IndustryStage, MaterialLedgerId, MaterialMarketQuote, MaterialStack, RecipeProfileV1,
    RejectReason,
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
    RecipePathSource, industry_transition::batch_durability::resolve_borrowed_recipe_pacing_params,
};

#[path = "recipe_schedule_logistics.rs"]
pub mod logistics;

#[derive(Clone, Copy)]
pub struct RecipeRequest<'a> {
    pub actor: &'a str,
    pub factory: &'a str,
    pub recipe: &'a str,
    pub plan: &'a RecipeExecutionPlan,
    pub route_ids: &'a [String],
    pub path_ids: &'a [String],
}

impl<'a> RecipeRequest<'a> {
    pub fn from_action(action: &'a Action) -> Option<Self> {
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
pub struct RecipeFactory<'a> {
    pub site_id: &'a str,
    pub builder: &'a str,
    pub slots: u16,
    pub durability_ppm: i64,
    pub tags: &'a [String],
    pub input: &'a MaterialLedgerId,
    pub output: &'a MaterialLedgerId,
}

pub trait RecipeRead<'a>: RecipePathSource<'a> {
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

pub enum GateRejection<'a> {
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
    pub fn hot_reason(self, request: RecipeRequest<'_>) -> RejectReason {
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

    pub fn note<'request>(
        &self,
        request: RecipeRequest<'request>,
    ) -> GateNote<'_, 'reason, 'request> {
        GateNote(self, request)
    }
}

pub struct GateNote<'borrow, 'reason, 'request>(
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

pub struct RecipeGate<'a> {
    pub factory: RecipeFactory<'a>,
    pub profile: Option<&'a RecipeProfileV1>,
    pub factory_profile: Option<&'a FactoryProfileV1>,
}

pub fn preferred_tags_match<'a, R: RecipeRead<'a>>(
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

pub fn gate<'a, R: RecipeRead<'a>>(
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
pub struct RecipeScheduleOrigin {
    pub is_emergency_power: bool,
    pub from_module_resolution: bool,
}

pub fn effective_execution_terms(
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

pub fn ledger_bytes(ledger: &MaterialLedgerId) -> u64 {
    match ledger {
        MaterialLedgerId::World => 0,
        MaterialLedgerId::Agent(id)
        | MaterialLedgerId::Site(id)
        | MaterialLedgerId::Factory(id) => id.len() as u64,
    }
}

pub enum ResourceRejection<'a> {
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
    pub fn hot_reason(self) -> RejectReason {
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

pub fn resources<'plan, 'state: 'plan, R: RecipeRead<'state>>(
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

pub struct MarketQuotes<R> {
    pub rows: Vec<MaterialMarketQuote>,
    _fee: R,
}

pub fn market_quotes<'a, R: RecipeRead<'a>>(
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
