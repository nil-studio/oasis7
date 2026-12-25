//! Settlement order is chronological, independent of the job-key order used
//! by the canonical state commitment.
use super::{
    ControlPageContext, PagedActionError, TickFrame,
    agents::pay_lookup,
    recipe_rows::{TerminalInput, invalid, pay_id_lookup},
};
use crate::{
    ActionId, AgentActivityV1, DomainEvent, RecipeJobState, World, WorldEventBody, WorldState,
};
use oasis7_agent_api::world_action::{MaterialLedgerId, OrdinaryStarterClaimV1};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{
    MemoryClass, MemoryReservation, ReservedValue, requested_btree_bytes,
};
use oasis7_world_state::{
    state::{
        FactoryProductionFailureDispositionV1, RecipeCompletionReceiptV1,
        StarterIndustrialMilestoneV1, industry_transition::PreparedRecipeLifecycle,
    },
    util::{JsonHashWorkErrorV1, measure_json_with_work_v1},
    world_rules::TickSupplyChanges,
};

type Result<T> = std::result::Result<T, PagedActionError>;

#[derive(serde::Serialize)]
struct Settlement {
    id: ActionId,
    order: u64,
    next: u64,
    failure: Option<FactoryProductionFailureDispositionV1>,
    receipt: Option<RecipeCompletionReceiptV1>,
    milestone: Option<StarterIndustrialMilestoneV1>,
    starter: Option<(String, OrdinaryStarterClaimV1)>,
}
#[derive(Default)]
pub(super) struct Settlements {
    ordered: Vec<ReservedValue<Settlement>>,
    backing: Option<MemoryReservation>,
}

impl Settlements {
    pub(super) fn project<'a, C: FnMut() -> bool>(
        &'a self,
        changes: &mut TickSupplyChanges<'a>,
        fee: &mut MemoryReservation,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        let n = self.ordered.len();
        if n == 0 {
            return Ok(());
        }
        if !self
            .backing
            .as_ref()
            .is_some_and(|f| f.uses_budget(ctx.memory_budget()))
        {
            return Err(invalid());
        }
        let bytes = requested_btree_bytes::<u64, u64>(n)
            .and_then(|v| v.checked_mul(3))
            .and_then(|v| v.checked_add(requested_btree_bytes::<&str, &OrdinaryStarterClaimV1>(n)?))
            .filter(|v| *v <= maximum.saturating_sub(fee.bytes()))
            .ok_or_else(invalid)?;
        fee.merge(&mut ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?)
            .map_err(|_| invalid())?;
        ctx.charge_work(n as u64, bytes as u64)?;
        for row in &self.ordered {
            if !row.uses_budget(ctx.memory_budget()) {
                return Err(invalid());
            }
            let id = row.id;
            for _ in 0..3 {
                pay_id_lookup(changes.orders.len() + 1, ctx)?;
            }
            if changes.orders.insert(id, row.order).is_some() {
                return Err(invalid());
            }
            changes.next_order = Some(row.next);
            if let Some(failure) = &row.failure {
                changes.failures.insert(id, failure);
            }
            if let Some(receipt) = &row.receipt {
                changes.completed.insert(id, receipt);
            }
            if let Some(value) = &row.milestone {
                changes.milestone = Some(value);
            }
            if let Some((key, claim)) = &row.starter {
                pay_lookup(changes.claims.len(), key, ctx)?;
                changes.claims.insert(key, claim);
            }
        }
        Ok(())
    }

    fn ensure_space<C: FnMut() -> bool>(
        &mut self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        if self.ordered.len() < self.ordered.capacity() {
            return Ok(());
        }
        let count = self
            .ordered
            .len()
            .checked_add(1)
            .and_then(usize::checked_next_power_of_two)
            .ok_or_else(invalid)?;
        let bytes = count
            .checked_mul(size_of::<ReservedValue<Settlement>>())
            .ok_or_else(invalid)?;
        ctx.charge_work(count as u64, bytes as u64)?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let mut next = Vec::new();
        next.try_reserve_exact(count).map_err(|_| invalid())?;
        if next.capacity() != count {
            return Err(invalid());
        }
        next.append(&mut self.ordered);
        self.ordered = next;
        self.backing = Some(fee);
        Ok(())
    }
}

struct Scratch {
    state: WorldState,
    fee: MemoryReservation,
    maximum: usize,
}

