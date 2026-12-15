//! Sparse recipe writes owned by the latest private Tick candidate.
use super::super::{Admitted, ControlPageContext, PagedActionError, Update};
use super::{agents::pay_lookup, build_factory::MapGrowth};
use crate::{ActionId, AgentActivityV1, MaterialMarketQuote, WorldState, WorldTime};
use oasis7_proto::memory_budget::{
    MemoryClass, MemoryReservation, ReservedValue, requested_btree_bytes,
};
use oasis7_world_state::state::{
    RecipeJobState, TickPendingRecipeJobs, TickRecipeFields,
    factory_durability_projection::TickRecipeProduction,
    industry_transition::recipe_start::RecipeStartPlan,
};
use std::collections::BTreeMap;

type Result<T> = std::result::Result<T, PagedActionError>;

pub(super) fn invalid() -> PagedActionError {
    PagedActionError::Invalid("tick recipe candidate")
}

pub(super) fn pay_id_lookup<C: FnMut() -> bool>(
    count: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    let visits = 12 * (u64::from(count.max(1).ilog2()) + 1);
    ctx.charge_work(visits, visits.saturating_mul(size_of::<ActionId>() as u64))?;
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) struct RecipeProduction {
    pub(super) job_id: ActionId,
    pub(super) active_jobs: u16,
    pub(super) started_at: WorldTime,
}

struct StringRows<T> {
    values: BTreeMap<String, Update<T>>,
    nodes: Option<MemoryReservation>,
}

impl<T> Default for StringRows<T> {
    fn default() -> Self {
        Self {
            values: BTreeMap::new(),
            nodes: None,
        }
    }
}

struct ProjectedStringRows<'a, T> {
    rows: Vec<(&'a str, &'a T)>,
    _fee: MemoryReservation,
}

impl<T> StringRows<T> {
    fn project<C: FnMut() -> bool>(
        &self,
        retained: impl Iterator<Item = impl AsRef<str>>,
        retained_count: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ProjectedStringRows<'_, T>> {
        let count = self.values.len();
        let bytes = count
            .checked_mul(size_of::<(&str, &T)>())
            .ok_or_else(invalid)?;
        ctx.charge_work(count as u64 + 1, bytes as u64)?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let mut rows = Vec::with_capacity(count);
        if rows.capacity() != count {
            return Err(invalid());
        }
        if count == 0 {
            return Ok(ProjectedStringRows { rows, _fee: fee });
        }
        if !self
            .nodes
            .as_ref()
            .is_some_and(|fee| fee.uses_budget(ctx.memory_budget()))
        {
            return Err(invalid());
        }
        // Pay both canonical merges and their ordered comparisons while holding
        // only borrowed keys. Charge the quote union's retained-key probes too.
        for id in retained {
            ctx.charge_work(12, 12_u64.saturating_mul(id.as_ref().len() as u64))?;
        }
        for (id, row) in &self.values {
            if !row.fee.uses_budget(ctx.memory_budget())
                || !row._key_fee.uses_budget(ctx.memory_budget())
            {
                return Err(invalid());
            }
            ctx.charge_work(12, 12_u64.saturating_mul(id.len() as u64))?;
            pay_lookup(retained_count, id, ctx)?;
            pay_lookup(retained_count, id, ctx)?;
            rows.push((id.as_str(), &row.value));
        }
        Ok(ProjectedStringRows { rows, _fee: fee })
    }

