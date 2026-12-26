use super::World;
use crate::world::{
    event_processing::{
        RecipeResourceRead,
        action_to_event_economy::action_to_event_economy_support::{
            governance_tax_bps_for_material_quotes, merge_recipe_consume_with_maintenance_sink,
            resolve_recipe_bottleneck_tags,
        },
    },
    logistics::material_transit_loss_bps_for_kind,
};
use crate::{
    Action, ActionId, DomainEvent, IndustryStage, MaterialLedgerId, MaterialStack, RecipeProfileV1,
    RejectReason, WorldError, WorldEventBody,
};
use oasis7_agent_api::FactoryProfileV1;
use oasis7_agent_api::world_action::{OutputContainerFull, ResourceKind};
pub(crate) use oasis7_runtime_paged_domain_steps::domains::industrial::recipe_schedule_admission::*;
use oasis7_world_state::state::{LogisticsPathAuthorityV1, RecipePathError, RecipePathSource};

struct Hot<'a>(&'a World, Option<RecipeResourceRead<'a>>);

impl<'a> RecipePathSource<'a> for Hot<'a> {
    type Error = WorldError;
    type Reservation = ();

    fn charge_work(&mut self, _: u64, _: u64) -> Result<(), Self::Error> {
        Ok(())
    }
    fn reserve(&mut self, _: usize) -> Result<(), Self::Error> {
        Ok(())
    }
    fn path(&mut self, id: &str) -> Result<Option<&'a LogisticsPathAuthorityV1>, Self::Error> {
        Ok(self.0.state.completed_logistics_paths.get(id))
    }
}

impl<'a> RecipeRead<'a> for Hot<'a> {
    fn actor_exists(&mut self, id: &str) -> Result<bool, Self::Error> {
        Ok(self.0.state.agents.contains_key(id))
    }
    fn has_unbuilt_pioneer_lease(&mut self, id: &str) -> Result<bool, Self::Error> {
        Ok(self.0.state.has_unbuilt_pioneer_lease(id))
    }
    fn factory(&mut self, id: &str) -> Result<Option<RecipeFactory<'a>>, Self::Error> {
        Ok(self.0.state.factories.get(id).map(|factory| RecipeFactory {
            site_id: &factory.site_id,
            builder: &factory.builder_agent_id,
            slots: self.0.state.effective_factory_concurrent_job_slots(id),
            durability_ppm: factory.durability_ppm,
            tags: &factory.spec.tags,
            input: &factory.input_ledger,
            output: &factory.output_ledger,
        }))
    }
    fn factory_profile(&mut self, id: &str) -> Result<Option<&'a FactoryProfileV1>, Self::Error> {
        Ok(self.0.state.factory_profiles.get(id))
    }
    fn pending_jobs(&mut self, id: &str) -> Result<usize, Self::Error> {
        Ok(self
            .0
            .state
            .pending_recipe_jobs
            .values()
            .filter(|job| job.factory_id == id)
            .count())
    }
    fn validator(&mut self, kind: &str) -> Result<Option<(&'a str, &'a str)>, Self::Error> {
        let Some(module) = self.0.resolve_product_module_for_stack_ref(kind) else {
            return Ok(None);
        };
        let manifest = self.0.active_module_manifest(module)?;
        Ok(Some((module, manifest.wasm_hash.as_str())))
    }
    fn stage(&mut self) -> Result<IndustryStage, Self::Error> {
        Ok(self.0.state.industry_progress.stage)
    }
    fn profile(&mut self, id: &str) -> Result<Option<&'a RecipeProfileV1>, Self::Error> {
        Ok(self.0.recipe_profile(id))
    }
    fn route(&mut self, id: &str) -> Result<Option<(&'a MaterialLedgerId, &'a str)>, Self::Error> {
        Ok(self
            .0
            .state
            .logistics_routes
            .get(id)
            .map(|route| (&route.to_ledger, route.kind.as_str())))
    }
    fn completed_route(&mut self, id: &str) -> Result<bool, Self::Error> {
        Ok(self.0.state.completed_logistics_route_ids.contains(id))
    }
    fn balance(&mut self, ledger: &MaterialLedgerId, kind: &str) -> Result<i64, Self::Error> {
        Ok(self.0.ledger_material_balance(ledger, kind))
    }
    fn electricity(&mut self, actor: &str) -> Result<i64, Self::Error> {
        Ok(self.0.state.agents.get(actor).map_or(0, |cell| {
            self.1
                .filter(|preview| preview.agent_id == actor)
                .map_or(&cell.state.resources, |preview| preview.resources)
                .get(ResourceKind::Electricity)
        }))
    }
    fn market_loss_bps(&mut self, kind: &str) -> Result<i64, Self::Error> {
        Ok(material_transit_loss_bps_for_kind(self.0, kind))
    }
    fn market_tax_bps(&mut self) -> Result<u16, Self::Error> {
        Ok(governance_tax_bps_for_material_quotes(
            &self.0.state.gameplay_policy,
        ))
    }
    fn product_stage(&mut self, id: &str) -> Result<Option<(&'a str, &'a str)>, Self::Error> {
        Ok(self
            .0
            .product_profile(id)
            .map(|profile| (profile.product_id.as_str(), profile.unlock_stage.as_str())))
    }
    fn scale_mining_output(
        &mut self,
        s: &str,
        r: &str,
        k: &str,
        a: i64,
    ) -> Result<i64, Self::Error> {
        Ok(self.0.state.scale_site_mining_output_amount(s, r, k, a))
    }
    fn output_container_capacity(
        &mut self,
        factory_id: &str,
        site_id: &str,
        recipe_id: &str,
        produce: &[MaterialStack],
        byproducts: &[MaterialStack],
    ) -> Result<Result<(), Box<OutputContainerFull>>, Self::Error> {
        if !self.0.state.has_factory_output_container_spec(factory_id) {
            return Ok(Ok(()));
        }
        let scaled = self.0.state.has_spatial_beacon_registry().then(|| {
            self.0
                .evaluate_site_mining_recipe_output(site_id, recipe_id, produce)
        });
        let eff = scaled.as_deref().unwrap_or(produce);
        Ok(self
            .0
            .state
            .check_factory_output_container_capacity(factory_id, eff, byproducts))
    }
}

