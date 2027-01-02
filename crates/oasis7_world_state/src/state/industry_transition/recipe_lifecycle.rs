use super::super::apply_domain_event_industry_helpers::validate_recipe_output_capacity;
use super::*;
use crate::AgentActivityV1;

impl PreparedRecipeLifecycle {
    pub fn prepare(
        state: &WorldState,
        event: &DomainEvent,
        now: WorldTime,
    ) -> Result<Self, WorldError> {
        match event {
            DomainEvent::RecipeStarted { .. } => Self::prepare_started(state, event, now),
            DomainEvent::RecipeCompleted { .. } => Self::prepare_completed(state, event, now),
            DomainEvent::FactoryProductionBlocked { .. } => {
                Self::prepare_blocked(state, event, now)
            }
            DomainEvent::FactoryProductionResumed {
                requester_agent_id,
                factory_id,
                ..
            } => {
                let factory = state.factories.get(factory_id).cloned().map(|mut value| {
                    value.production.status = if value.production.active_jobs > 0 {
                        FactoryProductionStatus::Running
                    } else {
                        FactoryProductionStatus::Idle
                    };
                    value.production.last_resumed_at = Some(now);
                    value.production.current_blocker_kind = None;
                    value.production.current_blocker_detail = None;
                    (factory_id.clone(), value)
                });
                Ok(Self::simple(
                    state,
                    event,
                    requester_agent_id,
                    now,
                    factory,
                    None,
                ))
            }
            DomainEvent::FactoryProductionPaused {
                requester_agent_id,
                factory_id,
                ..
            } => {
                let p4_mode =
                    crate::pitstop_and_regional_recognition::world_phase4_playability_rule_mode(
                        state,
                    );
                let factory = state.factories.get(factory_id).cloned().map(|mut value| {
                    let (paused, _) =
                        crate::pitstop_and_regional_recognition::pause_factory_production_with_pitstop_mode(
                            &value.production,
                            value.durability_ppm,
                            p4_mode,
                        );
                    value.production = paused;
                    (factory_id.clone(), value)
                });
                let mut progress = state.industry_progress.clone();
                refresh_progress(state, factory.as_ref(), &mut progress, now);
                Ok(Self::simple(
                    state,
                    event,
                    requester_agent_id,
                    now,
                    factory,
                    Some(progress),
                ))
            }
            _ => Err(invalid(
                "recipe lifecycle preparation requires supported event",
            )),
        }
    }

    fn simple(
        state: &WorldState,
        event: &DomainEvent,
        requester: &str,
        now: WorldTime,
        factory: Option<(String, FactoryState)>,
        progress: Option<IndustryProgressState>,
    ) -> Self {
        let (materials, world) = normalized_materials(state);
        let agent = state.agents.get(requester).cloned().map(|mut cell| {
            cell.last_active = now;
            (requester.to_string(), cell)
        });
        Self {
            world_rules: None,
            event: event.clone(),
            pending: None,
            settled_id: None,
            factory,
            ledgers: BTreeMap::from([(MaterialLedgerId::world(), world)]),
            materials,
            paths: BTreeMap::new(),
            agent,
            progress,
            failure_disposition: None,
            settlement_order: None,
            next_settlement_order: None,
            completion_receipt: None,
        }
    }

