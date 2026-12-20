//! Ordinary recipe replay and paid latest-row installation.
use super::{
    FrontData, PublishedActionResult, TickFrame,
    agents::{AgentRows, IndustryPower, PreparedIndustryActor, StagedIndustryStock, pay_lookup},
    factories::FactoryRows,
    material_transit::TransitRows,
    materials::{MaterialRows, PreparedBuildMaterials},
    recipe_rows::{PreparedRecipeRows, invalid, pay_id_lookup},
    rule_settlement::{RuleActionOrigin, SettledRuleAction},
};
use crate::world::{
    effect_event_stage::StageError, paged_actions::PagedActionError, paid_diagnostic,
};
use crate::{
    ActionEnvelope, ActionId, CausedBy, DomainEvent, MaterialLedgerId, RejectReason, WorldError,
    WorldTime,
};
use oasis7_formal_protocol::{
    incremental_execution::PreparedGuard,
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_world_state::{
    control_page_cbor::{ControlPageContext, OwnedTickDomainEvent, TickEventMeta},
    state::{
        LogisticsPathAuthorityV1, RecipePathSource,
        industry_transition::recipe_start::{
            RecipeStart, RecipeStartError, RecipeStartFactory, RecipeStartSource, plan_recipe_start,
        },
    },
};

type Result<T> = std::result::Result<T, PagedActionError>;

pub(super) struct RecipeStartRejection<'a> {
    front: &'a FrontData,
    reason: &'a RejectReason,
}

impl RecipeStartRejection<'_> {
    pub(super) fn reason_for(&self, front: &FrontData) -> Option<&RejectReason> {
        std::ptr::eq(self.front, front).then_some(self.reason)
    }
}

#[path = "paged_tick_essential.rs"]
pub(super) mod essential;
#[path = "paged_tick_recipe_native.rs"]
mod native;

struct Replay<'rows, 'base, 'work, 'ctx, C> {
    preview: Option<(&'rows str, i64)>,
    location: Option<&'rows oasis7_world_state::state::AgentLocationAuthorityV1>,
    supply: Option<&'rows oasis7_world_state::world_rules::EmergencySupplyStateV1>,
    policy: &'rows crate::GameplayPolicyState,
    factories: &'rows FactoryRows<'base>,
    agents: &'rows AgentRows<'base>,
    organization: &'rows super::organization::OrganizationRows<'base>,
    materials: &'rows MaterialRows<'base>,
    transit: &'rows TransitRows<'base>,
    modules: super::module_read_view::ModuleReadView<'rows>,
    stock: Option<StagedIndustryStock<'rows, 'base>>,
    spatial_mining: Option<Option<super::spatial_beacon::BudgetedSpatialPhysics>>,
    maximum: usize,
    ctx: &'work mut ControlPageContext<'ctx, C>,
}

impl<'rows, C: FnMut() -> bool> RecipePathSource<'rows> for Replay<'rows, '_, '_, '_, C> {
    type Error = PagedActionError;
    type Reservation = MemoryReservation;

    fn charge_work(&mut self, visits: u64, bytes: u64) -> Result<()> {
        self.ctx.charge_work(visits, bytes)?;
        Ok(())
    }

    fn reserve(&mut self, bytes: usize) -> Result<MemoryReservation> {
        Ok(self
            .ctx
            .memory_budget()
            .reserve(bytes, MemoryClass::Ordinary)?)
    }

    fn path(&mut self, id: &str) -> Result<Option<&'rows LogisticsPathAuthorityV1>> {
        let paths = &self.factories.base.state.completed_logistics_paths;
        pay_lookup(paths.len(), id, self.ctx)?;
        Ok(paths.get(id))
    }

    fn remaining(&mut self, id: &str, committed: i64) -> Result<i64> {
        self.factories.recipes.remaining(id, committed, self.ctx)
    }
}