impl Scratch {
    fn reserve<C: FnMut() -> bool>(
        &mut self,
        n: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        if n > self.maximum.saturating_sub(self.fee.bytes()) {
            return Err(invalid());
        }
        ctx.charge_work(n as u64, n as u64)?;
        self.fee
            .merge(&mut ctx.memory_budget().reserve(n, MemoryClass::Ordinary)?)
            .map_err(|_| invalid())
    }

    fn pay<T: serde::Serialize, C: FnMut() -> bool>(
        &mut self,
        row: &T,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        self.reserve(Self::row_bytes(row, ctx)?, ctx)
    }

    fn row_bytes<T: serde::Serialize, C: FnMut() -> bool>(
        row: &T,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<usize> {
        let n =
            measure_json_with_work_v1(row, &mut |n, b| ctx.charge_work(n, b)).map_err(
                |e| match e {
                    JsonHashWorkErrorV1::Work(e) => PagedActionError::from(e),
                    _ => invalid(),
                },
            )?;
        let bytes = n
            .checked_mul(48)
            .and_then(|n| n.checked_add(4096 + 4 * size_of::<T>()))
            .ok_or_else(invalid)?;
        Ok(bytes)
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Only the addressed job, output cells and factory enter the native
    /// recipe kernel. Root-bound jobs additionally need competing reservations.
    fn settlement_source(
        &self,
        id: ActionId,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Scratch> {
        let base = &self.base.state;
        let rows = &self.factories.recipes;
        let initial = 4 * size_of::<WorldState>() + 32768;
        if initial > maximum || rows.terminated(id, ctx)? {
            return Err(invalid());
        }
        ctx.charge_work(12, initial as u64)?;
        let fee = ctx
            .memory_budget()
            .reserve(initial, MemoryClass::Ordinary)?;
        let mut input = Scratch {
            state: WorldState {
                time: self.clock.time(),
                ..Default::default()
            },
            fee,
            maximum,
        };
        for count in [
            base.pending_recipe_jobs.len(),
            base.settled_recipe_job_ids.len(),
            base.recipe_completion_receipts.len(),
            base.factory_production_failure_dispositions.len(),
            base.industry_settlement_orders.len(),
        ] {
            pay_id_lookup(count, ctx)?;
        }
        let job = rows
            .pending(id, ctx)?
            .or_else(|| base.pending_recipe_jobs.get(&id))
            .ok_or_else(invalid)?;
        if job.job_id != id
            || job.ready_at > input.state.time
            || base.settled_recipe_job_ids.contains(&id)
        {
            return Err(invalid());
        }
        input.pay(job, ctx)?;
        input.state.pending_recipe_jobs.insert(id, job.clone());
        if let Some(r) = base.recipe_completion_receipts.get(&id) {
            input.pay(r, ctx)?;
            input.state.recipe_completion_receipts.insert(id, r.clone());
        }
        if let Some(r) = base.factory_production_failure_dispositions.get(&id) {
            input.pay(r, ctx)?;
            input
                .state
                .factory_production_failure_dispositions
                .insert(id, r.clone());
        }
        if let Some(order) = base.industry_settlement_orders.get(&id) {
            input.state.industry_settlement_orders.insert(id, *order);
        }
        let edits = self.organization.project_debits(rows, maximum, ctx)?;
        let changes = &edits.recovery;
        input.state.next_industry_settlement_order = changes
            .next_order
            .unwrap_or(base.next_industry_settlement_order);
        if let Some(v) = changes
            .milestone
            .or(base.industry_progress.starter_industrial_milestone.as_ref())
        {
            input.pay(v, ctx)?;
            input.state.industry_progress.starter_industrial_milestone = Some(v.clone());
        }
        self.settlement_factory(&mut input, &job.factory_id, ctx)?;
        for stack in job.produce.iter().chain(&job.byproducts) {
            ctx.charge_work(2, stack.kind.len() as u64)?;
            let amount = self
                .materials
                .raw_balance(&job.output_ledger, &stack.kind, ctx)?;
            if amount != 0 {
                input
                    .state
                    .material_ledgers
                    .entry(job.output_ledger.clone())
                    .or_default()
                    .insert(stack.kind.clone(), amount);
            }
            // The capacity check reads the raw ledger. Settlement separately
            // resolves legacy World balances against the full parent ledger,
            // even if this projection includes none of its unrelated keys.
            if job.output_ledger == MaterialLedgerId::World {
                let normalized =
                    self.materials
                        .build_balance(&job.output_ledger, &stack.kind, ctx)?;
                if normalized != 0 {
                    input.state.materials.insert(stack.kind.clone(), normalized);
                }
            }
        }
        self.completion_rules(&mut input, job, changes, ctx)?;
        Ok(input)
    }

    fn settlement_factory(
        &self,
        input: &mut Scratch,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        if let Some(fields) = self.factories.industrial_factory(id, ctx)? {
            input.pay(&fields, ctx)?;
            let value = serde_json::to_vec(&fields).map_err(|_| invalid())?;
            let factory = serde_json::from_slice(&value).map_err(|_| invalid())?;
            input.state.factories.insert(id.to_owned(), factory);
        }
        Ok(())
    }

    fn completion_rules(
        &self,
        input: &mut Scratch,
        job: &RecipeJobState,
        changes: &TickSupplyChanges<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        let base = &self.base.state;
        if base.world_rules.is_none() && changes.roots.is_empty() && changes.claims.is_empty() {
            return Ok(());
        }
        let empty = Default::default();
        let rules = base.world_rules.as_ref().unwrap_or(&empty);
        let mut current = oasis7_world_state::world_rules::WorldRulesStateV1::default();
        for (key, root) in rules
            .industrial_work
            .roots
            .iter()
            .map(|(k, v)| (k.as_str(), v))
            .chain(changes.roots.iter().map(|(&k, &v)| (k, v)))
        {
            pay_lookup(changes.roots.len(), key, ctx)?;
            if changes
                .roots
                .get(key)
                .is_some_and(|v| !std::ptr::eq(*v, root))
            {
                continue;
            }
            ctx.charge_work(
                2,
                (key.len() + job.industrial_root_ref.as_ref().map_or(0, |r| r.id.len())) as u64,
            )?;
            if root.started_job_id == Some(job.job_id)
                || job
                    .industrial_root_ref
                    .as_ref()
                    .is_some_and(|r| r.id == key)
            {
                input.pay(&(key, root), ctx)?;
                current
                    .industrial_work
                    .roots
                    .insert(key.into(), root.clone());
            }
        }
        for (key, claim) in rules
            .ordinary_starter
            .claims
            .iter()
            .map(|(k, v)| (k.as_str(), v))
            .chain(changes.claims.iter().map(|(&k, &v)| (k, v)))
        {
            ctx.charge_work(
                2,
                (job.requester_agent_id.len() + job.factory_id.len() + key.len()) as u64,
            )?;
            pay_lookup(changes.claims.len(), key, ctx)?;
            let claim = changes.claims.get(key).copied().unwrap_or(claim);
            if claim.reclaimed_at.is_some()
                || claim.agent_id != job.requester_agent_id
                || claim.factory_id != job.factory_id
            {
                continue;
            }
            input.pay(&(key, claim), ctx)?;
            current
                .ordinary_starter
                .claims
                .insert(key.into(), claim.clone());
            pay_lookup(rules.ordinary_starter.offers.len(), &claim.offer_id, ctx)?;
            if let Some(offer) = rules.ordinary_starter.offers.get(&claim.offer_id) {
                input.pay(offer, ctx)?;
                current
                    .ordinary_starter
                    .offers
                    .insert(claim.offer_id.clone(), offer.clone());
            }
        }
        if let Some(root) = &job.industrial_root_ref {
            pay_lookup(rules.industrial_work.dispositions.len(), &root.id, ctx)?;
            pay_lookup(changes.dispositions.len(), &root.id, ctx)?;
            if let Some(row) = changes
                .dispositions
                .get(root.id.as_str())
                .copied()
                .or_else(|| rules.industrial_work.dispositions.get(&root.id))
            {
                input.pay(row, ctx)?;
                current
                    .industrial_work
                    .dispositions
                    .insert(root.id.clone(), row.clone());
            }
            self.completion_identity(input, job, changes, &mut current, ctx)?;
        }
        input.state.world_rules = Some(current);
        Ok(())
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    fn completion_identity(
        &self,
        input: &mut Scratch,
        job: &RecipeJobState,
        changes: &TickSupplyChanges<'_>,
        current: &mut oasis7_world_state::world_rules::WorldRulesStateV1,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        use crate::agent_cell::AgentCell;
        use oasis7_agent_api::world_action::GeoPos;
        use oasis7_world_state::agent_state::AgentState;
        let base = &self.base.state;
        let actor = &job.requester_agent_id;
        let empty = Default::default();
        let rules = base.world_rules.as_ref().unwrap_or(&empty);
        for (key, row) in rules
            .agent_orders
            .iter()
            .map(|(k, v)| (k.as_str(), v))
            .chain(changes.manufacturing.iter().map(|(&k, &v)| (k, v)))
        {
            pay_lookup(changes.manufacturing.len(), key, ctx)?;
            ctx.charge_work(2, actor.len() as u64)?;
            let row = changes.manufacturing.get(key).copied().unwrap_or(row);
            if row.target_agent_id == *actor {
                input.pay(&(key, row), ctx)?;
                current.agent_orders.insert(key.into(), row.clone());
            }
        }
        let claim = self.claims.latest(actor, ctx)?;
        let sequence = self.claims.sequence(actor, ctx)?;
        if let Some(row) = claim {
            input.pay(row, ctx)?;
            input.state.agent_claims.insert(actor.clone(), row.clone());
            if sequence != 0 {
                input
                    .state
                    .agent_claim_acquisition_sequences
                    .insert(actor.clone(), sequence);
            }
        }
        let root = claim
            .and_then(|v| v.control_source.as_ref())
            .map(|v| &v.root_agent_id);
        for id in std::iter::once(actor).chain(root) {
            if self.agents.build_actor_exists(id, ctx)? {
                input.pay(id, ctx)?;
                input.state.agents.insert(
                    id.clone(),
                    AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), input.state.time),
                );
            }
            pay_lookup(base.starter_oc_claims.len(), id, ctx)?;
            if let Some(row) = self
                .starter_claims
                .accepted_raw(id, ctx)?
                .map(|(_, r)| r)
                .or_else(|| base.starter_oc_claims.get(id))
            {
                input.pay(row, ctx)?;
                input
                    .state
                    .starter_oc_claims
                    .insert(id.clone(), row.clone());
            }
        }
        let site = match &job.output_ledger {
            MaterialLedgerId::Site(id) => Some(id),
            MaterialLedgerId::Factory(id) => {
                if *id != job.factory_id {
                    self.settlement_factory(input, id, ctx)?;
                }
                input.state.factories.get(id).map(|f| &f.site_id)
            }
            _ => None,
        };
        if let Some(site) = site {
            pay_lookup(changes.sites.len(), site, ctx)?;
            pay_lookup(base.factory_site_authorities.len(), site, ctx)?;
            if let Some(a) = changes
                .sites
                .get(site.as_str())
                .copied()
                .or_else(|| base.factory_site_authorities.get(site))
            {
                let site = site.clone();
                input.pay(a, ctx)?;
                input.state.factory_site_authorities.insert(site, a.clone());
            }
        }
        let rows = &self.factories.recipes;
        let retained = base.pending_recipe_jobs.values().map(|row| (true, row));
        let pending = rows.pending_jobs().map(|row| (false, row));
        for (prior, other) in retained.chain(pending) {
            ctx.charge_work(2, 128)?;
            if other.job_id == job.job_id
                || rows.terminated(other.job_id, ctx)?
                || (prior && rows.pending(other.job_id, ctx)?.is_some())
            {
                continue;
            }
            let bytes = match &other.output_ledger {
                MaterialLedgerId::World => 0,
                MaterialLedgerId::Agent(id)
                | MaterialLedgerId::Site(id)
                | MaterialLedgerId::Factory(id) => id.len(),
            };
            ctx.charge_work(1, bytes as u64)?;
            if other.output_ledger == job.output_ledger {
                input.pay(other, ctx)?;
                input
                    .state
                    .pending_recipe_jobs
                    .insert(other.job_id, other.clone());
            }
        }
        Ok(())
    }
}

use crate::world::capability_authorization_command_stage::{
    RawCommandWorker, event_route::EventRouteFailure,
};
use oasis7_world_state::control_page_cbor::OwnedTickEvent;

pub(in crate::world) struct RecipeTerminalEvent(OwnedTickEvent);
impl RecipeTerminalEvent {
    pub(in crate::world) fn into_owned(self) -> OwnedTickEvent {
        self.0
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    // dark: #8600
    pub(super) fn run_due_economy(
        &mut self,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
        mut checkpoint: impl FnMut(&Self) -> Result<()>,
    ) -> std::result::Result<usize, EventRouteFailure> {
        let first = self
            .commands
            .stage
            .as_ref()
            .map_or(0, |s| s.private_event_count());
        let builds = self.contribute_due_factory_builds(maximum)?;
        let due = self.due_recipes(maximum)?;
        let (mut emitted, _fee) = self.contribute(|ctx| {
            let bytes = due
                .len()
                .checked_mul(size_of::<usize>())
                .filter(|n| *n <= maximum)
                .ok_or_else(invalid)?;
            ctx.charge_work(due.len() as u64, bytes as u64)?;
            let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
            let mut emitted = Vec::<usize>::new();
            emitted
                .try_reserve_exact(due.len())
                .map_err(|_| invalid())?;
            if emitted.capacity() != due.len() {
                return Err(invalid());
            }
            Ok((emitted, fee))
        })?;
        if !due.is_empty() {
            self.ensure_tick_journal_stage()?;
        }
        for next in due.iter() {
            let id = next.job_id;
            let mut source = self.contribute(|ctx| self.settlement_source(id, maximum, ctx))?;
            let job = &source.state.pending_recipe_jobs[&id];
            if self
                .base
                .state
                .has_factory_output_container_spec(&job.factory_id)
            {
                return Err(PagedActionError::Unsupported(
                    "configured output container completion requires hot settlement",
                )
                .into());
            }
            let mut block = None;
            if let Err(error) =
                oasis7_world_state::world_rules::validate_industrial_completion(&source.state, job)
            {
                let detail = format!("{error:?}");
                if source
                    .state
                    .factories
                    .get(&job.factory_id)
                    .is_some_and(|f| {
                        f.production.current_blocker_kind.as_deref() == Some("industrial_terminal")
                            && f.production.current_blocker_detail.as_deref() == Some(&detail)
                    })
                {
                    continue;
                }
                block = Some(("industrial_terminal", detail));
            } else {
                for index in 0..job.produce.len() + job.byproducts.len() {
                    if let Some(detail) =
                        self.validate_due_output(next, index, worker, maximum, &mut checkpoint)?
                    {
                        self.contribute(|ctx| {
                            ctx.charge_work(1, detail.len() as u64)?;
                            source.reserve(detail.len(), ctx)
                        })?;
                        block = Some(("product_validation", detail.to_string()));
                        break;
                    }
                }
            }
            let job = &source.state.pending_recipe_jobs[&id];
            let body = if let Some((kind, detail)) = block {
                DomainEvent::FactoryProductionBlocked {
                    action_id: id,
                    requester_agent_id: job.requester_agent_id.clone(),
                    factory_id: job.factory_id.clone(),
                    recipe_id: job.recipe_id.clone(),
                    blocker_kind: kind.into(),
                    blocker_detail: detail,
                }
            } else {
                // The module Tick checks the power grant only after industrial
                // and output validation, on the Ready branch of completion.
                if let Some(expected) = &job.emergency_power_world_binding {
                    self.contribute(|ctx| {
                        let current = super::economic_contracts::world_binding(self.base, ctx)?;
                        ctx.charge_work(1, expected.len() as u64)?;
                        if current.as_deref() != Some(expected) {
                            const REASON: &str = "essential_recipe_world_binding_mismatch";
                            return Err(crate::world::paged_actions::effects::paid_world_error(
                                ctx,
                                REASON.len(),
                                || crate::world_rules::invalid(REASON),
                            )?);
                        }
                        Ok(())
                    })?;
                }
                let WorldEventBody::Domain(event) = World::recipe_completion_body(job.clone())
                else {
                    unreachable!()
                };
                event
            };
            emitted.push(self.install_recipe_result(source, id, body, maximum)?);
        }
        self.route_system_events(
            (first..first + builds).chain(emitted.iter().copied()),
            worker,
            maximum,
        )?;
        Ok(builds + emitted.len())
    }

    fn install_recipe_result(
        &mut self,
        mut input: Scratch,
        id: ActionId,
        body: DomainEvent,
        maximum: usize,
    ) -> Result<usize> {
        let now = self.clock.time();
        let (event, writes, actor, materials, history, refresh) = self.contribute(|ctx| {
            input.pay(&body, ctx)?;
            let job = input.state.pending_recipe_jobs[&id].clone();
            let factory_id = &job.factory_id;
            let requester = &job.requester_agent_id;
            let before = input
                .state
                .industry_progress
                .starter_industrial_milestone
                .is_some();
            let transition = match PreparedRecipeLifecycle::prepare(&input.state, &body, now) {
                Ok(row) => row,
                Err(e) => {
                    return Err(crate::world::paged_actions::effects::paid_world_error(
                        ctx,
                        input.fee.bytes(),
                        || e,
                    )?);
                }
            };
            transition.install(&mut input.state);
            let state = &mut input.state;
            let terminal = state.settled_recipe_job_ids.contains(&id);
            let success = matches!(body, DomainEvent::RecipeCompleted { .. });
            let factory = state.factories.get(factory_id);
            let actor = if self.agents.build_actor_exists(requester, ctx)? {
                Some(self.agents.prepare_build_actor(requester, None, now, ctx)?)
            } else {
                None
            };
            let activity = if actor.is_none() {
                None
            } else {
                match &body {
                    DomainEvent::FactoryProductionBlocked {
                        blocker_kind,
                        blocker_detail,
                        ..
                    } => Some(AgentActivityV1::blocked(
                        "recipe",
                        id,
                        factory_id.clone(),
                        blocker_kind.clone(),
                        blocker_detail.clone(),
                        now,
                    )),
                    _ if factory.is_some_and(|f| f.production.active_jobs == 0) => {
                        Some(AgentActivityV1::idle(now))
                    }
                    _ => None,
                }
            };
            let bytes = Scratch::row_bytes(&(factory, &activity), ctx)?;
            let writes = self.factories.recipes.finish(
                TerminalInput {
                    id,
                    factory_id,
                    requester,
                    factory,
                    activity: activity.as_ref(),
                    bytes,
                    terminal,
                },
                maximum,
                ctx,
            )?;
            let materials = if success {
                let outputs = state.material_ledgers.get(&job.output_ledger);
                self.materials.prepare_ledger_writes(
                    &job.output_ledger,
                    || {
                        outputs
                            .into_iter()
                            .flat_map(|m| m.iter().map(|(k, v)| (k.as_str(), *v)))
                    },
                    true,
                    maximum,
                    ctx,
                )?
            } else {
                self.materials.prepare_ledger_writes(
                    &MaterialLedgerId::World,
                    std::iter::empty,
                    false,
                    maximum,
                    ctx,
                )?
            };
            let history = if terminal {
                let row = Settlement {
                    id,
                    order: *state
                        .industry_settlement_orders
                        .get(&id)
                        .ok_or_else(invalid)?,
                    next: state.next_industry_settlement_order,
                    failure: state.factory_production_failure_dispositions.remove(&id),
                    receipt: state.recipe_completion_receipts.remove(&id),
                    milestone: if before {
                        None
                    } else {
                        state.industry_progress.starter_industrial_milestone.take()
                    },
                    starter: state
                        .world_rules
                        .as_mut()
                        .and_then(|rules| rules.ordinary_starter.claims.pop_first()),
                };
                let bytes = Scratch::row_bytes(&row, ctx)?;
                if bytes > maximum {
                    return Err(invalid());
                }
                Some(
                    ctx.memory_budget()
                        .reserve(bytes, MemoryClass::Ordinary)?
                        .retain(row),
                )
            } else {
                None
            };
            let meta = self
                .commands
                .stage
                .as_ref()
                .ok_or_else(invalid)?
                .module_event_metadata();
            let domain = ctx.clone_tick_domain_event_graph(&body, maximum)?;
            let event = ctx.wrap_tick_domain_event(meta, domain, maximum)?;
            Ok((
                event,
                writes,
                actor,
                materials,
                history,
                success || !terminal,
            ))
        })?;
        let control = self.control;
        if history.is_some() {
            control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| self.factories.recipes.settlements.ensure_space(ctx))
            })?;
        }
        let stage = self.commands.stage.as_mut().expect("due recipe journal");
        let index = stage.private_event_count();
        let agents = &mut self.agents;
        stage.append_system_tail(
            control,
            super::SystemTailEvent::Recipe(RecipeTerminalEvent(event)),
            |body| {
                control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| agents.route_mailbox_data(body, maximum, ctx))
                })
            },
        )?;
        writes.apply(&mut self.factories);
        if let Some(actor) = actor {
            actor.apply(agents);
        }
        materials.apply(&mut self.materials);
        if let Some(row) = history {
            self.factories.recipes.settlements.ordered.push(row);
        }
        if refresh {
            let progress = self.contribute(|ctx| {
                let policy = self.latest_gameplay_policy(ctx)?;
                self.factories.prepare_industry_progress(
                    None,
                    policy.electricity_tax_bps > 0 || policy.data_tax_bps > 0,
                    now,
                    ctx,
                )
            })?;
            self.factories.apply_industry_stage(progress);
        }
        Ok(index)
    }
}
