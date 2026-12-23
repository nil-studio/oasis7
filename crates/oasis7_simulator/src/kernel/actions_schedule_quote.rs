use super::*;

/// Resource estimates only; this value grants no action admission or execution authority.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecipeResourceCost {
    pub electricity_cost: i64,
    pub data_cost: i64,
}
/// The ledger whose affordability this read-only query checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduleResourceScope {
    SimulatorStock,
    /// The host checks its own ledger separately, including again during execution.
    HostLedgers,
}
impl EconomyConfig {
    /// Estimate recipe inputs without checking inventory or action admission.
    pub fn recipe_resource_cost(
        &self,
        recipe_id: &str,
        batches: i64,
    ) -> Option<RecipeResourceCost> {
        if batches <= 0 {
            return None;
        }
        let plan = self.recipe_plan(recipe_id)?;
        Some(RecipeResourceCost {
            electricity_cost: plan.electricity_per_batch.saturating_mul(batches),
            data_cost: plan.hardware_per_batch.saturating_mul(batches),
        })
    }
}

impl WorldKernel {
    pub fn recipe_resource_cost(
        &self,
        recipe_id: &str,
        batches: i64,
    ) -> Option<RecipeResourceCost> {
        self.config.economy.recipe_resource_cost(recipe_id, batches)
    }

    pub fn quote_schedule_recipe(
        &self,
        owner: &ResourceOwner,
        factory_id: &str,
        recipe_id: &str,
        batches: i64,
    ) -> Result<ScheduleQuote, RejectReason> {
        self.query_schedule_recipe(
            owner,
            factory_id,
            recipe_id,
            batches,
            ScheduleResourceScope::SimulatorStock,
        )
    }

    /// Query recipe constraints and costs using the explicitly selected ledger authority.
    /// Host-ledger results are advisory until the host performs its own affordability checks.
    pub fn query_schedule_recipe(
        &self,
        owner: &ResourceOwner,
        factory_id: &str,
        recipe_id: &str,
        batches: i64,
        resource_scope: ScheduleResourceScope,
    ) -> Result<ScheduleQuote, RejectReason> {
        validate_schedule_request(recipe_id, batches)?;
        self.ensure_owner_exists(owner)?;

        let Some(factory) = self.model.factories.get(factory_id) else {
            return Err(RejectReason::FacilityNotFound {
                facility_id: factory_id.to_string(),
            });
        };
        if factory.owner != *owner {
            return Err(RejectReason::RuleDenied {
                notes: vec!["factory owner mismatch".to_string()],
            });
        }
        let site_owner = ResourceOwner::Location {
            location_id: factory.location_id.clone(),
        };
        self.ensure_colocated(owner, &site_owner)?;

        let power = match owner {
            ResourceOwner::Agent { agent_id } => Some(&self.model.agents[agent_id].power),
            ResourceOwner::Location { .. } => None,
        };
        let facts = ScheduleFacts {
            factory_kind: &factory.kind,
            stock: self
                .owner_stock(owner)
                .expect("owner exists after ensure_owner_exists"),
            power,
            simulator: match resource_scope {
                ScheduleResourceScope::SimulatorStock => Some((self, &factory.location_id)),
                ScheduleResourceScope::HostLedgers => None,
            },
        };
        self.config
            .schedule_quote(owner, factory_id, recipe_id, batches, facts)
    }
}

struct ScheduleFacts<'a> {
    factory_kind: &'a str,
    stock: &'a crate::ResourceStock,
    power: Option<&'a crate::AgentPowerStatus>,
    simulator: Option<(&'a WorldKernel, &'a str)>,
}

fn validate_schedule_request(recipe_id: &str, batches: i64) -> Result<(), RejectReason> {
    if recipe_id.trim().is_empty() {
        return Err(RejectReason::RuleDenied {
            notes: vec!["recipe_id cannot be empty".to_string()],
        });
    }
    if batches <= 0 {
        return Err(RejectReason::InvalidAmount { amount: batches });
    }
    Ok(())
}