    fn prepare_started(
        state: &WorldState,
        event: &DomainEvent,
        now: WorldTime,
    ) -> Result<Self, WorldError> {
        use super::super::logistics_path_authority::HotRecipeSource;
        use super::recipe_start::{
            RecipeStart, plan_recipe_inputs, plan_recipe_start, start_activity, start_production,
        };

        let input = RecipeStart::from_event(event).expect("recipe start dispatch");
        let mut source = HotRecipeSource(state);
        let (facts, electricity, prepared_rules) =
            if let Some(obligation) = input.emergency_power_obligation {
                let facts = plan_recipe_inputs(input, now, &mut source)
                    .map_err(|error| invalid(error.to_string()))?;
                let rules = prepare_emergency_recipe_start(state, input, obligation, now)?;
                (facts, None, Some(rules))
            } else {
                let plan = plan_recipe_start(input, now, &mut source)
                    .map_err(|error| invalid(error.to_string()))?;
                let electricity = plan.electricity;
                (plan.into_inputs(), Some(electricity), None)
            };
        let payer = facts.payer;
        let mut factory = state.factories[input.factory_id].clone();
        let mut agent = state.agents[payer].clone();
        let (mut materials, world) = normalized_materials(state);
        let world_id = MaterialLedgerId::World;
        let mut ledgers = BTreeMap::from([(world_id.clone(), world)]);
        let balances = if *input.consume_ledger == world_id {
            ledgers.get_mut(&world_id).expect("normalized World ledger")
        } else {
            ledgers
                .entry(input.consume_ledger.clone())
                .or_insert_with(|| {
                    state
                        .material_ledgers
                        .get(input.consume_ledger)
                        .cloned()
                        .unwrap_or_default()
                })
        };
        for (&kind, &amount) in &facts.materials {
            if amount == 0 {
                balances.remove(kind);
            } else {
                balances.insert(kind.to_owned(), amount);
            }
        }
        if *input.consume_ledger == world_id {
            materials = balances.clone();
        }
        if let Some(electricity) = electricity {
            agent
                .state
                .resources
                .set(ResourceKind::Electricity, electricity)
                .expect("recipe power already checked");
        }
        let paths = facts
            .paths
            .remaining_amounts()
            .map(|(path_id, remaining)| {
                let mut path = state.completed_logistics_paths[path_id].clone();
                path.remaining_recipe_amount = remaining;
                (path_id.to_owned(), path)
            })
            .collect();
        start_production(&mut factory.production, input, facts.active_jobs, now);
        start_activity(&mut agent, input, now);
        let mut progress = state.industry_progress.clone();
        for quote in input.market_quotes {
            progress
                .latest_market_quotes
                .insert(quote.kind.clone(), quote.clone());
        }
        let emergency_power_world_binding = prepared_rules
            .as_ref()
            .map(|rules| {
                rules
                    .emergency_supply
                    .world_id
                    .clone()
                    .filter(|binding| !binding.is_empty())
                    .ok_or_else(|| invalid("essential_recipe_world_binding_missing"))
            })
            .transpose()?;
        Ok(Self {
            world_rules: prepared_rules,
            event: event.clone(),
            pending: Some((
                input.job_id,
                Some(input.pending(payer, emergency_power_world_binding)),
            )),
            settled_id: None,
            factory: Some((input.factory_id.into(), factory)),
            ledgers,
            materials,
            paths,
            agent: Some((input.requester.into(), agent)),
            progress: Some(progress),
            failure_disposition: None,
            settlement_order: None,
            next_settlement_order: None,
            completion_receipt: None,
        })
    }

