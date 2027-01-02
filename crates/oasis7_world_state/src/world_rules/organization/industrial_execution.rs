//! Rehearse coupled industrial operations with the native reducers. Material,
//! identity and production inputs are drawn from the paid prefix, never from
//! an unrelated retained actor, factory or material table.
use super::emergency::product;
use super::*;
use crate::AgentCell;
use crate::agent_state::AgentState;
use crate::util::measure_json_with_work_v1 as measure;
use oasis7_agent_api::world_action::{GeoPos, RecipeSubstitutionCommandV1 as Op, ResourceKind};

pub(super) struct Transition<'a> {
    pub read: OrganizationAvailabilityRead<'a>,
    pub latest: SupplyInputs<'a>,
    pub input: RuleCommitInput<'a>,
    pub event: &'a DomainEvent,
    pub command: usize,
}

// Order visitors return ControlPageError directly, unlike the enclosing
// rule reducer. Preserve cancellation and budget failures at that boundary.
pub(super) fn order_bytes(
    order: &crate::world_rules::AgentIndustrialOrderV1,
    meter: &mut Meter<'_>,
) -> std::result::Result<usize, ControlPageError> {
    measure(order, meter.work).map_err(|error| match error {
        crate::util::JsonHashWorkErrorV1::Work(e) => e,
        _ => ControlPageError::Invalid("industrial order serialization"),
    })
}

pub(super) fn size<T: Serialize>(v: &T, meter: &mut Meter<'_>) -> Result<usize> {
    let n = measure(v, meter.work)?;
    Ok(checked_sum(&[size_of::<T>(), product(n, 16)?])?)
}

impl Transition<'_> {
    fn industrial_rules(
        &self,
        meter: &mut Meter<'_>,
        fund: &mut Funding,
    ) -> Result<WorldRulesStateV1> {
        let work = self.read.rules.map(|r| &r.industrial_work);
        let sub = self.read.rules.map(|r| &r.substitution);
        let prior = self.latest.prior;
        meter.scan(prior.len())?;
        let mut bytes = size_of::<WorldRulesStateV1>();
        if let Some(w) = work {
            bytes = checked_sum(&[bytes, escrow::footprint(w, meter)?])?;
        }
        if let Some(s) = sub {
            bytes = checked_sum(&[bytes, size(s, meter)?])?;
        }
        for row in prior {
            if let Some(w) = row.work.as_deref() {
                bytes = checked_sum(&[bytes, escrow::footprint(w, meter)?])?;
            }
            if let Some(s) = row.execution.as_deref() {
                bytes = checked_sum(&[bytes, size(s, meter)?])?;
            }
            if let Some(a) = &row.substitute {
                bytes = checked_sum(&[bytes, size(a, meter)?])?;
            }
        }
        fund.add(meter, bytes)?;
        meter.charge(bytes, bytes)?;
        let mut rules = WorldRulesStateV1 {
            industrial_work: work.cloned().unwrap_or_default(),
            substitution: sub.cloned().unwrap_or_default(),
            ..Default::default()
        };
        for row in prior {
            if let Some(w) = row.work.as_deref() {
                let target = &mut rules.industrial_work;
                target.lots.extend(w.lots.clone());
                target
                    .imported_lot_authorities
                    .extend(w.imported_lot_authorities.clone());
                target.roots.extend(w.roots.clone());
                target.bindings.extend(w.bindings.clone());
                target.sink_keys.extend(w.sink_keys.clone());
                target.receipts.extend(w.receipts.clone());
                target.dispositions.extend(w.dispositions.clone());
            }
            if let Some(s) = row.execution.as_deref() {
                let target = &mut rules.substitution;
                target.decisions.extend(s.decisions.clone());
                target.settlements.extend(s.settlements.clone());
                target
                    .conversion_domains
                    .extend(s.conversion_domains.clone());
                target.terminal_used.extend(s.terminal_used.clone());
                target
                    .retained_residuals
                    .extend(s.retained_residuals.clone());
            }
            if let Some((id, a)) = &row.substitute {
                rules
                    .substitution
                    .authorities
                    .insert(id.clone(), a.as_ref().clone());
            }
        }
        Ok(rules)
    }

    pub(super) fn identity(
        &self,
        state: &mut WorldState,
        meter: &mut Meter<'_>,
        scratch: &mut Funding,
    ) -> Result<()> {
        let actor = self.input.actor;
        let files = self.read.industrial_files(actor, meter)?;
        let bytes = size(&(&files.claim, files.starter), meter)?;
        scratch.add(
            meter,
            checked_sum(&[bytes, product(actor.len(), 16)?, 32768])?,
        )?;
        meter.charge(bytes, bytes)?;
        if let Some(row) = files.claim {
            state.agent_claims.insert(actor.into(), row.clone());
        }
        if let Some(seq) = files.sequence {
            state
                .agent_claim_acquisition_sequences
                .insert(actor.into(), seq);
        }
        if let Some((id, row)) = files.starter {
            state.starter_oc_claims.insert(id.into(), row.clone());
            if id != actor && self.read.actor_present(id, meter)? {
                state.agents.insert(
                    id.into(),
                    AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), state.time),
                );
            }
        }
        let mut cell = AgentCell::new(AgentState::new(actor, GeoPos::new(0, 0, 0)), state.time);
        cell.state.resources.amounts.insert(
            ResourceKind::Electricity,
            self.latest
                .electricity
                .ok_or(ControlPageError::Invalid("industrial actor stock"))?,
        );
        state.agents.insert(actor.into(), cell);
        let mut orders = BTreeMap::new();
        self.read
            .for_each_order(self.read.rules, meter, |id, o, m| {
                m.charge(1, actor.len().saturating_add(o.target_agent_id.len()))?;
                if o.target_agent_id == actor {
                    let n = order_bytes(o, m)?;
                    let bytes = checked_sum(&[
                        tree::<String, crate::world_rules::AgentIndustrialOrderV1>(1)?,
                        product(n, 8)?,
                        id.len(),
                    ])?;
                    scratch.add(m, bytes)?;
                    m.charge(bytes, bytes)?;
                    orders.insert(id.to_owned(), o.clone());
                }
                Ok(false)
            })?;
        state
            .world_rules
            .get_or_insert_with(Default::default)
            .agent_orders = orders;
        Ok(())
    }
}

