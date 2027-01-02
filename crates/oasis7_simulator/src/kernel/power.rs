use super::super::power::{AgentPowerState, ConsumeReason, PlantStatus, PowerEvent};
use super::super::types::{AgentId, FacilityId, ResourceKind};
use super::WorldKernel;
use super::types::WorldEvent;

const FACTORY_KIND_RADIATION_POWER_MK1: &str = "factory.power.radiation.mk1";
const FACTORY_KIND_THERMAL_POWER_MK1: &str = "factory.power.thermal.mk1";
const THERMAL_POWER_FUEL_KIND: &str = "carbon_fuel";
const THERMAL_POWER_FUEL_UNITS_PER_TICK: i64 = 1;

impl WorldKernel {
    /// Process power consumption for all agents (idle consumption).
    /// Returns a list of power events generated.
    pub fn process_power_tick(&mut self) -> Vec<WorldEvent> {
        let mut events = Vec::new();
        let idle_cost = self.config.power.idle_cost_per_tick;
        let power_config = self.config.power.clone();
        let thermal_capacity = self.config.physics.thermal_capacity;
        let thermal_dissipation = self.config.physics.thermal_dissipation;
        let thermal_dissipation_gradient_bps = self.config.physics.thermal_dissipation_gradient_bps;

        let mut pending_power_events = Vec::new();

        for (agent_id, agent) in self.model.agents.iter_mut() {
            if agent.power.is_shutdown() {
                continue;
            }

            let old_state = agent.power.state;
            let consumed = agent.power.consume(idle_cost, &power_config);
            let new_state = agent.power.state;
            let remaining = agent.power.level;
            let thermal_drop = Self::scaled_thermal_dissipation(
                agent.thermal.heat,
                thermal_capacity,
                thermal_dissipation,
                thermal_dissipation_gradient_bps,
            );
            if thermal_drop > 0 {
                agent.thermal.heat = agent.thermal.heat.saturating_sub(thermal_drop);
            }
            if consumed > 0 {
                pending_power_events.push(PowerEvent::PowerConsumed {
                    agent_id: agent_id.clone(),
                    amount: consumed,
                    reason: ConsumeReason::Idle,
                    remaining,
                });
            }

            if old_state != new_state {
                pending_power_events.push(PowerEvent::PowerStateChanged {
                    agent_id: agent_id.clone(),
                    from: old_state,
                    to: new_state,
                    trigger_level: remaining,
                });
            }
        }

        for power_event in pending_power_events {
            let event = self.record_event(super::types::WorldEventKind::Power(power_event));
            events.push(event);
        }

        events
    }

    fn scaled_thermal_dissipation(
        heat: i64,
        thermal_capacity: i64,
        thermal_dissipation: i64,
        thermal_dissipation_gradient_bps: i64,
    ) -> i64 {
        if heat <= 0 || thermal_dissipation <= 0 || thermal_dissipation_gradient_bps <= 0 {
            return 0;
        }

        let reference_heat = thermal_capacity.max(1) as i128;
        let numerator = (thermal_dissipation as i128)
            .saturating_mul(heat as i128)
            .saturating_mul(thermal_dissipation_gradient_bps as i128);
        let denominator = reference_heat.saturating_mul(10_000);
        let scaled = numerator
            .saturating_add(denominator.saturating_sub(1))
            .saturating_div(denominator);
        scaled.clamp(1, i64::MAX as i128) as i64
    }