impl crate::WorldConfig {
    /// Advisory estimate for a host where factories follow their builder's location.
    /// The host still checks its own input, output and payment ledgers. The two
    /// optional rows are the requester's stock and power and the factory's builder and kind.
    pub fn quote_builder_recipe(
        &self,
        agent_id: &str,
        agent: Option<(&crate::ResourceStock, &crate::AgentPowerStatus)>,
        factory_id: &str,
        factory: Option<(&str, &str)>,
        recipe_id: &str,
        batches: i64,
    ) -> Result<ScheduleQuote, RejectReason> {
        validate_schedule_request(recipe_id, batches)?;
        let (stock, power) = agent.ok_or_else(|| RejectReason::AgentNotFound {
            agent_id: agent_id.to_string(),
        })?;
        let (builder, factory_kind) = factory.ok_or_else(|| RejectReason::FacilityNotFound {
            facility_id: factory_id.to_string(),
        })?;
        if builder != agent_id {
            return Err(RejectReason::RuleDenied {
                notes: vec!["factory owner mismatch".to_string()],
            });
        }
        self.schedule_quote(
            &ResourceOwner::Agent {
                agent_id: agent_id.to_string(),
            },
            factory_id,
            recipe_id,
            batches,
            ScheduleFacts {
                factory_kind,
                stock,
                power: Some(power),
                simulator: None,
            },
        )
    }

    fn schedule_quote(
        &self,
        owner: &ResourceOwner,
        factory_id: &str,
        recipe_id: &str,
        batches: i64,
        facts: ScheduleFacts<'_>,
    ) -> Result<ScheduleQuote, RejectReason> {
        let ScheduleFacts {
            factory_kind,
            stock,
            power,
            simulator,
        } = facts;
        let Some(plan) = self.economy.recipe_plan(recipe_id) else {
            return Err(RejectReason::RuleDenied {
                notes: vec![format!("unsupported recipe_id: {recipe_id}")],
            });
        };
        if !factory_kind.eq_ignore_ascii_case(plan.required_factory_kind) {
            return Err(RejectReason::RuleDenied {
                notes: vec![format!(
                    "recipe {recipe_id} requires factory kind {}, got {factory_kind}",
                    plan.required_factory_kind,
                )],
            });
        }

        let electricity_cost = plan.electricity_per_batch.saturating_mul(batches);
        let hardware_cost = plan.hardware_per_batch.saturating_mul(batches);
        let data_output = plan.data_output_per_batch.saturating_mul(batches);
        let finished_product_units = plan
            .finished_product_units_per_batch
            .saturating_mul(batches);

        let available_electricity = stock.get(ResourceKind::Electricity);
        if let Some((kernel, location_id)) = simulator {
            if available_electricity < electricity_cost {
                return Err(RejectReason::InsufficientResource {
                    owner: owner.clone(),
                    kind: ResourceKind::Electricity,
                    requested: electricity_cost,
                    available: available_electricity,
                });
            }
            let available_hardware = stock.get(ResourceKind::Data);
            if available_hardware < hardware_cost {
                return Err(RejectReason::InsufficientResource {
                    owner: owner.clone(),
                    kind: ResourceKind::Data,
                    requested: hardware_cost,
                    available: available_hardware,
                });
            }
            if data_output > 0 {
                let data_after_cost = available_hardware.checked_sub(hardware_cost).ok_or(
                    RejectReason::InsufficientResource {
                        owner: owner.clone(),
                        kind: ResourceKind::Data,
                        requested: hardware_cost,
                        available: available_hardware,
                    },
                )?;
                if data_after_cost.checked_add(data_output).is_none() {
                    return Err(RejectReason::InvalidAmount {
                        amount: data_output,
                    });
                }
            }
            kernel.check_recipe_deposit_and_fuel_headroom(
                owner,
                location_id,
                plan.deposit_material_input,
                batches,
                plan.finished_product_id,
                finished_product_units,
            )?;
        }

        let electricity_after = available_electricity.saturating_sub(electricity_cost);
        let (runway_before_ticks, runway_after_ticks, downtime_threshold_ppm, risk_is_elevated) =
            match power {
                Some(power) => {
                    let power_state = self.power.compute_state(power.level, power.capacity);
                    let idle_cost_per_tick = self.power.idle_cost_per_tick;
                    let runway_ticks = if matches!(power_state, AgentPowerState::Shutdown) {
                        0
                    } else if idle_cost_per_tick <= 0 {
                        i64::MAX
                    } else {
                        power.level.max(0) / idle_cost_per_tick
                    };
                    let critical_threshold_pct = self.power.critical_threshold_pct.clamp(0, 100);
                    (
                        runway_ticks,
                        runway_ticks,
                        critical_threshold_pct.saturating_mul(10_000),
                        matches!(
                            power_state,
                            AgentPowerState::Critical | AgentPowerState::Shutdown
                        ),
                    )
                }
                None => (i64::MAX, i64::MAX, 0, false),
            };
        let continue_production_risk = if risk_is_elevated { "elevated" } else { "low" };
        let maintenance_pressure_delta = "unchanged";
        let recommended_pre_step = if risk_is_elevated {
            "restore_power_before_scheduling"
        } else {
            "schedule_now"
        };
        let recommended_maintenance_action = if risk_is_elevated {
            "restore_power"
        } else {
            "continue_production"
        };

        let Some(base_duration_ticks) = crate::canonical_recipe_base_duration_ticks(recipe_id)
        else {
            return Err(RejectReason::RuleDenied {
                notes: vec![format!(
                    "recipe has no canonical base duration: {recipe_id}"
                )],
            });
        };

        Ok(ScheduleQuote {
            owner: owner.clone(),
            factory_id: factory_id.to_string(),
            recipe_id: recipe_id.to_string(),
            batches,
            base_duration_ticks: i64::from(base_duration_ticks),
            electricity_cost,
            electricity_after,
            hardware_cost,
            data_output,
            finished_product_id: plan.finished_product_id.to_string(),
            finished_product_units,
            local_shortage_delay_ticks: 0,
            shortage_reason: "none".to_string(),
            recommended_pre_step: recommended_pre_step.to_string(),
            runway_before_ticks,
            runway_after_ticks,
            downtime_threshold_ppm,
            continue_production_risk: continue_production_risk.to_string(),
            maintenance_pressure_delta: maintenance_pressure_delta.to_string(),
            recommended_maintenance_action: recommended_maintenance_action.to_string(),
        })
    }
}