impl Transition<'_> {
    fn balance(
        &self,
        state: &mut WorldState,
        ledger: &MaterialLedgerId,
        kind: &str,
        meter: &mut Meter<'_>,
        scratch: &mut Funding,
    ) -> Result<()> {
        let owner = match ledger {
            MaterialLedgerId::Factory(id)
            | MaterialLedgerId::Agent(id)
            | MaterialLedgerId::Site(id) => id.as_str(),
            MaterialLedgerId::World => "",
        };
        let amount = self
            .read
            .raw_material_balance(ledger, owner, kind, None, meter)?;
        scratch.add(
            meter,
            checked_sum(&[
                owner.len(),
                kind.len(),
                tree::<String, i64>(1)?,
                tree::<MaterialLedgerId, BTreeMap<String, i64>>(1)?,
            ])?,
        )?;
        state
            .material_ledgers
            .entry(ledger.clone())
            .or_default()
            .insert(kind.into(), amount);
        Ok(())
    }

    fn inputs(
        &self,
        state: &mut WorldState,
        rules: &WorldRulesStateV1,
        meter: &mut Meter<'_>,
        scratch: &mut Funding,
    ) -> Result<()> {
        let base = super::world(self.read);
        let actor = self.input.actor;
        self.identity(state, meter, scratch)?;
        let ledger = MaterialLedgerId::agent(actor);
        for a in rules.substitution.authorities.values() {
            meter.charge(1, actor.len())?;
            if a.owner_id == actor {
                for kind in a.costs.keys() {
                    self.balance(state, &ledger, kind, meter, scratch)?;
                }
            }
        }
        self.jobs(state, rules, meter, scratch)?;
        let Some(row) = &self.latest.factory else {
            return Ok(());
        };
        let bytes = size(row, meter)?;
        scratch.add(meter, bytes)?;
        meter.charge(bytes, bytes)?;
        // Decode only this row so paused, resumed and recipe projections use
        // the identical field selection as the command's signed digest.
        let factory: crate::FactoryState = serde_json::from_slice(
            &serde_json::to_vec(row)
                .map_err(|_| ControlPageError::Invalid("industrial factory serialization"))?,
        )
        .map_err(|_| ControlPageError::Invalid("industrial factory projection"))?;
        state.industry_progress.stage = self.latest.stage;
        for (id, remaining) in self.latest.paths {
            meter.lookup(base.completed_logistics_paths.len(), id.len())?;
            if let Some(path) = base.completed_logistics_paths.get(*id) {
                let bytes = size(path, meter)?;
                scratch.add(meter, bytes)?;
                let mut path = path.clone();
                path.remaining_recipe_amount = *remaining;
                state.completed_logistics_paths.insert((*id).into(), path);
            }
        }
        for id in [&factory.input_ledger, &factory.output_ledger] {
            let site = match id {
                MaterialLedgerId::Factory(id) => {
                    meter.lookup(base.factories.len(), id.len())?;
                    if id == row.id {
                        Some(&factory.site_id)
                    } else if let Some(f) = self
                        .latest
                        .other_factories
                        .iter()
                        .find(|f| f.id == id.as_str())
                    {
                        let bytes = size(f, meter)?;
                        scratch.add(meter, bytes)?;
                        let mut snapshot = f.factory.clone();
                        snapshot.durability_ppm = f.durability_ppm;
                        state.factories.insert(id.clone(), snapshot);
                        Some(&f.factory.site_id)
                    } else {
                        None
                    }
                }
                MaterialLedgerId::Site(id) => Some(id),
                _ => None,
            };
            if let Some(id) = site {
                meter.lookup(base.factory_site_authorities.len(), id.len())?;
                meter.charge(
                    self.latest.prior.len(),
                    product(self.latest.prior.len(), id.len())?,
                )?;
                if let Some(a) = self
                    .latest
                    .prior
                    .iter()
                    .rev()
                    .filter_map(|r| r.starter.as_ref())
                    .find(|r| &r.site.0 == id)
                    .map(|r| &r.site.1)
                    .or_else(|| base.factory_site_authorities.get(id))
                {
                    let bytes = size(a, meter)?;
                    scratch.add(meter, bytes)?;
                    state.factory_site_authorities.insert(id.clone(), a.clone());
                }
            }
        }
        state.factories.insert(row.id.into(), factory);
        for root in rules
            .industrial_work
            .roots
            .values()
            .filter(|r| r.factory_id == row.id)
        {
            let id = &root.pinned_recipe_id;
            meter.lookup(base.recipe_profiles.len(), id.len())?;
            let changes = &self.latest.industry.recipes;
            meter.lookup(changes.len(), id.len())?;
            if let Some(p) = changes
                .get(id)
                .map(|r| &*r.0)
                .or_else(|| base.recipe_profiles.get(id))
            {
                let bytes = size(p, meter)?;
                scratch.add(meter, bytes)?;
                state.recipe_profiles.insert(id.clone(), p.clone());
            }
            let _plan = meter.reserve(64 << 10)?;
            meter.charge(4096, 64 << 10)?;
            if let Some(plan) = crate::builtin_or_progression_recipe_plan(id, root.accepted_batches)
            {
                for stack in plan.produce.iter().chain(&plan.byproducts) {
                    meter.lookup(base.product_profiles.len(), stack.kind.len())?;
                    let changes = &self.latest.industry.products;
                    meter.lookup(changes.len(), stack.kind.len())?;
                    if let Some(p) = changes
                        .get(&stack.kind)
                        .map(|r| &*r.0)
                        .or_else(|| base.product_profiles.get(&stack.kind))
                    {
                        let bytes = size(p, meter)?;
                        scratch.add(meter, bytes)?;
                        state.product_profiles.insert(stack.kind.clone(), p.clone());
                    }
                    self.balance(state, &root.output_ledger, &stack.kind, meter, scratch)?;
                }
                if let Ok(inputs) =
                    crate::world_rules::industrial_work_admission::industrial_effective_consume(
                        state, &plan,
                    )
                {
                    for input in inputs {
                        self.balance(
                            state,
                            &row.factory.input_ledger,
                            &input.kind,
                            meter,
                            scratch,
                        )?;
                    }
                }
            }
        }
        Ok(())
    }
    pub(super) fn jobs(
        &self,
        state: &mut WorldState,
        rules: &WorldRulesStateV1,
        meter: &mut Meter<'_>,
        scratch: &mut Funding,
    ) -> Result<()> {
        let base = super::world(self.read);
        state.next_industry_settlement_order = base.next_industry_settlement_order;
        if let WorldRuleCommandV1::IndustrialWork { command } = self.input.command
            && let oasis7_agent_api::world_action::IndustrialWorkCommandV1::TerminateRoot {
                root_ref,
            } = command.as_ref()
            && let Some(id) = rules
                .industrial_work
                .roots
                .get(&root_ref.id)
                .and_then(|r| r.started_job_id)
        {
            meter.lookup(base.factory_production_failure_dispositions.len(), 8)?;
            meter.lookup(base.industry_settlement_orders.len(), 8)?;
            if let Some(d) = base.factory_production_failure_dispositions.get(&id) {
                let n = size(d, meter)?;
                scratch.add(meter, n)?;
                state
                    .factory_production_failure_dispositions
                    .insert(id, d.clone());
            }
            if let Some(order) = base.industry_settlement_orders.get(&id) {
                state.industry_settlement_orders.insert(id, *order);
            }
        }
        for (id, job) in &base.pending_recipe_jobs {
            let bytes = size(job, meter)?;
            scratch.add(meter, bytes)?;
            state.pending_recipe_jobs.insert(*id, job.clone());
        }
        for job in self.latest.pending {
            let bytes = size(*job, meter)?;
            scratch.add(meter, bytes)?;
            state.pending_recipe_jobs.insert(job.job_id, (*job).clone());
        }
        meter.scan(base.settled_recipe_job_ids.len())?;
        scratch.add(meter, tree::<u64, ()>(base.settled_recipe_job_ids.len())?)?;
        state
            .settled_recipe_job_ids
            .clone_from(&base.settled_recipe_job_ids);
        for stop in self.latest.prior.iter().filter_map(|r| r.stop.as_ref()) {
            let id = stop.failure.action_id;
            meter.lookup(state.pending_recipe_jobs.len(), 8)?;
            state.pending_recipe_jobs.remove(&id);
            scratch.add(meter, tree::<u64, ()>(1)?)?;
            state.settled_recipe_job_ids.insert(id);
            state.next_industry_settlement_order = stop.next;
        }
        Ok(())
    }

    pub(super) fn apply(
        self,
        change: &mut SupplyRecovery,
        meter: &mut Meter<'_>,
        fund: &mut Funding,
    ) -> Result<()> {
        let conversion = match self.input.command {
            WorldRuleCommandV1::RecipeSubstitution { command } => match command.as_ref() {
                Op::Convert { decision_ref } => Some(decision_ref),
                _ => None,
            },
            _ => None,
        };
        if let Some(decision_ref) = conversion {
            let base = self.read.rules.map(|r| &r.substitution);
            let id = &decision_ref.id;
            let world = self
                .input
                .world_binding
                .ok_or_else(|| invalid("substitution_world_binding_missing"))?;
            crate::world_rules::recipe_substitution::qualified(decision_ref, world)?;
            meter.lookup(base.map_or(0, |s| s.decisions.len()), id.len())?;
            meter.lookup(base.map_or(0, |s| s.settlements.len()), id.len())?;
            let mut decision = base.and_then(|s| s.decisions.get(id));
            let mut done = base.and_then(|s| s.settlements.get(id));
            meter.scan(self.latest.prior.len())?;
            for sub in self
                .latest
                .prior
                .iter()
                .filter_map(|row| row.execution.as_deref())
            {
                meter.lookup(sub.decisions.len(), id.len())?;
                meter.lookup(sub.settlements.len(), id.len())?;
                decision = sub.decisions.get(id).or(decision);
                done = sub.settlements.get(id).or(done);
            }
            meter.charge(4, self.command)?;
            decision
                .filter(|d| d.decision_ref == *decision_ref && d.owner_id == self.input.actor)
                .ok_or_else(|| invalid("substitution_decision_missing"))?;
            if let Some(settled) = done {
                fund.add(meter, settled.receipt_ref.id.len())?;
                change.receipt.1.result_id = settled.receipt_ref.id.clone();
                return Ok(());
            }
        }
        let now = change.receipt.1.committed_at;
        let mut scratch = Funding::new(meter, usize::MAX)?;
        scratch.add(
            meter,
            checked_sum(&[size_of::<WorldState>(), self.command, 65536])?,
        )?;
        let mut state = WorldState {
            time: now,
            ..Default::default()
        };
        let rules = self.industrial_rules(meter, &mut scratch)?;
        self.inputs(&mut state, &rules, meter, &mut scratch)?;
        let actor = self.input.actor;
        let bytes = scratch.fee.as_ref().ok_or_else(allocation_limit)?.bytes();
        let _execution = meter.reserve(product(bytes, 8)?)?;
        meter.charge(product(bytes, 8)?, product(bytes, 32)?)?;
        let mut next = draft(self.event, rules.clone());
        next.agents
            .insert(actor.into(), state.agents[actor].clone());
        let result = match self.input.command {
            WorldRuleCommandV1::IndustrialWork { command } => {
                let result = next.industrial_work_command(
                    &state,
                    actor,
                    &change.receipt.0,
                    command,
                    now,
                    self.input.world_binding,
                )?;
                let missing = || ControlPageError::Invalid("industrial recipe effect");
                next.industry
                    .take()
                    .ok_or_else(missing)?
                    .install(&mut state);
                if let oasis7_agent_api::world_action::IndustrialWorkCommandV1::TerminateRoot {
                    root_ref,
                } = command.as_ref()
                {
                    let id = next
                        .rules
                        .industrial_work
                        .roots
                        .get(&root_ref.id)
                        .and_then(|r| r.started_job_id)
                        .ok_or_else(missing)?;
                    if !state.pending_recipe_jobs.contains_key(&id) {
                        let failure = state
                            .factory_production_failure_dispositions
                            .remove(&id)
                            .ok_or_else(missing)?;
                        let activity = state
                            .agents
                            .get_mut(actor)
                            .and_then(|a| a.activity.take())
                            .ok_or_else(missing)?;
                        let factory = state.factories.remove(&failure.factory_id);
                        let order = *state
                            .industry_settlement_orders
                            .get(&id)
                            .ok_or_else(missing)?;
                        let bytes = checked_sum(&[
                            size_of::<IndustrialStop>(),
                            size(&failure, meter)?,
                            size(&factory, meter)?,
                            size(&activity, meter)?,
                        ])?;
                        fund.add(meter, bytes)?;
                        change.stop = Some(Box::new(IndustrialStop {
                            failure,
                            order,
                            next: state.next_industry_settlement_order,
                            factory,
                            activity,
                            bytes,
                        }));
                    } else {
                        change.activity = None;
                    }
                } else {
                    let job = state
                        .pending_recipe_jobs
                        .remove(&self.input.action_id)
                        .ok_or_else(missing)?;
                    let job_bytes = size(&job, meter)?;
                    let active_jobs = state
                        .factories
                        .get(&job.factory_id)
                        .ok_or_else(missing)?
                        .production
                        .active_jobs;
                    let mut consumed = BTreeMap::new();
                    for input in &job.consume {
                        let value = state
                            .material_ledgers
                            .get(&job.consume_ledger)
                            .and_then(|l| l.get(&input.kind))
                            .copied()
                            .unwrap_or_default();
                        consumed.insert(input.kind.clone(), value);
                    }
                    let paths: BTreeMap<_, _> = state
                        .completed_logistics_paths
                        .into_iter()
                        .map(|(k, p)| (k, p.remaining_recipe_amount))
                        .collect();
                    let bytes = checked_sum(&[
                        job_bytes,
                        size_of::<IndustrialStart>(),
                        size(&consumed, meter)?,
                        size(&paths, meter)?,
                        emergency::table(&paths)?,
                        emergency::table(&consumed)?,
                    ])?;
                    fund.add(meter, bytes)?;
                    change.electricity = Some(
                        state.agents[actor]
                            .state
                            .resources
                            .get(ResourceKind::Electricity),
                    );
                    change.start = Some(Box::new(IndustrialStart {
                        job,
                        job_bytes,
                        active_jobs,
                        at: now,
                        consumed,
                        paths,
                    }));
                }
                result
            }
            WorldRuleCommandV1::RecipeSubstitution { command } => next.recipe_substitution(
                &state,
                actor,
                &change.receipt.0,
                command,
                now,
                self.input.world_binding,
            )?,
            _ => return Err(ControlPageError::Invalid("industrial command").into()),
        };
        let mut w = next.rules.industrial_work;
        let mut s = next.rules.substitution;
        let old = rules.industrial_work;
        w.roots = changed(w.roots, &old.roots);
        w.lots = changed(w.lots, &old.lots);
        w.imported_lot_authorities =
            changed(w.imported_lot_authorities, &old.imported_lot_authorities);
        w.receipts = changed(w.receipts, &old.receipts);
        w.dispositions = changed(w.dispositions, &old.dispositions);
        w.sink_keys.retain(|k| !old.sink_keys.contains(k));
        // A drained BTreeSet can retain an allocated root. Release it before
        // the scratch reservation ends and sparse backing is priced by length.
        if w.sink_keys.is_empty() {
            w.sink_keys = Default::default();
        }
        w.bindings = w.bindings.split_off(old.bindings.len());
        let old = rules.substitution;
        s.authorities = Default::default();
        s.decisions = changed(s.decisions, &old.decisions);
        s.settlements = changed(s.settlements, &old.settlements);
        s.terminal_used = changed(s.terminal_used, &old.terminal_used);
        s.retained_residuals = changed(s.retained_residuals, &old.retained_residuals);
        s.conversion_domains
            .retain(|k| !old.conversion_domains.contains(k));
        if s.conversion_domains.is_empty() {
            s.conversion_domains = Default::default();
        }
        let retained = checked_sum(&[
            escrow::footprint(&w, meter)?,
            size(&s, meter)?,
            emergency::table(&s.decisions)?,
            emergency::table(&s.settlements)?,
            emergency::table(&s.terminal_used)?,
            emergency::table(&s.retained_residuals)?,
            tree::<String, ()>(s.conversion_domains.len())?,
            result.capacity(),
        ])?;
        fund.add(meter, retained)?;
        change.execution = Some(Box::new(s));
        change.work = Some(Box::new(w));
        change.receipt.1.result_id = result;
        if let Some(decision_ref) = conversion {
            let power = next.agents[actor]
                .state
                .resources
                .get(ResourceKind::Electricity);
            change.electricity = Some(power);
            if let Some((ledger, mut amounts)) = next.ledgers.pop_first() {
                let d = &old.decisions[&decision_ref.id];
                amounts.retain(|kind, _| d.candidate.authority.costs.contains_key(kind));
                if !amounts.is_empty() {
                    let retained = checked_sum(&[
                        actor.len(),
                        size(&amounts, meter)?,
                        emergency::table(&amounts)?,
                    ])?;
                    fund.add(meter, retained)?;
                    change.conversion = Some((ledger, amounts));
                }
            }
        }
        Ok(())
    }
}

// Moving only changed rows into a fresh map also drops any empty root leaf
// from the reducer's temporary tables before their reservation expires.
fn changed<T: PartialEq>(
    rows: BTreeMap<String, T>,
    base: &BTreeMap<String, T>,
) -> BTreeMap<String, T> {
    rows.into_iter()
        .filter(|(id, v)| base.get(id) != Some(v))
        .collect()
}