impl<'rows, C: FnMut() -> bool> RecipeStartSource<'rows> for Replay<'rows, '_, '_, '_, C> {
    fn pending_job(&mut self, id: ActionId) -> Result<bool> {
        if self.factories.recipes.terminated(id, self.ctx)? {
            return Ok(false);
        }
        if self.factories.recipes.pending(id, self.ctx)?.is_some() {
            return Ok(true);
        }
        let rows = &self.factories.base.state.pending_recipe_jobs;
        pay_id_lookup(rows.len(), self.ctx)?;
        Ok(rows.contains_key(&id))
    }

    fn settled_job(&mut self, id: ActionId) -> Result<bool> {
        if self.factories.recipes.terminated(id, self.ctx)? {
            return Ok(true);
        }
        let rows = &self.factories.base.state.settled_recipe_job_ids;
        pay_id_lookup(rows.len(), self.ctx)?;
        Ok(rows.contains(&id))
    }

    fn retired_factory(&mut self, id: &str) -> Result<bool> {
        if self
            .factories
            .service
            .get(id, self.ctx)?
            .is_some_and(|row| row.retired())
        {
            return Ok(true);
        }
        let retired = &self.factories.base.state.retired_factory_ids;
        pay_lookup(retired.len(), id, self.ctx)?;
        Ok(retired.contains(id))
    }

    fn factory(&mut self, id: &str) -> Result<Option<RecipeStartFactory<'rows>>> {
        Ok(self.factories.read(id, self.ctx)?.map(|read| {
            let row = read.factory();
            RecipeStartFactory {
                builder: &row.builder_agent_id,
                recipe_slots: self
                    .factories
                    .base
                    .state
                    .effective_factory_concurrent_job_slots_for_base(id, row.spec.recipe_slots),
                active_jobs: read.active_jobs(),
                input_ledger: &row.input_ledger,
                output_ledger: &row.output_ledger,
            }
        }))
    }

    fn pending_factory_jobs(&mut self, id: &str) -> Result<usize> {
        self.factories
            .recipes
            .pending_count(&self.factories.base.state, id, self.ctx)
    }

    fn payer_exists(&mut self, id: &str) -> Result<bool> {
        self.agents.build_actor_exists(id, self.ctx)
    }

    fn electricity(&mut self, id: &str) -> Result<Option<i64>> {
        if self.payer_exists(id)? {
            Ok(Some(
                self.agents.industry_electricity(self.stock, id, self.ctx)?,
            ))
        } else {
            Ok(None)
        }
    }

    fn material_balance(&mut self, ledger: &MaterialLedgerId, kind: &str) -> Result<i64> {
        self.materials.build_balance(ledger, kind, self.ctx)
    }
}

struct RecipeWrites {
    debit: Option<essential::Debit>,
    material: PreparedBuildMaterials,
    actor: PreparedIndustryActor,
    rows: PreparedRecipeRows,
}

impl RecipeWrites {
    fn apply(
        self,
        factories: &mut FactoryRows<'_>,
        agents: &mut AgentRows<'_>,
        materials: &mut MaterialRows<'_>,
    ) {
        if let Some(debit) = self.debit {
            debit.apply(&mut factories.recipes.power);
        }
        self.material.apply(materials);
        self.actor.activity.apply(agents);
        self.rows.apply(&mut factories.recipes);
    }
}

