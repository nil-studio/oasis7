use super::*;

#[path = "actions_resolution_compound.rs"]
mod compound;
#[path = "actions_resolution_power_orders.rs"]
mod power_orders;

impl WorldKernel {
    pub(super) fn apply_build_factory(
        &mut self,
        owner: ResourceOwner,
        location_id: String,
        factory_id: String,
        factory_kind: String,
    ) -> WorldEventKind {
        if factory_id.trim().is_empty() {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::InvalidAmount { amount: 0 },
            };
        }
        if factory_kind.trim().is_empty() {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::RuleDenied {
                    notes: vec!["factory_kind cannot be empty".to_string()],
                },
            };
        }
        if !self.model.locations.contains_key(&location_id) {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::LocationNotFound { location_id },
            };
        }
        if self.model.factories.contains_key(&factory_id) {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::FacilityAlreadyExists {
                    facility_id: factory_id,
                },
            };
        }
        let built_power_plant =
            self.power_plant_for_built_factory(&factory_id, &factory_kind, &location_id, &owner);
        if built_power_plant.is_some() && self.model.power_plants.contains_key(&factory_id) {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::FacilityAlreadyExists {
                    facility_id: factory_id,
                },
            };
        }
        if let Err(reason) = self.ensure_owner_exists(&owner) {
            return WorldEventKind::ActionRejected { reason };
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

        let electricity_cost = self.config.economy.factory_build_electricity_cost;
        let hardware_cost = self.config.economy.factory_build_hardware_cost;

        let available_electricity = self
            .owner_stock(&owner)
            .map(|stock| stock.get(ResourceKind::Electricity))
            .unwrap_or(0);
        if available_electricity < electricity_cost {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::InsufficientResource {
                    owner,
                    kind: ResourceKind::Electricity,
                    requested: electricity_cost,
                    available: available_electricity,
                },
            };
        }
        let available_hardware = self
            .owner_stock(&owner)
            .map(|stock| stock.get(ResourceKind::Data))
            .unwrap_or(0);
        if available_hardware < hardware_cost {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::InsufficientResource {
                    owner,
                    kind: ResourceKind::Data,
                    requested: hardware_cost,
                    available: available_hardware,
                },
            };
        }

        if let Err(reason) =
            self.remove_from_owner(&owner, ResourceKind::Electricity, electricity_cost)
        {
            return WorldEventKind::ActionRejected { reason };
        }
        if let Err(reason) = self.remove_from_owner(&owner, ResourceKind::Data, hardware_cost) {
            return WorldEventKind::ActionRejected { reason };
        }

        self.model.factories.insert(
            factory_id.clone(),
            Factory {
                id: factory_id.clone(),
                owner: owner.clone(),
                location_id: location_id.clone(),
                kind: factory_kind.clone(),
            },
        );
        if let Some(plant) = built_power_plant {
            self.model.power_plants.insert(factory_id.clone(), plant);
        }
        WorldEventKind::FactoryBuilt {
            owner,
            location_id,
            factory_id,
            factory_kind,
            electricity_cost,
            hardware_cost,
        }
    }

    pub(super) fn apply_schedule_recipe(
        &mut self,
        owner: ResourceOwner,
        factory_id: String,
        recipe_id: String,
        batches: i64,
    ) -> WorldEventKind {
        if recipe_id.trim().is_empty() {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::RuleDenied {
                    notes: vec!["recipe_id cannot be empty".to_string()],
                },
            };
        }
        if batches <= 0 {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::InvalidAmount { amount: batches },
            };
        }
        if let Err(reason) = self.ensure_owner_exists(&owner) {
            return WorldEventKind::ActionRejected { reason };
        }

        let Some(factory) = self.model.factories.get(&factory_id).cloned() else {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::FacilityNotFound {
                    facility_id: factory_id,
                },
            };
        };
        if factory.owner != owner {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::RuleDenied {
                    notes: vec!["factory owner mismatch".to_string()],
                },
            };
        }
        let site_owner = ResourceOwner::Location {
            location_id: factory.location_id.clone(),
        };
        if let Err(reason) = self.ensure_colocated(&owner, &site_owner) {
            return WorldEventKind::ActionRejected { reason };
        }
        if let Err(reason) = self.ensure_owner_chunks_generated(&owner, &site_owner) {
            return WorldEventKind::ActionRejected { reason };
        }

        let Some(plan) = self.config.economy.recipe_plan(recipe_id.as_str()) else {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::RuleDenied {
                    notes: vec![format!("unsupported recipe_id: {recipe_id}")],
                },
            };
        };
        if !factory
            .kind
            .eq_ignore_ascii_case(plan.required_factory_kind)
        {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "recipe {recipe_id} requires factory kind {}, got {}",
                        plan.required_factory_kind, factory.kind
                    )],
                },
            };
        }
        let recipe_scale = batches;
        let electricity_cost = plan.electricity_per_batch.saturating_mul(recipe_scale);
        let hardware_cost = plan.hardware_per_batch.saturating_mul(recipe_scale);
        let data_output = plan.data_output_per_batch.saturating_mul(recipe_scale);
        let finished_product_units = plan
            .finished_product_units_per_batch
            .saturating_mul(recipe_scale);

        let available_electricity = self
            .owner_stock(&owner)
            .map(|stock| stock.get(ResourceKind::Electricity))
            .unwrap_or(0);
        if available_electricity < electricity_cost {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::InsufficientResource {
                    owner,
                    kind: ResourceKind::Electricity,
                    requested: electricity_cost,
                    available: available_electricity,
                },
            };
        }
        let available_hardware = self
            .owner_stock(&owner)
            .map(|stock| stock.get(ResourceKind::Data))
            .unwrap_or(0);
        if available_hardware < hardware_cost {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::InsufficientResource {
                    owner,
                    kind: ResourceKind::Data,
                    requested: hardware_cost,
                    available: available_hardware,
                },
            };
        }

        if data_output > 0
            && available_hardware
                .checked_sub(hardware_cost)
                .and_then(|data_after_cost| data_after_cost.checked_add(data_output))
                .is_none()
        {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::InvalidAmount {
                    amount: data_output,
                },
            };
        }

        let deposit_debit = match self.check_recipe_deposit_and_fuel_headroom(
            &owner,
            factory.location_id.as_str(),
            plan.deposit_material_input,
            recipe_scale,
            plan.finished_product_id,
            finished_product_units,
        ) {
            Ok(debit) => debit,
            Err(reason) => return WorldEventKind::ActionRejected { reason },
        };

        if let Err(reason) =
            self.remove_from_owner(&owner, ResourceKind::Electricity, electricity_cost)
        {
            return WorldEventKind::ActionRejected { reason };
        }
        if let Err(reason) = self.remove_from_owner(&owner, ResourceKind::Data, hardware_cost) {
            return WorldEventKind::ActionRejected { reason };
        }
        if data_output > 0
            && let Err(reason) = self.add_to_owner(&owner, ResourceKind::Data, data_output)
        {
            return WorldEventKind::ActionRejected { reason };
        }
        if let Some((deposit_kind, required_deposit)) = deposit_debit {
            let debited =
                self.try_debit_owner_material(&site_owner, deposit_kind, required_deposit);
            debug_assert!(debited, "prechecked site vein deposit debit");
        }
        if plan.finished_product_id == "carbon_fuel" && finished_product_units > 0 {
            let credited =
                self.try_credit_owner_material(&owner, "carbon_fuel", finished_product_units);
            debug_assert!(credited, "prechecked carbon_fuel credit");
        }

        WorldEventKind::RecipeScheduled {
            owner,
            factory_id,
            recipe_id,
            batches,
            electricity_cost,
            hardware_cost,
            data_output,
            finished_product_id: plan.finished_product_id.to_string(),
            finished_product_units,
        }
    }

    pub(super) fn prepare_power_transfer(
        &mut self,
        from: &ResourceOwner,
        to: &ResourceOwner,
        amount: i64,
    ) -> Result<PreparedPowerTransfer, RejectReason> {
        if amount <= 0 {
            return Err(RejectReason::InvalidAmount { amount });
        }
        self.ensure_owner_exists(from)?;
        self.ensure_owner_exists(to)?;
        self.ensure_owner_chunks_generated(from, to)?;
        if matches!(from, ResourceOwner::Location { .. })
            || matches!(to, ResourceOwner::Location { .. })
        {
            return Err(RejectReason::RuleDenied {
                notes: vec![LOCATION_ELECTRICITY_POOL_REMOVED_NOTE.to_string()],
            });
        }

        let from_location = self.owner_location_id(from)?;
        let to_location = self.owner_location_id(to)?;
        if matches!(from, ResourceOwner::Agent { .. }) || matches!(to, ResourceOwner::Agent { .. })
        {
            self.ensure_colocated(from, to)?;
        }

        let seller_available_before = self
            .owner_stock(from)
            .map(|stock| stock.get(ResourceKind::Electricity))
            .unwrap_or(0);
        if seller_available_before < amount {
            return Err(RejectReason::InsufficientResource {
                owner: from.clone(),
                kind: ResourceKind::Electricity,
                requested: amount,
                available: seller_available_before,
            });
        }

        let loss = if from_location != to_location {
            let distance_km = self.power_transfer_distance_km(&from_location, &to_location)?;
            let max_distance_km = self.config.power.transfer_max_distance_km;
            if distance_km > max_distance_km {
                return Err(RejectReason::PowerTransferDistanceExceeded {
                    distance_km,
                    max_distance_km,
                });
            }
            let loss = self.power_transfer_loss(amount, distance_km);
            if loss >= amount {
                return Err(RejectReason::PowerTransferLossExceedsAmount { amount, loss });
            }
            loss
        } else {
            0
        };

        Ok(PreparedPowerTransfer {
            loss,
            quoted_price_per_pu: self
                .power_quote_view()
                .quote_power_market_price_per_pu(amount, seller_available_before),
        })
    }

    pub(super) fn transfer_power(
        &mut self,
        from: &ResourceOwner,
        to: &ResourceOwner,
        amount: i64,
        requested_price_per_pu: i64,
    ) -> Result<PowerEvent, RejectReason> {
        if requested_price_per_pu < 0 {
            return Err(RejectReason::InvalidAmount {
                amount: requested_price_per_pu,
            });
        }

        let prepared = self.prepare_power_transfer(from, to, amount)?;
        let executed_price_per_pu = self
            .power_quote_view()
            .resolve_power_transfer_price(requested_price_per_pu, prepared.quoted_price_per_pu)?;

        let delivered = amount - prepared.loss;
        self.remove_from_owner(from, ResourceKind::Electricity, amount)?;
        if delivered > 0 {
            self.add_to_owner(to, ResourceKind::Electricity, delivered)?;
        } else {
            return Err(RejectReason::PowerTransferLossExceedsAmount {
                amount,
                loss: prepared.loss,
            });
        }
        let settlement_amount = delivered.saturating_mul(executed_price_per_pu);

        Ok(PowerEvent::PowerTransferred {
            from: from.clone(),
            to: to.clone(),
            amount,
            loss: prepared.loss,
            quoted_price_per_pu: prepared.quoted_price_per_pu,
            price_per_pu: executed_price_per_pu,
            settlement_amount,
        })
    }

    pub(super) fn owner_location_id(&self, owner: &ResourceOwner) -> Result<String, RejectReason> {
        match owner {
            ResourceOwner::Agent { agent_id } => self
                .model
                .agents
                .get(agent_id)
                .map(|agent| agent.location_id.clone())
                .ok_or_else(|| RejectReason::AgentNotFound {
                    agent_id: agent_id.clone(),
                }),
            ResourceOwner::Location { location_id } => {
                if self.model.locations.contains_key(location_id) {
                    Ok(location_id.clone())
                } else {
                    Err(RejectReason::LocationNotFound {
                        location_id: location_id.clone(),
                    })
                }
            }
        }
    }

    pub(super) fn power_transfer_distance_km(
        &self,
        from_location_id: &str,
        to_location_id: &str,
    ) -> Result<i64, RejectReason> {
        let from = self.model.locations.get(from_location_id).ok_or_else(|| {
            RejectReason::LocationNotFound {
                location_id: from_location_id.to_string(),
            }
        })?;
        let to = self.model.locations.get(to_location_id).ok_or_else(|| {
            RejectReason::LocationNotFound {
                location_id: to_location_id.to_string(),
            }
        })?;
        let distance_cm = space_distance_cm(from.pos, to.pos);
        let distance_km = (distance_cm + CM_PER_KM - 1) / CM_PER_KM;
        Ok(distance_km)
    }

    pub(super) fn power_transfer_loss(&self, amount: i64, distance_km: i64) -> i64 {
        if amount <= 0 || distance_km <= 0 {
            return 0;
        }
        let bps = self.config.power.transfer_loss_per_km_bps;
        if bps <= 0 {
            return 0;
        }
        let loss = (amount as i128)
            .saturating_mul(distance_km as i128)
            .saturating_mul(bps as i128)
            / 10_000;
        loss.min(amount as i128) as i64
    }

    pub(super) fn validate_transfer(
        &self,
        from: &ResourceOwner,
        to: &ResourceOwner,
        kind: ResourceKind,
        amount: i64,
    ) -> Result<(), RejectReason> {
        if amount <= 0 {
            return Err(RejectReason::InvalidAmount { amount });
        }

        self.ensure_owner_exists(from)?;
        self.ensure_owner_exists(to)?;
        self.ensure_colocated(from, to)?;

        let available = self
            .owner_stock(from)
            .map(|stock| stock.get(kind))
            .unwrap_or(0);
        if available < amount {
            return Err(RejectReason::InsufficientResource {
                owner: from.clone(),
                kind,
                requested: amount,
                available,
            });
        }

        Ok(())
    }

    pub(super) fn apply_transfer(
        &mut self,
        from: &ResourceOwner,
        to: &ResourceOwner,
        kind: ResourceKind,
        amount: i64,
    ) -> Result<(), RejectReason> {
        self.remove_from_owner(from, kind, amount)?;
        self.add_to_owner(to, kind, amount)?;
        Ok(())
    }

    pub(in crate::kernel) fn ensure_module_visual_anchor_exists(
        &self,
        anchor: &ModuleVisualAnchor,
    ) -> Result<(), RejectReason> {
        match anchor {
            ModuleVisualAnchor::Agent { agent_id } => {
                if self.model.agents.contains_key(agent_id) {
                    Ok(())
                } else {
                    Err(RejectReason::AgentNotFound {
                        agent_id: agent_id.clone(),
                    })
                }
            }
            ModuleVisualAnchor::Location { location_id } => {
                if self.model.locations.contains_key(location_id) {
                    Ok(())
                } else {
                    Err(RejectReason::LocationNotFound {
                        location_id: location_id.clone(),
                    })
                }
            }
            ModuleVisualAnchor::Absolute { pos } => {
                if self.config.space.contains(*pos) {
                    Ok(())
                } else {
                    Err(RejectReason::PositionOutOfBounds { pos: *pos })
                }
            }
        }
    }

    pub(in crate::kernel) fn ensure_owner_exists(
        &self,
        owner: &ResourceOwner,
    ) -> Result<(), RejectReason> {
        match owner {
            ResourceOwner::Agent { agent_id } => {
                if self.model.agents.contains_key(agent_id) {
                    Ok(())
                } else {
                    Err(RejectReason::AgentNotFound {
                        agent_id: agent_id.clone(),
                    })
                }
            }
            ResourceOwner::Location { location_id } => {
                if self.model.locations.contains_key(location_id) {
                    Ok(())
                } else {
                    Err(RejectReason::LocationNotFound {
                        location_id: location_id.clone(),
                    })
                }
            }
        }
    }

    /// Classifies whether two kernel resource owners qualify for a zero-distance
    /// co-located direct handoff or require cross-location transit logistics.
    pub fn classify_owner_handoff_mode(
        &self,
        from: &ResourceOwner,
        to: &ResourceOwner,
    ) -> Result<oasis7_agent_api::world_action::HandoffMode, RejectReason> {
        use oasis7_agent_api::world_action::HandoffMode;
        self.ensure_owner_exists(from)?;
        self.ensure_owner_exists(to)?;
        if let (
            ResourceOwner::Location { location_id: left },
            ResourceOwner::Location { location_id: right },
        ) = (from, to)
        {
            if left == right {
                return Err(RejectReason::LocationTransferNotAllowed {
                    from: left.clone(),
                    to: right.clone(),
                });
            }
            return Ok(HandoffMode::TransitLogistics);
        }
        let from_location = self.owner_location_id(from)?;
        let to_location = self.owner_location_id(to)?;
        if from_location == to_location {
            Ok(HandoffMode::DirectColocated)
        } else {
            Ok(HandoffMode::TransitLogistics)
        }
    }

    pub(in crate::kernel) fn ensure_colocated(
        &self,
        from: &ResourceOwner,
        to: &ResourceOwner,
    ) -> Result<(), RejectReason> {
        match (from, to) {
            (ResourceOwner::Agent { agent_id }, ResourceOwner::Location { location_id }) => {
                let agent =
                    self.model
                        .agents
                        .get(agent_id)
                        .ok_or_else(|| RejectReason::AgentNotFound {
                            agent_id: agent_id.clone(),
                        })?;
                if agent.location_id != *location_id {
                    return Err(RejectReason::AgentNotAtLocation {
                        agent_id: agent_id.clone(),
                        location_id: location_id.clone(),
                    });
                }
            }
            (ResourceOwner::Location { location_id }, ResourceOwner::Agent { agent_id }) => {
                let agent =
                    self.model
                        .agents
                        .get(agent_id)
                        .ok_or_else(|| RejectReason::AgentNotFound {
                            agent_id: agent_id.clone(),
                        })?;
                if agent.location_id != *location_id {
                    return Err(RejectReason::AgentNotAtLocation {
                        agent_id: agent_id.clone(),
                        location_id: location_id.clone(),
                    });
                }
            }
            (
                ResourceOwner::Agent { agent_id },
                ResourceOwner::Agent {
                    agent_id: other_agent_id,
                },
            ) => {
                let agent =
                    self.model
                        .agents
                        .get(agent_id)
                        .ok_or_else(|| RejectReason::AgentNotFound {
                            agent_id: agent_id.clone(),
                        })?;
                let other = self.model.agents.get(other_agent_id).ok_or_else(|| {
                    RejectReason::AgentNotFound {
                        agent_id: other_agent_id.clone(),
                    }
                })?;
                if agent.location_id != other.location_id {
                    return Err(RejectReason::AgentsNotCoLocated {
                        agent_id: agent_id.clone(),
                        other_agent_id: other_agent_id.clone(),
                    });
                }
            }
            (
                ResourceOwner::Location { location_id },
                ResourceOwner::Location {
                    location_id: other_location_id,
                },
            ) => {
                return Err(RejectReason::LocationTransferNotAllowed {
                    from: location_id.clone(),
                    to: other_location_id.clone(),
                });
            }
        }
        Ok(())
    }

    pub(in crate::kernel) fn ensure_owner_chunks_generated(
        &mut self,
        from: &ResourceOwner,
        to: &ResourceOwner,
    ) -> Result<(), RejectReason> {
        self.ensure_owner_chunk_generated(from)?;
        self.ensure_owner_chunk_generated(to)?;
        Ok(())
    }

    pub(super) fn ensure_owner_chunk_generated(
        &mut self,
        owner: &ResourceOwner,
    ) -> Result<(), RejectReason> {
        if let Some(pos) = self.owner_pos(owner)? {
            self.ensure_chunk_generated_at(pos, ChunkGenerationCause::Action)?;
        }
        Ok(())
    }
}