    /// Process power generation for all power plants.
    /// Returns a list of power events generated.
    pub fn process_power_generation_tick(&mut self) -> Vec<WorldEvent> {
        let mut events = Vec::new();
        let plant_ids: Vec<FacilityId> = self.model.power_plants.keys().cloned().collect();

        for plant_id in plant_ids {
            let (base_output, previous_output, location_id, owner) = {
                let plant = match self.model.power_plants.get_mut(&plant_id) {
                    Some(plant) => plant,
                    None => continue,
                };
                if plant.status != PlantStatus::Running {
                    plant.current_output = 0;
                    continue;
                }
                let previous_output = plant.current_output;
                let output = plant.effective_output();
                (
                    output,
                    previous_output,
                    plant.location_id.clone(),
                    plant.owner.clone(),
                )
            };

            if base_output <= 0 {
                continue;
            }
            let mut output = base_output;

            let factory_kind = self
                .model
                .factories
                .get(&plant_id)
                .map(|factory| factory.kind.as_str());
            let is_radiation_power_factory = factory_kind
                .is_some_and(|kind| kind.eq_ignore_ascii_case(FACTORY_KIND_RADIATION_POWER_MK1));
            let is_thermal_power_factory = factory_kind
                .is_some_and(|kind| kind.eq_ignore_ascii_case(FACTORY_KIND_THERMAL_POWER_MK1));
            if is_radiation_power_factory {
                let Some(location) = self.model.locations.get(&location_id) else {
                    continue;
                };
                let available_radiation = self.radiation_available_at(location.pos).max(0);
                output = output.min(available_radiation);
            }
            if is_thermal_power_factory
                && self.owner_material_balance(&owner, THERMAL_POWER_FUEL_KIND)
                    < THERMAL_POWER_FUEL_UNITS_PER_TICK
            {
                if let Some(plant) = self.model.power_plants.get_mut(&plant_id) {
                    plant.current_output = 0;
                }
                if previous_output > 0 {
                    let stalled_event = PowerEvent::PowerGenerated {
                        plant_id: plant_id.clone(),
                        location_id: location_id.clone(),
                        amount: 0,
                    };
                    events.push(
                        self.record_event(super::types::WorldEventKind::Power(stalled_event)),
                    );
                }
                continue;
            }
            if let Some(plant) = self.model.power_plants.get_mut(&plant_id) {
                plant.current_output = output;
            }
            if output <= 0 {
                continue;
            }

            if self
                .add_to_owner(&owner, ResourceKind::Electricity, output)
                .is_err()
            {
                if let Some(plant) = self.model.power_plants.get_mut(&plant_id) {
                    plant.current_output = 0;
                }
                if previous_output > 0 {
                    let stalled_event = PowerEvent::PowerGenerated {
                        plant_id: plant_id.clone(),
                        location_id: location_id.clone(),
                        amount: 0,
                    };
                    events.push(
                        self.record_event(super::types::WorldEventKind::Power(stalled_event)),
                    );
                }
                continue;
            }
            if is_thermal_power_factory {
                let debited = self.try_debit_owner_material(
                    &owner,
                    THERMAL_POWER_FUEL_KIND,
                    THERMAL_POWER_FUEL_UNITS_PER_TICK,
                );
                debug_assert!(debited, "prechecked thermal carbon_fuel balance must debit");
            }
            let power_event = PowerEvent::PowerGenerated {
                plant_id: plant_id.clone(),
                location_id: location_id.clone(),
                amount: output,
            };
            let event = self.record_event(super::types::WorldEventKind::Power(power_event));
            events.push(event);
        }

        events
    }

    /// Consume power from an agent for a specific reason.
    /// Returns the power event if power was consumed.
    pub fn consume_agent_power(
        &mut self,
        agent_id: &AgentId,
        amount: i64,
        reason: ConsumeReason,
    ) -> Option<WorldEvent> {
        let power_config = self.config.power.clone();

        let (consumed, remaining, old_state, new_state) = {
            let agent = self.model.agents.get_mut(agent_id)?;

            if agent.power.is_shutdown() {
                return None;
            }

            let old_state = agent.power.state;
            let consumed = agent.power.consume(amount, &power_config);
            let new_state = agent.power.state;

            if consumed == 0 {
                return None;
            }

            (consumed, agent.power.level, old_state, new_state)
        };

        let power_event = PowerEvent::PowerConsumed {
            agent_id: agent_id.clone(),
            amount: consumed,
            reason,
            remaining,
        };
        let event = self.record_event(super::types::WorldEventKind::Power(power_event));

        if old_state != new_state {
            let state_event = PowerEvent::PowerStateChanged {
                agent_id: agent_id.clone(),
                from: old_state,
                to: new_state,
                trigger_level: remaining,
            };
            self.record_event(super::types::WorldEventKind::Power(state_event));
        }

        Some(event)
    }

