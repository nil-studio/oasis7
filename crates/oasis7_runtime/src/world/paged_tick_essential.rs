//! A restricted power debit never writes the builder's personal stock.
use super::super::build_factory::MapGrowth;
use super::*;
use crate::world::recipe_schedule_admission::{RecipeRead, RecipeRequest};
use oasis7_world_state::{
    state::industry_transition::batch_durability::resolve_borrowed_recipe_pacing_params,
    world_rules::{invalid as denied, need_key},
};
use std::collections::BTreeMap;

#[derive(Default)]
pub(in super::super) struct PowerRows {
    pub(in super::super) values: BTreeMap<String, i64>,
    nodes: Option<MemoryReservation>,
    keys: Option<MemoryReservation>,
}
pub(super) struct Debit {
    key: String,
    remaining: i64,
    nodes: MapGrowth,
    key_fee: MemoryReservation,
    pub(super) binding: String,
    _binding_fee: MemoryReservation,
}
impl Debit {
    pub(super) fn apply(self, rows: &mut PowerRows) {
        self.nodes.apply(&mut rows.nodes);
        if rows.values.insert(self.key, self.remaining).is_none() {
            let mut fee = self.key_fee;
            if let Some(previous) = &mut rows.keys {
                previous
                    .merge(&mut fee)
                    .expect("same restricted balance pool");
            } else {
                rows.keys = Some(fee);
            }
        }
    }
}
fn charge_service<C: FnMut() -> bool>(
    service: &oasis7_agent_api::world_action::EmergencyServiceRegistrationV1,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    for value in [
        &service.obligation_id,
        &service.beneficiary_id,
        &service.controller_id,
        &service.region_id,
        &service.location_id,
        &service.source_ref,
    ]
    .into_iter()
    .chain(&service.recipe_ids)
    {
        ctx.charge_work(8, 8 * value.len() as u64)?;
    }
    Ok(())
}
pub(super) fn prepare<C: FnMut() -> bool>(
    envelope: &ActionEnvelope,
    now: u64,
    maximum: usize,
    read: &mut Replay<'_, '_, '_, '_, C>,
) -> Result<(OwnedTickDomainEvent, Option<Debit>)> {
    let crate::Action::ScheduleEssentialRecipe {
        requester_agent_id: actor,
        factory_id: factory,
        recipe_id: recipe,
        batches,
        obligation_id: id,
    } = &envelope.action
    else {
        return Err(invalid());
    };
    let pacing = {
        let recipe_profile = RecipeRead::profile(read, recipe)?;
        let factory_profile = RecipeRead::factory_profile(read, factory)?;
        let factory_row = RecipeRead::factory(read, factory)?;
        let tags = factory_row.map_or(&[][..], |row| row.tags);
        let durability_ppm = factory_row.map_or(
            oasis7_agent_api::world_quote::FACTORY_DURABILITY_MAX_PPM,
            |row| row.durability_ppm,
        );
        resolve_borrowed_recipe_pacing_params(
            recipe,
            recipe_profile,
            factory_profile,
            tags,
            durability_ppm,
        )
    };
    let ctx = &mut *read.ctx;
    let world = read.factories.base;
    let state = &world.state;
    let rows = &read.factories.recipes.power;
    let mut scratch = ctx.memory_budget().reserve(1024, MemoryClass::Ordinary)?;
    macro_rules! reject {
        ($error:expr) => {
            return Ok((
                native::reject(envelope.id, format_args!("{:?}", $error), maximum, ctx)?,
                None,
            ))
        };
    }
    let plan = oasis7_agent_api::world_quote::builtin_paced_recipe_plan_with_work_v1(
        recipe,
        *batches,
        pacing,
        &mut |n, bytes, heap| {
            ctx.charge_work(n, bytes as u64)?;
            if heap > 0 {
                let mut fee = ctx.memory_budget().reserve(heap, MemoryClass::Ordinary)?;
                scratch.merge(&mut fee).map_err(|_| invalid())?;
            }
            Ok::<_, PagedActionError>(())
        },
    )?;
    let Some(plan) = plan else {
        reject!(denied("unsupported_essential_recipe"));
    };
    let Some(supply) = read
        .supply
        .or_else(|| state.world_rules.as_ref().map(|r| &r.emergency_supply))
    else {
        reject!(denied("resource_blocked"));
    };

    let (binding, fee) = super::super::organization_deposit_action::paid_binding(world, ctx)?;
    let (Some(binding), Some(binding_fee)) = (binding, fee) else {
        reject!(denied("emergency_supply_world_binding_mismatch"));
    };
    if supply.world_id.as_ref() != Some(&binding) {
        reject!(denied("emergency_supply_world_binding_mismatch"));
    }
    pay_lookup(supply.minimum_services.len(), id, ctx)?;
    pay_lookup(supply.services.len(), id, ctx)?;
    let Some(source) = supply.minimum_services.get(id) else {
        reject!(denied("need_source_unverifiable"));
    };
    let Some(service) = supply.services.get(id) else {
        reject!(denied("need_source_unverifiable"));
    };
    charge_service(service, ctx)?;
    charge_service(&source.registration, ctx)?;
    let owner =
        state.resolved_agent_owner_view_with(actor, &mut |n, bytes| ctx.charge_work(n, bytes))?;
    if let Some(owner) = owner {
        let bytes = owner.player_id.len()
            + owner.source_id.formatted_len().ok_or_else(invalid)?
            + owner.primary_agent_id.len();
        ctx.charge_work(6, 6 * bytes as u64)?;
    }
    for blocked in &state.gameplay_policy.blocked_agents {
        ctx.charge_work(2, (actor.len() + blocked.len()) as u64)?;
    }
    pay_lookup(state.agent_location_authorities.len(), actor, ctx)?;
    pay_lookup(state.location_anchors.len(), &service.location_id, ctx)?;
    ctx.charge_work(8, (actor.len() * 4 + id.len() * 4) as u64)?;
    let mut strings = ctx
        .memory_budget()
        .reserve(actor.len() + id.len() + 128, MemoryClass::Ordinary)?;
    scratch.merge(&mut strings).map_err(|_| invalid())?;
    pay_lookup(supply.minimum_services.len(), id, ctx)?;
    pay_lookup(supply.services.len(), id, ctx)?;
    pay_lookup(supply.services.len(), id, ctx)?;
    if let Err(error) = supply.check_consumption_at(
        state,
        actor,
        id,
        now,
        owner,
        read.location
            .or_else(|| state.agent_location_authorities.get(actor)),
    ) {
        reject!(error);
    }
    let lookup = need_key(id, now / 60 * 60);
    pay_lookup(rows.values.len(), &lookup, ctx)?;
    pay_lookup(supply.restricted_power.len(), &lookup, ctx)?;
    pay_lookup(service.recipe_ids.len(), recipe, ctx)?;
    let latest = rows.values.get(&lookup).copied();
    let key_fee = ctx
        .memory_budget()
        .reserve(lookup.len(), MemoryClass::Ordinary)?;
    let (key, remaining) =
        match supply.consumption_balance(actor, id, recipe, now, plan.power_required, latest) {
            Ok(value) => value,
            Err(error) => reject!(error),
        };
    if read.agents.read(actor, ctx)?.is_none() {
        reject!(denied("actor_not_found"));
    }
    let count = rows
        .values
        .len()
        .checked_add(usize::from(latest.is_none()))
        .ok_or_else(invalid)?;
    let nodes = MapGrowth::prepare::<String, i64, _>(count, rows.nodes.as_ref(), ctx)?;
    let request = RecipeRequest {
        actor,
        factory,
        recipe,
        plan: &plan,
        route_ids: &[],
        path_ids: &[],
    };
    let mut preview = Replay {
        supply: read.supply,
        location: read.location,
        policy: read.policy,
        factories: read.factories,
        agents: read.agents,
        organization: read.organization,
        materials: read.materials,
        transit: read.transit,
        modules: read.modules,
        stock: read.stock,
        maximum,
        ctx: read.ctx,
        preview: Some((actor, plan.power_required)),
    };
    let event = native::event(envelope, request, now, maximum, &mut preview)?;
    if !matches!(event.value(), DomainEvent::RecipeStarted { .. }) {
        return Ok((event, None));
    }
    if read
        .factories
        .read(factory, read.ctx)?
        .is_none_or(|row| row.factory().site_location_id.as_ref() != Some(&service.location_id))
    {
        let (reason, fee) = paid_diagnostic::prepare(
            format_args!("essential_recipe_location_mismatch"),
            size_of::<WorldError>(),
            maximum,
            "essential recipe replay",
            read.ctx,
        )?;
        return Err(StageError::PaidWorld {
            error: WorldError::ResourceBalanceInvalid { reason },
            _fee: fee,
        }
        .into());
    }
    Ok((
        event,
        Some(Debit {
            key,
            remaining,
            nodes,
            key_fee,
            binding,
            _binding_fee: binding_fee,
        }),
    ))
}