    fn prepare_completed(
        state: &WorldState,
        event: &DomainEvent,
        now: WorldTime,
    ) -> Result<Self, WorldError> {
        let DomainEvent::RecipeCompleted {
            committed_recipe_origin,
            job_id,
            requester_agent_id,
            factory_id,
            recipe_id,
            accepted_batches,
            produce,
            byproducts,
            output_ledger,
            bottleneck_tags,
            logistics_route_ids,
            logistics_path_ids,
            ..
        } = event
        else {
            unreachable!()
        };
        let (mut materials, world) = normalized_materials(state);
        let mut completion_receipt = RecipeCompletionReceiptV1 {
            committed_recipe_origin: committed_recipe_origin.clone(),
            job_id: *job_id,
            requester_agent_id: requester_agent_id.clone(),
            factory_id: factory_id.clone(),
            recipe_id: recipe_id.clone(),
            accepted_batches: *accepted_batches,
            produce: produce.clone(),
            byproducts: byproducts.clone(),
            output_ledger: output_ledger.clone(),
            bottleneck_tags: bottleneck_tags.clone(),
            logistics_route_ids: logistics_route_ids.clone(),
            logistics_path_ids: logistics_path_ids.clone(),
        };
        if let Some(existing) = state.recipe_completion_receipts.get(job_id)
            && existing != &completion_receipt
        {
            return Err(invalid(format!(
                "recipe completion conflicts with persisted receipt: job_id={job_id}"
            )));
        }
        if state.settled_recipe_job_ids.contains(job_id) {
            return Ok(Self::idempotent(
                state,
                event,
                requester_agent_id,
                materials,
                world,
            ));
        }
        let pending = state
            .pending_recipe_jobs
            .get(job_id)
            .cloned()
            .ok_or_else(|| {
                invalid(format!(
                    "recipe completion has no pending job: job_id={job_id}"
                ))
            })?;
        crate::world_rules::validate_industrial_completion(state, &pending)?;
        if now < pending.ready_at {
            return Err(invalid(format!(
                "recipe completion is early: job_id={job_id} ready_at={} now={now}",
                pending.ready_at
            )));
        }
        if pending.committed_recipe_origin != *committed_recipe_origin
            || pending.requester_agent_id != *requester_agent_id
            || pending.factory_id != *factory_id
            || pending.recipe_id != *recipe_id
            || pending.accepted_batches != *accepted_batches
            || pending.produce != *produce
            || pending.byproducts != *byproducts
            || pending.output_ledger != *output_ledger
            || pending.bottleneck_tags != *bottleneck_tags
            || pending.logistics_route_ids != *logistics_route_ids
            || pending.logistics_path_ids != *logistics_path_ids
        {
            return Err(invalid(format!(
                "recipe completion does not match pending commitment: job_id={job_id}"
            )));
        }
        completion_receipt.committed_recipe_origin = pending.committed_recipe_origin.clone();
        validate_recipe_output_capacity(
            &state.material_ledgers,
            output_ledger,
            produce,
            byproducts,
        )
        .map_err(|r| invalid(format!("recipe output preflight failed: {r}")))?;
        let world_id = MaterialLedgerId::world();
        let mut ledgers = BTreeMap::from([(world_id.clone(), world)]);
        if output_ledger != &world_id {
            ledgers.insert(
                output_ledger.clone(),
                state
                    .material_ledgers
                    .get(output_ledger)
                    .cloned()
                    .unwrap_or_default(),
            );
        }
        for stack in produce.iter().chain(byproducts) {
            add_material_balance_for_ledger(&mut ledgers, output_ledger, &stack.kind, stack.amount)
                .map_err(|r| invalid(format!("recipe produce failed: {r}")))?;
        }
        if output_ledger == &world_id {
            materials = ledgers[&world_id].clone();
        }
        let snapshot = FactoryProductionSnapshot::from_recipe_job(&pending);
        let mut factory = state.factories.get(factory_id).cloned();
        if let Some(value) = factory.as_mut() {
            value.production.active_jobs = value.production.active_jobs.saturating_sub(1);
            if value.production.current_job_id == Some(*job_id) {
                value.production.current_job_id = None;
            }
            value.production.current_recipe_id = None;
            value.production.last_completed_at = Some(now);
            value.production.completed_jobs = value.production.completed_jobs.saturating_add(1);
            let same =
                value.production.last_completed_canonical_snapshot.as_ref() == Some(&snapshot);
            value.production.same_recipe_repeat_count = if same {
                value.production.same_recipe_repeat_count.saturating_add(1)
            } else {
                1
            };
            value.production.last_completed_recipe_id = Some(recipe_id.clone());
            value.production.last_completed_canonical_snapshot = Some(snapshot);
            if value.production.active_jobs == 0 {
                value.production.status = FactoryProductionStatus::Idle;
            }
        }
        let mut progress = state.industry_progress.clone();
        progress.completed_recipe_jobs = progress.completed_recipe_jobs.saturating_add(1);
        if progress.starter_industrial_milestone.is_none()
            && *accepted_batches > 0
            && factory_id == STARTER_SMELTER_FACTORY_ID
            && recipe_id == STARTER_SMELTER_RECIPE_ID
            && state
                .factories
                .get(factory_id)
                .is_some_and(|factory| factory.output_ledger == *output_ledger)
            && produce
                .iter()
                .any(|stack| stack.kind == "iron_ingot" && stack.amount > 0)
        {
            progress.starter_industrial_milestone = Some(StarterIndustrialMilestoneV1 {
                settlement_summary: pending.committed_recipe_origin.as_ref().map(|_| {
                    StarterIndustrialSettlementSummaryV1 {
                        requester_agent_id: pending.requester_agent_id.clone(),
                        accepted_batches: pending.accepted_batches,
                        consume: pending.consume.clone(),
                        power_required: pending.power_required,
                        produce: pending.produce.clone(),
                    }
                }),
                committed_recipe_origin: pending.committed_recipe_origin.clone(),
                profile_id: STARTER_INDUSTRIAL_PROFILE_ID.to_string(),
                profile_revision: STARTER_INDUSTRIAL_PROFILE_REVISION,
                factory_id: factory_id.clone(),
                recipe_id: recipe_id.clone(),
                output_ledger: output_ledger.clone(),
                settlement_job_id: *job_id,
                settled_at: now,
            });
        }
        let prepared_rules = crate::world_rules::ordinary_starter_completion(state, &pending, now);
        let factory_update = factory.map(|value| (factory_id.clone(), value));
        refresh_progress(state, factory_update.as_ref(), &mut progress, now);
        let no_active = factory_update
            .as_ref()
            .is_some_and(|(_, value)| value.production.active_jobs == 0);
        let agent = state
            .agents
            .get(requester_agent_id)
            .cloned()
            .map(|mut cell| {
                if no_active {
                    cell.activity = Some(AgentActivityV1::idle(now));
                }
                cell.last_active = now;
                (requester_agent_id.clone(), cell)
            });
        Ok(Self {
            world_rules: prepared_rules,
            event: event.clone(),
            pending: Some((*job_id, None)),
            settled_id: Some(*job_id),
            factory: factory_update,
            ledgers,
            materials,
            paths: BTreeMap::new(),
            agent,
            progress: Some(progress),
            failure_disposition: None,
            settlement_order: Some((
                *job_id,
                state
                    .industry_settlement_orders
                    .get(job_id)
                    .copied()
                    .unwrap_or(state.next_industry_settlement_order),
            )),
            next_settlement_order: (!state.industry_settlement_orders.contains_key(job_id))
                .then(|| state.next_industry_settlement_order.saturating_add(1)),
            completion_receipt: Some((*job_id, completion_receipt)),
        })
    }

