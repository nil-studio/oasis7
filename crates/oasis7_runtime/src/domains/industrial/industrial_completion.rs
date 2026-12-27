use super::World;
use super::staged_writes::{StagedFactoryConstruction, StagedIndustrialCompletion};
use crate::transaction::{
    BorrowedWorldView, DurableCommitConfirmation, StagedTransition, TransitionContext,
    TransitionReject,
};
use crate::{DomainEvent, RecipeJobState, WorldEventBody};

pub(crate) enum IndustrialCompletionGuard {
    Ready,
    Blocked(Option<Box<WorldEventBody>>),
}

impl World {
    pub(crate) fn recipe_completion_body(job: RecipeJobState) -> WorldEventBody {
        WorldEventBody::Domain(DomainEvent::RecipeCompleted {
            committed_recipe_origin: job.committed_recipe_origin,
            job_id: job.job_id,
            requester_agent_id: job.requester_agent_id,
            factory_id: job.factory_id,
            recipe_id: job.recipe_id,
            accepted_batches: job.accepted_batches,
            produce: job.produce,
            byproducts: job.byproducts,
            output_ledger: job.output_ledger,
            bottleneck_tags: job.bottleneck_tags,
            logistics_route_ids: job.logistics_route_ids,
            logistics_path_ids: job.logistics_path_ids,
        })
    }
    pub(crate) fn industrial_completion_guard(
        &self,
        job: &RecipeJobState,
    ) -> IndustrialCompletionGuard {
        let Err(error) = crate::world_rules::validate_industrial_completion(self.state(), job)
        else {
            return IndustrialCompletionGuard::Ready;
        };
        let detail = format!("{error:?}");
        let unchanged = self
            .state()
            .factories
            .get(&job.factory_id)
            .is_some_and(|factory| {
                factory.production.current_blocker_kind.as_deref() == Some("industrial_terminal")
                    && factory.production.current_blocker_detail.as_deref() == Some(&detail)
            });
        IndustrialCompletionGuard::Blocked((!unchanged).then(|| {
            Box::new(WorldEventBody::Domain(
                DomainEvent::FactoryProductionBlocked {
                    action_id: job.job_id,
                    requester_agent_id: job.requester_agent_id.clone(),
                    factory_id: job.factory_id.clone(),
                    recipe_id: job.recipe_id.clone(),
                    blocker_kind: "industrial_terminal".into(),
                    blocker_detail: detail,
                },
            ))
        }))
    }

    pub(crate) fn install_staged_industrial<T: StagedTransition>(
        &mut self,
        transition: &T,
        caused_by: Option<crate::CausedBy>,
    ) -> Result<(), crate::WorldError> {
        let commit = {
            let view = BorrowedWorldView::new(self)?;
            transition
                .prepare(&view, &TransitionContext::new(self.state.time, caused_by))
                .map_err(TransitionReject::into_world_error)?
        };
        commit
            .install_confirmed_unchecked_head(self, DurableCommitConfirmation::Confirmed)
            .map_err(TransitionReject::into_world_error)
    }

