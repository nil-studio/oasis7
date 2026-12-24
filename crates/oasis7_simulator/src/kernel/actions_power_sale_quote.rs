use super::*;

impl WorldKernel {
    pub fn quote_harvest_radiation_survival(
        &self,
        buyer: &ResourceOwner,
        max_amount: i64,
    ) -> Result<PowerSurvivalQuote, RejectReason> {
        let ResourceOwner::Agent { agent_id } = buyer else {
            return Err(RejectReason::RuleDenied {
                notes: vec![LOCATION_ELECTRICITY_POOL_REMOVED_NOTE.to_string()],
            });
        };
        let agent = self
            .model
            .agents
            .get(agent_id)
            .ok_or_else(|| RejectReason::AgentNotFound {
                agent_id: agent_id.clone(),
            })?;
        let location_pos = self
            .model
            .locations
            .get(&agent.location_id)
            .ok_or_else(|| RejectReason::LocationNotFound {
                location_id: agent.location_id.clone(),
            })?
            .pos;
        let mut projection = self.clone();
        projection.ensure_chunk_generated_at(location_pos, ChunkGenerationCause::Action)?;
        projection
            .power_quote_view()
            .quote_harvest_radiation_survival(buyer, max_amount)
    }

    pub(super) fn power_quote_view(&self) -> PowerQuoteView<'_, Location> {
        PowerQuoteView {
            config: &self.config,
            agents: &self.model.agents,
            locations: &self.model.locations,
        }
    }

    pub fn quote_power_survival(
        &self,
        buyer: &ResourceOwner,
        seller: &ResourceOwner,
        amount: i64,
        requested_price_per_pu: i64,
    ) -> Result<PowerSurvivalQuote, RejectReason> {
        self.power_quote_view()
            .quote_power_survival(buyer, seller, amount, requested_price_per_pu)
    }

    pub fn quote_power_sale(
        &self,
        seller: &ResourceOwner,
        buyer: &ResourceOwner,
        amount: i64,
        requested_price_per_pu: i64,
    ) -> Result<PowerSaleQuote, RejectReason> {
        self.power_quote_view()
            .quote_power_sale(seller, buyer, amount, requested_price_per_pu)
    }
}

/// A power quote only needs its participants and, for harvest, all visible
/// radiation sources in location ID order. Callers supply sanitized config and
/// already generated locations. Native kernels retain their chunk preflight.
pub struct PowerQuoteView<'a, L> {
    pub config: &'a crate::WorldConfig,
    pub agents: &'a BTreeMap<String, Agent>,
    pub locations: &'a BTreeMap<String, L>,
}

