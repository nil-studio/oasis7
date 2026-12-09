use super::factory_build_start::{
    FactoryBuildStart, FactoryBuildStartError, HotFactoryBuildSource, plan_factory_build_start,
};
use super::factory_service::{FactoryServiceChange, hot_service_plan};
use super::*;

fn refresh_progress_without_factory(
    state: &WorldState,
    progress: &mut IndustryProgressState,
    now: WorldTime,
    removed: &str,
) {
    let current = progress.stage;
    let active_completed_jobs = state
        .factories
        .iter()
        .filter(|(id, _)| id.as_str() != removed)
        .map(|(_, factory)| factory.production.completed_jobs)
        .sum::<u64>();
    let stable = state
        .factories
        .iter()
        .filter(|(id, _)| id.as_str() != removed)
        .any(|(_, factory)| factory_has_canonical_stable_line(factory));
    let governance_enabled =
        state.gameplay_policy.electricity_tax_bps > 0 || state.gameplay_policy.data_tax_bps > 0;
    let next = industry_stage_for_progress(
        stable,
        active_completed_jobs,
        progress.completed_material_transits,
        governance_enabled,
    );
    if next != current {
        progress.stage = next;
        progress.stage_updated_at = now;
    }
}

impl PreparedFactoryLifecycle {
    pub fn prepare(
        state: &WorldState,
        event: &DomainEvent,
        now: WorldTime,
    ) -> Result<Self, WorldError> {
        match event {
            DomainEvent::FactoryBuildStarted { .. } => Self::prepare_started(state, event, now),
            DomainEvent::FactoryBuilt {
                job_id,
                builder_agent_id,
                site_id,
                spec,
            } => Self::prepare_built(state, event, now, *job_id, builder_agent_id, site_id, spec),
            DomainEvent::FactoryDurabilityChanged {
                factory_id,
                durability_ppm,
                ..
            } => {
                let (materials, world) = normalized_materials(state);
                let factory = state.factories.get(factory_id).cloned().map(|mut value| {
                    value.durability_ppm = super::super::factory_durability_projection::
                        normalized_factory_durability_ppm(*durability_ppm);
                    (factory_id.clone(), Some(value))
                });
                Ok(Self {
                    event: event.clone(),
                    pending: None,
                    factory,
                    settled_id: None,
                    retired_insert: None,
                    pending_recipe_deletions: BTreeSet::new(),
                    ledgers: BTreeMap::from([(MaterialLedgerId::world(), world)]),
                    materials,
                    agent: None,
                    progress: None,
                    construction_receipt: None,
                    recycle_receipt: None,
                })
            }
            DomainEvent::FactoryMaintained { .. } | DomainEvent::FactoryRecycled { .. } => {
                Self::prepare_service(state, event, now)
            }
            _ => Err(invalid(
                "factory lifecycle preparation requires supported event",
            )),
        }
    }

    fn prepare_started(
        state: &WorldState,
        event: &DomainEvent,
        now: WorldTime,
    ) -> Result<Self, WorldError> {
        let input = FactoryBuildStart::from_event(event).expect("factory build start event");
        let plan = plan_factory_build_start(state, input, now, &mut HotFactoryBuildSource(state))
            .map_err(|error| match error {
            FactoryBuildStartError::Source(never) => match never {},
            FactoryBuildStartError::Capacity => invalid("factory build allocation capacity"),
            FactoryBuildStartError::Rejected(reason) => invalid(reason.to_string()),
        })?;
        let world_id = MaterialLedgerId::World;
        let mut ledgers =
            BTreeMap::from([(world_id.clone(), normalized_world_materials(state).clone())]);
        let balances = ledgers
            .entry(plan.job.consume_ledger.clone())
            .or_insert_with(|| {
                state
                    .material_ledgers
                    .get(plan.job.consume_ledger)
                    .cloned()
                    .unwrap_or_default()
            });
        for (kind, balance) in plan.material_updates() {
            if balance == 0 {
                balances.remove(kind);
            } else {
                balances.insert(kind.to_owned(), balance);
            }
        }
        let mut agent = state
            .agents
            .get(input.builder)
            .cloned()
            .expect("validated builder");
        if let Some(electricity) = plan.electricity {
            agent
                .state
                .resources
                .set(ResourceKind::Electricity, electricity)
                .expect("planned resource balance");
        }
        agent.last_active = plan.last_active;
        Ok(Self {
            event: event.clone(),
            pending: Some((input.job_id, Some(plan.job.build_job()))),
            factory: None,
            settled_id: None,
            retired_insert: None,
            pending_recipe_deletions: BTreeSet::new(),
            materials: ledgers[&world_id].clone(),
            ledgers,
            agent: Some((input.builder.into(), agent)),
            progress: None,
            construction_receipt: None,
            recycle_receipt: None,
        })
    }

