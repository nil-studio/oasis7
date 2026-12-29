use oasis7_agent_api::world_action::ResourceKind;
use oasis7_world_state::state::{
    BorrowedColocatedHandoffDecision, classify_material_transfer_handoff_with_work,
    validate_target_material_stack_limit,
};
use std::convert::Infallible;

use super::{LogisticsSlaMetrics, World};
use crate::{
    DomainEvent, MaterialLedgerId, MaterialTransitPriority, RejectReason, WorldError, WorldEvent,
    WorldEventBody, WorldTime,
};

pub use oasis7_runtime_paged_domain_steps::domains::industrial::logistics_helpers::{
    DIRECT_COLOCATED_QUOTE_PATH_PREFIX, LogisticsTransferQuote,
};
pub(crate) use oasis7_runtime_paged_domain_steps::domains::industrial::logistics_helpers::{
    LogisticsTransferPathPlan, MATERIAL_TRANSFER_MAX_DISTANCE_KM, logistics_path_id,
    logistics_route_id, logistics_route_matches, material_transit_loss_amount,
    material_transit_loss_bps_for_state, material_transit_priority_for_profile,
    material_transit_priority_for_state, material_transit_ticks,
    max_sent_within_target_stack_limit, normalize_logistics_route_kind,
};
pub(crate) use oasis7_runtime_paged_domain_steps::domains::industrial::logistics_route_source as route_source;
use route_source::{
    PathInput, RequestedRoutes, Route, RouteSource, base_route, path_cost, requested_path,
    unmetered,
};

impl RouteSource for World {
    fn route_count(&self) -> usize {
        self.state.logistics_routes.len()
    }

    fn route(&self, key: &str) -> Option<Route<'_>> {
        self.state
            .logistics_routes
            .get_key_value(key)
            .map(base_route)
    }

    fn routes(&self) -> impl Iterator<Item = Route<'_>> {
        self.state.logistics_routes.iter().map(base_route)
    }

    fn profile_count(&self) -> usize {
        self.state.material_profiles.len()
    }

    fn loss_bps(&self, kind: &str) -> i64 {
        material_transit_loss_bps_for_kind(self, kind)
    }
}

pub(crate) struct PreparedDueMaterialTransits {
    pub(crate) bodies: Vec<WorldEventBody>,
    pub(crate) logistics_sla_metrics: LogisticsSlaMetrics,
}

pub(crate) fn material_transit_priority_for_kind(
    world: &World,
    kind: &str,
) -> MaterialTransitPriority {
    material_transit_priority_for_state(&world.state, kind)
}

pub(crate) fn material_transit_loss_bps_for_kind(world: &World, kind: &str) -> i64 {
    material_transit_loss_bps_for_state(&world.state, kind)
}

/// Resolves the immutable route/path inputs for a material transfer.
///
/// Route availability and capacity are intentionally evaluated here but not reserved. The
/// action evaluator and the quote both consume this same pure result; the action still performs
/// the authoritative reservation and ledger checks while applying the resulting event.
#[expect(
    clippy::too_many_arguments,
    reason = "Transfer path resolution preserves the action/quote input tuple explicitly."
)]
pub(crate) fn resolve_logistics_transfer_path(
    world: &World,
    from_ledger: &MaterialLedgerId,
    to_ledger: &MaterialLedgerId,
    kind: &str,
    amount: i64,
    distance_km: i64,
    priority: Option<MaterialTransitPriority>,
    route_id: Option<&str>,
    route_ids: &[String],
    auto_reroute: bool,
) -> Result<LogisticsTransferPathPlan, RejectReason> {
    let input = PathInput {
        from: from_ledger,
        to: to_ledger,
        kind,
        amount,
        distance_km,
        priority,
        legacy_id: route_id,
        route_ids,
        auto_reroute,
    };
    let plan = unmetered(route_source::resolve(world, &input, |_, _| Ok(())))
        .map_err(RejectReason::from)?;
    let route_ids = plan.route_ids().map(str::to_owned).collect::<Vec<_>>();
    Ok(LogisticsTransferPathPlan {
        effective_kind: plan.kind.to_owned(),
        route_priority: plan.priority,
        effective_distance_km: plan.distance_km,
        path_id: logistics_path_id(&route_ids),
        route_ids,
        tariff_electricity_total: plan.tariff,
        reroute_count: plan.reroute_count,
    })
}