impl<L: std::borrow::Borrow<Location>> PowerQuoteView<'_, L> {
    pub fn quote_harvest_radiation_survival(
        &self,
        buyer: &ResourceOwner,
        max_amount: i64,
    ) -> Result<PowerSurvivalQuote, RejectReason> {
        let ResourceOwner::Agent { agent_id } = buyer else {
            return Err(RejectReason::RuleDenied {
                notes: vec![LOCATION_ELECTRICITY_POOL_REMOVED_NOTE.to_string()],
            });
        };
        let agent = self
            .agents
            .get(agent_id)
            .ok_or_else(|| RejectReason::AgentNotFound {
                agent_id: agent_id.clone(),
            })?;
        let location = self.locations.get(&agent.location_id).ok_or_else(|| {
            RejectReason::LocationNotFound {
                location_id: agent.location_id.clone(),
            }
        })?;
        if max_amount <= 0 {
            return Err(RejectReason::InvalidAmount { amount: max_amount });
        }
        let local_available = self.radiation_available_at(location.borrow().pos);
        if local_available <= 0 {
            return Err(RejectReason::RadiationUnavailable {
                location_id: agent.location_id.clone(),
            });
        }

        let physics = &self.config.physics;
        let capped_available = if physics.max_harvest_per_tick > 0 {
            local_available.min(physics.max_harvest_per_tick)
        } else {
            local_available
        };
        let mut power_gain_estimate = max_amount.min(capped_available);
        if physics.thermal_capacity > 0 && agent.thermal.heat > physics.thermal_capacity {
            let ratio =
                (physics.thermal_capacity as f64 / agent.thermal.heat as f64).clamp(0.1, 1.0);
            power_gain_estimate = (power_gain_estimate as f64 * ratio).floor() as i64;
            if power_gain_estimate <= 0 {
                return Err(RejectReason::ThermalOverload {
                    heat: agent.thermal.heat,
                    capacity: physics.thermal_capacity,
                });
            }
        }

        let current_power_level = agent.resources.get(ResourceKind::Electricity);
        let recovered_power = current_power_level.checked_add(power_gain_estimate).ok_or(
            RejectReason::InvalidAmount {
                amount: power_gain_estimate,
            },
        )?;
        let power_capacity = agent.power.capacity;
        let power_state_before_value = self
            .config
            .power
            .compute_state(current_power_level, power_capacity);
        let power_state_after_value = self
            .config
            .power
            .compute_state(recovered_power, power_capacity);
        let idle_cost = self.config.power.idle_cost_per_tick.max(1);
        let survival_runway_ticks = recovered_power / idle_cost;
        let next_action_affordability_after_recovery =
            self.power_next_action_affordability(recovered_power, power_capacity);
        let recommended_power_action = self.power_survival_recommended_action(
            power_state_after_value,
            next_action_affordability_after_recovery,
        );
        let shutdown_avoidance_reason = self.power_survival_recovery_summary(
            power_state_before_value,
            power_state_after_value,
            survival_runway_ticks,
            &recommended_power_action,
        );

        Ok(PowerSurvivalQuote {
            agent_id: agent_id.clone(),
            current_power_level,
            power_state_before: power_state_before_value.label().to_string(),
            recovery_action: "harvest_radiation".to_string(),
            recovery_amount: max_amount,
            power_gain_estimate,
            price_per_pu: 0,
            price_or_time_cost: 0,
            power_state_after_recovery: power_state_after_value.label().to_string(),
            survival_runway_ticks,
            next_action_affordability_after_recovery: next_action_affordability_after_recovery
                .to_string(),
            shutdown_avoidance_reason,
            recommended_power_action,
        })
    }

    pub fn quote_power_survival(
        &self,
        buyer: &ResourceOwner,
        seller: &ResourceOwner,
        amount: i64,
        requested_price_per_pu: i64,
    ) -> Result<PowerSurvivalQuote, RejectReason> {
        if requested_price_per_pu < 0 {
            return Err(RejectReason::InvalidAmount {
                amount: requested_price_per_pu,
            });
        }

        let ResourceOwner::Agent { agent_id } = buyer else {
            return Err(RejectReason::RuleDenied {
                notes: vec![LOCATION_ELECTRICITY_POOL_REMOVED_NOTE.to_string()],
            });
        };
        let buyer_agent = self
            .agents
            .get(agent_id)
            .ok_or_else(|| RejectReason::AgentNotFound {
                agent_id: agent_id.clone(),
            })?;
        let current_power_level = buyer_agent.resources.get(ResourceKind::Electricity);
        let power_capacity = buyer_agent.power.capacity;
        let power_state_before_value = self
            .config
            .power
            .compute_state(current_power_level, power_capacity);
        let power_state_before = power_state_before_value.label().to_string();

        let prepared = self.prepare_power_transfer_read_only(seller, buyer, amount)?;
        let price_per_pu = self
            .resolve_power_transfer_price(requested_price_per_pu, prepared.quoted_price_per_pu)?;
        let power_gain_estimate = amount - prepared.loss;
        let price_or_time_cost = power_gain_estimate.saturating_mul(price_per_pu);
        let recovered_power = current_power_level.checked_add(power_gain_estimate).ok_or(
            RejectReason::InvalidAmount {
                amount: power_gain_estimate,
            },
        )?;
        let power_state_after_value = self
            .config
            .power
            .compute_state(recovered_power, power_capacity);
        let power_state_after_recovery = power_state_after_value.label().to_string();
        let idle_cost = self.config.power.idle_cost_per_tick.max(1);
        let survival_runway_ticks = recovered_power / idle_cost;
        let next_action_affordability_after_recovery =
            self.power_next_action_affordability(recovered_power, power_capacity);
        let recommended_power_action = self.power_survival_recommended_action(
            power_state_after_value,
            next_action_affordability_after_recovery,
        );
        let shutdown_avoidance_reason = self.power_survival_recovery_summary(
            power_state_before_value,
            power_state_after_value,
            survival_runway_ticks,
            &recommended_power_action,
        );

        Ok(PowerSurvivalQuote {
            agent_id: agent_id.clone(),
            current_power_level,
            power_state_before,
            recovery_action: "buy_power".to_string(),
            recovery_amount: amount,
            power_gain_estimate,
            price_per_pu,
            price_or_time_cost,
            power_state_after_recovery,
            survival_runway_ticks,
            next_action_affordability_after_recovery: next_action_affordability_after_recovery
                .to_string(),
            shutdown_avoidance_reason,
            recommended_power_action,
        })
    }

    pub fn quote_power_sale(
        &self,
        seller: &ResourceOwner,
        buyer: &ResourceOwner,
        amount: i64,
        requested_price_per_pu: i64,
    ) -> Result<PowerSaleQuote, RejectReason> {
        if requested_price_per_pu < 0 {
            return Err(RejectReason::InvalidAmount {
                amount: requested_price_per_pu,
            });
        }

        let ResourceOwner::Agent { agent_id } = seller else {
            return Err(RejectReason::RuleDenied {
                notes: vec![LOCATION_ELECTRICITY_POOL_REMOVED_NOTE.to_string()],
            });
        };
        let seller_agent =
            self.agents
                .get(agent_id)
                .ok_or_else(|| RejectReason::AgentNotFound {
                    agent_id: agent_id.clone(),
                })?;
        let current_power_level = seller_agent.resources.get(ResourceKind::Electricity);
        let power_capacity = seller_agent.power.capacity;
        let power_state_before = self
            .config
            .power
            .compute_state(current_power_level, power_capacity)
            .label()
            .to_string();

        let prepared = self.prepare_power_transfer_read_only(seller, buyer, amount)?;
        let price_per_pu = self
            .resolve_power_transfer_price(requested_price_per_pu, prepared.quoted_price_per_pu)?;
        let delivered = amount - prepared.loss;
        let expected_revenue = delivered.saturating_mul(price_per_pu);
        let remaining_power = current_power_level.saturating_sub(amount);
        let power_state_after_sale = self
            .config
            .power
            .compute_state(remaining_power, power_capacity)
            .label()
            .to_string();
        let idle_cost = self.config.power.idle_cost_per_tick.max(1);
        let remaining_runway_ticks = remaining_power / idle_cost;
        let next_action_affordability_after_sale =
            self.power_next_action_affordability(remaining_power, power_capacity);
        let production_interrupt_risk = matches!(
            self.config
                .power
                .compute_state(remaining_power, power_capacity),
            AgentPowerState::Critical | AgentPowerState::Shutdown
        );
        let recommended_sale_action = self.power_sale_recommended_action(
            amount,
            current_power_level,
            remaining_power,
            power_capacity,
            production_interrupt_risk,
        );
        let why_sale_is_safe_or_risky = self.power_sale_risk_summary(
            remaining_power,
            remaining_runway_ticks,
            production_interrupt_risk,
            recommended_sale_action,
        );

        Ok(PowerSaleQuote {
            agent_id: agent_id.clone(),
            current_power_level,
            power_state_before,
            sale_amount: amount,
            price_per_pu,
            expected_revenue,
            power_state_after_sale,
            remaining_runway_ticks,
            next_action_affordability_after_sale: next_action_affordability_after_sale.to_string(),
            production_interrupt_risk,
            recommended_sale_action: recommended_sale_action.to_string(),
            why_sale_is_safe_or_risky,
        })
    }

    fn prepare_power_transfer_read_only(
        &self,
        from: &ResourceOwner,
        to: &ResourceOwner,
        amount: i64,
    ) -> Result<PreparedPowerTransfer, RejectReason> {
        if amount <= 0 {
            return Err(RejectReason::InvalidAmount { amount });
        }
        let seller = self.transfer_agent(from)?;
        let buyer = self.transfer_agent(to)?;
        let (Some((seller_id, seller)), Some((buyer_id, buyer))) = (seller, buyer) else {
            return Err(RejectReason::RuleDenied {
                notes: vec![LOCATION_ELECTRICITY_POOL_REMOVED_NOTE.to_string()],
            });
        };
        // Electricity is agent-only. Cross-location transfers fail the
        // colocation check before pricing, so successful quotes have zero loss.
        if seller.location_id != buyer.location_id {
            return Err(RejectReason::AgentsNotCoLocated {
                agent_id: seller_id.to_owned(),
                other_agent_id: buyer_id.to_owned(),
            });
        }
        let seller_available_before = seller.resources.get(ResourceKind::Electricity);
        if seller_available_before < amount {
            return Err(RejectReason::InsufficientResource {
                owner: from.clone(),
                kind: ResourceKind::Electricity,
                requested: amount,
                available: seller_available_before,
            });
        }

        Ok(PreparedPowerTransfer {
            loss: 0,
            quoted_price_per_pu: self
                .quote_power_market_price_per_pu(amount, seller_available_before),
        })
    }

    // Validate both owners before rejecting location pools, as in execution.
    fn transfer_agent<'a>(
        &'a self,
        owner: &'a ResourceOwner,
    ) -> Result<Option<(&'a str, &'a Agent)>, RejectReason> {
        match owner {
            ResourceOwner::Agent { agent_id } => self
                .agents
                .get(agent_id)
                .map(|agent| Some((agent_id.as_str(), agent)))
                .ok_or_else(|| RejectReason::AgentNotFound {
                    agent_id: agent_id.clone(),
                }),
            ResourceOwner::Location { location_id } if self.locations.contains_key(location_id) => {
                Ok(None)
            }
            ResourceOwner::Location { location_id } => Err(RejectReason::LocationNotFound {
                location_id: location_id.clone(),
            }),
        }
    }

    pub(super) fn quote_power_market_price_per_pu(
        &self,
        amount: i64,
        seller_available_before: i64,
    ) -> i64 {
        let cfg = &self.config.power;
        let min_price = cfg.market_price_min_per_pu.max(0);
        let max_price = cfg.market_price_max_per_pu.max(min_price);
        let base_price = cfg.market_base_price_per_pu.clamp(min_price, max_price);

        // Pure supply-demand pricing:
        // demand_pressure_bps = clamp((requested / available - 1) * 10_000, 0, max_bps)
        let demand_pressure_bps = if seller_available_before <= 0 {
            cfg.market_scarcity_price_max_bps
        } else {
            ((amount as i128)
                .saturating_mul(10_000)
                .saturating_div(seller_available_before as i128))
            .saturating_sub(10_000)
            .clamp(0, cfg.market_scarcity_price_max_bps as i128) as i64
        };
        let demand_premium =
            ((base_price as i128).saturating_mul(demand_pressure_bps as i128) / 10_000) as i64;

        base_price
            .saturating_add(demand_premium)
            .clamp(min_price, max_price)
    }

    pub(super) fn radiation_available_at(&self, harvest_pos: GeoPos) -> i64 {
        let physics = &self.config.physics;
        let near_range_cm = CHUNK_SIZE_X_CM.max(1) as f64;
        let mut near_sources = 0.0;
        let mut background = 0.0;

        for source in self.locations.values() {
            let source = source.borrow();
            let contribution = self.radiation_source_contribution(harvest_pos, source);
            if !contribution.is_finite() || contribution <= 0.0 {
                continue;
            }

            let source_radius_cm = source.profile.radius_cm.max(1) as f64;
            let source_distance_cm = space_distance_cm(harvest_pos, source.pos).max(0) as f64;
            let surface_distance_cm = (source_distance_cm - source_radius_cm).max(0.0);

            if surface_distance_cm <= near_range_cm {
                near_sources += contribution;
            } else {
                background += contribution;
            }
        }

        let floor = physics.radiation_floor.max(0);
        let floor_cap = physics.radiation_floor_cap_per_tick.max(0);
        let floor_contribution = floor.min(floor_cap) as f64;
        let total = near_sources + background + floor_contribution;
        if !total.is_finite() {
            if total.is_sign_positive() {
                i64::MAX
            } else {
                floor.min(floor_cap)
            }
        } else {
            let floored = total.floor().max(0.0);
            if floored >= i64::MAX as f64 {
                i64::MAX
            } else {
                floored as i64
            }
        }
    }

    fn radiation_source_contribution(&self, harvest_pos: GeoPos, source: &Location) -> f64 {
        let emission = source.profile.radiation_emission_per_tick.max(0) as f64;
        if !emission.is_finite() || emission <= 0.0 {
            return 0.0;
        }

        let source_radius_cm = source.profile.radius_cm.max(1) as f64;
        let source_distance_cm = space_distance_cm(harvest_pos, source.pos).max(0) as f64;
        let surface_distance_cm = (source_distance_cm - source_radius_cm).max(0.0);
        let normalized_distance = surface_distance_cm / source_radius_cm;

        let geometric_attenuation = 1.0 / (1.0 + normalized_distance * normalized_distance);
        let decay_k = self.config.physics.radiation_decay_k;
        let medium_decay = if surface_distance_cm == 0.0 {
            if decay_k.is_nan() { 0.0 } else { 1.0 }
        } else if !decay_k.is_finite() {
            if decay_k.is_sign_positive() && !decay_k.is_nan() {
                0.0
            } else {
                return 0.0;
            }
        } else {
            (-decay_k * surface_distance_cm).exp()
        };
        let contribution = emission * geometric_attenuation * medium_decay;
        if contribution.is_finite() && contribution > 0.0 {
            contribution
        } else {
            0.0
        }
    }

    pub(super) fn resolve_power_transfer_price(
        &self,
        requested_price_per_pu: i64,
        quoted_price_per_pu: i64,
    ) -> Result<i64, RejectReason> {
        if self.config.power.dynamic_price_enabled {
            if requested_price_per_pu == 0 {
                return Ok(quoted_price_per_pu);
            }
            let price_band_bps = self.config.power.market_price_band_bps;
            let quote = quoted_price_per_pu.max(1) as i128;
            let deviation_bps = ((requested_price_per_pu as i128 - quoted_price_per_pu as i128)
                .abs()
                .saturating_mul(10_000))
            .saturating_div(quote);
            if deviation_bps > price_band_bps as i128 {
                return Err(RejectReason::RuleDenied {
                    notes: vec![format!(
                        "requested power price {} out of band (quote {}, band_bps {}, deviation_bps {})",
                        requested_price_per_pu, quoted_price_per_pu, price_band_bps, deviation_bps
                    )],
                });
            }
            Ok(requested_price_per_pu)
        } else {
            Ok(requested_price_per_pu)
        }
    }

    fn power_next_action_affordability(
        &self,
        remaining_power: i64,
        power_capacity: i64,
    ) -> &'static str {
        let decision_cost = self.config.power.decision_cost.max(1);
        let idle_cost = self.config.power.idle_cost_per_tick.max(1);
        let move_cost = self.config.movement_cost(1).max(1);
        if matches!(
            self.config
                .power
                .compute_state(remaining_power, power_capacity),
            AgentPowerState::Normal
        ) && remaining_power >= decision_cost + idle_cost + move_cost
        {
            "healthy"
        } else if remaining_power >= decision_cost.max(idle_cost).max(move_cost) {
            "limited"
        } else {
            "blocked"
        }
    }

    fn power_survival_recommended_action(
        &self,
        power_state_after_recovery: AgentPowerState,
        next_action_affordability_after_recovery: &str,
    ) -> String {
        if matches!(
            power_state_after_recovery,
            AgentPowerState::Critical | AgentPowerState::Shutdown
        ) {
            "buy_more_power".to_string()
        } else if matches!(next_action_affordability_after_recovery, "healthy") {
            "buy_power".to_string()
        } else {
            "buy_power_partial".to_string()
        }
    }

    fn power_survival_recovery_summary(
        &self,
        power_state_before: AgentPowerState,
        power_state_after_recovery: AgentPowerState,
        survival_runway_ticks: i64,
        recommended_power_action: &str,
    ) -> String {
        if matches!(
            power_state_before,
            AgentPowerState::Critical | AgentPowerState::Shutdown
        ) && power_state_after_recovery.can_act()
        {
            format!(
                "recovery restores {} runway ticks and lifts agent from {} to {}; recommended action: {}",
                survival_runway_ticks,
                power_state_before.label(),
                power_state_after_recovery.label(),
                recommended_power_action
            )
        } else {
            format!(
                "recovery leaves agent in {} with {} runway ticks; recommended action: {}",
                power_state_after_recovery.label(),
                survival_runway_ticks,
                recommended_power_action
            )
        }
    }

    fn power_sale_recommended_action(
        &self,
        amount: i64,
        current_power_level: i64,
        remaining_power: i64,
        power_capacity: i64,
        production_interrupt_risk: bool,
    ) -> &'static str {
        if production_interrupt_risk {
            "defer_sale"
        } else if amount.saturating_mul(2) >= current_power_level
            || matches!(
                self.power_next_action_affordability(remaining_power, power_capacity),
                "limited"
            )
        {
            "sell_partial"
        } else {
            "sell_full"
        }
    }

    fn power_sale_risk_summary(
        &self,
        remaining_power: i64,
        remaining_runway_ticks: i64,
        production_interrupt_risk: bool,
        recommended_sale_action: &str,
    ) -> String {
        if production_interrupt_risk {
            format!(
                "sale would leave {} power and {} critical power runway ticks; recommended action: {}",
                remaining_power, remaining_runway_ticks, recommended_sale_action
            )
        } else {
            format!(
                "sale leaves {} power and {} runway ticks; recommended action: {}",
                remaining_power, remaining_runway_ticks, recommended_sale_action
            )
        }
    }
}