    fn prepare_blocked(
        state: &WorldState,
        event: &DomainEvent,
        now: WorldTime,
    ) -> Result<Self, WorldError> {
        let DomainEvent::FactoryProductionBlocked {
            action_id,
            requester_agent_id,
            factory_id,
            recipe_id,
            blocker_kind,
            blocker_detail,
            ..
        } = event
        else {
            unreachable!()
        };
        let terminal = matches!(
            blocker_kind.as_str(),
            "product_validation" | "industrial_termination"
        );
        let pending = state.pending_recipe_jobs.get(action_id).cloned();
        if terminal
            && let Some(existing) = state.factory_production_failure_dispositions.get(action_id)
        {
            if existing.requester_agent_id == *requester_agent_id
                && existing.factory_id == *factory_id
                && existing.recipe_id == *recipe_id
                && existing.blocker_kind == *blocker_kind
                && existing.blocker_detail == *blocker_detail
            {
                let (materials, world) = normalized_materials(state);
                return Ok(Self::idempotent(
                    state,
                    event,
                    requester_agent_id,
                    materials,
                    world,
                ));
            }
            return Err(invalid(format!(
                "product-validation blocker conflicts with persisted disposition: job_id={action_id}"
            )));
        }
        if terminal && pending.is_none() {
            let (materials, world) = normalized_materials(state);
            return Ok(Self::idempotent(
                state,
                event,
                requester_agent_id,
                materials,
                world,
            ));
        }
        if let Some(pending) = pending.as_ref()
            && terminal
            && (pending.requester_agent_id != *requester_agent_id
                || pending.factory_id != *factory_id
                || pending.recipe_id != *recipe_id)
        {
            return Err(invalid(format!(
                "product-validation blocker does not match pending commitment: job_id={action_id}"
            )));
        }
        let mut factory = state.factories.get(factory_id).cloned();
        if let Some(value) = factory.as_mut() {
            if terminal && pending.is_some() {
                value.production.active_jobs = value.production.active_jobs.saturating_sub(1);
            }
            value.production.status = FactoryProductionStatus::Blocked;
            value.production.last_blocked_at = Some(now);
            value.production.current_blocker_kind = Some(blocker_kind.clone());
            value.production.current_blocker_detail = Some(blocker_detail.clone());
            value.production.current_job_id = None;
            value.production.current_recipe_id = None;
            value.production.last_completed_recipe_id = None;
            value.production.same_recipe_repeat_count = 0;
            value.production.last_completed_canonical_snapshot = None;
        }
        let factory = factory.map(|value| (factory_id.clone(), value));
        let mut progress = state.industry_progress.clone();
        if !terminal {
            refresh_progress(state, factory.as_ref(), &mut progress, now);
        }
        let mut agent = state.agents.get(requester_agent_id).cloned();
        if let Some(cell) = agent.as_mut() {
            cell.activity = Some(AgentActivityV1::blocked(
                "recipe",
                *action_id,
                factory_id.clone(),
                blocker_kind.clone(),
                blocker_detail.clone(),
                now,
            ));
            cell.last_active = now;
        }
        let (materials, world) = normalized_materials(state);
        let failure_disposition = terminal.then(|| {
            let pending = pending.as_ref().expect("terminal pending validated");
            (
                *action_id,
                FactoryProductionFailureDispositionV1 {
                    action_id: *action_id,
                    requester_agent_id: pending.requester_agent_id.clone(),
                    factory_id: pending.factory_id.clone(),
                    recipe_id: pending.recipe_id.clone(),
                    blocker_kind: blocker_kind.clone(),
                    blocker_detail: blocker_detail.clone(),
                    disposition_kind: "consumed_lost".into(),
                    consumed_inputs: pending.consume.clone(),
                    lost_inputs: pending.consume.clone(),
                    consumed_power: pending.power_required,
                    lost_power: pending.power_required,
                    next_action: if blocker_kind == "industrial_termination" {
                        "inspect_industrial_termination"
                    } else {
                        "inspect_product_validation_and_reschedule"
                    }
                    .into(),
                    next_recheck: None,
                },
            )
        });
        let settlement_order = terminal.then(|| {
            (
                *action_id,
                state
                    .industry_settlement_orders
                    .get(action_id)
                    .copied()
                    .unwrap_or(state.next_industry_settlement_order),
            )
        });
        let next_settlement_order = (terminal
            && !state.industry_settlement_orders.contains_key(action_id))
        .then(|| state.next_industry_settlement_order.saturating_add(1));
        Ok(Self {
            world_rules: None,
            event: event.clone(),
            pending: terminal.then_some((*action_id, None)),
            settled_id: terminal.then_some(*action_id),
            factory,
            ledgers: BTreeMap::from([(MaterialLedgerId::world(), world)]),
            materials,
            paths: BTreeMap::new(),
            agent: agent.map(|cell| (requester_agent_id.clone(), cell)),
            progress: (!terminal).then_some(progress),
            failure_disposition,
            settlement_order,
            next_settlement_order,
            completion_receipt: None,
        })
    }

