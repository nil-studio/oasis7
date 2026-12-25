//! Shared historical RecipeStarted checks and ordinary detached write facts.
use super::super::logistics_path_authority::{
    HotRecipeSource, charge_ledgers, charge_recipe_lookup,
};
use super::*;
use crate::{AgentActivityV1, CommittedRecipeOrigin, events::MaterialMarketQuote};
use oasis7_agent_api::world_resource::{StockError, checked_resource_remove_v1};
use oasis7_proto::memory_budget::requested_btree_bytes;
use std::{fmt, mem::size_of};

#[derive(Clone, Copy)]
pub struct RecipeStart<'a> {
    pub emergency_power_obligation: Option<&'a str>,
    pub committed_recipe_origin: &'a Option<CommittedRecipeOrigin>,
    pub job_id: ActionId,
    pub requester: &'a str,
    pub factory_id: &'a str,
    pub recipe_id: &'a str,
    pub accepted_batches: u32,
    pub consume: &'a Vec<MaterialStack>,
    pub produce: &'a Vec<MaterialStack>,
    pub byproducts: &'a Vec<MaterialStack>,
    pub power_required: i64,
    pub power_owner: Option<&'a str>,
    pub duration_ticks: u32,
    pub consume_ledger: &'a MaterialLedgerId,
    pub output_ledger: &'a MaterialLedgerId,
    pub bottleneck_tags: &'a Vec<String>,
    pub market_quotes: &'a Vec<MaterialMarketQuote>,
    pub logistics_route_ids: &'a Vec<String>,
    pub logistics_path_ids: &'a Vec<String>,
    pub ready_at: WorldTime,
}

impl<'a> RecipeStart<'a> {
    pub fn from_event(event: &'a DomainEvent) -> Option<Self> {
        let DomainEvent::RecipeStarted {
            emergency_power_obligation,
            committed_recipe_origin,
            job_id,
            requester_agent_id,
            factory_id,
            recipe_id,
            accepted_batches,
            consume,
            produce,
            byproducts,
            power_required,
            power_owner_agent_id,
            duration_ticks,
            consume_ledger,
            output_ledger,
            bottleneck_tags,
            market_quotes,
            logistics_route_ids,
            logistics_path_ids,
            ready_at,
        } = event
        else {
            return None;
        };
        Some(Self {
            emergency_power_obligation: emergency_power_obligation.as_deref(),
            committed_recipe_origin,
            job_id: *job_id,
            requester: requester_agent_id,
            factory_id,
            recipe_id,
            accepted_batches: *accepted_batches,
            consume,
            produce,
            byproducts,
            power_required: *power_required,
            power_owner: power_owner_agent_id.as_deref(),
            duration_ticks: *duration_ticks,
            consume_ledger,
            output_ledger,
            bottleneck_tags,
            market_quotes,
            logistics_route_ids,
            logistics_path_ids,
            ready_at: *ready_at,
        })
    }

    pub(crate) fn pending(self, owner: &str, emergency_binding: Option<String>) -> RecipeJobState {
        RecipeJobState {
            industrial_root_ref: None,
            emergency_power_world_binding: emergency_binding,
            committed_recipe_origin: self.committed_recipe_origin.clone(),
            job_id: self.job_id,
            requester_agent_id: self.requester.into(),
            factory_id: self.factory_id.into(),
            recipe_id: self.recipe_id.into(),
            accepted_batches: self.accepted_batches,
            consume: self.consume.clone(),
            produce: self.produce.clone(),
            byproducts: self.byproducts.clone(),
            power_required: self.power_required,
            power_owner_agent_id: Some(owner.into()),
            duration_ticks: self.duration_ticks,
            consume_ledger: self.consume_ledger.clone(),
            output_ledger: self.output_ledger.clone(),
            bottleneck_tags: self.bottleneck_tags.clone(),
            logistics_route_ids: self.logistics_route_ids.clone(),
            logistics_path_ids: self.logistics_path_ids.clone(),
            ready_at: self.ready_at,
        }
    }
}