pub(crate) fn schedule_hot(
    world: &World,
    action_id: ActionId,
    action: &Action,
    recipe_resources: Option<RecipeResourceRead<'_>>,
    from_module_resolution: bool,
) -> Result<WorldEventBody, WorldError> {
    let request = RecipeRequest::from_action(action).expect("matched ScheduleRecipe action");
    let mut read = Hot(world, recipe_resources);
    let gate = match gate(request, &mut read)? {
        Ok(gate) => gate,
        Err(reason) => {
            return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                action_id,
                reason: reason.hot_reason(request),
            }));
        }
    };
    let factory = gate.factory;
    let recipe_profile = gate.profile;
    let RecipeRequest {
        actor: requester_agent_id,
        factory: factory_id,
        recipe: recipe_id,
        plan,
        ..
    } = request;
    let (power_required, duration_ticks) = effective_execution_terms(
        request,
        &gate,
        RecipeScheduleOrigin {
            is_emergency_power: recipe_resources.is_some(),
            from_module_resolution,
        },
    );
    let effective_produce = if world.state.has_spatial_beacon_registry()
        && plan.produce.iter().any(|s| {
            s.amount > 0
                && (crate::WorldState::is_site_mining_ore_kind(&s.kind)
                    || recipe_id.contains("miner.extract_"))
        }) {
        world.evaluate_site_mining_recipe_output(factory.site_id, recipe_id, &plan.produce)
    } else {
        plan.produce.clone()
    };
    let effective_consume =
        merge_recipe_consume_with_maintenance_sink(world, &plan.consume, &effective_produce);
    // Both direct and module-backed new submissions are
    // site-bound. Historical RecipeStarted events remain
    // reducer-compatible through their persisted ledgers.
    let consume_ledger = factory.input;
    let bound = match logistics::bindings(request, consume_ledger, &effective_consume, &mut read)? {
        Ok(bound) => bound,
        Err(reason) => return Ok(reject_rule(action_id, reason)),
    };
    match bound.verify(consume_ledger, &effective_consume, &mut read) {
        Ok(()) => {}
        Err(RecipePathError::Source(error)) => return Err(error),
        Err(RecipePathError::Capacity) => {
            return Ok(reject_rule(
                action_id,
                "recipe path allocation capacity overflow",
            ));
        }
        Err(RecipePathError::Rejected(reason)) => return Ok(reject_rule(action_id, reason)),
    }
    if let Err(reason) = resources(factory, &effective_consume, power_required, &mut read)? {
        return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
            action_id,
            reason: reason.hot_reason(),
        }));
    }
    let quotes = market_quotes(factory, &effective_consume, &mut read)?;
    let bottleneck_tags = resolve_recipe_bottleneck_tags(recipe_profile, &effective_consume);
    // The selected ledger is always the preferred site in ordinary admission.
    let ready_at = world.state.time.saturating_add(duration_ticks as u64);
    Ok(WorldEventBody::Domain(DomainEvent::RecipeStarted {
        emergency_power_obligation: None,
        committed_recipe_origin: None,
        job_id: action_id,
        requester_agent_id: requester_agent_id.to_owned(),
        factory_id: factory_id.to_owned(),
        recipe_id: recipe_id.to_owned(),
        accepted_batches: plan.accepted_batches,
        consume: effective_consume,
        produce: effective_produce,
        byproducts: plan.byproducts.clone(),
        power_required,
        power_owner_agent_id: Some(factory.builder.to_owned()),
        duration_ticks,
        consume_ledger: consume_ledger.clone(),
        output_ledger: factory.output.clone(),
        bottleneck_tags,
        market_quotes: quotes.rows,
        logistics_route_ids: bound.routes,
        logistics_path_ids: bound.paths,
        ready_at,
    }))
}

fn reject_rule(action_id: ActionId, note: impl std::fmt::Display) -> WorldEventBody {
    WorldEventBody::Domain(DomainEvent::ActionRejected {
        action_id,
        reason: RejectReason::RuleDenied {
            notes: vec![note.to_string()],
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_world_state::world::pure_helpers::recipe_preferred_tags_compatible;

    #[test]
    fn borrowed_factory_tags_keep_the_original_any_normalized_match() {
        let world = World::new();
        let mut hot = Hot(&world, None);
        for (preferred, installed) in [
            (vec![], vec!["irrelevant"]),
            (vec![" ", "\t"], vec![" "]),
            (vec!["wrong", " CORE "], vec!["core"]),
            (vec!["wrong", " core "], vec!["engine"]),
            (vec!["Ü"], vec!["ü"]),
        ] {
            let preferred = preferred.into_iter().map(str::to_owned).collect::<Vec<_>>();
            let installed = installed.into_iter().map(str::to_owned).collect::<Vec<_>>();
            assert_eq!(
                preferred_tags_match(&preferred, &installed, &mut hot).unwrap(),
                recipe_preferred_tags_compatible(&preferred, &installed),
            );
        }
    }
}