    fn idempotent(
        state: &WorldState,
        event: &DomainEvent,
        requester: &str,
        materials: BTreeMap<String, i64>,
        world: BTreeMap<String, i64>,
    ) -> Self {
        Self {
            world_rules: None,
            event: event.clone(),
            pending: None,
            settled_id: None,
            factory: None,
            ledgers: BTreeMap::from([(MaterialLedgerId::world(), world)]),
            materials,
            paths: BTreeMap::new(),
            agent: state
                .agents
                .get(requester)
                .cloned()
                .map(|cell| (requester.to_string(), cell)),
            progress: None,
            failure_disposition: None,
            settlement_order: None,
            next_settlement_order: None,
            completion_receipt: None,
        }
    }

    pub fn matches(&self, event: &DomainEvent) -> bool {
        &self.event == event
    }

    pub fn install(self, state: &mut WorldState) {
        if let Some(rules) = self.world_rules {
            state.world_rules = Some(rules);
        }
        state.material_ledgers.extend(self.ledgers);
        state.materials = self.materials;
        if let Some((id, pending)) = self.pending {
            match pending {
                Some(value) => {
                    state.pending_recipe_jobs.insert(id, value);
                }
                None => {
                    state.pending_recipe_jobs.remove(&id);
                }
            }
        }
        if let Some(id) = self.settled_id {
            state.settled_recipe_job_ids.insert(id);
        }
        if let Some((id, factory)) = self.factory {
            state.factories.insert(id, factory);
        }
        state.completed_logistics_paths.extend(self.paths);
        if let Some((id, agent)) = self.agent {
            state.agents.insert(id, agent);
        }
        if let Some(progress) = self.progress {
            state.industry_progress = progress;
        }
        if let Some((id, disposition)) = self.failure_disposition {
            state
                .factory_production_failure_dispositions
                .insert(id, disposition);
        }
        if let Some((id, order)) = self.settlement_order {
            state.industry_settlement_orders.insert(id, order);
        }
        if let Some(next) = self.next_settlement_order {
            state.next_industry_settlement_order = next;
        }
        if let Some((id, receipt)) = self.completion_receipt {
            state.recipe_completion_receipts.insert(id, receipt);
        }
    }

