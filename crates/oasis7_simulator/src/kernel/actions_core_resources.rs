use super::*;

impl WorldKernel {
    pub(super) fn apply_harvest_radiation(
        &mut self,
        agent_id: String,
        max_amount: i64,
    ) -> WorldEventKind {
        if max_amount <= 0 {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::InvalidAmount { amount: max_amount },
            };
        }
        let location_id = match self.model.agents.get(&agent_id) {
            Some(agent) => agent.location_id.clone(),
            None => {
                return WorldEventKind::ActionRejected {
                    reason: RejectReason::AgentNotFound { agent_id },
                };
            }
        };
        let location_pos = match self.model.locations.get(&location_id) {
            Some(location) => location.pos,
            None => {
                return WorldEventKind::ActionRejected {
                    reason: RejectReason::LocationNotFound { location_id },
                };
            }
        };
        if let Err(reason) =
            self.ensure_chunk_generated_at(location_pos, ChunkGenerationCause::Action)
        {
            return WorldEventKind::ActionRejected { reason };
        }
        let harvest_pos = match self.model.locations.get(&location_id) {
            Some(location) => location.pos,
            None => {
                return WorldEventKind::ActionRejected {
                    reason: RejectReason::LocationNotFound { location_id },
                };
            }
        };
        let local_available = self.radiation_available_at(harvest_pos);
        if local_available <= 0 {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::RadiationUnavailable { location_id },
            };
        }
        let physics = &self.config.physics;
        let mut available_for_harvest = local_available;
        if physics.max_harvest_per_tick > 0 {
            available_for_harvest = available_for_harvest.min(physics.max_harvest_per_tick);
        }
        let mut harvested = max_amount.min(available_for_harvest);
        let Some(agent) = self.model.agents.get_mut(&agent_id) else {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::AgentNotFound { agent_id },
            };
        };
        if physics.thermal_capacity > 0 && agent.thermal.heat > physics.thermal_capacity {
            let heat = agent.thermal.heat;
            let capacity = physics.thermal_capacity;
            let ratio = (capacity as f64 / heat as f64).clamp(0.1, 1.0);
            harvested = (harvested as f64 * ratio).floor() as i64;
            if harvested <= 0 {
                return WorldEventKind::ActionRejected {
                    reason: RejectReason::ThermalOverload { heat, capacity },
                };
            }
        }
        if harvested > 0 {
            if let Err(reason) = agent.resources.add(ResourceKind::Electricity, harvested) {
                return WorldEventKind::ActionRejected {
                    reason: match reason {
                        StockError::NegativeAmount { amount } => {
                            RejectReason::InvalidAmount { amount }
                        }
                        StockError::Insufficient { .. } => {
                            RejectReason::InvalidAmount { amount: harvested }
                        }
                        StockError::Overflow { delta, .. } => {
                            RejectReason::InvalidAmount { amount: delta }
                        }
                    },
                };
            }
            if physics.heat_factor > 0 {
                agent.thermal.heat = agent
                    .thermal
                    .heat
                    .saturating_add(harvested * physics.heat_factor);
            }
        }
        WorldEventKind::RadiationHarvested {
            agent_id,
            location_id,
            amount: harvested,
            available: local_available,
        }
    }

    pub(super) fn apply_transfer_resource(
        &mut self,
        from: ResourceOwner,
        to: ResourceOwner,
        kind: ResourceKind,
        amount: i64,
    ) -> WorldEventKind {
        if let Err(reason) = self.ensure_owner_chunks_generated(&from, &to) {
            return WorldEventKind::ActionRejected { reason };
        }
        match self.validate_transfer(&from, &to, kind, amount) {
            Ok(()) => {
                if let Err(reason) = self.apply_transfer(&from, &to, kind, amount) {
                    WorldEventKind::ActionRejected { reason }
                } else {
                    WorldEventKind::ResourceTransferred {
                        from,
                        to,
                        kind,
                        amount,
                    }
                }
            }
            Err(reason) => WorldEventKind::ActionRejected { reason },
        }
    }

    pub(super) fn apply_debug_grant_resource(
        &mut self,
        owner: ResourceOwner,
        kind: ResourceKind,
        amount: i64,
    ) -> WorldEventKind {
        if amount <= 0 {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::InvalidAmount { amount },
            };
        }
        if let Err(reason) = self.ensure_owner_exists(&owner) {
            return WorldEventKind::ActionRejected { reason };
        }
        if let Err(reason) = self.add_to_owner(&owner, kind, amount) {
            return WorldEventKind::ActionRejected { reason };
        }
        WorldEventKind::DebugResourceGranted {
            owner,
            kind,
            amount,
        }
    }

    pub(super) fn apply_mine_compound(
        &mut self,
        owner: ResourceOwner,
        location_id: String,
        compound_mass_g: i64,
    ) -> WorldEventKind {
        if compound_mass_g <= 0 {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::InvalidAmount {
                    amount: compound_mass_g,
                },
            };
        }
        if let Err(reason) = self.ensure_owner_exists(&owner) {
            return WorldEventKind::ActionRejected { reason };
        }
        if !self.model.locations.contains_key(&location_id) {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::LocationNotFound { location_id },
            };
        }
        let site_owner = ResourceOwner::Location {
            location_id: location_id.clone(),
        };
        if let Err(reason) = self.ensure_colocated(&owner, &site_owner) {
            return WorldEventKind::ActionRejected { reason };
        }
        if let Err(reason) = self.ensure_owner_chunks_generated(&owner, &site_owner) {
            return WorldEventKind::ActionRejected { reason };
        }

        let max_per_action = self.config.economy.mine_compound_max_per_action_g;
        if max_per_action > 0 && compound_mass_g > max_per_action {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::InvalidAmount {
                    amount: compound_mass_g,
                },
            };
        }

        let mined_so_far = self
            .model
            .locations
            .get(&location_id)
            .map(|location| location.mined_compound_g.max(0))
            .unwrap_or(0);
        let max_per_location = self.config.economy.mine_compound_max_per_location_g;
        if max_per_location > 0 {
            let available = max_per_location.saturating_sub(mined_so_far).max(0);
            if compound_mass_g > available {
                return WorldEventKind::ActionRejected {
                    reason: RejectReason::InsufficientResource {
                        owner: site_owner.clone(),
                        kind: ResourceKind::Data,
                        requested: compound_mass_g,
                        available,
                    },
                };
            }
        }

        let extraction_plan = match self.plan_compound_extraction(&location_id, compound_mass_g) {
            Ok(plan) => plan,
            Err(reason) => return WorldEventKind::ActionRejected { reason },
        };
        let electricity_cost = self.compute_mine_compound_electricity_cost(compound_mass_g);
        let available_electricity = self
            .owner_stock(&owner)
            .map(|stock| stock.get(ResourceKind::Electricity))
            .unwrap_or(0);
        if available_electricity < electricity_cost {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::InsufficientResource {
                    owner: owner.clone(),
                    kind: ResourceKind::Electricity,
                    requested: electricity_cost,
                    available: available_electricity,
                },
            };
        }

        for (element, amount_g) in &extraction_plan {
            if let Err(reason) =
                self.consume_fragment_resource_for_action(&location_id, *element, *amount_g)
            {
                return WorldEventKind::ActionRejected { reason };
            }
        }
        if let Some(location) = self.model.locations.get_mut(&location_id) {
            location.mined_compound_g = mined_so_far.saturating_add(compound_mass_g);
        }

        if let Err(reason) =
            self.remove_from_owner(&owner, ResourceKind::Electricity, electricity_cost)
        {
            return WorldEventKind::ActionRejected { reason };
        }
        if let Err(reason) = self.add_to_owner(&owner, ResourceKind::Data, compound_mass_g) {
            return WorldEventKind::ActionRejected { reason };
        }

        WorldEventKind::CompoundMined {
            owner,
            location_id,
            compound_mass_g,
            electricity_cost,
            extracted_elements: extraction_plan.into_iter().collect::<BTreeMap<_, _>>(),
        }
    }

    pub(super) fn apply_refine_compound(
        &mut self,
        owner: ResourceOwner,
        compound_mass_g: i64,
    ) -> WorldEventKind {
        if compound_mass_g <= 0 {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::InvalidAmount {
                    amount: compound_mass_g,
                },
            };
        }
        if let Err(reason) = self.ensure_owner_chunk_generated(&owner) {
            return WorldEventKind::ActionRejected { reason };
        }

        let (electricity_cost, hardware_output) =
            self.compute_refine_compound_outputs(compound_mass_g);
        if hardware_output <= 0 {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::InvalidAmount {
                    amount: compound_mass_g,
                },
            };
        }

        let available_compound = self
            .owner_stock(&owner)
            .map(|stock| stock.get(ResourceKind::Data))
            .unwrap_or(0);
        if available_compound < compound_mass_g {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::InsufficientResource {
                    owner: owner.clone(),
                    kind: ResourceKind::Data,
                    requested: compound_mass_g,
                    available: available_compound,
                },
            };
        }

        let available = self
            .owner_stock(&owner)
            .map(|stock| stock.get(ResourceKind::Electricity))
            .unwrap_or(0);
        if available < electricity_cost {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::InsufficientResource {
                    owner: owner.clone(),
                    kind: ResourceKind::Electricity,
                    requested: electricity_cost,
                    available,
                },
            };
        }

        if let Err(reason) = self.remove_from_owner(&owner, ResourceKind::Data, compound_mass_g) {
            return WorldEventKind::ActionRejected { reason };
        }
        if let Err(reason) =
            self.remove_from_owner(&owner, ResourceKind::Electricity, electricity_cost)
        {
            return WorldEventKind::ActionRejected { reason };
        }
        if let Err(reason) = self.add_to_owner(&owner, ResourceKind::Data, hardware_output) {
            return WorldEventKind::ActionRejected { reason };
        }

        WorldEventKind::CompoundRefined {
            owner,
            compound_mass_g,
            electricity_cost,
            hardware_output,
        }
    }
}
