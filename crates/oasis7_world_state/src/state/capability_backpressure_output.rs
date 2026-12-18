//! Bounded `OutputContainerSpec` prechecks, `FactoryOutputBufferHeldV1` overflow
//! retention, conservation-verified dual byproduct clearance reducers, and
//! unified factory backpressure read-model projection (`§6.9.2`).
// dark: #9839

use std::collections::{BTreeMap, BTreeSet};

use oasis7_agent_api::world_action::{
    BackfillSlagSubgradeRequestV1, BackfillTargetV1, ByproductClearanceComparisonViewV1,
    ByproductClearanceQuoteV1, ByproductClearedToSinkReceiptV1, CapabilityHostTarget,
    ClearByproductToSinkRequestV1, FactoryCapabilityBackpressureViewV1, FactoryOutputBufferHeldV1,
    MAX_STRUCTURAL_FRAME_SLAG_OFFSET, MountedCapabilitySlot, OutputContainerFull,
    OutputContainerOccupancyEntryV1, OutputContainerSpec, SlagSubgradeBackfillQuoteV1,
    SlagSubgradeBackfillReceiptV1, apply_slag_offset_to_factory_spec,
    clearance_electricity_cost_for_units, compute_bounded_slag_backfill,
    is_industrial_byproduct_kind, site_subgrade_sink_ledger, site_waste_sink_ledger,
};

use super::super::industry_transition::PreparedMaterialTransfer;
use super::super::*;
use super::{
    deterministic_sub_transfer_id, ledger_balance, resolve_host_target_scope_for_write,
    resolve_ledger_scope_for_write,
};

/// Tuple outcome returned by [`WorldState::execute_backfill_slag_subgrade`].
pub type SlagSubgradeBackfillOutcome = (
    SlagSubgradeBackfillReceiptV1,
    Option<FactoryModuleSpec>,
    Vec<DomainEvent>,
    Vec<u8>,
);

/// Classify whether a settled material stack in `factory.output_ledger` occupies an
/// output container slot on `factory`, even when `spec.per_kind_capacity` omits a
/// numeric cap for that product, while excluding co-located raw/upstream feedstocks.
fn is_settled_factory_output_kind(
    factory: &FactoryState,
    spec: Option<&OutputContainerSpec>,
    kind: &str,
) -> bool {
    if spec.is_some_and(|s| s.per_kind_capacity.contains_key(kind))
        || is_industrial_byproduct_kind(kind)
    {
        return true;
    }
    if factory.input_ledger == factory.output_ledger
        && matches!(
            kind,
            "structural_frame" | "heat_coil" | "refractory_brick" | "circuit_board" | "servo_motor"
        )
    {
        return false;
    }
    if matches!(
        kind,
        "iron_ore" | "copper_ore" | "silicate_ore" | "carbon_fuel"
    ) {
        return factory.spec.tags.iter().any(|t| t == "miner");
    }
    if factory.input_ledger == factory.output_ledger
        && matches!(
            kind,
            "iron_ingot" | "copper_wire" | "polymer_resin" | "alloy_plate"
        )
        && factory.spec.tags.iter().any(|t| t == "assembler")
        && !factory.spec.tags.iter().any(|t| t == "smelter")
    {
        return false;
    }
    true
}

impl WorldState {
    /// Jointly check `current_output + in_flight_reserved_output + planned_produce_and_byproducts`
    /// against `factory_id`'s configured [`OutputContainerSpec`] (`§6.9.2`).
    ///
    /// Returns `Ok(())` when no `OutputContainerSpec` is configured on `factory_id`,
    /// preserving legacy unbounded default fixtures.
    pub fn check_factory_output_container_capacity(
        &self,
        factory_id: &str,
        planned_produce: &[MaterialStack],
        planned_byproducts: &[MaterialStack],
    ) -> Result<(), Box<OutputContainerFull>> {
        self.check_factory_output_container_capacity_inner(
            factory_id,
            planned_produce,
            planned_byproducts,
            true,
            None,
        )
    }

    /// Check whether a completing in-flight job's outputs still fit inside `factory_id`'s
    /// `OutputContainerSpec` (excluding `completing_job_id` from `pending_recipe_jobs`).
    pub fn check_factory_output_container_capacity_for_completing_job(
        &self,
        completing_job_id: ActionId,
        factory_id: &str,
        produce: &[MaterialStack],
        byproducts: &[MaterialStack],
    ) -> Result<(), Box<OutputContainerFull>> {
        self.check_factory_output_container_capacity_inner(
            factory_id,
            produce,
            byproducts,
            true,
            Some(completing_job_id),
        )
    }

    /// Check whether a buffer-held output batch can now release into `factory_id`'s container,
    /// excluding other off-container `buffer_held_outputs` batches to avoid multi-batch deadlock.
    pub fn check_factory_output_container_capacity_excluding_held(
        &self,
        factory_id: &str,
        held_stacks: &[MaterialStack],
    ) -> Result<(), Box<OutputContainerFull>> {
        self.check_factory_output_container_capacity_inner(
            factory_id,
            held_stacks,
            &[],
            false,
            None,
        )
    }