    pub fn serialize_agents<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        serialize_agents(&self.event, self.agent.as_ref(), state, out)
    }

    pub fn serialize_materials<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field("materials", &self.materials)?;
        out.serialize_field(
            "material_ledgers",
            &SparseOverlay {
                base: &state.material_ledgers,
                updates: &self.ledgers,
            },
        )
    }

    pub fn serialize_failure_dispositions<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        if let Some((id, value)) = &self.failure_disposition {
            out.serialize_field(
                "factory_production_failure_dispositions",
                &SparseOverlay {
                    base: &state.factory_production_failure_dispositions,
                    updates: &BTreeMap::from([(*id, value.clone())]),
                },
            )
        } else {
            out.serialize_field(
                "factory_production_failure_dispositions",
                &state.factory_production_failure_dispositions,
            )
        }
    }

    pub fn serialize_settlement_history<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field(
            "next_industry_settlement_order",
            &self
                .next_settlement_order
                .unwrap_or(state.next_industry_settlement_order),
        )?;
        if let Some((id, order)) = self.settlement_order {
            out.serialize_field(
                "industry_settlement_orders",
                &SparseOverlay {
                    base: &state.industry_settlement_orders,
                    updates: &BTreeMap::from([(id, order)]),
                },
            )
        } else {
            out.serialize_field(
                "industry_settlement_orders",
                &state.industry_settlement_orders,
            )
        }
    }

    pub fn serialize_terminal_receipts<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        if let Some((id, receipt)) = &self.completion_receipt {
            out.serialize_field(
                "recipe_completion_receipts",
                &SparseOverlay {
                    base: &state.recipe_completion_receipts,
                    updates: &BTreeMap::from([(*id, receipt.clone())]),
                },
            )?;
        } else if !state.recipe_completion_receipts.is_empty() {
            out.serialize_field(
                "recipe_completion_receipts",
                &state.recipe_completion_receipts,
            )?;
        }
        if !state.factory_recycle_receipts.is_empty() {
            out.serialize_field("factory_recycle_receipts", &state.factory_recycle_receipts)?;
        }
        Ok(())
    }

    pub fn serialize_logistics<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field("logistics_routes", &state.logistics_routes)?;
        out.serialize_field(
            "completed_logistics_route_ids",
            &state.completed_logistics_route_ids,
        )?;
        out.serialize_field(
            "completed_logistics_paths",
            &SparseOverlay {
                base: &state.completed_logistics_paths,
                updates: &self.paths,
            },
        )?;
        out.serialize_field(
            "settled_logistics_transit_ids",
            &state.settled_logistics_transit_ids,
        )?;
        out.serialize_field(
            "logistics_settlement_receipts",
            &state.logistics_settlement_receipts,
        )?;
        out.serialize_field(
            "direct_material_transfer_receipts",
            &state.direct_material_transfer_receipts,
        )
    }

    pub fn serialize_factory_fields<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let factories = self.factory.clone().into_iter().collect();
        out.serialize_field(
            "factories",
            &SparseOverlay {
                base: &state.factories,
                updates: &factories,
            },
        )?;
        out.serialize_field("retired_factory_ids", &state.retired_factory_ids)?;
        out.serialize_field(
            "settled_factory_build_ids",
            &state.settled_factory_build_ids,
        )?;
        out.serialize_field("pending_factory_builds", &state.pending_factory_builds)?;
        let pending = self.pending.clone().into_iter().collect();
        out.serialize_field(
            "pending_recipe_jobs",
            &SparseOptionalOverlay {
                base: &state.pending_recipe_jobs,
                changes: &pending,
            },
        )?;
        out.serialize_field(
            "settled_recipe_job_ids",
            &SetInsertOneOverlay {
                base: &state.settled_recipe_job_ids,
                insert: self.settled_id.as_ref(),
            },
        )
    }

    pub fn serialize_pending_and_progress<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field(
            "pending_material_transits",
            &state.pending_material_transits,
        )?;
        out.serialize_field(
            "industry_progress",
            self.progress.as_ref().unwrap_or(&state.industry_progress),
        )
    }
}