    fn get<C: FnMut() -> bool>(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&T>> {
        pay_lookup(self.values.len(), id, ctx)?;
        let previous = self.values.get(id);
        if previous.is_some_and(|row| {
            !row.fee.uses_budget(ctx.memory_budget())
                || !row._key_fee.uses_budget(ctx.memory_budget())
        }) {
            return Err(invalid());
        }
        Ok(previous.map(|row| &row.value))
    }

    fn prepare<'id, D, I, C>(
        &self,
        changes: impl Fn() -> I,
        mut value: impl FnMut(D, &mut ControlPageContext<'_, C>) -> Result<Admitted<T>>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedStringRows<T>>
    where
        I: Iterator<Item = (&'id str, D)>,
        C: FnMut() -> bool,
    {
        let mut capacity = self.values.len();
        let mut count = 0_usize;
        let mut key_bytes = 0_usize;
        for (id, _) in changes() {
            count = count.checked_add(1).ok_or_else(invalid)?;
            key_bytes = key_bytes.checked_add(id.len()).ok_or_else(invalid)?;
            capacity = capacity
                .checked_add(usize::from(self.get(id, ctx)?.is_none()))
                .ok_or_else(invalid)?;
        }
        let inline = count
            .checked_mul(size_of::<Update<T>>())
            .ok_or_else(invalid)?;
        if inline.checked_add(key_bytes).ok_or_else(invalid)? > maximum {
            return Err(invalid());
        }
        ctx.charge_work(count as u64, inline as u64)?;
        let scratch = ctx.memory_budget().reserve(inline, MemoryClass::Ordinary)?;
        let growth =
            MapGrowth::prepare::<String, Update<T>, _>(capacity, self.nodes.as_ref(), ctx)?;
        let mut writes = Vec::with_capacity(count);
        for (id, data) in changes() {
            pay_lookup(capacity, id, ctx)?;
            pay_lookup(capacity, id, ctx)?;
            writes.push(Update::new(id, value(data, ctx)?, ctx)?);
        }
        Ok(PreparedStringRows {
            writes,
            growth,
            _scratch: scratch,
        })
    }
}

struct PreparedStringRows<T> {
    writes: Vec<Update<T>>,
    growth: MapGrowth,
    _scratch: MemoryReservation,
}

impl<T> PreparedStringRows<T> {
    fn apply(self, rows: &mut StringRows<T>) {
        self.growth.apply(&mut rows.nodes);
        for mut write in self.writes {
            drop(rows.values.remove_entry(&write.key));
            let id = std::mem::take(&mut write.key);
            rows.values.insert(id, write);
        }
    }
}

#[derive(Default)]
pub(super) struct RecipeRows {
    pub(super) settlements: super::recipe_settlement::Settlements,
    terminated: BTreeMap<ActionId, ()>,
    terminal_nodes: Option<MemoryReservation>,
    terminal_factories: StringRows<crate::FactoryState>,
    pub(super) power: super::recipe::essential::PowerRows,
    pending: BTreeMap<ActionId, ReservedValue<RecipeJobState>>,
    pending_nodes: Option<MemoryReservation>,
    productions: StringRows<RecipeProduction>,
    activities: StringRows<AgentActivityV1>,
    paths: StringRows<i64>,
    quotes: StringRows<MaterialMarketQuote>,
}

pub(super) struct PendingRecipeProjection<'a> {
    jobs: BTreeMap<ActionId, &'a RecipeJobState>,
    _fee: MemoryReservation,
}

impl PendingRecipeProjection<'_> {
    pub(super) fn fields(&self) -> &TickPendingRecipeJobs<'_> {
        &self.jobs
    }
}

pub(super) struct RecipeFieldProjection<'a> {
    paths: ProjectedStringRows<'a, i64>,
    quotes: ProjectedStringRows<'a, MaterialMarketQuote>,
}

impl RecipeFieldProjection<'_> {
    pub(super) fn fields(&self) -> TickRecipeFields<'_> {
        TickRecipeFields {
            remaining: &self.paths.rows,
            quotes: &self.quotes.rows,
        }
    }
}