    fn check_factory_output_container_capacity_inner(
        &self,
        factory_id: &str,
        planned_produce: &[MaterialStack],
        planned_byproducts: &[MaterialStack],
        include_buffer_held: bool,
        exclude_job_id: Option<ActionId>,
    ) -> Result<(), Box<OutputContainerFull>> {
        let Ok(registry) = self.capability_backpressure_registry() else {
            return Ok(());
        };
        let Some(spec) = registry.output_container_specs.get(factory_id) else {
            return Ok(());
        };
        let Some(factory) = self.factories.get(factory_id) else {
            return Ok(());
        };
        let output_ledger = &factory.output_ledger;

        let mut planned_by_kind = BTreeMap::<String, u64>::new();
        for stack in planned_produce.iter().chain(planned_byproducts.iter()) {
            if stack.amount > 0 && !stack.kind.trim().is_empty() {
                let entry = planned_by_kind.entry(stack.kind.clone()).or_default();
                *entry = entry.saturating_add(stack.amount as u64);
            }
        }
        if planned_by_kind.is_empty() {
            return Ok(());
        }

        let mut in_flight_by_kind = BTreeMap::<String, u64>::new();
        for job in self.pending_recipe_jobs.values() {
            if exclude_job_id == Some(job.job_id) {
                continue;
            }
            if job.factory_id == factory_id || &job.output_ledger == output_ledger {
                for stack in job.produce.iter().chain(job.byproducts.iter()) {
                    if stack.amount > 0 {
                        let entry = in_flight_by_kind.entry(stack.kind.clone()).or_default();
                        *entry = entry.saturating_add(stack.amount as u64);
                    }
                }
            }
        }
        if include_buffer_held {
            for held in registry.buffer_held_outputs.values() {
                if held.factory_id == factory_id || &held.output_ledger == output_ledger {
                    for stack in &held.held_stacks {
                        if stack.amount > 0 {
                            let entry = in_flight_by_kind.entry(stack.kind.clone()).or_default();
                            *entry = entry.saturating_add(stack.amount as u64);
                        }
                    }
                }
            }
        }

        let mut tracked_kinds = BTreeSet::<String>::new();
        for kind in spec.per_kind_capacity.keys() {
            tracked_kinds.insert(kind.clone());
        }
        for kind in in_flight_by_kind.keys() {
            tracked_kinds.insert(kind.clone());
        }
        for kind in planned_by_kind.keys() {
            tracked_kinds.insert(kind.clone());
        }
        if let Some(balances) = (output_ledger == &MaterialLedgerId::World)
            .then(|| {
                self.material_ledgers
                    .get(&MaterialLedgerId::World)
                    .filter(|m| !m.is_empty())
                    .unwrap_or(&self.materials)
            })
            .or_else(|| self.material_ledgers.get(output_ledger))
        {
            for (kind, &amt) in balances {
                if amt > 0 && is_settled_factory_output_kind(factory, Some(spec), kind) {
                    tracked_kinds.insert(kind.clone());
                }
            }
        }

        let distinct_after = tracked_kinds
            .iter()
            .filter(|kind| {
                let settled = ledger_balance(self, output_ledger, kind).max(0) as u64;
                let inflight = in_flight_by_kind.get(*kind).copied().unwrap_or(0);
                let planned = planned_by_kind.get(*kind).copied().unwrap_or(0);
                settled.saturating_add(inflight).saturating_add(planned) > 0
            })
            .count();
        let distinct_slots_used = u8::try_from(distinct_after).unwrap_or(u8::MAX);

        // 1. Check per-kind capacity limits first (byproducts and main outputs).
        for (kind, &planned) in &planned_by_kind {
            if let Some(&capacity_limit) = spec.per_kind_capacity.get(kind) {
                let current_output = ledger_balance(self, output_ledger, kind).max(0) as u64;
                let in_flight_reserved_output = in_flight_by_kind.get(kind).copied().unwrap_or(0);
                let total_required = current_output
                    .saturating_add(in_flight_reserved_output)
                    .saturating_add(planned);
                if total_required > capacity_limit {
                    return Err(Box::new(OutputContainerFull {
                        factory_id: factory_id.to_string(),
                        output_ledger: output_ledger.clone(),
                        blocking_kind: kind.clone(),
                        current_output,
                        in_flight_reserved_output,
                        planned_output: planned,
                        capacity_limit,
                        shortfall_capacity: total_required - capacity_limit,
                        distinct_slots_used,
                        max_distinct_slots: spec.max_distinct_slots,
                        slot_limit_exceeded: false,
                    }));
                }
            }
        }

        // 2. Check max_distinct_slots across distinct output/byproduct stacks.
        if distinct_after > usize::from(spec.max_distinct_slots) {
            let blocking_kind = planned_by_kind
                .keys()
                .find(|kind| {
                    let settled = ledger_balance(self, output_ledger, kind).max(0) as u64;
                    let inflight = in_flight_by_kind.get(*kind).copied().unwrap_or(0);
                    settled == 0 && inflight == 0
                })
                .or_else(|| planned_by_kind.keys().next())
                .cloned()
                .unwrap_or_default();
            let planned_output = planned_by_kind.get(&blocking_kind).copied().unwrap_or(1);
            let capacity_limit = spec
                .per_kind_capacity
                .get(&blocking_kind)
                .copied()
                .unwrap_or(0);
            return Err(Box::new(OutputContainerFull {
                factory_id: factory_id.to_string(),
                output_ledger: output_ledger.clone(),
                blocking_kind,
                current_output: 0,
                in_flight_reserved_output: 0,
                planned_output,
                capacity_limit,
                shortfall_capacity: planned_output.max(1),
                distinct_slots_used,
                max_distinct_slots: spec.max_distinct_slots,
                slot_limit_exceeded: true,
            }));
        }

        Ok(())
    }

