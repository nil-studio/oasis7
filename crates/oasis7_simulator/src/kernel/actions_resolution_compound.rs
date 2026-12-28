use super::*;

impl WorldKernel {
    pub(in crate::kernel) fn radiation_available_at(&self, harvest_pos: GeoPos) -> i64 {
        self.power_quote_view().radiation_available_at(harvest_pos)
    }

    pub(in crate::kernel::actions) fn compute_mine_compound_electricity_cost(
        &self,
        compound_mass_g: i64,
    ) -> i64 {
        let mass_kg = compound_mass_g.saturating_add(999).saturating_div(1000);
        mass_kg.saturating_mul(self.config.economy.mine_electricity_cost_per_kg)
    }

    pub(in crate::kernel::actions) fn plan_compound_extraction(
        &self,
        location_id: &str,
        compound_mass_g: i64,
    ) -> Result<Vec<(FragmentElementKind, i64)>, RejectReason> {
        let location = self.model.locations.get(location_id).ok_or_else(|| {
            RejectReason::LocationNotFound {
                location_id: location_id.to_string(),
            }
        })?;
        let budget = location.fragment_budget.as_ref().ok_or_else(|| {
            RejectReason::InsufficientResource {
                owner: ResourceOwner::Location {
                    location_id: location_id.to_string(),
                },
                kind: ResourceKind::Data,
                requested: compound_mass_g,
                available: 0,
            }
        })?;

        let total_available = budget
            .remaining_by_element_g
            .values()
            .copied()
            .filter(|amount| *amount > 0)
            .sum::<i64>();
        if total_available < compound_mass_g {
            return Err(RejectReason::InsufficientResource {
                owner: ResourceOwner::Location {
                    location_id: location_id.to_string(),
                },
                kind: ResourceKind::Data,
                requested: compound_mass_g,
                available: total_available,
            });
        }

        let mut remaining = compound_mass_g;
        let mut plan = Vec::new();
        for (element, available) in &budget.remaining_by_element_g {
            if remaining <= 0 {
                break;
            }
            if *available <= 0 {
                continue;
            }
            let consume = (*available).min(remaining);
            if consume > 0 {
                plan.push((*element, consume));
                remaining = remaining.saturating_sub(consume);
            }
        }
        if remaining > 0 {
            return Err(RejectReason::InsufficientResource {
                owner: ResourceOwner::Location {
                    location_id: location_id.to_string(),
                },
                kind: ResourceKind::Data,
                requested: compound_mass_g,
                available: compound_mass_g.saturating_sub(remaining),
            });
        }
        Ok(plan)
    }

    pub(in crate::kernel::actions) fn consume_fragment_resource_for_action(
        &mut self,
        location_id: &str,
        kind: FragmentElementKind,
        amount_g: i64,
    ) -> Result<(), RejectReason> {
        self.consume_fragment_resource(location_id, kind, amount_g)
            .map(|_| ())
            .map_err(|err| self.fragment_error_to_reject_reason(location_id, err))
    }
}