/// Replay reads that can change before the next event. Material balances are
/// from the normalized World compatibility view for the World ledger.
pub trait RecipeStartSource<'view>: RecipePathSource<'view> {
    fn pending_job(&mut self, id: ActionId) -> Result<bool, Self::Error>;
    fn settled_job(&mut self, id: ActionId) -> Result<bool, Self::Error>;
    fn retired_factory(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn factory(&mut self, id: &str) -> Result<Option<RecipeStartFactory<'view>>, Self::Error>;
    fn pending_factory_jobs(&mut self, id: &str) -> Result<usize, Self::Error>;
    fn payer_exists(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn electricity(&mut self, id: &str) -> Result<Option<i64>, Self::Error>;
    fn material_balance(
        &mut self,
        ledger: &MaterialLedgerId,
        kind: &str,
    ) -> Result<i64, Self::Error>;
}

pub struct RecipeStartFactory<'a> {
    pub builder: &'a str,
    pub recipe_slots: u16,
    pub active_jobs: u16,
    pub input_ledger: &'a MaterialLedgerId,
    pub output_ledger: &'a MaterialLedgerId,
}

/// Detached values plus borrowed original event facts. The caller still owns
/// the destination maps and acceptance of the entire write set.
pub struct RecipeStartPlan<'a, R> {
    pub request: RecipeStart<'a>,
    pub payer: &'a str,
    pub electricity: i64,
    pub active_jobs: u16,
    pub started_at: WorldTime,
    inputs: RecipeInputs<'a, R>,
}

impl<R> RecipeStartPlan<'_, R> {
    /// Selected input balances after canonical World normalization.
    pub fn material_updates(&self) -> impl Iterator<Item = (&str, i64)> + '_ {
        self.inputs
            .materials
            .iter()
            .map(|(&kind, &amount)| (kind, amount))
    }

    /// Remaining authority on the completed paths consumed by this input.
    pub fn path_updates(&self) -> impl Iterator<Item = (&str, i64)> + '_ {
        self.inputs.paths.remaining_amounts()
    }
}

pub(super) struct RecipeInputs<'a, R> {
    pub(super) payer: &'a str,
    pub(super) active_jobs: u16,
    pub(super) materials: BTreeMap<&'a str, i64>,
    pub(super) paths: RecipePathPlan<'a, R>,
    _reservation: R,
}

#[derive(Debug)]
pub enum RecipeStartError<'a, 'view, E> {
    Source(E),
    Capacity,
    Rejected(RecipeStartRejection<'a, 'view>),
}

#[derive(Debug)]
pub struct RecipeStartRejection<'a, 'view>(Rejection<'a, 'view>);