    fn prepare_built(
        state: &WorldState,
        event: &DomainEvent,
        now: WorldTime,
        job_id: ActionId,
        builder: &str,
        site_id: &str,
        spec: &FactoryModuleSpec,
    ) -> Result<Self, WorldError> {
        let (materials, world) = normalized_materials(state);
        if state.settled_factory_build_ids.contains(&job_id) {
            if state
                .factories
                .get(&spec.factory_id)
                .is_some_and(|factory| {
                    factory.builder_agent_id == builder
                        && factory.site_id == site_id
                        && factory.spec == *spec
                })
            {
                return Ok(Self::no_op(state, event, builder, materials, world));
            }
            return Err(invalid(format!(
                "settled factory build completion does not match receipt: job_id={job_id}"
            )));
        }
        let pending = state.pending_factory_builds.get(&job_id).ok_or_else(|| {
            invalid(format!(
                "factory build completion has no pending job: job_id={job_id}"
            ))
        })?;
        if state.retired_factory_ids.contains(&spec.factory_id) {
            return Err(invalid(format!(
                "factory built for retired identity: factory_id={}",
                spec.factory_id
            )));
        }
        if pending.builder_agent_id != builder
            || pending.site_id != site_id
            || pending.spec != *spec
        {
            return Err(invalid(format!(
                "factory build completion does not match pending commitment: job_id={job_id}"
            )));
        }
        if now < pending.ready_at {
            return Err(invalid(format!(
                "factory build completion is early: job_id={job_id} ready_at={} now={now}",
                pending.ready_at
            )));
        }
        if state.factories.contains_key(&spec.factory_id) {
            return Err(invalid(format!(
                "factory build completion would overwrite active factory: factory_id={}",
                spec.factory_id
            )));
        }
        let site_ledger = MaterialLedgerId::site(site_id.to_string());
        let factory = FactoryState {
            factory_id: spec.factory_id.clone(),
            site_id: site_id.into(),
            builder_agent_id: builder.into(),
            spec: spec.clone(),
            input_ledger: site_ledger.clone(),
            output_ledger: site_ledger,
            durability_ppm: 1_000_000,
            production: FactoryProductionState::default(),
            site_authority_revision: pending.site_authority_revision,
            site_location_id: pending.site_location_id.clone(),
            location_anchor_revision: pending.location_anchor_revision,
            construction_power_profile_key: pending
                .construction_power_obligation
                .as_ref()
                .map(|value| value.profile_key.clone()),
            construction_power_profile_revision: pending
                .construction_power_obligation
                .as_ref()
                .map(|value| value.profile_revision),
            built_at: now,
        };
        let agent = state.agents.get(builder).cloned().map(|mut cell| {
            cell.last_active = now;
            (builder.to_string(), cell)
        });
        let mut progress = state.industry_progress.clone();
        material_transit::refresh_progress_stage(state, &mut progress, now);
        Ok(Self {
            event: event.clone(),
            pending: Some((job_id, None)),
            factory: Some((spec.factory_id.clone(), Some(factory))),
            settled_id: Some(job_id),
            retired_insert: None,
            pending_recipe_deletions: BTreeSet::new(),
            ledgers: BTreeMap::from([(MaterialLedgerId::world(), world)]),
            materials,
            agent,
            progress: Some(progress),
            construction_receipt: pending
                .construction_power_obligation
                .clone()
                .map(|value| (spec.factory_id.clone(), value)),
            recycle_receipt: None,
        })
    }