#[cfg(test)]
mod recipe_cost_tests {
    use super::*;

    #[test]
    fn economy_estimates_match_configured_kernel_and_preserve_recipe_rules() {
        let economy = EconomyConfig {
            recipe_electricity_cost_per_batch: 11,
            recipe_hardware_cost_per_batch: 3,
            ..Default::default()
        };
        let kernel = WorldKernel::with_config(crate::WorldConfig {
            economy: economy.clone(),
            ..Default::default()
        });
        for (id, batches, electricity_cost, data_cost) in [
            ("recipe.smelter.iron_ingot", 2, 22, 6),
            ("  ReCiPe.IrOn_InGoT ", 2, 22, 6),
            ("recipe.alloy_plate", 3, 42, 18),
            ("recipe.miner.extract_iron_ore", 2, 10, 0),
            ("recipe.assembler.motor_mk1", i64::MAX, i64::MAX, i64::MAX),
        ] {
            let expected = Some(RecipeResourceCost {
                electricity_cost,
                data_cost,
            });
            assert_eq!(economy.recipe_resource_cost(id, batches), expected, "{id}");
            assert_eq!(kernel.recipe_resource_cost(id, batches), expected, "{id}");
        }
        for (id, batches) in [
            ("recipe.unknown", 1),
            ("recipe.iron_ingot", 0),
            ("recipe.iron_ingot", -1),
        ] {
            assert_eq!(economy.recipe_resource_cost(id, batches), None);
            assert_eq!(kernel.recipe_resource_cost(id, batches), None);
        }
    }
}