    /// Charge an agent's power.
    /// Returns the power event if power was added.
    pub fn charge_agent_power(&mut self, agent_id: &AgentId, amount: i64) -> Option<WorldEvent> {
        let power_config = self.config.power.clone();

        let (added, new_level, old_state, new_state) = {
            let agent = self.model.agents.get_mut(agent_id)?;

            let old_state = agent.power.state;
            let added = agent.power.charge(amount, &power_config);
            let new_state = agent.power.state;

            if added == 0 {
                return None;
            }

            (added, agent.power.level, old_state, new_state)
        };

        let power_event = PowerEvent::PowerCharged {
            agent_id: agent_id.clone(),
            amount: added,
            new_level,
        };
        let event = self.record_event(super::types::WorldEventKind::Power(power_event));

        if old_state != new_state {
            let state_event = PowerEvent::PowerStateChanged {
                agent_id: agent_id.clone(),
                from: old_state,
                to: new_state,
                trigger_level: new_level,
            };
            self.record_event(super::types::WorldEventKind::Power(state_event));
        }

        Some(event)
    }

    /// Get the power state of an agent.
    pub fn agent_power_state(&self, agent_id: &AgentId) -> Option<AgentPowerState> {
        self.model.agents.get(agent_id).map(|a| a.power.state)
    }

    /// Check if an agent is shut down.
    pub fn is_agent_shutdown(&self, agent_id: &AgentId) -> bool {
        self.model
            .agents
            .get(agent_id)
            .map(|a| a.power.is_shutdown())
            .unwrap_or(false)
    }

    /// Get all shutdown agents.
    pub fn shutdown_agents(&self) -> Vec<AgentId> {
        self.model
            .agents
            .iter()
            .filter(|(_, a)| a.power.is_shutdown())
            .map(|(id, _)| id.clone())
            .collect()
    }

    pub(super) fn power_plant_for_built_factory(
        &self,
        factory_id: &str,
        factory_kind: &str,
        location_id: &str,
        owner: &super::super::types::ResourceOwner,
    ) -> Option<super::super::power::PowerPlant> {
        let capacity_per_tick =
            if factory_kind.eq_ignore_ascii_case(FACTORY_KIND_RADIATION_POWER_MK1) {
                self.config.economy.radiation_power_plant_output_per_tick
            } else if factory_kind.eq_ignore_ascii_case(FACTORY_KIND_THERMAL_POWER_MK1) {
                self.config
                    .economy
                    .radiation_power_plant_output_per_tick
                    .saturating_mul(2)
            } else {
                return None;
            };
        Some(super::super::power::PowerPlant {
            id: factory_id.to_string(),
            location_id: location_id.to_string(),
            owner: owner.clone(),
            capacity_per_tick,
            current_output: 0,
            fuel_cost_per_pu: 0,
            maintenance_cost: 0,
            status: PlantStatus::Running,
            efficiency: 1.0,
            degradation: 0.0,
        })
    }

    pub(super) fn owner_material_key(owner: &super::super::types::ResourceOwner) -> String {
        match owner {
            super::super::types::ResourceOwner::Agent { agent_id } => format!("agent:{agent_id}"),
            super::super::types::ResourceOwner::Location { location_id } => {
                format!("location:{location_id}")
            }
        }
    }

    pub fn owner_material_balance(
        &self,
        owner: &super::super::types::ResourceOwner,
        kind: &str,
    ) -> i64 {
        let key = Self::owner_material_key(owner);
        self.model
            .owner_materials
            .get(&key)
            .and_then(|row| row.get(kind))
            .copied()
            .unwrap_or(0)
    }

    pub(super) fn try_credit_owner_material(
        &mut self,
        owner: &super::super::types::ResourceOwner,
        kind: &str,
        amount: i64,
    ) -> bool {
        if amount <= 0 {
            return amount == 0;
        }
        let current = self.owner_material_balance(owner, kind);
        let Some(next) = current.checked_add(amount) else {
            return false;
        };
        let key = Self::owner_material_key(owner);
        self.model
            .owner_materials
            .entry(key)
            .or_default()
            .insert(kind.to_string(), next);
        true
    }

    pub(super) fn try_debit_owner_material(
        &mut self,
        owner: &super::super::types::ResourceOwner,
        kind: &str,
        amount: i64,
    ) -> bool {
        if amount <= 0 {
            return amount == 0;
        }
        let current = self.owner_material_balance(owner, kind);
        if current < amount {
            return false;
        }
        let next = current - amount;
        let key = Self::owner_material_key(owner);
        if let Some(row) = self.model.owner_materials.get_mut(&key) {
            if next == 0 {
                row.remove(kind);
            } else {
                row.insert(kind.to_string(), next);
            }
            if row.is_empty() {
                self.model.owner_materials.remove(&key);
            }
        }
        true
    }

