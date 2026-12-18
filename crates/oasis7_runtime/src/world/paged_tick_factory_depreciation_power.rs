//! Periodic M4 power plant `owner Electricity` settlement on `TickFrame` depreciation events.

use super::*;
use crate::world::capability_authorization_command_stage::TrustedCommandStage;
use crate::world::capability_authorization_command_stage::module_charge::NativeActorStock;
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_agent_api::world_quote::power_plant_generation_profile_for_spec;
use oasis7_world_state::{
    PowerPlantTickSettlementOutcome, plan_power_plant_periodic_settlement_from_parts,
};

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Update private candidate fields from an admitted depreciation body.
    /// The enclosing private prologue owns event admission and routing.
    pub(in super::super) fn contribute_factory_depreciation_fields(
        &mut self,
        body: &crate::DomainEvent,
        maximum: usize,
    ) -> Result<bool, PagedActionError> {
        self.contribute_factory_depreciation_fields_with_stage(None, body, maximum)
    }

    pub(super) fn contribute_factory_depreciation_fields_with_stage(
        &mut self,
        stage: Option<&mut TrustedCommandStage<'_>>,
        body: &crate::DomainEvent,
        maximum: usize,
    ) -> Result<bool, PagedActionError> {
        let world = self.agents.projection_base();
        let tick_now = self.clock.time();
        let agents = &self.agents;
        let factories = &self.factories;
        let materials = &mut self.materials;
        let (normalization, durability, fuel_edit, actor_edit) =
            self.control.with_io(move |tx, _, _, ctx| {
                tx.contribute(move |_| {
                    ctx.contribute(move |ctx| {
                        ctx.charge_work(1, 0)?;
                        if !factories.projection_base_matches(&world.state)
                            || !materials.projection_base_matches(&world.state)
                        {
                            return Err(PagedActionError::Invalid("tick factory candidate source"));
                        }
                        let mut fuel_edit = None;
                        let mut actor_edit = None;
                        let mut stage_credit: Option<(String, i64)> = None;
                        if let crate::DomainEvent::FactoryDurabilityChanged {
                            factory_id,
                            previous_durability_ppm,
                            durability_ppm,
                            reason,
                        } = body
                            && let Some(read) = factories.read(factory_id, ctx)?
                            && read.production_status() != crate::FactoryProductionStatus::Paused
                            && let Some(profile) =
                                power_plant_generation_profile_for_spec(&read.factory().spec)
                        {
                            let owner_id = read.factory().builder_agent_id.as_str();
                            let current_owner_electricity = if let Some(s) = stage.as_deref()
                                && let Some(v) = s.supply_power(owner_id, ctx)?
                            {
                                Some(v)
                            } else {
                                agents.latest_actor_stock(
                                    owner_id,
                                    ResourceKind::Electricity,
                                    ctx,
                                )?
                            };
                            let current_fuel_available = match &profile.fuel_input_per_tick {
                                Some(fuel) => materials.build_balance(
                                    &read.factory().input_ledger,
                                    fuel.kind.as_str(),
                                    ctx,
                                )?,
                                None => 0,
                            };
                            let mut outcome = plan_power_plant_periodic_settlement_from_parts(
                                read.factory(),
                                read.durability_ppm(),
                                *previous_durability_ppm,
                                *durability_ppm,
                                reason,
                                current_owner_electricity,
                                current_fuel_available,
                            );
                            if let PowerPlantTickSettlementOutcome::Credited(mut credit) = outcome
                                && let Some(spatial) =
                                    super::super::spatial_beacon::BudgetedSpatialPhysics::decode_from_state(
                                        &world.state,
                                        true,
                                        maximum,
                                        ctx,
                                    )?
                            {
                                let attenuated = spatial.attenuate_power(
                                    &read.factory().site_id,
                                    credit.electricity_credited,
                                    tick_now,
                                    ctx,
                                )?;
                                outcome = match oasis7_agent_api::world_resource::checked_resource_add_v1(
                                    ResourceKind::Electricity,
                                    credit.electricity_before,
                                    attenuated,
                                ) {
                                    Ok(after) => {
                                        credit.electricity_credited = attenuated;
                                        credit.electricity_after = after;
                                        PowerPlantTickSettlementOutcome::Credited(credit)
                                    }
                                    Err(_) => {
                                        PowerPlantTickSettlementOutcome::StalledElectricityOverflow {
                                            owner_agent_id: credit.owner_agent_id,
                                            electricity_before: credit.electricity_before,
                                            attempted_credit: attenuated,
                                        }
                                    }
                                };
                            }
                            if let PowerPlantTickSettlementOutcome::Credited(credit) = outcome {
                                if let Some(debit) = &credit.fuel_debit {
                                    fuel_edit = Some(materials.prepare_transit_materials(
                                        [
                                            Some((
                                                &debit.ledger,
                                                debit.material_kind.as_str(),
                                                debit.balance_after,
                                            )),
                                            None,
                                        ],
                                        ctx,
                                    )?);
                                }
                                actor_edit = Some(agents.prepare_actor_stock(
                                    owner_id,
                                    Some((ResourceKind::Electricity, credit.electricity_after)),
                                    None,
                                    ctx,
                                )?);
                                stage_credit =
                                    Some((credit.owner_agent_id, credit.electricity_after));
                            }
                        }
                        // A missing Factory still normalizes materials. Prepare both
                        // before the control contribution's last cancellation poll.
                        let normalization =
                            materials.prepare_factory_depreciation_body(body, maximum, ctx)?;
                        let durability = factories.prepare_durability_event(body, ctx)?;
                        if durability.is_some()
                            && let (Some(stage_mut), Some((owner_id, amount))) =
                                (stage, stage_credit.as_ref())
                        {
                            let stock = agents
                                .resources(owner_id.as_str(), ctx)?
                                .ok_or_else(invalid)?;
                            let data = agents.actor_stock_override(
                                owner_id.as_str(),
                                ResourceKind::Data,
                                ctx,
                            )?;
                            let last_active = agents
                                .read(owner_id.as_str(), ctx)?
                                .ok_or_else(invalid)?
                                .last_active();
                            stage_mut.apply_supply_power(
                                NativeActorStock {
                                    id: owner_id.as_str(),
                                    stock,
                                    kind: ResourceKind::Electricity,
                                    amount: *amount,
                                    other_edit: data.map(|v| (ResourceKind::Data, v)),
                                    last_active,
                                },
                                maximum,
                                ctx,
                            )?;
                        }
                        Ok((normalization, durability, fuel_edit, actor_edit))
                    })
                })
            })?;
        let changed = durability.is_some();
        if let Some(durability) = durability {
            durability.apply(&mut self.factories);
        }
        normalization.apply();
        if let Some(fuel) = fuel_edit {
            fuel.apply(&mut self.materials);
        }
        if let Some(actor) = actor_edit {
            actor.apply(&mut self.agents);
        }
        Ok(changed)
    }
}