fn prepare_replay<C: FnMut() -> bool>(
    event: &DomainEvent,
    now: WorldTime,
    maximum: usize,
    mut view: Replay<'_, '_, '_, '_, C>,
    guard: PreparedGuard,
    debit: Option<essential::Debit>,
) -> Result<Option<RecipeWrites>> {
    let Some(started) = RecipeStart::from_event(event) else {
        return Ok(None);
    };
    view.factories.qualify(view.ctx)?;
    let planned = if debit.is_some() {
        oasis7_world_state::state::industry_transition::recipe_start::plan_restricted_recipe_inputs(
            started, now, &mut view,
        )
    } else {
        plan_recipe_start(started, now, &mut view)
    };
    let plan = match planned {
        Ok(plan) => plan,
        Err(RecipeStartError::Source(error)) => return Err(error),
        Err(RecipeStartError::Capacity) => return Err(invalid()),
        Err(RecipeStartError::Rejected(reason)) => {
            let (reason, fee) = paid_diagnostic::prepare(
                format_args!("{reason}"),
                size_of::<WorldError>(),
                maximum,
                "tick recipe replay rejection",
                view.ctx,
            )?;
            return Err(StageError::PaidWorld {
                error: WorldError::ResourceBalanceInvalid { reason },
                _fee: fee,
            }
            .into());
        }
    };
    let material = view.materials.prepare_ledger_writes(
        plan.request.consume_ledger,
        || plan.material_updates(),
        false,
        maximum,
        view.ctx,
    )?;
    let actor = view.agents.prepare_industry_actor(
        view.stock,
        guard,
        IndustryPower {
            payer: plan.payer,
            after: debit.is_none().then_some(plan.electricity),
            now: plan.started_at,
            event,
        },
        maximum,
        view.ctx,
    )?;
    let rows = view.factories.recipes.prepare(
        &plan,
        debit.as_ref().map(|v| v.binding.as_str()),
        maximum,
        view.ctx,
    )?;
    Ok(Some(RecipeWrites {
        debit,
        material,
        actor,
        rows,
    }))
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    #[cfg(test)]
    pub(super) fn contribute_schedule_recipe(
        &mut self,
        front: &FrontData,
        maximum: usize,
        admit: impl FnOnce(&OwnedTickDomainEvent, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            if !front.original.uses_budget(ctx.memory_budget()) {
                return Err(invalid());
            }
            Ok(())
        })?;
        let Some((event, writes)) =
            self.prepare_recipe_start(&front.original, None, maximum, admit)?
        else {
            return Ok(None);
        };
        if let Some(writes) = writes {
            writes.apply(&mut self.factories, &mut self.agents, &mut self.materials);
        }
        Ok(Some(event))
    }

    fn prepare_recipe_start(
        &self,
        envelope: &ActionEnvelope,
        stock: Option<StagedIndustryStock<'_, '_>>,
        maximum: usize,
        admit: impl FnOnce(&OwnedTickDomainEvent, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Option<(OwnedTickDomainEvent, Option<RecipeWrites>)>> {
        self.prepare_recipe_start_with_origin(envelope, stock, false, maximum, admit)
    }

    fn prepare_recipe_start_with_origin(
        &self,
        envelope: &ActionEnvelope,
        stock: Option<StagedIndustryStock<'_, '_>>,
        from_module_resolution: bool,
        maximum: usize,
        admit: impl FnOnce(&OwnedTickDomainEvent, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Option<(OwnedTickDomainEvent, Option<RecipeWrites>)>> {
        let now = self.clock.time();
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|tx| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    ctx.charge_work(1, size_of::<crate::ActionEnvelope>() as u64)?;
                    self.factories.qualify(ctx)?;
                    let mut read = Replay {
                        location: match &envelope.action {
                            crate::Action::ScheduleEssentialRecipe {
                                requester_agent_id, ..
                            } => self
                                .organization
                                .starter_location(requester_agent_id, ctx)?,
                            _ => None,
                        },
                        supply: self.organization.latest_supply(ctx)?,
                        preview: None,
                        policy: self.latest_gameplay_policy(ctx)?,
                        factories: &self.factories,
                        agents: &self.agents,
                        organization: &self.organization,
                        materials: &self.materials,
                        transit: &self.transit,
                        modules: self.modules.view(),
                        stock,
                        spatial_mining: None,
                        maximum,
                        ctx,
                    };
                    let (event, debit) = if let Some(request) =
                        crate::world::recipe_schedule_admission::RecipeRequest::from_action(
                            &envelope.action,
                        ) {
                        (
                            native::event(
                                envelope,
                                request,
                                now,
                                from_module_resolution,
                                maximum,
                                &mut read,
                            )?,
                            None,
                        )
                    } else if matches!(
                        envelope.action,
                        crate::Action::ScheduleEssentialRecipe { .. }
                    ) {
                        essential::prepare(envelope, now, maximum, &mut read)?
                    } else {
                        return Ok(None);
                    };
                    let writes =
                        prepare_replay(event.value(), now, maximum, read, tx.guard(), debit)?;
                    Ok(admit(&event, ctx)?.then_some((event, writes)))
                })
            })
        })
    }

    // dark: #8600
    pub(super) fn publish_recipe_start<'front>(
        &mut self,
        front: &'front FrontData,
        settled: SettledRuleAction<'front>,
        maximum: usize,
    ) -> Result<Option<(PublishedActionResult, RuleActionOrigin<'front>)>> {
        let selected = self.admitted_rule_action(front, &settled)?;
        self.ensure_tick_journal_stage()?;
        let stage = self
            .commands
            .stage
            .as_ref()
            .expect("admitted Recipe start Stage");
        let stock = StagedIndustryStock {
            stage,
            rows: stage
                .indexed_state_root_fields(self.control)?
                .agent_resources,
        };
        let from_module_resolution = matches!(
            front.original.action,
            crate::Action::ScheduleRecipeWithModule { .. }
        ) && settled.is_from_module_resolution();
        let Some((event, writes)) = self.prepare_recipe_start_with_origin(
            selected,
            Some(stock),
            from_module_resolution,
            maximum,
            |_, _| Ok(true),
        )?
        else {
            return Ok(None);
        };
        let origin = settled.into_origin();
        if let Some(accepted) = self.prepare_front_accepted(front, maximum)? {
            self.publish_action_outcome(front, accepted, maximum)?;
        }
        self.ensure_tick_journal_stage()?;
        let index = self
            .commands
            .stage
            .as_ref()
            .expect("admitted Recipe start Stage")
            .private_event_count();
        let Some(mut writes) = writes else {
            let DomainEvent::ActionRejected { action_id, reason } = event.value() else {
                return self.contribute(|_| Err(PagedActionError::Invalid("Recipe start refusal")));
            };
            if *action_id != front.original.id {
                return self.contribute(|_| {
                    Err(PagedActionError::Invalid(
                        "Recipe start refusal original front",
                    ))
                });
            }
            let refusal = RecipeStartRejection { front, reason };
            let outcome = self.prepare_recipe_start_rejected(front, &refusal, maximum)?;
            drop(event);
            let id = self.publish_action_outcome(front, outcome, maximum)?;
            return Ok(Some((PublishedActionResult { id, index }, origin)));
        };
        let stock = writes.actor.stock.take();
        if stock.is_some() == writes.debit.is_some() {
            return self.contribute(|_| Err(invalid()));
        }
        let control = self.control;
        let agents = &mut self.agents;
        let stage = self
            .commands
            .stage
            .as_mut()
            .expect("admitted Recipe start Stage");
        let cause = CausedBy::Action(front.original.id);
        let meta = TickEventMeta {
            caused_by: Some(&cause),
            ..stage.module_event_metadata()
        };
        let event = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.wrap_tick_domain_event(meta, event, maximum)
                    .map_err(PagedActionError::from)
            })
        })?;
        let id = stage.append_indexed_recipe_start_using(
            control,
            front.original.id,
            event,
            stock,
            |body| {
                control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| agents.route_mailbox_data(body, maximum, ctx))
                })
            },
        )?;
        writes.apply(&mut self.factories, &mut self.agents, &mut self.materials);
        Ok(Some((PublishedActionResult { id, index }, origin)))
    }
}

#[cfg(test)]
#[path = "paged_tick_recipe_tests.rs"]
pub(super) mod tests;

// dark: #8600
#[path = "paged_tick_recipe_followup.rs"]
mod followup;