fn route_capacity_available_amount(world: &World, route_ids: &[String]) -> Option<i64> {
    route_ids
        .iter()
        .map(|route_id| {
            world.state.logistics_routes.get(route_id).map(|route| {
                route
                    .capacity_units
                    .saturating_sub(route.reserved_capacity_units)
                    .max(0)
            })
        })
        .collect::<Option<Vec<_>>>()
        .and_then(|capacities| capacities.into_iter().min())
}

#[expect(
    clippy::too_many_arguments,
    reason = "Blocked-path diagnostics mirror the route quote input tuple for deterministic recovery hints."
)]
fn blocked_route_path_plan(
    world: &World,
    from_ledger: &MaterialLedgerId,
    to_ledger: &MaterialLedgerId,
    kind: &str,
    amount: i64,
    distance_km: i64,
    priority: Option<MaterialTransitPriority>,
    route_id: Option<&str>,
    route_ids: &[String],
) -> Option<(LogisticsTransferPathPlan, bool)> {
    let requested = RequestedRoutes::new(route_ids, route_id);
    let normalized_kind = normalize_logistics_route_kind(kind)?;
    if let Some(route_id) = route_id {
        let route = world.state.logistics_routes.get(route_id)?;
        if route_ids.is_empty()
            && !logistics_route_matches(
                route,
                from_ledger,
                to_ledger,
                normalized_kind.as_str(),
                distance_km,
                priority,
            )
        {
            return None;
        }
    }
    // A suspended route can be quoted conditionally only when the whole
    // requested route is structurally valid with the same original inputs.
    let input = PathInput {
        from: from_ledger,
        to: to_ledger,
        kind,
        amount,
        distance_km,
        priority,
        legacy_id: route_id,
        route_ids,
        auto_reroute: false,
    };
    let path = unmetered(requested_path(
        world,
        &input,
        requested,
        normalized_kind.as_str(),
        &mut |_, _| Ok(()),
    ))?;
    if path.edges().all(|route| route.is_available(amount)) {
        return None;
    }
    let cost = unmetered(path_cost(world, path, amount, &mut |_, _| Ok(())))?;
    let effective_distance_km = cost.distance_km;
    if effective_distance_km > MATERIAL_TRANSFER_MAX_DISTANCE_KM {
        return None;
    }
    let first = path.first()?.row;
    let path_unavailable = path.edges().any(|route| !route.available);
    let route_ids = path
        .edges()
        .map(|route| route.id.to_owned())
        .collect::<Vec<_>>();
    Some((
        LogisticsTransferPathPlan {
            effective_kind: first.kind.clone(),
            route_priority: Some(first.priority),
            effective_distance_km,
            path_id: logistics_path_id(&route_ids),
            route_ids,
            tariff_electricity_total: cost.tariff,
            reroute_count: 0,
        },
        path_unavailable,
    ))
}

fn resolver_error_allows_blocked_quote(reason: &RejectReason) -> bool {
    matches!(
        reason,
        RejectReason::RuleDenied { notes }
            if notes.iter().any(|note| {
                note == "requested logistics path is unavailable or at capacity"
                    || note == "no available logistics path to destination"
            })
    )
}

impl World {
    pub fn pending_material_transits_len(&self) -> usize {
        self.state.pending_material_transits.len()
    }