#[cfg(test)]
mod non_finite_and_large_span_tests {
    use super::*;
    use crate::world_model::{Location, WorldConfig};

    #[test]
    fn radiation_available_at_preserves_floor_when_decay_constant_is_nan_or_infinite() {
        let mut config = WorldConfig::default();
        config.physics.radiation_floor = 7;
        config.physics.radiation_floor_cap_per_tick = 7;
        config.physics.radiation_decay_k = f64::NAN;

        let mut source = Location::new("rad-1", "rad-1", GeoPos::new(0, 0, 0));
        source.profile.radius_cm = 500;
        source.profile.radiation_emission_per_tick = 100;
        let mut locations = BTreeMap::new();
        locations.insert("rad-1".to_string(), source);
        let agents = BTreeMap::new();

        let view = PowerQuoteView {
            config: &config,
            agents: &agents,
            locations: &locations,
        };
        assert_eq!(view.radiation_available_at(GeoPos::new(0, 0, 0)), 7);
        assert_eq!(view.radiation_available_at(GeoPos::new(1_000, 0, 0)), 7);

        let mut inf_config = config;
        inf_config.physics.radiation_decay_k = f64::INFINITY;
        let inf_view = PowerQuoteView {
            config: &inf_config,
            agents: &agents,
            locations: &locations,
        };
        assert_eq!(inf_view.radiation_available_at(GeoPos::new(0, 0, 0)), 107);
        assert_eq!(inf_view.radiation_available_at(GeoPos::new(1_000, 0, 0)), 7);
    }

    #[test]
    fn move_towards_geo_pos_handles_full_i64_coordinate_span_without_overflow() {
        let from = GeoPos::new(i64::MIN, i64::MIN, i64::MIN);
        let to = GeoPos::new(i64::MAX, i64::MAX, i64::MAX);
        let moved = super::super::core::move_towards_geo_pos(from, to, 1_000);
        assert!(moved.x_cm > from.x_cm);
        assert!(moved.y_cm > from.y_cm);
        assert!(moved.z_cm > from.z_cm);

        let reverse = super::super::core::move_towards_geo_pos(to, from, 1_000);
        assert!(reverse.x_cm < to.x_cm);
        assert!(reverse.y_cm < to.y_cm);
        assert!(reverse.z_cm < to.z_cm);
    }
}