    pub(super) fn is_thermal_power_plant_id(&self, plant_id: &str) -> bool {
        self.model.factories.get(plant_id).is_some_and(|factory| {
            factory
                .kind
                .eq_ignore_ascii_case(FACTORY_KIND_THERMAL_POWER_MK1)
        })
    }

    pub fn seed_location_deposit(&mut self, location_id: &str, kind: &str, amount: i64) -> bool {
        let site_owner = super::super::types::ResourceOwner::Location {
            location_id: location_id.to_string(),
        };
        self.try_credit_owner_material(&site_owner, kind, amount)
    }

    pub(super) fn check_recipe_deposit_and_fuel_headroom(
        &self,
        owner: &super::super::types::ResourceOwner,
        location_id: &str,
        deposit_input: Option<(&'static str, i64)>,
        batches: i64,
        finished_product_id: &str,
        finished_product_units: i64,
    ) -> Result<Option<(&'static str, i64)>, crate::RejectReason> {
        use super::super::types::ResourceOwner;
        use crate::RejectReason;
        let deposit_debit = if let Some((deposit_kind, per_batch)) = deposit_input {
            let required = per_batch
                .checked_mul(batches)
                .ok_or(RejectReason::InvalidAmount { amount: batches })?;
            let site_owner = ResourceOwner::Location {
                location_id: location_id.to_string(),
            };
            let available = self.owner_material_balance(&site_owner, deposit_kind);
            if available < required {
                return Err(RejectReason::RuleDenied {
                    notes: vec![format!(
                        "insufficient {deposit_kind} deposit at {location_id}: need {required}, have {available}"
                    )],
                });
            }
            Some((deposit_kind, required))
        } else {
            None
        };
        if finished_product_id == "carbon_fuel"
            && finished_product_units > 0
            && self
                .owner_material_balance(owner, "carbon_fuel")
                .checked_add(finished_product_units)
                .is_none()
        {
            return Err(RejectReason::InvalidAmount {
                amount: finished_product_units,
            });
        }
        Ok(deposit_debit)
    }

    pub(super) fn replay_recipe_deposit_and_fuel(
        &mut self,
        owner: &super::super::types::ResourceOwner,
        location_id: &str,
        recipe_id: &str,
        batches: i64,
        finished_product_id: &str,
        finished_product_units: i64,
    ) -> Result<(), super::super::persist_error::PersistError> {
        use super::super::persist_error::PersistError;
        use super::super::types::ResourceOwner;
        let normalized_recipe_id = recipe_id.trim().to_ascii_lowercase();
        if let Some((deposit_kind, deposit_per_batch)) = match normalized_recipe_id.as_str() {
            "recipe.miner.extract_iron_ore" => Some(("fragment_iron_vein", 4_i64)),
            "recipe.miner.extract_copper_ore" => Some(("fragment_copper_vein", 3_i64)),
            "recipe.miner.extract_carbon_fuel" => Some(("fragment_carbon_vein", 3_i64)),
            "recipe.miner.extract_silicate_ore" => Some(("fragment_silicate_vein", 1_i64)),
            _ => None,
        } {
            let Some(required_deposit) = deposit_per_batch.checked_mul(batches) else {
                return Err(PersistError::ReplayConflict {
                    message: format!("deposit requirement overflow during replay: {recipe_id}"),
                });
            };
            let site_owner = ResourceOwner::Location {
                location_id: location_id.to_string(),
            };
            if !self.try_debit_owner_material(&site_owner, deposit_kind, required_deposit) {
                return Err(PersistError::ReplayConflict {
                    message: format!(
                        "insufficient {deposit_kind} deposit during recipe replay: {recipe_id}"
                    ),
                });
            }
        }
        if finished_product_id == "carbon_fuel"
            && finished_product_units > 0
            && !self.try_credit_owner_material(owner, "carbon_fuel", finished_product_units)
        {
            return Err(PersistError::ReplayConflict {
                message: "carbon_fuel overflow during recipe replay".to_string(),
            });
        }
        Ok(())
    }
}