    /// Derives the existing transfer priority, loss, and timing rules without
    /// reserving materials or consuming a transit slot.
    #[expect(
        clippy::too_many_arguments,
        reason = "Public quote API preserves its stable transfer request argument order."
    )]
    pub fn logistics_transfer_quote(
        &self,
        requester_agent_id: &str,
        from_ledger: &MaterialLedgerId,
        to_ledger: &MaterialLedgerId,
        kind: &str,
        amount: i64,
        distance_km: i64,
        requested_priority: Option<MaterialTransitPriority>,
    ) -> Result<LogisticsTransferQuote, RejectReason> {
        self.logistics_transfer_quote_with_path(
            requester_agent_id,
            from_ledger,
            to_ledger,
            kind,
            amount,
            distance_km,
            requested_priority,
            &[],
            false,
        )
    }

    /// Derives a route-aware transfer quote without reserving materials, capacity, or a
    /// journal entry. Empty route bindings retain the legacy direct-transfer semantics.
    #[expect(
        clippy::too_many_arguments,
        reason = "Public route-aware quote API preserves its stable transfer request argument order."
    )]
    pub fn logistics_transfer_quote_with_path(
        &self,
        requester_agent_id: &str,
        from_ledger: &MaterialLedgerId,
        to_ledger: &MaterialLedgerId,
        kind: &str,
        amount: i64,
        distance_km: i64,
        requested_priority: Option<MaterialTransitPriority>,
        route_ids: &[String],
        auto_reroute: bool,
    ) -> Result<LogisticsTransferQuote, RejectReason> {
        self.logistics_transfer_quote_with_route_id(
            requester_agent_id,
            from_ledger,
            to_ledger,
            kind,
            amount,
            distance_km,
            requested_priority,
            None,
            route_ids,
            auto_reroute,
        )
    }

    /// Derives a route-aware transfer quote while preserving the legacy route
    /// binding as a distinct input for exact action/quote tuple validation.
    #[expect(
        clippy::too_many_arguments,
        reason = "Public route-bound quote API preserves its stable transfer request argument order."
    )]
    pub fn logistics_transfer_quote_with_route_id(
        &self,
        requester_agent_id: &str,
        from_ledger: &MaterialLedgerId,
        to_ledger: &MaterialLedgerId,
        kind: &str,
        amount: i64,
        distance_km: i64,
        requested_priority: Option<MaterialTransitPriority>,
        route_id: Option<&str>,
        route_ids: &[String],
        auto_reroute: bool,
    ) -> Result<LogisticsTransferQuote, RejectReason> {
        if !self.state.agents.contains_key(requester_agent_id) {
            return Err(RejectReason::AgentNotFound {
                agent_id: requester_agent_id.to_string(),
            });
        }
        if from_ledger == to_ledger {
            return Err(RejectReason::RuleDenied {
                notes: vec!["from_ledger and to_ledger cannot be the same".to_string()],
            });
        }
        if crate::WorldState::is_reserved_capability_backpressure_ledger(from_ledger)
            || crate::WorldState::is_reserved_capability_backpressure_ledger(to_ledger)
        {
            return Err(RejectReason::RuleDenied {
                notes: vec![
                    "internal capability or output-buffer ledger cannot be targeted by TransferMaterial"
                        .to_string(),
                ],
            });
        }
        if kind.trim().is_empty() {
            return Err(RejectReason::RuleDenied {
                notes: vec!["material kind cannot be empty".to_string()],
            });
        }
        if amount <= 0 {
            return Err(RejectReason::InvalidAmount { amount });
        }
        if distance_km < 0 {
            return Err(RejectReason::RuleDenied {
                notes: vec!["distance_km must be >= 0".to_string()],
            });
        }
        if distance_km > MATERIAL_TRANSFER_MAX_DISTANCE_KM {
            return Err(RejectReason::MaterialTransferDistanceExceeded {
                distance_km,
                max_distance_km: MATERIAL_TRANSFER_MAX_DISTANCE_KM,
            });
        }

        let (path_plan, route_resolution_available, path_unavailable) =
            match resolve_logistics_transfer_path(
                self,
                from_ledger,
                to_ledger,
                kind,
                amount,
                distance_km,
                requested_priority,
                route_id,
                route_ids,
                auto_reroute,
            ) {
                Ok(plan) => (Some(plan), true, false),
                Err(reason) if resolver_error_allows_blocked_quote(&reason) => {
                    if let Some((blocked_plan, path_unavailable)) = blocked_route_path_plan(
                        self,
                        from_ledger,
                        to_ledger,
                        kind,
                        amount,
                        distance_km,
                        requested_priority,
                        route_id,
                        route_ids,
                    ) {
                        // A quote reports a conditional, non-mutating capacity blocker while the
                        // action returns the same rejection reason from the shared resolver. Retain
                        // the validated path metadata so the player can identify and compare it.
                        (Some(blocked_plan), false, path_unavailable)
                    } else {
                        return Err(reason);
                    }
                }
                Err(reason) => return Err(reason),
            };

        let requested_route_ids = if route_ids.is_empty() {
            route_id
                .map(|route_id| vec![route_id.to_string()])
                .unwrap_or_default()
        } else {
            route_ids.to_vec()
        };
        let effective_kind = path_plan
            .as_ref()
            .map(|plan| plan.effective_kind.as_str())
            .or_else(|| {
                requested_route_ids
                    .first()
                    .and_then(|route_id| self.state.logistics_routes.get(route_id))
                    .map(|route| route.kind.as_str())
            })
            .unwrap_or(kind);
        let effective_distance_km = path_plan
            .as_ref()
            .map(|plan| plan.effective_distance_km)
            .unwrap_or(distance_km);
        let path_bound = path_plan
            .as_ref()
            .is_some_and(|plan| plan.path_id.is_some());
        let handoff_decision = match classify_material_transfer_handoff_with_work(
            &self.state,
            requester_agent_id,
            from_ledger,
            to_ledger,
            0,
            0,
            effective_distance_km,
            path_bound,
            None,
            &mut |_, _| Ok::<_, Infallible>(()),
        ) {
            Ok(Ok(decision)) => decision,
            Ok(Err(denial)) => {
                return Err(RejectReason::RuleDenied {
                    notes: vec![denial.rule_note().to_string()],
                });
            }
            Err(never) => match never {},
        };
        let colocated_path_id = match handoff_decision {
            BorrowedColocatedHandoffDecision::DirectColocated(scope) => Some(format!(
                "{}{}",
                DIRECT_COLOCATED_QUOTE_PATH_PREFIX,
                scope.primary_site_id().unwrap_or(scope.location_id)
            )),
            BorrowedColocatedHandoffDecision::LegacyUnanchoredZeroDistance
            | BorrowedColocatedHandoffDecision::TransitLogistics => None,
        };
        let is_direct_colocated = colocated_path_id.is_some();

        let source_amount_before = self.ledger_material_balance(from_ledger, effective_kind);
        let destination_amount_before = self.ledger_material_balance(to_ledger, effective_kind);
        let stack_limit = self
            .state
            .material_profiles
            .get(effective_kind)
            .map(|profile| profile.stack_limit);
        let route_capacity = if path_unavailable {
            Some(0)
        } else {
            path_plan
                .as_ref()
                .and_then(|plan| route_capacity_available_amount(self, plan.route_ids.as_slice()))
                .or_else(|| route_capacity_available_amount(self, requested_route_ids.as_slice()))
        };
        let (effective_priority, priority_reason) = match requested_priority {
            Some(priority) => (priority, "explicit_priority".to_string()),
            None => (
                path_plan
                    .as_ref()
                    .and_then(|plan| plan.route_priority)
                    .unwrap_or_else(|| material_transit_priority_for_kind(self, effective_kind)),
                if path_plan
                    .as_ref()
                    .and_then(|plan| plan.route_priority)
                    .is_some()
                {
                    "route_priority".to_string()
                } else {
                    "material_default_priority".to_string()
                },
            ),
        };
        let loss_bps = if effective_distance_km == 0 {
            0
        } else {
            let base_bps = material_transit_loss_bps_for_kind(self, effective_kind);
            if self.state.has_spatial_beacon_registry() {
                let eff_routes = path_plan
                    .as_ref()
                    .map(|plan| plan.route_ids.as_slice())
                    .unwrap_or(requested_route_ids.as_slice());
                self.state.effective_transit_loss_bps_per_km_for_transfer(
                    base_bps,
                    from_ledger,
                    to_ledger,
                    eff_routes,
                    self.state.time,
                )
            } else {
                base_bps
            }
        };
        let source_and_route_upper = source_amount_before
            .max(0)
            .min(route_capacity.unwrap_or(i64::MAX));
        let max_transferable_amount = max_sent_within_target_stack_limit(
            source_and_route_upper,
            destination_amount_before,
            effective_distance_km,
            loss_bps,
            stack_limit,
        );
        let raw_loss_amount = material_transit_loss_amount(amount, effective_distance_km, loss_bps);
        let raw_received_amount = amount.saturating_sub(raw_loss_amount);
        let target_stack_fits = validate_target_material_stack_limit(
            destination_amount_before,
            raw_received_amount,
            stack_limit,
        )
        .is_ok();
        let ticks_until_arrival =
            material_transit_ticks(effective_distance_km).max(u64::from(path_bound));
        let inflight_before = self.state.pending_material_transits.len();
        let tariff_electricity_total = path_plan
            .as_ref()
            .map(|plan| plan.tariff_electricity_total)
            .unwrap_or(0);
        let electricity_available = self
            .state
            .agents
            .get(requester_agent_id)
            .map(|cell| cell.state.resources.get(ResourceKind::Electricity))
            .unwrap_or_default();
        let effective_route_ids = path_plan
            .as_ref()
            .map(|plan| plan.route_ids.as_slice())
            .unwrap_or(requested_route_ids.as_slice());
        let effective_inflight_capacity = self
            .state
            .effective_default_material_transit_cap_for_routes(
                requester_agent_id,
                from_ledger,
                route_id,
                effective_route_ids,
            );
        let capacity_available = if path_bound || effective_distance_km > 0 {
            inflight_before < effective_inflight_capacity
        } else {
            true
        };
        let path_capacity_available = path_plan
            .as_ref()
            .map(|plan| {
                plan.route_ids.iter().all(|route_id| {
                    self.route(route_id)
                        .is_some_and(|route| route.is_available(amount))
                })
            })
            .unwrap_or(false);
        let submission_feasible = route_resolution_available
            && source_amount_before >= amount
            && target_stack_fits
            && capacity_available
            && path_capacity_available
            && electricity_available >= tariff_electricity_total;
        let (sent_amount, expected_loss_amount, expected_received_amount) = if submission_feasible {
            (amount, raw_loss_amount, raw_received_amount)
        } else {
            (0, 0, 0)
        };
        let recommendation = if path_unavailable {
            "route_unavailable"
        } else if source_amount_before < amount {
            "reduce_amount_or_source_materials"
        } else if !target_stack_fits {
            "reduce_amount_for_target_stack_limit"
        } else if !path_capacity_available || !capacity_available {
            "wait_for_transit_capacity"
        } else if electricity_available < tariff_electricity_total {
            "restore_power_or_use_lower_tariff_route"
        } else if is_direct_colocated {
            "submit_direct_colocated_handoff"
        } else if effective_distance_km == 0 {
            "submit_immediate_transfer"
        } else {
            "submit_transfer"
        };

        Ok(LogisticsTransferQuote {
            requester_agent_id: requester_agent_id.to_string(),
            from_ledger: from_ledger.clone(),
            to_ledger: to_ledger.clone(),
            kind: effective_kind.to_string(),
            requested_amount: amount,
            submission_feasible,
            max_transferable_amount,
            sent_amount,
            distance_km: effective_distance_km,
            loss_bps,
            expected_loss_amount,
            expected_received_amount,
            source_amount_before,
            source_amount_after: source_amount_before.saturating_sub(sent_amount),
            destination_amount_before,
            destination_expected_amount_after: destination_amount_before
                .saturating_add(expected_received_amount),
            ticks_until_arrival,
            ready_at: self
                .state
                .time
                .saturating_add(1)
                .saturating_add(ticks_until_arrival),
            effective_priority,
            priority_reason,
            inflight_before,
            inflight_capacity: effective_inflight_capacity,
            path_id: colocated_path_id
                .or_else(|| path_plan.as_ref().and_then(|plan| plan.path_id.clone())),
            route_ids: path_plan
                .as_ref()
                .map(|plan| plan.route_ids.clone())
                .unwrap_or_default(),
            tariff_electricity_total,
            reroute_count: path_plan
                .as_ref()
                .map(|plan| plan.reroute_count)
                .unwrap_or(0),
            recommendation: recommendation.to_string(),
            conditional: true,
        })
    }

    pub(crate) fn prepare_due_material_transits_at(
        &self,
        now: WorldTime,
    ) -> PreparedDueMaterialTransits {
        let mut due_jobs: Vec<_> = self
            .state
            .pending_material_transits
            .values()
            .filter(|job| job.ready_at <= now)
            .cloned()
            .collect();
        due_jobs.sort_by_key(|job| (job.ready_at, job.priority, job.job_id));

        let mut logistics_sla_metrics = self.logistics_sla_metrics.clone();
        let mut bodies = Vec::with_capacity(due_jobs.len());
        for job in due_jobs {
            let loss_amount =
                material_transit_loss_amount(job.amount, job.distance_km, job.loss_bps);
            let received_amount = job.amount.saturating_sub(loss_amount);
            logistics_sla_metrics.record_completion(job.ready_at, now, job.priority);
            bodies.push(WorldEventBody::Domain(
                DomainEvent::MaterialTransitCompleted {
                    job_id: job.job_id,
                    requester_agent_id: job.requester_agent_id,
                    from_ledger: job.from_ledger,
                    to_ledger: job.to_ledger,
                    kind: job.kind,
                    sent_amount: job.amount,
                    received_amount,
                    loss_amount,
                    distance_km: job.distance_km,
                    priority: job.priority,
                    route_id: job.route_id,
                    path_id: job.path_id,
                    route_ids: job.route_ids,
                    tariff_electricity_total: job.tariff_electricity_total,
                    reroute_count: job.reroute_count,
                },
            ));
        }
        PreparedDueMaterialTransits {
            bodies,
            logistics_sla_metrics,
        }
    }

    pub(crate) fn set_logistics_sla_metrics(&mut self, metrics: LogisticsSlaMetrics) {
        self.logistics_sla_metrics = metrics;
    }

    #[cfg(test)]
    pub(crate) fn prepared_due_material_transits_for_test(
        &self,
        now: WorldTime,
    ) -> (Vec<(u64, MaterialTransitPriority)>, LogisticsSlaMetrics) {
        let prepared = self.prepare_due_material_transits_at(now);
        let ordered = prepared
            .bodies
            .iter()
            .filter_map(|body| match body {
                WorldEventBody::Domain(DomainEvent::MaterialTransitCompleted {
                    job_id,
                    priority,
                    ..
                }) => Some((*job_id, *priority)),
                _ => None,
            })
            .collect();
        (ordered, prepared.logistics_sla_metrics)
    }

    pub(crate) fn collect_due_material_transits_for_wear(
        &self,
        now: WorldTime,
    ) -> Vec<oasis7_world_state::state::MaterialTransitJobState> {
        if !self
            .state
            .module_states
            .contains_key(oasis7_agent_api::world_action::M4_CAPABILITY_BACKPRESSURE_STATE_KEY)
        {
            return Vec::new();
        }
        let mut jobs: Vec<_> = self
            .state
            .pending_material_transits
            .values()
            .filter(|job| job.ready_at <= now && job.distance_km > 0)
            .cloned()
            .collect();
        jobs.sort_by_key(|job| (job.ready_at, job.priority, job.job_id));
        jobs
    }

    pub(crate) fn apply_mounted_drone_wear_for_settled_transits(
        &mut self,
        now: WorldTime,
        due_jobs_for_wear: &[oasis7_world_state::state::MaterialTransitJobState],
    ) -> Result<Option<WorldEvent>, WorldError> {
        if due_jobs_for_wear.is_empty() {
            return Ok(None);
        }
        let mut preview_state = self.state.clone();
        let mut latest_encoded = None;
        let mut last_job_id = 0;
        for job in due_jobs_for_wear {
            if self
                .state
                .settled_logistics_transit_ids
                .contains(&job.job_id)
                && let Some((_, encoded)) =
                    preview_state.consume_mounted_drone_service_unit_for_transit(job, now)?
            {
                latest_encoded = Some(encoded);
                last_job_id = job.job_id;
            }
        }
        if let Some(state_bytes) = latest_encoded {
            self.append_event(
                WorldEventBody::ModuleStateUpdated(oasis7_wasm_abi::ModuleStateUpdate {
                    module_id: oasis7_agent_api::world_action::M4_CAPABILITY_BACKPRESSURE_STATE_KEY
                        .to_string(),
                    trace_id: format!("drone-wear:{now}:{last_job_id}"),
                    state: state_bytes,
                }),
                None,
            )?;
            return Ok(self.journal.events.last().cloned());
        }
        Ok(None)
    }

    pub(crate) fn process_due_material_transits(&mut self) -> Result<Vec<WorldEvent>, WorldError> {
        let now = self.state.time;
        let wave3_due_bodies = self.preview_phase4_wave3_due_transits(now);
        let due_jobs_for_wear = self.collect_due_material_transits_for_wear(now);
        let wave2_due_bodies =
            if super::phase4_wave2_adapter::is_phase4_wave2_corridor_mode_active(&self.state) {
                let mut cursor = (self.next_event_id, self.next_event_id_era);
                self.prepare_due_material_transits_at(now)
                    .bodies
                    .into_iter()
                    .map(|body| {
                        let (id, next_id, next_era) =
                            Self::preview_next_event_id(cursor.0, cursor.1);
                        cursor = (next_id, next_era);
                        (id, now, body)
                    })
                    .collect()
            } else {
                Vec::new()
            };
        let prev_next_event_id = self.next_event_id;
        self.install_staged_industrial(
            &super::staged_writes::StagedDueMaterialTransits { now: Some(now) },
            None,
        )?;
        let wave3_persisted_ev = self.persist_phase4_wave3_transit_events(&wave3_due_bodies)?;
        let _ = self.apply_mounted_drone_wear_for_settled_transits(now, &due_jobs_for_wear)?;
        if !wave2_due_bodies.is_empty() {
            let _ = self.persist_phase4_corridor_logistics_events(&wave2_due_bodies)?;
        }
        let added = self.next_event_id.saturating_sub(prev_next_event_id) as usize;
        let start = self.journal.events.len().saturating_sub(added);
        Ok(self.reconstruct_wave3_due_transit_events(
            now,
            prev_next_event_id,
            &wave3_due_bodies,
            wave3_persisted_ev,
            &self.journal.events[start..],
        ))
    }
}