fn refresh_progress(
    state: &WorldState,
    factory_update: Option<&(String, FactoryState)>,
    progress: &mut IndustryProgressState,
    now: WorldTime,
) {
    let factories = state.factories.iter().map(|(id, factory)| {
        factory_update
            .filter(|(update_id, _)| update_id == id)
            .map(|(_, update)| update)
            .unwrap_or(factory)
    });
    let collected = factories.collect::<Vec<_>>();
    let jobs = collected
        .iter()
        .map(|factory| factory.production.completed_jobs)
        .sum::<u64>();
    let stable = collected
        .iter()
        .any(|factory| factory_has_canonical_stable_line(factory));
    let current = progress.stage;
    let governed =
        state.gameplay_policy.electricity_tax_bps > 0 || state.gameplay_policy.data_tax_bps > 0;
    let next =
        industry_stage_for_progress(stable, jobs, progress.completed_material_transits, governed);
    if next != current {
        progress.stage = next;
        progress.stage_updated_at = now;
    }
}

pub(crate) fn prepare_emergency_recipe_start(
    state: &WorldState,
    input: super::recipe_start::RecipeStart<'_>,
    obligation: &str,
    now: WorldTime,
) -> Result<crate::world_rules::WorldRulesStateV1, WorldError> {
    let canonical =
        crate::builtin_or_progression_recipe_plan(input.recipe_id, input.accepted_batches)
            .ok_or_else(|| invalid("unsupported_essential_recipe"))?;
    if crate::state::apply_domain_event_industry_helpers::recipe_consume_with_maintenance(
        state,
        &canonical.consume,
        &canonical.produce,
    ) != *input.consume
        || canonical.power_required != input.power_required
        || canonical.produce != *input.produce
        || canonical.byproducts != *input.byproducts
        || input.duration_ticks < canonical.duration_ticks
        || input.ready_at < now.saturating_add(u64::from(canonical.duration_ticks))
    {
        return Err(invalid("essential_recipe_plan_mismatch"));
    }
    let mut rules = state
        .world_rules
        .clone()
        .ok_or_else(|| invalid("resource_blocked"))?;
    let service = rules
        .emergency_supply
        .services
        .get(obligation)
        .ok_or_else(|| invalid("need_source_unverifiable"))?;
    if state.factories[input.factory_id].site_location_id.as_ref() != Some(&service.location_id)
        || state
            .agent_location_authorities
            .get(input.requester)
            .is_none_or(|loc| !loc.active || loc.location_id != service.location_id)
    {
        return Err(invalid("essential_recipe_location_mismatch"));
    }
    rules.emergency_supply = rules.emergency_supply.prepare_consumption_for_world(
        state,
        input.requester,
        obligation,
        input.recipe_id,
        now,
        input.power_required,
    )?;
    Ok(rules)
}