#[derive(Debug)]
enum Rejection<'a, 'view> {
    Origin,
    Pending(ActionId),
    Settled(ActionId),
    Retired(&'a str),
    Factory(&'a str),
    PayerMissing(ActionId, &'a str),
    PayerMismatch(ActionId, &'a str, &'a str, &'view str),
    PayerAbsent(ActionId, &'a str),
    NoSlots(&'a str),
    Busy(&'a str, u16, usize, u16),
    Input(&'a str, &'a MaterialLedgerId, &'view MaterialLedgerId),
    Output(&'a str, &'a MaterialLedgerId, &'view MaterialLedgerId),
    Batches(ActionId),
    Timing(ActionId, u32, WorldTime, WorldTime),
    Stack(&'static str),
    Aggregate(&'a str),
    Paths(RecipePathRejection<'a>),
    Material(&'a str, i64, i64),
    PowerNegative(ActionId, i64),
    PowerInsufficient,
    PowerStock(&'a str, StockError),
    Emergency,
}

impl fmt::Display for RecipeStartRejection<'_, '_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        use Rejection::*;
        match &self.0 {
            Origin => out.write_str("recipe start committed origin mismatch"),
            Pending(id) => write!(out, "recipe start job is already pending: job_id={id}"),
            Settled(id) => write!(
                out,
                "recipe start job identity is already settled: job_id={id}"
            ),
            Retired(id) => write!(out, "recipe scheduled for retired factory: factory_id={id}"),
            Factory(id) => write!(out, "recipe factory not found: factory_id={id}"),
            PayerMissing(job, factory) => write!(
                out,
                "recipe power owner is missing: job_id={job} factory_id={factory}"
            ),
            PayerMismatch(job, payer, requester, builder) => write!(
                out,
                "recipe power owner mismatch: job_id={job} payer={payer} requester={requester} builder={builder} "
            ),
            PayerAbsent(job, payer) => write!(
                out,
                "recipe power owner agent not found: job_id={job} payer={payer}"
            ),
            NoSlots(factory) => write!(
                out,
                "recipe factory has no execution slots: factory_id={factory}"
            ),
            Busy(factory, active, pending, slots) => write!(
                out,
                "recipe factory has no free execution slot: factory_id={factory} active_jobs={active} pending_jobs={pending} recipe_slots={slots}"
            ),
            Input(factory, consume, expected) => write!(
                out,
                "recipe consume ledger does not match factory input or world fallback: factory_id={factory} consume_ledger={consume} input_ledger={expected}"
            ),
            Output(factory, output, expected) => write!(
                out,
                "recipe output ledger does not match committed factory route: factory_id={factory} output_ledger={output} expected={expected}"
            ),
            Batches(job) => write!(
                out,
                "recipe accepted_batches must be positive: job_id={job}"
            ),
            Timing(job, duration, ready, now) => write!(
                out,
                "recipe timing commitment is invalid: job_id={job} duration_ticks={duration} ready_at={ready} now={now}"
            ),
            Stack(label) => write!(
                out,
                "recipe {label} stack invalid: {label} stack must have a non-empty kind and amount > 0"
            ),
            Aggregate(kind) => write!(
                out,
                "recipe consume aggregation failed: material amount overflow for kind={kind}"
            ),
            Paths(reason) => write!(out, "recipe logistics path authority failed: {reason}"),
            Material(kind, requested, available) => write!(
                out,
                "recipe consume failed: insufficient material {kind}: requested={requested} available={available}"
            ),
            PowerNegative(job, power) => write!(
                out,
                "recipe power_required must be non-negative: job_id={job} power_required={power}"
            ),
            PowerInsufficient => out.write_str("insufficient electricity"),
            PowerStock(payer, error) => write!(
                out,
                "recipe power consume failed for payer {payer}: {error:?}"
            ),
            Emergency => out.write_str("ordinary recipe start requires agent electricity"),
        }
    }
}

impl<E: fmt::Display> fmt::Display for RecipeStartError<'_, '_, E> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Source(error) => error.fmt(out),
            Self::Capacity => out.write_str("recipe start allocation capacity overflow"),
            Self::Rejected(reason) => reason.fmt(out),
        }
    }
}

impl<'a, 'view, E> From<Rejection<'a, 'view>> for RecipeStartError<'a, 'view, E> {
    fn from(value: Rejection<'a, 'view>) -> Self {
        Self::Rejected(RecipeStartRejection(value))
    }
}

pub(super) fn plan_recipe_inputs<'a, 'view, S: RecipeStartSource<'view>>(
    input: RecipeStart<'a>,
    now: WorldTime,
    source: &mut S,
) -> Result<RecipeInputs<'a, S::Reservation>, RecipeStartError<'a, 'view, S::Error>> {
    use RecipeStartError::{Capacity, Source};
    use Rejection::*;
    let RecipeStart {
        job_id,
        requester,
        factory_id,
        recipe_id,
        consume,
        produce,
        byproducts,
        consume_ledger,
        output_ledger,
        ..
    } = input;
    source
        .charge_work(1, size_of::<RecipeStart<'_>>() as u64)
        .map_err(Source)?;
    if let Some(origin) = input.committed_recipe_origin {
        let submission = &origin.submission;
        let bytes = requester
            .len()
            .saturating_add(factory_id.len())
            .saturating_add(recipe_id.len())
            .saturating_add(submission.verified_player_id.len())
            .saturating_add(
                submission
                    .hosted_registration_nonce
                    .as_ref()
                    .map_or(0, String::len),
            )
            .saturating_add(origin.consensus_submitter_player_id.len())
            .saturating_add(3 * 64);
        source.charge_work(9, bytes as u64).map_err(Source)?;
        if !origin.matches_recipe(requester, factory_id, recipe_id) {
            return Err(Origin.into());
        }
    }
    if source.pending_job(job_id).map_err(Source)? {
        return Err(Pending(job_id).into());
    }
    if source.settled_job(job_id).map_err(Source)? {
        return Err(Settled(job_id).into());
    }
    if source.retired_factory(factory_id).map_err(Source)? {
        return Err(Retired(factory_id).into());
    }
    let factory = source
        .factory(factory_id)
        .map_err(Source)?
        .ok_or(Factory(factory_id))?;
    let payer = input.power_owner.ok_or(PayerMissing(job_id, factory_id))?;
    source
        .charge_work(2, (payer.len() as u64).saturating_mul(2))
        .map_err(Source)?;
    if payer != factory.builder || payer != requester {
        return Err(PayerMismatch(job_id, payer, requester, factory.builder).into());
    }
    if !source.payer_exists(payer).map_err(Source)? {
        return Err(PayerAbsent(job_id, payer).into());
    }
    if factory.recipe_slots == 0 {
        return Err(NoSlots(factory_id).into());
    }
    let pending = source.pending_factory_jobs(factory_id).map_err(Source)?;
    if pending >= usize::from(factory.recipe_slots) || factory.active_jobs >= factory.recipe_slots {
        return Err(Busy(
            factory_id,
            factory.active_jobs,
            pending,
            factory.recipe_slots,
        )
        .into());
    }
    charge_ledgers(source, consume_ledger).map_err(Source)?;
    let expected = if *consume_ledger == MaterialLedgerId::World {
        &MaterialLedgerId::World
    } else if consume_ledger == factory.input_ledger {
        factory.output_ledger
    } else {
        return Err(Input(factory_id, consume_ledger, factory.input_ledger).into());
    };
    charge_ledgers(source, output_ledger).map_err(Source)?;
    if output_ledger != expected {
        return Err(Output(factory_id, output_ledger, expected).into());
    }
    if input.accepted_batches == 0 {
        return Err(Batches(job_id).into());
    }
    if input.duration_ticks == 0 || input.ready_at <= now {
        return Err(Timing(job_id, input.duration_ticks, input.ready_at, now).into());
    }
    for (label, stacks) in [
        ("consume", consume),
        ("produce", produce),
        ("byproduct", byproducts),
    ] {
        for stack in stacks {
            source
                .charge_work(1, stack.kind.len() as u64)
                .map_err(Source)?;
            if stack.kind.trim().is_empty() || stack.amount <= 0 {
                return Err(Stack(label).into());
            }
        }
    }
    let bytes = requested_btree_bytes::<&str, i64>(consume.len()).ok_or(Capacity)?;
    let reservation = source.reserve(bytes).map_err(Source)?;
    let mut materials = BTreeMap::<&str, i64>::new();
    for stack in consume {
        let kind = stack.kind.as_str();
        charge_recipe_lookup(source, materials.len() + 1, kind.len()).map_err(Source)?;
        let used = materials.entry(kind).or_default();
        *used = used.checked_add(stack.amount).ok_or(Aggregate(kind))?;
    }
    let paths = plan_recipe_path_amounts(
        source,
        consume_ledger,
        input.logistics_route_ids,
        input.logistics_path_ids,
        consume,
    )
    .map_err(|error| match error {
        RecipePathError::Capacity => Capacity,
        RecipePathError::Source(error) => Source(error),
        RecipePathError::Rejected(reason) => RecipeStartError::from(Paths(reason)),
    })?;
    for (&kind, amount) in &mut materials {
        source.charge_work(1, 0).map_err(Source)?;
        let available = source
            .material_balance(consume_ledger, kind)
            .map_err(Source)?;
        if available < *amount {
            return Err(Material(kind, *amount, available).into());
        }
        *amount = available - *amount;
    }
    if input.power_required < 0 {
        return Err(PowerNegative(job_id, input.power_required).into());
    }
    Ok(RecipeInputs {
        payer,
        active_jobs: factory.active_jobs.saturating_add(1),
        materials,
        paths,
        _reservation: reservation,
    })
}

/// Material and path plan only. The Tick writer separately qualifies the
/// emergency service and debits its restricted balance instead of Actor stock.
pub fn plan_restricted_recipe_inputs<'a, 'view, S: RecipeStartSource<'view>>(
    request: RecipeStart<'a>,
    now: WorldTime,
    source: &mut S,
) -> Result<RecipeStartPlan<'a, S::Reservation>, RecipeStartError<'a, 'view, S::Error>> {
    if request.emergency_power_obligation.is_none() {
        return Err(Rejection::Emergency.into());
    }
    let inputs = plan_recipe_inputs(request, now, source)?;
    let electricity = source
        .electricity(inputs.payer)
        .map_err(RecipeStartError::Source)?
        .ok_or(Rejection::PayerAbsent(request.job_id, inputs.payer))?;
    Ok(RecipeStartPlan {
        request,
        payer: inputs.payer,
        electricity,
        active_jobs: inputs.active_jobs,
        started_at: now,
        inputs,
    })
}
/// Prepare ordinary electricity, activity and material/path changes without
/// materializing a state graph. Emergency power uses the separate Hot authority.
pub fn plan_recipe_start<'a, 'view, S: RecipeStartSource<'view>>(
    request: RecipeStart<'a>,
    now: WorldTime,
    source: &mut S,
) -> Result<RecipeStartPlan<'a, S::Reservation>, RecipeStartError<'a, 'view, S::Error>> {
    if request.emergency_power_obligation.is_some() {
        return Err(Rejection::Emergency.into());
    }
    let inputs = plan_recipe_inputs(request, now, source)?;
    let electricity_before = source
        .electricity(inputs.payer)
        .map_err(RecipeStartError::Source)?
        .ok_or(Rejection::PayerAbsent(request.job_id, inputs.payer))?;
    if electricity_before < request.power_required {
        return Err(Rejection::PowerInsufficient.into());
    }
    let electricity = checked_resource_remove_v1(
        ResourceKind::Electricity,
        electricity_before,
        request.power_required,
    )
    .map_err(|err| Rejection::PowerStock(inputs.payer, err))?;
    source.charge_work(1, 0).map_err(RecipeStartError::Source)?;
    Ok(RecipeStartPlan {
        request,
        payer: inputs.payer,
        electricity,
        active_jobs: inputs.active_jobs,
        started_at: now,
        inputs,
    })
}

impl<'a, R> RecipeStartPlan<'a, R> {
    pub(super) fn into_inputs(self) -> RecipeInputs<'a, R> {
        self.inputs
    }
}

pub(super) fn start_production(
    production: &mut FactoryProductionState,
    started: RecipeStart<'_>,
    active_jobs: u16,
    now: WorldTime,
) {
    production.active_jobs = active_jobs;
    production.current_job_id = Some(started.job_id);
    production.current_recipe_id = Some(started.recipe_id.into());
    production.last_started_at = Some(now);
    production.status = FactoryProductionStatus::Running;
}

pub(super) fn start_activity(agent: &mut AgentCell, started: RecipeStart<'_>, now: WorldTime) {
    agent.activity = Some(AgentActivityV1::executing(
        "recipe",
        started.job_id,
        started.factory_id,
        now,
    ));
    agent.last_active = now;
}

impl<'a> RecipeStartSource<'a> for HotRecipeSource<'a> {
    fn pending_job(&mut self, id: ActionId) -> Result<bool, Self::Error> {
        Ok(self.0.pending_recipe_jobs.contains_key(&id))
    }
    fn settled_job(&mut self, id: ActionId) -> Result<bool, Self::Error> {
        Ok(self.0.settled_recipe_job_ids.contains(&id))
    }
    fn retired_factory(&mut self, id: &str) -> Result<bool, Self::Error> {
        Ok(self.0.retired_factory_ids.contains(id))
    }
    fn factory(&mut self, id: &str) -> Result<Option<RecipeStartFactory<'a>>, Self::Error> {
        Ok(self.0.factories.get(id).map(|factory| RecipeStartFactory {
            builder: &factory.builder_agent_id,
            recipe_slots: self.0.effective_factory_concurrent_job_slots(id),
            active_jobs: factory.production.active_jobs,
            input_ledger: &factory.input_ledger,
            output_ledger: &factory.output_ledger,
        }))
    }
    fn pending_factory_jobs(&mut self, id: &str) -> Result<usize, Self::Error> {
        Ok(self
            .0
            .pending_recipe_jobs
            .values()
            .filter(|job| job.factory_id == id)
            .count())
    }
    fn payer_exists(&mut self, id: &str) -> Result<bool, Self::Error> {
        Ok(self.0.agents.contains_key(id))
    }
    fn electricity(&mut self, id: &str) -> Result<Option<i64>, Self::Error> {
        Ok(self
            .0
            .agents
            .get(id)
            .map(|agent| agent.state.resources.get(ResourceKind::Electricity)))
    }
    fn material_balance(
        &mut self,
        ledger: &MaterialLedgerId,
        kind: &str,
    ) -> Result<i64, Self::Error> {
        let balances = if *ledger == MaterialLedgerId::World {
            Some(normalized_world_materials(self.0))
        } else {
            self.0.material_ledgers.get(ledger)
        };
        Ok(balances
            .and_then(|entries| entries.get(kind))
            .copied()
            .unwrap_or_default())
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "recipe_start_tests.rs"]
mod tests;