    pub(crate) fn install_staged_industrial_completion(
        &mut self,
        job: &RecipeJobState,
    ) -> Result<Option<crate::WorldEvent>, crate::WorldError> {
        let should_hold_overflow = self
            .state
            .check_factory_output_container_capacity_for_completing_job(
                job.job_id,
                &job.factory_id,
                &job.produce,
                &job.byproducts,
            )
            .is_err();
        let prev = self.next_event_id;
        self.install_staged_industrial(&StagedIndustrialCompletion { job }, None)?;
        let completed_event = (self.next_event_id > prev)
            .then(|| self.journal.events.last().cloned())
            .flatten();
        if matches!(
            completed_event.as_ref().map(|e| &e.body),
            Some(WorldEventBody::Domain(DomainEvent::RecipeCompleted { .. }))
        ) {
            if should_hold_overflow {
                self.park_completed_recipe_outputs_in_held_buffer(job)?;
            }
            if self
                .state
                .has_factory_output_container_spec(&job.factory_id)
            {
                let _ = self.release_held_factory_outputs_via_events(&job.factory_id, None)?;
            }
            if self.state.module_states.contains_key(
                oasis7_world_state::subsurface_discovery::M4_SUBSURFACE_DISCOVERY_STATE_KEY,
            ) {
                let is_mining = job.recipe_id.contains("miner.extract_")
                    || job.produce.iter().any(|s| {
                        s.amount > 0 && crate::WorldState::is_site_mining_ore_kind(&s.kind)
                    });
                if is_mining
                    && let Some(site_id) = self
                        .state
                        .factories
                        .get(&job.factory_id)
                        .map(|f| f.site_id.clone())
                    && self
                        .record_subsurface_mining_cycle_journaled(
                            &site_id,
                            job.accepted_batches.max(1),
                        )?
                        .is_some()
                {
                    let _ = self.settle_subsurface_reveal_journaled(
                        &site_id,
                        &job.factory_id,
                        &job.requester_agent_id,
                        oasis7_world_state::subsurface_discovery::SubsurfaceDiscoveryTriggerKindV1::CumulativeMiningThreshold,
                    )?;
                }
            }
        }
        Ok(completed_event)
    }

    pub(crate) fn install_action_or_factory_event(
        &mut self,
        action_id: crate::ActionId,
        action: &crate::Action,
        event_body: WorldEventBody,
        caused_by: Option<crate::CausedBy>,
    ) -> Result<crate::WorldEventId, crate::WorldError> {
        if let crate::Action::BuildFactory {
            builder_agent_id,
            site_id,
            spec,
        } = action
        {
            self.install_staged_industrial(
                &StagedFactoryConstruction {
                    action_id,
                    builder_agent_id,
                    site_id,
                    spec,
                    validate_materials: true,
                    module_id: None,
                },
                caused_by,
            )?;
            return self.journal.events.last().map(|e| e.id).ok_or_else(|| {
                crate::WorldError::ResourceBalanceInvalid {
                    reason: "missing factory construction event".into(),
                }
            });
        }
        self.append_event(event_body, caused_by)
    }

    pub(crate) fn process_due_industrial_completions(
        &mut self,
    ) -> Result<Vec<crate::WorldEvent>, crate::WorldError> {
        let now = self.state.time;
        let mut due_builds: Vec<_> = self
            .state
            .pending_factory_builds
            .values()
            .filter(|j| j.ready_at <= now)
            .cloned()
            .collect();
        due_builds.sort_by_key(|j| {
            (
                self.production_priority_for_factory_job(j) as u8,
                j.ready_at,
                j.job_id,
            )
        });
        let mut emitted = Vec::with_capacity(due_builds.len());
        for job in due_builds {
            let (fid, sid) = (job.spec.factory_id.clone(), job.site_id.clone());
            self.append_event(
                WorldEventBody::Domain(DomainEvent::FactoryBuilt {
                    job_id: job.job_id,
                    builder_agent_id: job.builder_agent_id,
                    site_id: job.site_id,
                    spec: job.spec,
                }),
                None,
            )?;
            if let Some(event) = self.journal.events.last() {
                emitted.push(event.clone());
            }
            self.on_factory_built_record_site_tradeoff(&fid, &sid)?;
        }
        let binding = self.world_rule_binding();
        let mut due_recipes: Vec<_> = self
            .state
            .pending_recipe_jobs
            .values()
            .filter(|j| {
                j.ready_at <= now
                    && j.emergency_power_world_binding
                        .as_ref()
                        .is_none_or(|b| binding.as_ref() == Some(b))
            })
            .cloned()
            .collect();
        due_recipes.sort_by_key(|j| {
            (
                self.production_priority_for_recipe_job(j) as u8,
                j.ready_at,
                j.job_id,
            )
        });
        for job in due_recipes {
            if let Some(event) = self.install_staged_industrial_completion(&job)? {
                emitted.push(event);
            }
        }
        Ok(emitted)
    }
}
