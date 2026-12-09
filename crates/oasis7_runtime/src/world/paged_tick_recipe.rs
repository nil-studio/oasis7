//! Ordinary recipe replay and paid latest-row installation.
use super::{
    FrontData, TickFrame,
    agents::{AgentRows, PreparedBuildActor, pay_lookup},
    factories::FactoryRows,
    material_transit::TransitRows,
    materials::{MaterialRows, PreparedBuildMaterials},
    recipe_rows::{PreparedRecipeRows, invalid, pay_id_lookup},
};
use crate::world::{
    effect_event_stage::StageError, paged_actions::PagedActionError, paid_diagnostic,
};
use crate::{ActionId, DomainEvent, MaterialLedgerId, WorldError, WorldTime};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_world_state::{
    control_page_cbor::{ControlPageContext, OwnedTickDomainEvent},
    state::{
        LogisticsPathAuthorityV1, RecipePathSource,
        industry_transition::recipe_start::{
            RecipeStart, RecipeStartError, RecipeStartFactory, RecipeStartSource, plan_recipe_start,
        },
    },
};

type Result<T> = std::result::Result<T, PagedActionError>;

#[path = "paged_tick_recipe_native.rs"]
mod native;

struct Replay<'rows, 'base, 'work, 'ctx, C> {
    factories: &'rows FactoryRows<'base>,
    agents: &'rows AgentRows<'base>,
    materials: &'rows MaterialRows<'base>,
    transit: &'rows TransitRows<'base>,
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
        if self.factories.recipes.pending(id, self.ctx)?.is_some() {
            return Ok(true);
        }
        let rows = &self.factories.base.state.pending_recipe_jobs;
        pay_id_lookup(rows.len(), self.ctx)?;
        Ok(rows.contains_key(&id))
    }

    fn settled_job(&mut self, id: ActionId) -> Result<bool> {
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
                recipe_slots: row.spec.recipe_slots,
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
            Ok(Some(self.agents.build_actor_electricity(id, self.ctx)?))
        } else {
            Ok(None)
        }
    }

    fn material_balance(&mut self, ledger: &MaterialLedgerId, kind: &str) -> Result<i64> {
        self.materials.build_balance(ledger, kind, self.ctx)
    }
}

struct RecipeWrites {
    material: PreparedBuildMaterials,
    actor: PreparedBuildActor,
    rows: PreparedRecipeRows,
}

impl RecipeWrites {
    fn apply(
        self,
        factories: &mut FactoryRows<'_>,
        agents: &mut AgentRows<'_>,
        materials: &mut MaterialRows<'_>,
    ) {
        self.material.apply(materials);
        self.actor.apply(agents);
        self.rows.apply(&mut factories.recipes);
    }
}

fn prepare_replay<C: FnMut() -> bool>(
    event: &DomainEvent,
    now: WorldTime,
    maximum: usize,
    mut view: Replay<'_, '_, '_, '_, C>,
) -> Result<Option<RecipeWrites>> {
    let Some(started) = RecipeStart::from_event(event) else {
        return Ok(None);
    };
    view.factories.qualify(view.ctx)?;
    let plan = match plan_recipe_start(started, now, &mut view) {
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
    let actor = view.agents.prepare_build_actor(
        plan.payer,
        Some(plan.electricity),
        plan.started_at,
        view.ctx,
    )?;
    let rows = view.factories.recipes.prepare(&plan, maximum, view.ctx)?;
    Ok(Some(RecipeWrites {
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
    // dark: #8600
    pub(super) fn contribute_schedule_recipe(
        &mut self,
        front: &FrontData,
        maximum: usize,
        admit: impl FnOnce(&OwnedTickDomainEvent, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        let now = self.clock.time();
        let prepared = self.contribute(|ctx| {
            ctx.charge_work(1, size_of::<crate::ActionEnvelope>() as u64)?;
            if !front.original.uses_budget(ctx.memory_budget()) {
                return Err(invalid());
            }
            let Some(request) = crate::world::recipe_schedule_admission::RecipeRequest::from_action(
                &front.original.action,
            ) else {
                return Ok(None);
            };
            self.factories.qualify(ctx)?;
            let mut read = Replay {
                factories: &self.factories,
                agents: &self.agents,
                materials: &self.materials,
                transit: &self.transit,
                maximum,
                ctx,
            };
            let event = native::event(&front.original, request, now, maximum, &mut read)?;
            let writes = prepare_replay(event.value(), now, maximum, read)?;
            Ok(admit(&event, ctx)?.then_some((event, writes)))
        })?;
        let Some((event, writes)) = prepared else {
            return Ok(None);
        };
        if let Some(writes) = writes {
            writes.apply(&mut self.factories, &mut self.agents, &mut self.materials);
        }
        Ok(Some(event))
    }
}

#[cfg(test)]
#[path = "paged_tick_recipe_tests.rs"]
mod tests;