    fn no_op(
        state: &WorldState,
        event: &DomainEvent,
        builder: &str,
        materials: BTreeMap<String, i64>,
        world: BTreeMap<String, i64>,
    ) -> Self {
        Self {
            event: event.clone(),
            pending: None,
            factory: None,
            settled_id: None,
            retired_insert: None,
            pending_recipe_deletions: BTreeSet::new(),
            ledgers: BTreeMap::from([(MaterialLedgerId::world(), world)]),
            materials,
            agent: state
                .agents
                .get(builder)
                .cloned()
                .map(|cell| (builder.to_string(), cell)),
            progress: None,
            construction_receipt: None,
            recycle_receipt: None,
        }
    }

    fn prepare_service(
        state: &WorldState,
        event: &DomainEvent,
        now: WorldTime,
    ) -> Result<Self, WorldError> {
        let plan = hot_service_plan(state, event)?;
        let world_id = MaterialLedgerId::World;
        let mut ledgers =
            BTreeMap::from([(world_id.clone(), normalized_world_materials(state).clone())]);
        if let Some(ledger) = plan.ledger {
            let balances = ledgers.entry(ledger.clone()).or_insert_with(|| {
                state
                    .material_ledgers
                    .get(ledger)
                    .cloned()
                    .unwrap_or_default()
            });
            for (kind, amount) in plan.material_updates() {
                if amount == 0 {
                    balances.remove(kind);
                } else {
                    balances.insert(kind.to_owned(), amount);
                }
            }
        }
        let mut retired_insert = None;
        let mut recycle_receipt = None;
        let mut progress = None;
        let factory = match plan.change {
            FactoryServiceChange::Maintenance { id, durability } => {
                let mut factory = state.factories[id].clone();
                factory.durability_ppm = durability;
                Some((id.to_owned(), Some(factory)))
            }
            FactoryServiceChange::Retire { id } => {
                retired_insert = Some(id.to_owned());
                let mut next = state.industry_progress.clone();
                refresh_progress_without_factory(state, &mut next, now, id);
                progress = Some(next);
                let DomainEvent::FactoryRecycled {
                    operator_agent_id,
                    factory_id,
                    recycle_ledger,
                    recovered,
                    durability_ppm,
                } = event
                else {
                    unreachable!("recycle event");
                };
                recycle_receipt = Some((
                    id.to_owned(),
                    FactoryRecycleReceiptV1 {
                        operator_agent_id: operator_agent_id.clone(),
                        factory_id: factory_id.clone(),
                        recycle_ledger: recycle_ledger.clone(),
                        recovered: recovered.clone(),
                        durability_ppm: *durability_ppm,
                    },
                ));
                Some((id.to_owned(), None))
            }
            FactoryServiceChange::AlreadyRetired => None,
            FactoryServiceChange::Pause { .. } => unreachable!("factory service pause reducer"),
        };
        Ok(Self {
            event: event.clone(),
            pending: None,
            factory,
            settled_id: None,
            retired_insert,
            // The admitted recycle has already proved that no recipe references this key.
            pending_recipe_deletions: BTreeSet::new(),
            materials: ledgers[&world_id].clone(),
            ledgers,
            agent: match event {
                DomainEvent::FactoryRecycled {
                    operator_agent_id, ..
                } if matches!(plan.change, FactoryServiceChange::AlreadyRetired) => {
                    // Preserve the existing projection carrier without updating activity.
                    state
                        .agents
                        .get(operator_agent_id)
                        .cloned()
                        .map(|cell| (operator_agent_id.clone(), cell))
                }
                _ => plan.operator.and_then(|id| touched_agent(state, id, now)),
            },
            progress,
            construction_receipt: None,
            recycle_receipt,
        })
    }