impl RecipeRows {
    pub(super) fn project_pending<'a, C: FnMut() -> bool>(
        &'a self,
        base: &WorldState,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<PendingRecipeProjection<'a>>> {
        let count = self.pending.len();
        if count == 0 {
            return Ok(None);
        }
        ctx.qualify_owned_control_allocations()?;
        if !self
            .pending_nodes
            .as_ref()
            .is_some_and(|fee| fee.uses_budget(ctx.memory_budget()))
        {
            return Err(invalid());
        }
        let bytes = requested_btree_bytes::<ActionId, &RecipeJobState>(count)
            .and_then(|bytes| bytes.checked_add(size_of::<PendingRecipeProjection<'_>>()))
            .ok_or_else(invalid)?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let mut jobs = BTreeMap::new();
        for id in self.pending.keys().copied() {
            let row = self.pending(id, ctx)?.ok_or_else(invalid)?;
            pay_id_lookup(count, ctx)?;
            // Canonical output counts inserted keys on each serialization pass.
            pay_id_lookup(base.pending_recipe_jobs.len(), ctx)?;
            pay_id_lookup(base.pending_recipe_jobs.len(), ctx)?;
            jobs.insert(id, row);
        }
        let visits = base
            .pending_recipe_jobs
            .len()
            .checked_add(count)
            .and_then(|items| items.checked_mul(12))
            .ok_or_else(invalid)?;
        ctx.charge_work(
            visits as u64,
            (visits as u64).saturating_mul(size_of::<ActionId>() as u64),
        )?;
        Ok(Some(PendingRecipeProjection { jobs, _fee: fee }))
    }

    pub(super) fn project_production<C: FnMut() -> bool>(
        &self,
        id: &str,
        production: RecipeProduction,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<TickRecipeProduction<'_>> {
        let job = self.pending(production.job_id, ctx)?.ok_or_else(invalid)?;
        ctx.charge_work(1, (id.len() + job.factory_id.len()) as u64)?;
        if job.job_id != production.job_id || job.factory_id != id {
            return Err(invalid());
        }
        Ok(TickRecipeProduction {
            job_id: production.job_id,
            recipe_id: &job.recipe_id,
            active_jobs: production.active_jobs,
            started_at: production.started_at,
        })
    }

    pub(super) fn project_fields<C: FnMut() -> bool>(
        &self,
        base: &WorldState,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<RecipeFieldProjection<'_>>> {
        if self.paths.values.is_empty() && self.quotes.values.is_empty() {
            return Ok(None);
        }
        ctx.qualify_owned_control_allocations()?;
        let paths = &base.completed_logistics_paths;
        let quotes = &base.industry_progress.latest_market_quotes;
        Ok(Some(RecipeFieldProjection {
            paths: self.paths.project(paths.keys(), paths.len(), ctx)?,
            quotes: self.quotes.project(quotes.keys(), quotes.len(), ctx)?,
        }))
    }

    pub(super) fn pending<C: FnMut() -> bool>(
        &self,
        id: ActionId,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&RecipeJobState>> {
        pay_id_lookup(self.pending.len(), ctx)?;
        let row = self.pending.get(&id);
        if row.is_some_and(|row| !row.uses_budget(ctx.memory_budget())) {
            return Err(invalid());
        }
        Ok(row.map(|row| &**row))
    }

    pub(super) fn pending_len(&self) -> usize {
        self.pending.len()
    }

    pub(super) fn pending_jobs(&self) -> impl Iterator<Item = &RecipeJobState> {
        self.pending.values().map(|row| &**row)
    }

    pub(super) fn pending_count<C: FnMut() -> bool>(
        &self,
        state: &WorldState,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<usize> {
        let mut count = 0_usize;
        for job in self
            .pending
            .values()
            .map(|row| &**row)
            .chain(state.pending_recipe_jobs.values())
        {
            ctx.charge_work(1, job.factory_id.len().saturating_add(id.len()) as u64)?;
            if self.terminated(job.job_id, ctx)? {
                continue;
            }
            count = count
                .checked_add(usize::from(job.factory_id == id))
                .ok_or_else(invalid)?;
        }
        Ok(count)
    }

    pub(super) fn production<C: FnMut() -> bool>(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<RecipeProduction>> {
        Ok(self.productions.get(id, ctx)?.copied())
    }

    pub(super) fn has_activities(&self) -> bool {
        !self.activities.values.is_empty()
    }

    pub(super) fn activity<C: FnMut() -> bool>(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&AgentActivityV1>> {
        self.activities.get(id, ctx)
    }

    pub(super) fn remaining<C: FnMut() -> bool>(
        &self,
        id: &str,
        previous: i64,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<i64> {
        Ok(self.paths.get(id, ctx)?.copied().unwrap_or(previous))
    }

    pub(super) fn quote<C: FnMut() -> bool>(
        &self,
        kind: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&MaterialMarketQuote>> {
        self.quotes.get(kind, ctx)
    }

    pub(super) fn prepare<C: FnMut() -> bool>(
        &self,
        plan: &RecipeStartPlan<'_, MemoryReservation>,
        binding: Option<&str>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedRecipeRows> {
        let event = plan.request;
        let count = self.pending.len().checked_add(1).ok_or_else(invalid)?;
        pay_id_lookup(count, ctx)?;
        let growth = MapGrowth::prepare::<ActionId, ReservedValue<RecipeJobState>, _>(
            count,
            self.pending_nodes.as_ref(),
            ctx,
        )?;
        let pending = ctx.construct_bound_recipe_start_job(plan, binding, maximum)?;
        let productions = self.productions.prepare(
            || std::iter::once((event.factory_id, ())),
            |(), ctx| {
                Ok(Admitted::new(
                    RecipeProduction {
                        job_id: event.job_id,
                        active_jobs: plan.active_jobs,
                        started_at: plan.started_at,
                    },
                    ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?,
                ))
            },
            maximum,
            ctx,
        )?;
        let activities = self.activities.prepare(
            || std::iter::once((event.requester, ())),
            |(), ctx| {
                let bytes = event
                    .factory_id
                    .len()
                    .checked_add("recipe".len())
                    .ok_or_else(invalid)?;
                if bytes > maximum {
                    return Err(invalid());
                }
                ctx.charge_work(1, bytes as u64)?;
                let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
                Ok(Admitted::new(
                    AgentActivityV1::executing(
                        "recipe",
                        event.job_id,
                        event.factory_id,
                        plan.started_at,
                    ),
                    fee,
                ))
            },
            maximum,
            ctx,
        )?;
        let paths = self.paths.prepare(
            || plan.path_updates(),
            |amount, ctx| {
                Ok(Admitted::new(
                    amount,
                    ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?,
                ))
            },
            maximum,
            ctx,
        )?;
        let quotes = self.quotes.prepare(
            || {
                event
                    .market_quotes
                    .iter()
                    .map(|quote| (quote.kind.as_str(), quote))
            },
            |quote, ctx| {
                ctx.charge_work(1, quote.kind.len() as u64)?;
                let fee = ctx
                    .memory_budget()
                    .reserve(quote.kind.len(), MemoryClass::Ordinary)?;
                Ok(Admitted::new(quote.clone(), fee))
            },
            maximum,
            ctx,
        )?;
        Ok(PreparedRecipeRows {
            pending,
            growth,
            productions,
            activities,
            paths,
            quotes,
        })
    }
}

pub(super) struct PreparedRecipeRows {
    pending: ReservedValue<RecipeJobState>,
    growth: MapGrowth,
    productions: PreparedStringRows<RecipeProduction>,
    activities: PreparedStringRows<AgentActivityV1>,
    paths: PreparedStringRows<i64>,
    quotes: PreparedStringRows<MaterialMarketQuote>,
}

impl PreparedRecipeRows {
    pub(super) fn apply(self, target: &mut RecipeRows) {
        self.growth.apply(&mut target.pending_nodes);
        target.pending.insert(self.pending.job_id, self.pending);
        self.productions.apply(&mut target.productions);
        self.activities.apply(&mut target.activities);
        self.paths.apply(&mut target.paths);
        self.quotes.apply(&mut target.quotes);
    }
}

pub(super) struct BlockedActivity(PreparedStringRows<AgentActivityV1>);

impl BlockedActivity {
    pub(super) fn apply(self, recipes: &mut RecipeRows) {
        self.0.apply(&mut recipes.activities);
    }
}

impl RecipeRows {
    pub(super) fn prepare_blocked_activity<C: FnMut() -> bool>(
        &self,
        event: &crate::DomainEvent,
        now: WorldTime,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<BlockedActivity> {
        let crate::DomainEvent::FactoryProductionBlocked {
            action_id,
            requester_agent_id,
            factory_id,
            blocker_kind,
            blocker_detail,
            ..
        } = event
        else {
            return Err(invalid());
        };
        let bytes = "recipe"
            .len()
            .checked_add(factory_id.len())
            .and_then(|n| n.checked_add(blocker_kind.len()))
            .and_then(|n| n.checked_add(blocker_detail.len()))
            .filter(|n| *n <= maximum)
            .ok_or_else(invalid)?;
        let writes = self.activities.prepare(
            || std::iter::once((requester_agent_id.as_str(), ())),
            |(), ctx| {
                ctx.charge_work(4, bytes as u64)?;
                let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
                Ok(Admitted::new(
                    AgentActivityV1::blocked(
                        "recipe",
                        *action_id,
                        factory_id.as_str(),
                        blocker_kind.as_str(),
                        blocker_detail.as_str(),
                        now,
                    ),
                    fee,
                ))
            },
            maximum,
            ctx,
        )?;
        Ok(BlockedActivity(writes))
    }
}

impl RecipeRows {
    pub(super) fn industrial_start<C: FnMut() -> bool>(
        &self,
        start: &oasis7_world_state::world_rules::IndustrialStart,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedRecipeRows> {
        let job = &start.job;
        let count = self.pending.len().checked_add(1).ok_or_else(invalid)?;
        pay_id_lookup(count, ctx)?;
        let growth = MapGrowth::prepare::<ActionId, ReservedValue<RecipeJobState>, _>(
            count,
            self.pending_nodes.as_ref(),
            ctx,
        )?;
        if start.job_bytes > maximum {
            return Err(invalid());
        }
        ctx.charge_work(1, start.job_bytes as u64)?;
        let pending = ctx
            .memory_budget()
            .reserve(start.job_bytes, MemoryClass::Ordinary)?
            .retain(job.clone());
        let productions = self.productions.prepare(
            || std::iter::once((job.factory_id.as_str(), ())),
            |(), ctx| {
                Ok(Admitted::new(
                    RecipeProduction {
                        job_id: job.job_id,
                        active_jobs: start.active_jobs,
                        started_at: start.at,
                    },
                    ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?,
                ))
            },
            maximum,
            ctx,
        )?;
        let activities = self.activities.prepare(
            || std::iter::once((job.requester_agent_id.as_str(), ())),
            |(), ctx| {
                let fee = ctx.memory_budget().reserve(
                    job.factory_id.len().checked_add(6).ok_or_else(invalid)?,
                    MemoryClass::Ordinary,
                )?;
                Ok(Admitted::new(
                    AgentActivityV1::executing("recipe", job.job_id, &job.factory_id, start.at),
                    fee,
                ))
            },
            maximum,
            ctx,
        )?;
        let paths = self.paths.prepare(
            || start.paths.iter().map(|(id, v)| (id.as_str(), *v)),
            |amount, ctx| {
                Ok(Admitted::new(
                    amount,
                    ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?,
                ))
            },
            maximum,
            ctx,
        )?;
        let quotes = self.quotes.prepare(
            std::iter::empty::<(&str, MaterialMarketQuote)>,
            |q, ctx| {
                Ok(Admitted::new(
                    q,
                    ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?,
                ))
            },
            maximum,
            ctx,
        )?;
        Ok(PreparedRecipeRows {
            pending,
            growth,
            productions,
            activities,
            paths,
            quotes,
        })
    }
}

pub(super) struct TerminalInput<'a> {
    pub id: ActionId,
    pub factory_id: &'a str,
    pub requester: &'a str,
    pub factory: Option<&'a crate::FactoryState>,
    pub activity: Option<&'a AgentActivityV1>,
    pub bytes: usize,
    pub terminal: bool,
}
pub(super) struct TerminalWrites {
    terminal: bool,
    id: ActionId,
    growth: MapGrowth,
    factories: PreparedStringRows<crate::FactoryState>,
    activities: PreparedStringRows<AgentActivityV1>,
    factory_id: ReservedValue<String>,
}

impl RecipeRows {
    pub(super) fn terminated<C: FnMut() -> bool>(
        &self,
        id: ActionId,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool> {
        pay_id_lookup(self.terminated.len(), ctx)?;
        Ok(self.terminated.contains_key(&id))
    }
    pub(super) fn terminal_factory<C: FnMut() -> bool>(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&crate::FactoryState>> {
        self.terminal_factories.get(id, ctx)
    }
    pub(super) fn terminate<C: FnMut() -> bool>(
        &self,
        stop: &oasis7_world_state::world_rules::IndustrialStop,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<TerminalWrites> {
        let f = &stop.failure;
        self.finish(
            TerminalInput {
                id: f.action_id,
                factory_id: &f.factory_id,
                requester: &f.requester_agent_id,
                factory: stop.factory.as_ref(),
                activity: Some(&stop.activity),
                bytes: stop.bytes,
                terminal: true,
            },
            maximum,
            ctx,
        )
    }
    pub(super) fn finish<C: FnMut() -> bool>(
        &self,
        stop: TerminalInput<'_>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<TerminalWrites> {
        let id = stop.id;
        let payment = |ctx: &mut ControlPageContext<'_, C>| -> Result<MemoryReservation> {
            if stop.bytes > maximum {
                return Err(invalid());
            }
            ctx.charge_work(1, stop.bytes as u64)?;
            Ok(ctx
                .memory_budget()
                .reserve(stop.bytes, MemoryClass::Ordinary)?)
        };
        let count = self.terminated.len().checked_add(1).ok_or_else(invalid)?;
        let growth =
            MapGrowth::prepare::<ActionId, (), _>(count, self.terminal_nodes.as_ref(), ctx)?;
        pay_id_lookup(count, ctx)?;
        pay_id_lookup(self.pending.len(), ctx)?;
        pay_lookup(self.productions.values.len(), stop.factory_id, ctx)?;
        let factory_id = ctx
            .memory_budget()
            .reserve(stop.factory_id.len(), MemoryClass::Ordinary)?
            .retain(stop.factory_id.to_owned());
        let factories = self.terminal_factories.prepare(
            || stop.factory.into_iter().map(|v| (stop.factory_id, v)),
            |v, ctx| {
                let fee = payment(ctx)?;
                Ok(Admitted::new(v.clone(), fee))
            },
            maximum,
            ctx,
        )?;
        let activities = self.activities.prepare(
            || stop.activity.into_iter().map(|a| (stop.requester, a)),
            |a, ctx| {
                let fee = payment(ctx)?;
                Ok(Admitted::new(a.clone(), fee))
            },
            maximum,
            ctx,
        )?;
        Ok(TerminalWrites {
            terminal: stop.terminal,
            id,
            growth,
            factories,
            activities,
            factory_id,
        })
    }
}
impl TerminalWrites {
    pub(super) fn apply(self, rows: &mut super::factories::FactoryRows<'_>) {
        let target = &mut rows.recipes;
        self.growth.apply(&mut target.terminal_nodes);
        if self.terminal {
            target.terminated.insert(self.id, ());
            target.pending.remove(&self.id);
        }
        target.productions.values.remove(self.factory_id.as_str());
        rows.service.clear_before_terminal(self.factory_id.as_str());
        self.factories.apply(&mut target.terminal_factories);
        self.activities.apply(&mut target.activities);
    }
}