    /// Hold an already-running job's completed outputs in `FactoryOutputBufferHeldV1`
    /// if the factory's `OutputContainerSpec` shrank mid-flight and cannot currently fit them.
    #[expect(
        clippy::too_many_arguments,
        reason = "Explicit output buffer-held record binds job, factory, recipe, ledger, and held stacks."
    )]
    pub fn hold_factory_output_in_buffer(
        &mut self,
        job_id: ActionId,
        factory_id: &str,
        recipe_id: &str,
        output_ledger: &MaterialLedgerId,
        stacks: Vec<MaterialStack>,
        reason: impl Into<String>,
        now: WorldTime,
    ) -> Result<(FactoryOutputBufferHeldV1, Vec<u8>), WorldError> {
        let mut registry = self.capability_backpressure_registry()?;
        if let Some(existing) = registry.buffer_held_outputs.get(&job_id).cloned() {
            let encoded = registry.encode_bytes();
            return Ok((existing, encoded));
        }
        let record = FactoryOutputBufferHeldV1 {
            job_id,
            factory_id: factory_id.to_string(),
            recipe_id: recipe_id.to_string(),
            output_ledger: output_ledger.clone(),
            held_stacks: stacks,
            held_at_tick: now,
            reason: reason.into(),
        };
        registry.buffer_held_outputs.insert(job_id, record.clone());
        let encoded = self.store_capability_backpressure_registry(&registry);
        Ok((record, encoded))
    }

    /// Read-only quote for `ClearByproductToSink`.
    pub fn quote_clear_byproduct_to_sink(
        &self,
        operator_agent_id: &str,
        factory_id: &str,
        kind: &str,
        requested_amount: i64,
    ) -> ByproductClearanceQuoteV1 {
        let electricity_before = self
            .agents
            .get(operator_agent_id)
            .map(|cell| cell.state.resources.get(ResourceKind::Electricity))
            .unwrap_or(0);
        let Some(factory) = self.factories.get(factory_id) else {
            return ByproductClearanceQuoteV1 {
                factory_id: factory_id.to_string(),
                site_id: String::new(),
                output_ledger: MaterialLedgerId::World,
                sink_ledger: site_waste_sink_ledger("unknown"),
                kind: kind.to_string(),
                requested_amount,
                available_amount: 0,
                electricity_cost: 0,
                electricity_before,
                electricity_after: None,
                can_execute: false,
                blocking_reason: Some(format!("factory not found: {factory_id}")),
            };
        };
        let sink_ledger = site_waste_sink_ledger(&factory.site_id);
        let available_amount = ledger_balance(self, &factory.output_ledger, kind);
        let electricity_cost_opt = clearance_electricity_cost_for_units(requested_amount);
        let electricity_cost = electricity_cost_opt.unwrap_or(0);
        let mut blocking_reason = None;

        if !self.agents.contains_key(operator_agent_id) {
            blocking_reason = Some(format!("operator agent not found: {operator_agent_id}"));
        } else if !is_industrial_byproduct_kind(kind) {
            blocking_reason = Some(format!(
                "material `{kind}` is not an industrial byproduct eligible for waste-sink clearance"
            ));
        } else if requested_amount <= 0 {
            blocking_reason = Some(format!(
                "clearance amount must be > 0, got {requested_amount}"
            ));
        } else if electricity_cost_opt.is_none() {
            blocking_reason = Some(format!(
                "clearance electricity cost overflow for amount={requested_amount}"
            ));
        } else if let Err(err) = resolve_host_target_scope_for_write(
            self,
            operator_agent_id,
            &CapabilityHostTarget::Factory {
                factory_id: factory_id.to_string(),
            },
        ) {
            blocking_reason = Some(err);
        } else if available_amount < requested_amount {
            blocking_reason = Some(format!(
                "insufficient settled byproduct `{kind}` in factory output_ledger: requested={requested_amount} available={available_amount}"
            ));
        } else if electricity_before < electricity_cost {
            blocking_reason = Some(format!(
                "insufficient owner Electricity for byproduct clearance: need={electricity_cost} available={electricity_before}"
            ));
        }

        let can_execute = blocking_reason.is_none();
        ByproductClearanceQuoteV1 {
            factory_id: factory_id.to_string(),
            site_id: factory.site_id.clone(),
            output_ledger: factory.output_ledger.clone(),
            sink_ledger,
            kind: kind.to_string(),
            requested_amount,
            available_amount,
            electricity_cost,
            electricity_before,
            electricity_after: can_execute.then(|| electricity_before - electricity_cost),
            can_execute,
            blocking_reason,
        }
    }

    /// Read-only quote for `BackfillSlagSubgrade`.
    pub fn quote_backfill_slag_subgrade(
        &self,
        operator_agent_id: &str,
        slag_ledger: &MaterialLedgerId,
        consume_ledger: &MaterialLedgerId,
        target: &BackfillTargetV1,
        requested_structural_frame_offset: i64,
    ) -> SlagSubgradeBackfillQuoteV1 {
        let site_id = target.site_id().to_string();
        let subgrade_sink_ledger = site_subgrade_sink_ledger(&site_id);
        let base_structural_frame_cost = target.base_structural_frame_cost();
        let slag_available = ledger_balance(self, slag_ledger, "slag");
        let structural_frame_available = ledger_balance(self, consume_ledger, "structural_frame");

        let mut blocking_reason = None;
        let mut structural_frame_offset = 0;
        let mut slag_required = 0;

        match compute_bounded_slag_backfill(
            base_structural_frame_cost,
            requested_structural_frame_offset,
        ) {
            Ok((offset, slag)) => {
                structural_frame_offset = offset;
                slag_required = slag;
            }
            Err(err) => blocking_reason = Some(err),
        }

        if blocking_reason.is_none() && !self.agents.contains_key(operator_agent_id) {
            blocking_reason = Some(format!("operator agent not found: {operator_agent_id}"));
        }
        if blocking_reason.is_none()
            && matches!(target, BackfillTargetV1::BuildFactory { .. })
            && consume_ledger != &MaterialLedgerId::agent(operator_agent_id)
        {
            blocking_reason = Some(format!(
                "BuildFactory backfill consume_ledger must match builder agent ledger agent:{operator_agent_id}, got {consume_ledger}"
            ));
        }

        if blocking_reason.is_none() {
            match (
                resolve_ledger_scope_for_write(self, operator_agent_id, slag_ledger),
                resolve_ledger_scope_for_write(self, operator_agent_id, consume_ledger),
                resolve_host_target_scope_for_write(
                    self,
                    operator_agent_id,
                    &CapabilityHostTarget::Site {
                        site_id: site_id.clone(),
                    },
                ),
            ) {
                (Ok(slag_scope), Ok(consume_scope), Ok(site_scope)) => {
                    if slag_scope.location_id != site_scope.location_id {
                        blocking_reason = Some(format!(
                            "slag_ledger ({}) is not co-located with build site {} ({})",
                            slag_scope.location_id, site_id, site_scope.location_id
                        ));
                    } else if consume_scope.location_id != site_scope.location_id {
                        blocking_reason = Some(format!(
                            "consume_ledger ({}) is not co-located with build site {} ({})",
                            consume_scope.location_id, site_id, site_scope.location_id
                        ));
                    }
                }
                (Err(err), _, _) | (_, Err(err), _) | (_, _, Err(err)) => {
                    blocking_reason = Some(err);
                }
            }
        }

        let net_structural_frame_cost =
            base_structural_frame_cost.saturating_sub(structural_frame_offset);
        if blocking_reason.is_none() && slag_available < slag_required {
            blocking_reason = Some(format!(
                "insufficient settled slag for subgrade backfill: need={slag_required} available={slag_available}"
            ));
        }
        if blocking_reason.is_none() && structural_frame_available < net_structural_frame_cost {
            blocking_reason = Some(format!(
                "insufficient structural_frame after slag offset: need={net_structural_frame_cost} available={structural_frame_available}"
            ));
        }

        SlagSubgradeBackfillQuoteV1 {
            site_id,
            slag_ledger: slag_ledger.clone(),
            subgrade_sink_ledger,
            base_structural_frame_cost,
            structural_frame_offset,
            net_structural_frame_cost,
            slag_required,
            slag_available,
            structural_frame_available,
            can_execute: blocking_reason.is_none(),
            blocking_reason,
        }
    }

    /// Execute atomic `ClearByproductToSink`:
    /// debits `Electricity` from `operator_agent_id` into World treasury `resources[Electricity]`
    /// and transfers `amount` of byproduct from `factory.output_ledger` into `waste-sink:<site_id>`.
    pub fn execute_clear_byproduct_to_sink(
        &mut self,
        action_id: ActionId,
        operator_agent_id: &str,
        request: &ClearByproductToSinkRequestV1,
        now: WorldTime,
    ) -> Result<(ByproductClearedToSinkReceiptV1, DomainEvent, Vec<u8>), WorldError> {
        let invalid = |reason: String| WorldError::ResourceBalanceInvalid { reason };
        if request.request_id.trim().is_empty() {
            return Err(invalid(
                "clear_byproduct_to_sink request_id cannot be empty".into(),
            ));
        }
        let mut registry = self.capability_backpressure_registry()?;
        if let Some(existing) = registry
            .byproduct_clearance_receipts
            .get(&request.request_id)
            .cloned()
        {
            let matches = existing.operator_agent_id == operator_agent_id
                && existing.factory_id == request.factory_id
                && existing.kind == request.kind
                && existing.cleared_amount == request.amount;
            if !matches {
                return Err(invalid(format!(
                    "clear_byproduct_to_sink request_id conflict: {}",
                    request.request_id
                )));
            }
            let replay_event = DomainEvent::MaterialTransferred {
                transfer_id: Some(existing.transfer_id),
                requester_agent_id: existing.operator_agent_id.clone(),
                from_ledger: existing.from_output_ledger.clone(),
                to_ledger: existing.to_sink_ledger.clone(),
                kind: existing.kind.clone(),
                amount: existing.cleared_amount,
                distance_km: 0,
                priority: MaterialTransitPriority::Standard,
                route_id: None,
            };
            let encoded = registry.encode_bytes();
            return Ok((existing, replay_event, encoded));
        }

        if !self.agents.contains_key(operator_agent_id) {
            return Err(WorldError::AgentNotFound {
                agent_id: operator_agent_id.to_string(),
            });
        }
        let quote = self.quote_clear_byproduct_to_sink(
            operator_agent_id,
            &request.factory_id,
            &request.kind,
            request.amount,
        );
        if !quote.can_execute {
            return Err(invalid(
                quote
                    .blocking_reason
                    .unwrap_or_else(|| "clear_byproduct_to_sink rejected".into()),
            ));
        }

        let transfer_id =
            deterministic_sub_transfer_id(action_id, 0xC1EA_B790, &request.request_id);
        let transfer_event = DomainEvent::MaterialTransferred {
            transfer_id: Some(transfer_id),
            requester_agent_id: operator_agent_id.to_string(),
            from_ledger: quote.output_ledger.clone(),
            to_ledger: quote.sink_ledger.clone(),
            kind: request.kind.clone(),
            amount: request.amount,
            distance_km: 0,
            priority: MaterialTransitPriority::Standard,
            route_id: None,
        };
        let prepared_transfer = PreparedMaterialTransfer::prepare(self, &transfer_event, now)?;

        // Prepare electricity debit -> World treasury conservation before mutating self.
        let mut updated_operator = self
            .agents
            .get(operator_agent_id)
            .expect("verified operator agent")
            .clone();
        updated_operator
            .state
            .resources
            .remove(ResourceKind::Electricity, quote.electricity_cost)
            .map_err(|err| invalid(format!("clearance electricity debit failed: {err:?}")))?;
        updated_operator.last_active = now;
        let next_treasury_electricity = self
            .resources
            .get(&ResourceKind::Electricity)
            .copied()
            .unwrap_or(0)
            .checked_add(quote.electricity_cost)
            .ok_or_else(|| invalid("world treasury electricity overflow".into()))?;

        // Install both material transfer and conserved electricity debit atomically.
        prepared_transfer.install(self);
        self.agents
            .insert(operator_agent_id.to_string(), updated_operator);
        self.resources
            .insert(ResourceKind::Electricity, next_treasury_electricity);

        let receipt = ByproductClearedToSinkReceiptV1 {
            receipt_id: format!("byproduct-cleared:{}", request.request_id),
            request_id: request.request_id.clone(),
            transfer_id,
            operator_agent_id: operator_agent_id.to_string(),
            factory_id: request.factory_id.clone(),
            site_id: quote.site_id,
            from_output_ledger: quote.output_ledger,
            to_sink_ledger: quote.sink_ledger,
            kind: request.kind.clone(),
            cleared_amount: request.amount,
            electricity_cost: quote.electricity_cost,
            cleared_at_tick: now,
        };
        registry
            .byproduct_clearance_receipts
            .insert(request.request_id.clone(), receipt.clone());
        let encoded = self.store_capability_backpressure_registry(&registry);
        Ok((receipt, transfer_event, encoded))
    }

    /// Execute atomic `BackfillSlagSubgrade`:
    /// verifies co-location, consumes `offset * SLAG_UNITS_PER_STRUCTURAL_FRAME_OFFSET`
    /// settled `slag` into `subgrade-sink:<site_id>`, and:
    /// - for `BackfillTargetV1::BuildFactory`: returns the adjusted `FactoryModuleSpec`
    ///   with `structural_frame` reduced by `offset` so the enclosing construction
    ///   transaction commits both `slag` sink and reduced `structural_frame` atomically;
    /// - for `BackfillTargetV1::RoutePrep`: also consumes `(base_structural_frame_cost - offset)`
    ///   `structural_frame` into `subgrade-sink:<site_id>` in the same transaction.
    pub fn execute_backfill_slag_subgrade(
        &mut self,
        action_id: ActionId,
        build_job_id: Option<ActionId>,
        operator_agent_id: &str,
        request: &BackfillSlagSubgradeRequestV1,
        now: WorldTime,
    ) -> Result<SlagSubgradeBackfillOutcome, WorldError> {
        let invalid = |reason: String| WorldError::ResourceBalanceInvalid { reason };
        if request.request_id.trim().is_empty() {
            return Err(invalid(
                "backfill_slag_subgrade request_id cannot be empty".into(),
            ));
        }
        let request_target_digest = request.target.canonical_digest();
        let mut registry = self.capability_backpressure_registry()?;
        if let Some(existing) = registry
            .slag_backfill_receipts
            .get(&request.request_id)
            .cloned()
        {
            let matches = existing.operator_agent_id == operator_agent_id
                && existing.build_job_id == build_job_id
                && existing.site_id == request.target.site_id()
                && existing.slag_ledger == request.slag_ledger
                && existing.consume_ledger == request.consume_ledger
                && existing.structural_frame_offset == request.requested_structural_frame_offset
                && existing.target_digest == request_target_digest;
            if !matches {
                return Err(invalid(format!(
                    "backfill_slag_subgrade request_id conflict: {}",
                    request.request_id
                )));
            }
            let adjusted_spec = match &request.target {
                BackfillTargetV1::BuildFactory { spec, .. } => Some(
                    apply_slag_offset_to_factory_spec(spec, existing.structural_frame_offset)
                        .map_err(invalid)?,
                ),
                BackfillTargetV1::RoutePrep { .. } => None,
            };
            let encoded = registry.encode_bytes();
            return Ok((existing, adjusted_spec, Vec::new(), encoded));
        }

        if !self.agents.contains_key(operator_agent_id) {
            return Err(WorldError::AgentNotFound {
                agent_id: operator_agent_id.to_string(),
            });
        }
        let quote = self.quote_backfill_slag_subgrade(
            operator_agent_id,
            &request.slag_ledger,
            &request.consume_ledger,
            &request.target,
            request.requested_structural_frame_offset,
        );
        if !quote.can_execute {
            return Err(invalid(
                quote
                    .blocking_reason
                    .unwrap_or_else(|| "backfill_slag_subgrade rejected".into()),
            ));
        }

        let site_scope = resolve_host_target_scope_for_write(
            self,
            operator_agent_id,
            &CapabilityHostTarget::Site {
                site_id: quote.site_id.clone(),
            },
        )
        .map_err(invalid)?;

        let (adjusted_spec, target_summary) = match &request.target {
            BackfillTargetV1::BuildFactory { site_id, spec } => {
                let adjusted =
                    apply_slag_offset_to_factory_spec(spec, quote.structural_frame_offset)
                        .map_err(invalid)?;
                (
                    Some(adjusted),
                    format!("build_factory:{}:site:{}", spec.factory_id, site_id),
                )
            }
            BackfillTargetV1::RoutePrep {
                site_id, route_id, ..
            } => (None, format!("route_prep:{route_id}:site:{site_id}")),
        };

        let slag_transfer_id =
            deterministic_sub_transfer_id(action_id, 0x51A6_BACF, &request.request_id);
        let slag_transfer_event = DomainEvent::MaterialTransferred {
            transfer_id: Some(slag_transfer_id),
            requester_agent_id: operator_agent_id.to_string(),
            from_ledger: request.slag_ledger.clone(),
            to_ledger: quote.subgrade_sink_ledger.clone(),
            kind: "slag".to_string(),
            amount: quote.slag_required,
            distance_km: 0,
            priority: MaterialTransitPriority::Standard,
            route_id: None,
        };
        let prepared_slag = PreparedMaterialTransfer::prepare(self, &slag_transfer_event, now)?;

        let mut events = vec![slag_transfer_event];
        if matches!(request.target, BackfillTargetV1::RoutePrep { .. }) {
            let frame_transfer_id =
                deterministic_sub_transfer_id(action_id, 0xF2A3_BACF, &request.request_id);
            let frame_event = DomainEvent::MaterialTransferred {
                transfer_id: Some(frame_transfer_id),
                requester_agent_id: operator_agent_id.to_string(),
                from_ledger: request.consume_ledger.clone(),
                to_ledger: quote.subgrade_sink_ledger.clone(),
                kind: "structural_frame".to_string(),
                amount: quote.net_structural_frame_cost,
                distance_km: 0,
                priority: MaterialTransitPriority::Standard,
                route_id: None,
            };
            // Stage on a temporary clone after slag transfer so neither installs if frame fails.
            let mut preview = self.clone();
            prepared_slag.install(&mut preview);
            let prepared_frame = PreparedMaterialTransfer::prepare(&preview, &frame_event, now)?;
            prepared_frame.install(&mut preview);
            self.material_ledgers = preview.material_ledgers;
            self.materials = preview.materials;
            self.direct_material_transfer_receipts = preview.direct_material_transfer_receipts;
            self.agents = preview.agents;
            events.push(frame_event);
        } else {
            prepared_slag.install(self);
        }

        let receipt = SlagSubgradeBackfillReceiptV1 {
            receipt_id: format!("slag-backfill:{}", request.request_id),
            request_id: request.request_id.clone(),
            slag_transfer_id,
            build_job_id,
            operator_agent_id: operator_agent_id.to_string(),
            site_id: quote.site_id,
            location_id: site_scope.location_id,
            slag_ledger: request.slag_ledger.clone(),
            consume_ledger: request.consume_ledger.clone(),
            subgrade_sink_ledger: quote.subgrade_sink_ledger,
            slag_consumed: quote.slag_required,
            base_structural_frame_cost: quote.base_structural_frame_cost,
            structural_frame_offset: quote.structural_frame_offset,
            net_structural_frame_consumed: quote.net_structural_frame_cost,
            target_summary,
            target_digest: request_target_digest,
            settled_at_tick: now,
        };
        registry
            .slag_backfill_receipts
            .insert(request.request_id.clone(), receipt.clone());
        let encoded = self.store_capability_backpressure_registry(&registry);
        Ok((receipt, adjusted_spec, events, encoded))
    }

    /// Release any `FactoryOutputBufferHeldV1` entries on `factory_id` whose held stacks
    /// now fit inside `factory_id`'s `OutputContainerSpec` after clearance.
    pub fn release_held_factory_outputs_if_capacity_freed(
        &mut self,
        factory_id: &str,
    ) -> Result<(Vec<FactoryOutputBufferHeldV1>, Vec<u8>), WorldError> {
        let mut registry = self.capability_backpressure_registry()?;
        let held_job_ids: Vec<u64> = registry
            .buffer_held_outputs
            .iter()
            .filter(|(_, held)| held.factory_id == factory_id)
            .map(|(job_id, _)| *job_id)
            .collect();
        let mut released = Vec::new();
        for job_id in held_job_ids {
            let candidate = registry.buffer_held_outputs[&job_id].clone();
            if self
                .check_factory_output_container_capacity_excluding_held(
                    factory_id,
                    &candidate.held_stacks,
                )
                .is_ok()
            {
                let mut batch_deltas = BTreeMap::<String, i64>::new();
                let mut batch_invalid_or_overflow = false;
                for stack in &candidate.held_stacks {
                    if stack.amount < 0 {
                        batch_invalid_or_overflow = true;
                        break;
                    }
                    if stack.amount > 0 {
                        let entry = batch_deltas.entry(stack.kind.clone()).or_default();
                        match entry.checked_add(stack.amount) {
                            Some(sum) => *entry = sum,
                            None => {
                                batch_invalid_or_overflow = true;
                                break;
                            }
                        }
                    }
                }
                if batch_invalid_or_overflow {
                    continue;
                }
                let fits_i64_ledger = batch_deltas.iter().all(|(kind, &delta)| {
                    ledger_balance(self, &candidate.output_ledger, kind)
                        .checked_add(delta)
                        .is_some()
                });
                if !fits_i64_ledger {
                    continue;
                }

                if candidate.output_ledger == MaterialLedgerId::World
                    && self
                        .material_ledgers
                        .get(&MaterialLedgerId::World)
                        .is_none_or(|m| m.is_empty())
                    && !self.materials.is_empty()
                {
                    self.material_ledgers
                        .insert(MaterialLedgerId::World, self.materials.clone());
                }
                let ledger_entry = self
                    .material_ledgers
                    .entry(candidate.output_ledger.clone())
                    .or_default();
                for (kind, delta) in batch_deltas {
                    let cur = ledger_entry.entry(kind).or_default();
                    *cur = cur.checked_add(delta).expect("preflighted i64 addition");
                }
                if candidate.output_ledger == MaterialLedgerId::World {
                    self.materials = ledger_entry.clone();
                }
                registry.buffer_held_outputs.remove(&job_id);
                released.push(candidate);
            }
        }
        let encoded = self.store_capability_backpressure_registry(&registry);
        Ok((released, encoded))
    }

    /// Project a unified [`FactoryCapabilityBackpressureViewV1`] for Viewer and pure API parity.
    pub fn project_factory_capability_backpressure_view(
        &self,
        operator_agent_id: &str,
        factory_id: &str,
    ) -> Option<FactoryCapabilityBackpressureViewV1> {
        let factory = self.factories.get(factory_id)?;
        let registry = self.capability_backpressure_registry().unwrap_or_default();
        let mounted_slots: Vec<MountedCapabilitySlot> = registry
            .mounted_slots
            .values()
            .filter(|slot| match &slot.host_target {
                CapabilityHostTarget::Factory {
                    factory_id: target_factory,
                } => target_factory == factory_id,
                CapabilityHostTarget::Site { site_id } => site_id == &factory.site_id,
                _ => false,
            })
            .cloned()
            .collect();

        let spec = registry.output_container_specs.get(factory_id).cloned();
        let buffer_held: Vec<FactoryOutputBufferHeldV1> = registry
            .buffer_held_outputs
            .values()
            .filter(|held| held.factory_id == factory_id)
            .cloned()
            .collect();

        let mut in_flight_by_kind = BTreeMap::<String, u64>::new();
        for job in self.pending_recipe_jobs.values() {
            if job.factory_id == factory_id || job.output_ledger == factory.output_ledger {
                for stack in job.produce.iter().chain(job.byproducts.iter()) {
                    if stack.amount > 0 {
                        *in_flight_by_kind.entry(stack.kind.clone()).or_default() +=
                            stack.amount as u64;
                    }
                }
            }
        }
        let mut held_by_kind = BTreeMap::<String, u64>::new();
        for held in &buffer_held {
            for stack in &held.held_stacks {
                if stack.amount > 0 {
                    *held_by_kind.entry(stack.kind.clone()).or_default() += stack.amount as u64;
                }
            }
        }

        let mut tracked_kinds = BTreeSet::<String>::new();
        if let Some(ref container_spec) = spec {
            for kind in container_spec.per_kind_capacity.keys() {
                tracked_kinds.insert(kind.clone());
            }
        }
        if let Some(balances) = (factory.output_ledger == MaterialLedgerId::World)
            .then(|| {
                self.material_ledgers
                    .get(&MaterialLedgerId::World)
                    .filter(|m| !m.is_empty())
                    .unwrap_or(&self.materials)
            })
            .or_else(|| self.material_ledgers.get(&factory.output_ledger))
        {
            for (kind, &amt) in balances {
                if amt > 0 && is_settled_factory_output_kind(factory, spec.as_ref(), kind) {
                    tracked_kinds.insert(kind.clone());
                }
            }
        }
        for kind in in_flight_by_kind.keys().chain(held_by_kind.keys()) {
            tracked_kinds.insert(kind.clone());
        }

        let mut occupancy = Vec::new();
        let mut distinct_slots_used = 0u8;
        let mut is_backpressured = !buffer_held.is_empty();
        let mut clearance_comparisons = Vec::new();

        for kind in tracked_kinds {
            let settled_i64 = ledger_balance(self, &factory.output_ledger, &kind).max(0);
            let settled_amount = settled_i64 as u64;
            let in_flight_reserved_amount = in_flight_by_kind.get(&kind).copied().unwrap_or(0);
            let buffer_held_amount = held_by_kind.get(&kind).copied().unwrap_or(0);
            let committed_total = settled_amount
                .saturating_add(in_flight_reserved_amount)
                .saturating_add(buffer_held_amount);
            let capacity_limit = spec
                .as_ref()
                .and_then(|s| s.per_kind_capacity.get(&kind).copied())
                .unwrap_or(u64::MAX);
            if committed_total > 0 {
                distinct_slots_used = distinct_slots_used.saturating_add(1);
            }
            let remaining_capacity = capacity_limit.saturating_sub(committed_total);
            let saturated = spec.is_some() && committed_total >= capacity_limit;
            if saturated {
                is_backpressured = true;
            }
            let is_byproduct = is_industrial_byproduct_kind(&kind);
            if is_byproduct && settled_i64 > 0 {
                let clear_to_sink_quote = self.quote_clear_byproduct_to_sink(
                    operator_agent_id,
                    factory_id,
                    &kind,
                    settled_i64,
                );
                let slag_subgrade_backfill_quote = (kind == "slag").then(|| {
                    let max_offset = (settled_i64 / 4).clamp(1, MAX_STRUCTURAL_FRAME_SLAG_OFFSET);
                    self.quote_backfill_slag_subgrade(
                        operator_agent_id,
                        &factory.output_ledger,
                        &MaterialLedgerId::agent(operator_agent_id),
                        &BackfillTargetV1::RoutePrep {
                            site_id: factory.site_id.clone(),
                            route_id: format!("local-subgrade:{}", factory.site_id),
                            base_structural_frame_cost: 8,
                        },
                        max_offset,
                    )
                });
                clearance_comparisons.push(ByproductClearanceComparisonViewV1 {
                    factory_id: factory_id.to_string(),
                    site_id: factory.site_id.clone(),
                    byproduct_kind: kind.clone(),
                    available_amount: settled_i64,
                    clear_to_sink_quote,
                    slag_subgrade_backfill_quote,
                });
            }
            if committed_total > 0 || spec.is_some() {
                occupancy.push(OutputContainerOccupancyEntryV1 {
                    kind,
                    is_byproduct,
                    settled_amount,
                    in_flight_reserved_amount,
                    buffer_held_amount,
                    committed_total,
                    capacity_limit,
                    remaining_capacity,
                    saturated,
                });
            }
        }
        if let Some(ref container_spec) = spec
            && distinct_slots_used >= container_spec.max_distinct_slots
        {
            is_backpressured = true;
        }

        Some(FactoryCapabilityBackpressureViewV1 {
            factory_id: factory_id.to_string(),
            site_id: factory.site_id.clone(),
            base_recipe_slots: factory.spec.recipe_slots,
            effective_concurrent_job_slots: self.effective_factory_concurrent_job_slots(factory_id),
            mounted_slots,
            output_container_spec: spec,
            occupancy,
            buffer_held,
            distinct_slots_used,
            is_backpressured,
            clearance_comparisons,
        })
    }
}