    pub fn matches(&self, event: &DomainEvent) -> bool {
        &self.event == event
    }

    pub fn install(self, state: &mut WorldState) {
        state.material_ledgers.extend(self.ledgers);
        state.materials = self.materials;
        if let Some((id, pending)) = self.pending {
            match pending {
                Some(job) => {
                    state.pending_factory_builds.insert(id, job);
                }
                None => {
                    state.pending_factory_builds.remove(&id);
                }
            }
        }
        if let Some((id, factory)) = self.factory {
            match factory {
                Some(value) => {
                    state.factories.insert(id, value);
                }
                None => {
                    state.factories.remove(&id);
                }
            }
        }
        if let Some(id) = self.settled_id {
            state.settled_factory_build_ids.insert(id);
        }
        if let Some(id) = self.retired_insert {
            state.retired_factory_ids.insert(id);
        }
        for id in self.pending_recipe_deletions {
            state.pending_recipe_jobs.remove(&id);
        }
        if let Some((id, agent)) = self.agent {
            state.agents.insert(id, agent);
        }
        if let Some(progress) = self.progress {
            state.industry_progress = progress;
        }
        if let Some((id, receipt)) = self.construction_receipt {
            state.factory_construction_receipts.insert(id, receipt);
        }
        if let Some((id, receipt)) = self.recycle_receipt {
            state.factory_recycle_receipts.insert(id, receipt);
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

    pub fn serialize_factory_fields<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let factories = self.factory.clone().into_iter().collect();
        out.serialize_field(
            "factories",
            &SparseOptionalOverlay {
                base: &state.factories,
                changes: &factories,
            },
        )?;
        out.serialize_field(
            "retired_factory_ids",
            &SetInsertOneOverlay {
                base: &state.retired_factory_ids,
                insert: self.retired_insert.as_ref(),
            },
        )?;
        out.serialize_field(
            "settled_factory_build_ids",
            &SetInsertOneOverlay {
                base: &state.settled_factory_build_ids,
                insert: self.settled_id.as_ref(),
            },
        )?;
        let pending = self.pending.clone().into_iter().collect();
        out.serialize_field(
            "pending_factory_builds",
            &SparseOptionalOverlay {
                base: &state.pending_factory_builds,
                changes: &pending,
            },
        )?;
        let recipe_deletions = self
            .pending_recipe_deletions
            .iter()
            .map(|id| (*id, None))
            .collect();
        out.serialize_field(
            "pending_recipe_jobs",
            &SparseOptionalOverlay {
                base: &state.pending_recipe_jobs,
                changes: &recipe_deletions,
            },
        )?;
        out.serialize_field("settled_recipe_job_ids", &state.settled_recipe_job_ids)
    }

    pub fn serialize_transit_and_progress<S: SerializeStruct>(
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

    pub fn serialize_construction_receipts<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        if let Some((id, receipt)) = &self.construction_receipt {
            out.serialize_field(
                "factory_construction_receipts",
                &SparseOverlay {
                    base: &state.factory_construction_receipts,
                    updates: &BTreeMap::from([(id.clone(), receipt.clone())]),
                },
            )
        } else if !state.factory_construction_receipts.is_empty() {
            out.serialize_field(
                "factory_construction_receipts",
                &state.factory_construction_receipts,
            )
        } else {
            Ok(())
        }
    }

    pub fn serialize_terminal_receipts<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        if !state.recipe_completion_receipts.is_empty() {
            out.serialize_field(
                "recipe_completion_receipts",
                &state.recipe_completion_receipts,
            )?;
        }
        if let Some((id, receipt)) = &self.recycle_receipt {
            out.serialize_field(
                "factory_recycle_receipts",
                &SparseOverlay {
                    base: &state.factory_recycle_receipts,
                    updates: &BTreeMap::from([(id.clone(), receipt.clone())]),
                },
            )?;
        } else if !state.factory_recycle_receipts.is_empty() {
            out.serialize_field("factory_recycle_receipts", &state.factory_recycle_receipts)?;
        }
        Ok(())
    }
}
