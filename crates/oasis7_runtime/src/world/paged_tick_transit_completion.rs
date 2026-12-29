//! The autonomous material tail owns its ordered census, effects and SLA counters.
//! All state below belongs to the private Tick, including partial failure paths.
use super::super::rule_frame::TickRulePrefix;
use super::*;
use crate::world::capability_authorization_command_stage::{
    RawCommandWorker, event_route::EventRouteFailure,
};
use crate::world::{LogisticsSlaMetrics, logistics::material_transit_loss_amount};
use oasis7_proto::memory_budget::{ReservedValue, requested_btree_bytes};
use oasis7_world_state::{
    control_page_cbor::OwnedTickEvent,
    state::{
        LogisticsPathAuthorityV1, LogisticsSettlementReceiptV1,
        industry_transition::settle_material_path,
    },
};

#[derive(Default)]
pub(super) struct CompletionRows {
    pub(super) fee: Option<MemoryReservation>,
    metrics: Option<LogisticsSlaMetrics>,
    closed: bool,
}
pub(in crate::world) struct NativeTransitCompletion(OwnedTickEvent);
impl NativeTransitCompletion {
    pub(in crate::world) fn into_owned(self) -> OwnedTickEvent {
        self.0
    }
}
pub(in crate::world) struct TransitCredit<'a>(NativeActorStock<'a>, i64);
impl<'a> TransitCredit<'a> {
    pub(in crate::world) fn into_stage_input(self) -> (NativeActorStock<'a>, i64) {
        (self.0, self.1)
    }
}

type Due = (u64, MaterialTransitPriority, ActionId);
type PaidDueJobs = ReservedValue<Vec<MaterialTransitJobState>>;
fn add(a: usize, b: usize) -> Result<usize> {
    a.checked_add(b).ok_or_else(invalid)
}
fn mul(a: usize, b: usize) -> Result<usize> {
    a.checked_mul(b).ok_or_else(invalid)
}
fn reserve(
    n: usize,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<MemoryReservation> {
    if n > maximum {
        return Err(invalid());
    }
    ctx.charge_work(1, n as u64)?;
    Ok(ctx.memory_budget().reserve(n, MemoryClass::Ordinary)?)
}

impl TransitRows<'_> {
    fn census(
        &self,
        now: u64,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<ReservedValue<Vec<Due>>> {
        self.qualify(ctx)?;
        if self.completion.closed {
            return Err(invalid());
        }
        let base = &self.base.pending_material_transits;
        let count = add(base.len(), self.pending.len())?;
        let fee = reserve(
            add(size_of::<Vec<Due>>(), mul(count, size_of::<Due>())?)?,
            maximum,
            ctx,
        )?;
        let mut due = Vec::with_capacity(count);
        for (&key, row) in base.iter().chain(&self.pending) {
            ctx.charge_work(1, size_of::<Due>() as u64)?;
            if row.ready_at > now {
                continue;
            }
            pay_id_lookup(base.len(), ctx)?;
            pay_id_lookup(self.pending.len(), ctx)?;
            if key != row.job_id || (base.contains_key(&key) && self.pending.contains_key(&key)) {
                return Err(invalid());
            }
            due.push((row.ready_at, row.priority, row.job_id));
        }
        let levels = (usize::BITS - due.len().leading_zeros()) as usize;
        let visits = mul(mul(8, add(levels, 1)?)?, due.len())?;
        ctx.charge_work(visits as u64, mul(visits, size_of::<Due>())? as u64)?;
        Ok(fee.retain(std::collections::BinaryHeap::from(due).into_sorted_vec()))
    }

    fn due_job_ref(
        &self,
        key: ActionId,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<&MaterialTransitJobState> {
        pay_id_lookup(self.pending.len(), ctx)?;
        pay_id_lookup(self.base.pending_material_transits.len(), ctx)?;
        self.pending
            .get(&key)
            .or_else(|| self.base.pending_material_transits.get(&key))
            .ok_or_else(invalid)
    }

    fn due_job_fields(
        row: &MaterialTransitJobState,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<MemoryReservation> {
        owned_fee(
            [&row.requester_agent_id, &row.kind],
            [&row.from_ledger, &row.to_ledger],
            [row.route_id.as_deref(), row.path_id.as_deref()],
            &row.route_ids,
            maximum
                .checked_sub(size_of::<MaterialTransitJobState>())
                .ok_or_else(invalid)?,
            ctx,
        )
    }

    fn due_job(
        &self,
        key: ActionId,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<ReservedValue<MaterialTransitJobState>> {
        let row = self.due_job_ref(key, ctx)?;
        let mut fee = reserve(size_of::<MaterialTransitJobState>(), maximum, ctx)?;
        let mut child = Self::due_job_fields(row, maximum, ctx)?;
        fee.merge(&mut child).map_err(|_| invalid())?;
        Ok(fee.retain(row.clone()))
    }

    fn route_writes(
        &mut self,
        job: &MaterialTransitJobState,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<()> {
        let mut fee = owned_fee(
            ["", ""],
            [&job.from_ledger, &job.to_ledger],
            [None, job.path_id.as_deref()],
            &job.route_ids,
            maximum,
            ctx,
        )?;
        let len = job.route_ids.len();
        let nodes = requested_btree_bytes::<String, i64>(len).ok_or_else(invalid)?;
        let mut tree = reserve(nodes, maximum, ctx)?;
        fee.merge(&mut tree).map_err(|_| invalid())?;
        let mut payouts = BTreeMap::<String, i64>::new();
        for id in &job.route_ids {
            pay_lookup(self.base.logistics_routes.len(), id, ctx)?;
            pay_lookup(self.industry.routes.len(), id, ctx)?;
            let Some((_, route)) = self.lookup_row(id) else {
                continue;
            };
            let owner = &route.owner_agent_id;
            let tariff = route
                .tariff_electricity_per_unit
                .saturating_mul(job.amount)
                .max(0);
            if tariff > 0 {
                pay_lookup(len, owner, ctx)?;
                if let Some(n) = payouts.get_mut(owner) {
                    *n = n.saturating_add(tariff)
                } else {
                    pay_lookup(len, owner, ctx)?;
                    let mut key = reserve(owner.len(), maximum, ctx)?;
                    fee.merge(&mut key).map_err(|_| invalid())?;
                    payouts.insert(owner.clone(), tariff);
                }
            }
            pay_lookup(self.route_reservations.len(), id, ctx)?;
            let before = self
                .route_reservations
                .get(id)
                .copied()
                .unwrap_or(route.reserved_capacity_units);
            PreparedRoutes::prepare(
                self,
                || std::iter::once((id.as_str(), before.saturating_sub(job.amount))),
                ctx,
            )?
            .apply(self);
        }
        for id in job.route_ids.iter().chain(job.route_id.iter()) {
            pay_lookup(self.completed_routes.len(), id, ctx)?;
            if !self.completed_routes.contains(id) {
                let n = add(self.completed_routes.len(), 1)?;
                let key = reserve(id.len(), maximum, ctx)?;
                MapGrowth::prepare::<String, (), _>(n, self.completed_nodes.as_ref(), ctx)?
                    .apply(&mut self.completed_nodes);
                pay_lookup(n, id, ctx)?;
                self.completed_routes.insert(id.clone());
                retain(&mut self.owned_fields, key);
            }
        }
        let receipts = &mut self.industry.settlements;
        let count = add(receipts.len(), 1)?;
        pay_id_lookup(count, ctx)?;
        let bytes = requested_btree_bytes::<ActionId, LogisticsSettlementReceiptV1>(count)
            .ok_or_else(invalid)?;
        let mut growth = reserve(
            bytes.saturating_sub(
                requested_btree_bytes::<ActionId, LogisticsSettlementReceiptV1>(count - 1)
                    .ok_or_else(invalid)?,
            ),
            maximum,
            ctx,
        )?;
        fee.merge(&mut growth).map_err(|_| invalid())?;
        if fee.bytes() > maximum {
            return Err(invalid());
        }
        receipts.insert(
            job.job_id,
            LogisticsSettlementReceiptV1 {
                job_id: job.job_id,
                path_id: job.path_id.clone(),
                route_ids: job.route_ids.clone(),
                tariff_electricity_total: job.tariff_electricity_total.max(0),
                owner_payouts: payouts,
                governance_tax_electricity: 0,
            },
        );
        retain(&mut self.completion.fee, fee);
        Ok(())
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Freeze the same ordered base + FIFO overlay as native settlement.
    /// A row limit is a logical refusal. Physical failures poison the frame.
    /// Keep the vector and each owned job charged through terminal validation.
    pub(in crate::world) fn freeze_due_transit_jobs(
        &self,
        max_rows: usize,
        maximum: usize,
    ) -> Result<Option<PaidDueJobs>> {
        let now = self.clock.time();
        let due = self.contribute(|ctx| self.transit.census(now, maximum, ctx))?;
        if due.len() > max_rows {
            return Ok(None);
        }
        type Row = MaterialTransitJobState;
        let mut fee = self.contribute(|ctx| {
            reserve(
                add(size_of::<Vec<Row>>(), mul(due.len(), size_of::<Row>())?)?,
                maximum,
                ctx,
            )
        })?;
        let mut jobs = Vec::with_capacity(due.len());
        for &(_, _, id) in due.iter() {
            // The vector already owns the inline job storage. Charge only
            // the dynamic fields before cloning each admitted row.
            self.contribute(|ctx| {
                let row = self.transit.due_job_ref(id, ctx)?;
                let mut fields = TransitRows::due_job_fields(row, maximum, ctx)?;
                fee.merge(&mut fields).map_err(|_| invalid())?;
                jobs.push(row.clone());
                Ok(())
            })?;
        }
        Ok(Some(fee.retain(jobs)))
    }

    /// Fix the source range before routing. A reducer may append its own
    /// audit events, but those cannot become additional source transits.
    // dark: #8600
    pub(in super::super) fn run_due_material_transits(
        &mut self,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
    ) -> std::result::Result<usize, EventRouteFailure> {
        let count = self.contribute_due_material_transits(maximum)?;
        if count == 0 {
            return Ok(0);
        }
        let end = self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            Ok(self
                .commands
                .stage
                .as_ref()
                .ok_or_else(invalid)?
                .private_event_count())
        })?;
        let base = self.base;
        let state = &base.state.module_states;
        let read = |key: &str, ctx: &mut ControlPageContext<'_, C>| {
            pay_lookup(state.len(), key, ctx)?;
            Ok(state.get(key).map(Vec::as_slice))
        };
        for index in end.checked_sub(count).ok_or_else(invalid)?..end {
            self.run_private_post_event(
                index,
                None,
                TickRulePrefix {
                    treasury: &base.state.resources,
                    read_reducer_state: &read,
                },
                worker,
                maximum,
            )?;
        }
        Ok(count)
    }

    /// A single group is published before any of its PostEvent routes.
    fn contribute_due_material_transits(&mut self, maximum: usize) -> Result<usize> {
        let now = self.clock.time();
        let due = self.contribute(|ctx| self.transit.census(now, maximum, ctx))?;
        if !due.is_empty() {
            self.ensure_tick_journal_stage()?;
            self.contribute(|ctx| {
                let _m = ctx.memory_budget().reserve(256, MemoryClass::Ordinary)?;
                if crate::domains::industrial::phase4_wave2_adapter::is_phase4_wave2_corridor_mode_active_metered(
                    &self.base.state,
                    |v, b| ctx.charge_work(v, b),
                )? {
                    return Err(PagedActionError::Unsupported(
                        "phase4 wave2 corridor logistics evidence requires hot settlement",
                    ));
                }
                Ok(())
            })?;
        }
        for &(_, _, id) in due.iter() {
            let job = self.contribute(|ctx| self.transit.due_job(id, maximum, ctx))?;
            if job.distance_km > 0
                && self.base.state.count_active_mounted_drones_for_routes(
                    &job.requester_agent_id,
                    &job.from_ledger,
                    job.route_id.as_deref(),
                    &job.route_ids,
                ) > 0
            {
                self.contribute(|_| {
                    Err(PagedActionError::Unsupported(
                        "mounted logistics drone wear requires hot settlement",
                    ))
                })?;
            }
            self.contribute(|ctx| {
                let _m = ctx.memory_budget().reserve(256, MemoryClass::Ordinary)?;
                if crate::domains::peacetime_coordination_adapter::is_phase4_wave3_peacetime_mode_active_metered(
                    &self.base.state,
                    |v, b| ctx.charge_work(v, b),
                )? {
                    return Err(PagedActionError::Unsupported(
                        "phase4 wave3 peacetime transit evidence requires hot settlement",
                    ));
                }
                Ok(())
            })?;
            self.complete_transit(&job, maximum)?;
        }
        self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            Ok(())
        })?;
        self.transit.completion.closed = true;
        Ok(due.len())
    }

    fn complete_transit(&mut self, job: &MaterialTransitJobState, maximum: usize) -> Result<()> {
        let now = self.clock.time();
        let control = self.control;
        let (body, received, replay) = self.contribute(|ctx| {
            if job.amount < 0 {
                return Err(invalid());
            }
            let loss = material_transit_loss_amount(job.amount, job.distance_km, job.loss_bps);
            let received = job.amount - loss;
            let body = ctx.construct_tick_domain_event_body(
                DomainEventParts::MaterialTransitCompleted {
                    job_id: job.job_id,
                    requester_agent_id: &job.requester_agent_id,
                    from_ledger: &job.from_ledger,
                    to_ledger: &job.to_ledger,
                    kind: &job.kind,
                    sent_amount: job.amount,
                    received_amount: received,
                    loss_amount: loss,
                    distance_km: job.distance_km,
                    priority: &job.priority,
                    route_id: job.route_id.as_deref(),
                    path_id: job.path_id.as_deref(),
                    route_ids: TickTextList::Strings(&job.route_ids),
                    tariff_electricity_total: job.tariff_electricity_total,
                    reroute_count: job.reroute_count,
                },
                maximum,
            )?;
            let old = &self.base.state.settled_logistics_transit_ids;
            pay_id_lookup(old.len(), ctx)?;
            Ok((body, received, old.contains(&job.job_id)))
        })?;
        if !replay {
            self.install_arrival(job, received, maximum)?;
        } else {
            let materials = &mut self.materials;
            let normalize = control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| materials.prepare_normalization(maximum, ctx))
            })?;
            normalize.apply();
        }
        let stage = self.commands.stage.as_mut().ok_or_else(invalid)?;
        let agents = &mut self.agents;
        let event = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                agents.route_mailbox_data(body.value(), maximum, ctx)?;
                Ok::<_, PagedActionError>(ctx.wrap_tick_domain_event(
                    stage.module_event_metadata(),
                    body,
                    maximum,
                )?)
            })
        })?;
        stage.append_indexed_transit_completion(control, NativeTransitCompletion(event))?;
        let metrics = self
            .transit
            .completion
            .metrics
            .get_or_insert_with(|| self.base.logistics_sla_metrics.clone());
        metrics.record_completion(job.ready_at, now, job.priority);
        Ok(())
    }

    fn install_arrival(
        &mut self,
        job: &MaterialTransitJobState,
        received: i64,
        maximum: usize,
    ) -> Result<()> {
        let now = self.clock.time();
        let (materials, progress, path) = self.contribute(|ctx| {
            let to = &job.to_ledger;
            let edit = if received > 0 {
                let before = self.materials.build_balance(to, &job.kind, ctx)?;
                let Some(next) = before.checked_add(received) else {
                    let diagnostic =
                        "material transit completion preflight failed: material balance overflow";
                    let (reason, fee) = paid_diagnostic::prepare(
                        format_args!(
                            "{diagnostic}: kind={} current={before} amount={received}",
                            job.kind
                        ),
                        size_of::<WorldError>(),
                        maximum,
                        CAPACITY,
                        ctx,
                    )?;
                    return Err(StageError::PaidWorld {
                        error: WorldError::ResourceBalanceInvalid { reason },
                        _fee: fee,
                    }
                    .into());
                };
                Some((job.kind.as_str(), next))
            } else {
                None
            };
            let materials = self.materials.prepare_ledger_writes(
                to,
                || edit.into_iter(),
                true,
                maximum,
                ctx,
            )?;
            let policy = self.latest_gameplay_policy(ctx)?;
            let progress = self.factories.prepare_progress_after_transits(
                None,
                policy.electricity_tax_bps > 0 || policy.data_tax_bps > 0,
                now,
                add(self.transit.industry.settlements.len(), 1)? as u64,
                ctx,
            )?;
            let path = if let Some(id) = &job.path_id {
                let rows = &self.transit.industry.paths;
                let retained = &self.base.state.completed_logistics_paths;
                pay_lookup(rows.len(), id, ctx)?;
                pay_lookup(retained.len(), id, ctx)?;
                let staged = rows.get(id);
                let previous = staged.or_else(|| retained.get(id));
                let remaining = if staged.is_none()
                    && let Some(p) = previous
                {
                    Some(
                        self.factories
                            .recipes
                            .remaining(id, p.remaining_recipe_amount, ctx)?,
                    )
                } else {
                    None
                };
                let mut fee = owned_fee(
                    [id, &job.kind],
                    [&job.from_ledger, &job.to_ledger],
                    [Some(id.as_str()), None],
                    &job.route_ids,
                    maximum,
                    ctx,
                )?;
                let count = add(rows.len(), usize::from(staged.is_none()))?;
                let bytes = requested_btree_bytes::<String, LogisticsPathAuthorityV1>(count)
                    .ok_or_else(invalid)?
                    .saturating_sub(
                        requested_btree_bytes::<String, LogisticsPathAuthorityV1>(rows.len())
                            .ok_or_else(invalid)?,
                    );
                let mut extra = reserve(bytes, maximum, ctx)?;
                let diagnostic = reserve(add(256, mul(2, id.len())?)?, maximum, ctx)?;
                fee.merge(&mut extra).map_err(|_| invalid())?;
                if fee.bytes() > maximum {
                    return Err(invalid());
                }
                if let Some(p) = previous {
                    ctx.charge_work(1, id.len() as u64)?;
                    if p.path_id != *id {
                        return Err(invalid());
                    }
                }
                pay_lookup(count, id, ctx)?;
                let path = settle_material_path(previous, job, id.clone(), received, remaining)
                    .map_err(|error| StageError::PaidWorld {
                        error,
                        _fee: diagnostic,
                    })?;
                Some((path, fee))
            } else {
                None
            };
            Ok((materials, progress, path))
        })?;
        let control = self.control;
        let rows = &mut self.transit;
        let agents = &mut self.agents;
        let stage = self.commands.stage.as_mut().ok_or_else(invalid)?;
        control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                rows.route_writes(job, maximum, ctx)?;
                if let Some((path, fee)) = path {
                    rows.industry.paths.insert(path.path_id.clone(), path);
                    retain(&mut rows.completion.fee, fee);
                }
                pay_id_lookup(rows.industry.settlements.len(), ctx)?;
                let receipt = &rows.industry.settlements[&job.job_id];
                let mut remaining = receipt.tariff_electricity_total;
                for (id, share) in &receipt.owner_payouts {
                    if remaining == 0 {
                        break;
                    }
                    ctx.charge_work(1, id.len() as u64)?;
                    let credit = remaining.min(*share);
                    remaining -= credit;
                    if let Some(stock) = agents.resources(id, ctx)? {
                        let actor = agents.read(id, ctx)?.ok_or_else(invalid)?;
                        let paid = NativeActorStock {
                            id,
                            stock,
                            kind: ResourceKind::Electricity,
                            amount: agents
                                .latest_actor_stock(id, ResourceKind::Electricity, ctx)?
                                .ok_or_else(invalid)?,
                            other_edit: agents
                                .actor_stock_override(id, ResourceKind::Data, ctx)?
                                .map(|v| (ResourceKind::Data, v)),
                            last_active: actor.last_active(),
                        };
                        stage.apply_completion_credit(TransitCredit(paid, credit), maximum, ctx)?;
                    }
                }
                let requester = &job.requester_agent_id;
                if agents.build_actor_exists(requester, ctx)? {
                    agents
                        .prepare_actor_stock(requester, None, Some(now), ctx)?
                        .apply(agents);
                }
                Ok::<_, PagedActionError>(())
            })
        })?;
        materials.apply(&mut self.materials);
        self.factories.apply_industry_stage(progress);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        super::build_factory::tests::with_frame,
        tests::{OPERATOR, fixture},
    };
    use super::*;
    use crate::agent_cell::AgentCell;
    use crate::{World, WorldEventBody};
    use oasis7_agent_api::world_action::GeoPos;
    use oasis7_world_state::agent_state::AgentState;
    const MAX: usize = 8 << 20;
    fn world() -> World {
        let mut w = fixture();
        for (id, owner) in [("a-route", "passive"), ("b-route", OPERATOR)] {
            let route = w.state.logistics_routes.get_mut(id).unwrap();
            route.owner_agent_id = owner.into();
            route.reserved_capacity_units = 20;
            route.capacity_units = 50;
        }
        w.state.agents.insert(
            "passive".into(),
            AgentCell::new(AgentState::new("passive", GeoPos::new(0, 0, 0)), 0),
        );
        for (job_id, ready_at) in [(3, 1), (9, 1), (8, 0), (6, 5)] {
            w.state.pending_material_transits.insert(
                job_id,
                MaterialTransitJobState {
                    job_id,
                    requester_agent_id: OPERATOR.into(),
                    from_ledger: MaterialLedgerId::site("source"),
                    to_ledger: MaterialLedgerId::site("target"),
                    kind: "ore".into(),
                    amount: 5,
                    distance_km: 100,
                    loss_bps: 20,
                    priority: if job_id == 9 {
                        MaterialTransitPriority::Urgent
                    } else {
                        MaterialTransitPriority::Standard
                    },
                    route_id: Some("a-route".into()),
                    path_id: Some("path".into()),
                    route_ids: vec!["b-route".into(), "a-route".into()],
                    tariff_electricity_total: 12,
                    reroute_count: 0,
                    ready_at,
                },
            );
        }
        w
    }

    // An offline candidate sees only committed loss inputs. The host owns the
    // order, credit, route, receipt and publication. Never accept a matching prefix.
    struct LossInput {
        id: ActionId,
        amount: i64,
        distance_km: i64,
        loss_bps: i64,
    }

    fn shadow_matches(
        rows: &[LossInput],
        native: &[WorldEventBody],
        batch_rows: usize,
        mut evaluate: impl FnMut(&[LossInput]) -> Option<Vec<(ActionId, i64)>>,
    ) -> bool {
        if batch_rows == 0 || rows.len() != native.len() {
            return false;
        }
        rows.chunks(batch_rows)
            .zip(native.chunks(batch_rows))
            .all(|(batch, events)| {
                let Some(output) = evaluate(batch) else {
                    return false;
                };
                output.len() == batch.len()
                    && batch
                        .iter()
                        .zip(events)
                        .zip(output)
                        .all(|((row, event), (id, loss))| {
                            let WorldEventBody::Domain(DomainEvent::MaterialTransitCompleted {
                                job_id,
                                sent_amount,
                                received_amount,
                                loss_amount,
                                distance_km,
                                ..
                            }) = event
                            else {
                                return false;
                            };
                            row.id == id
                                && *job_id == id
                                && *distance_km == row.distance_km
                                && *sent_amount == row.amount
                                && (0..=row.amount).contains(&loss)
                                && *loss_amount == loss
                                && *received_amount == row.amount - loss
                        })
            })
    }

    fn check_loss_batches(input: &[LossInput], native: &[WorldEventBody]) {
        // Golden responses for this fixture, independent of the native formula.
        // A later guest can replace this callback without receiving a World.
        let golden = |batch: &[LossInput]| {
            batch
                .iter()
                .map(
                    |row| match (row.id, row.amount, row.distance_km, row.loss_bps) {
                        (8, 2, 100, 20) | (9, 3, 100, 20) => Some((row.id, 0)),
                        (3, 5, 100, 20) => Some((row.id, 1)),
                        _ => None,
                    },
                )
                .collect::<Option<Vec<_>>>()
        };
        assert_eq!(input.iter().map(|r| r.id).collect::<Vec<_>>(), [8, 9, 3]);
        for width in [1, 2, 3, 256] {
            assert!(shadow_matches(input, native, width, golden));
        }
        assert!(!shadow_matches(input, native, 0, golden));
        assert!(!shadow_matches(input, &native[..2], 2, golden));
        let mut reordered = native.to_vec();
        reordered.swap(0, 1);
        assert!(!shadow_matches(input, &reordered, 2, golden));
        assert!(!shadow_matches(input, native, 2, |batch| {
            if batch[0].id == 3 {
                None
            } else {
                golden(batch)
            }
        }));
        for bad in [
            vec![(8, 0)],
            vec![(8, 0), (9, 0), (3, 1)],
            vec![(9, 0), (8, 0)],
            vec![(8, 0), (8, 0)],
            vec![(8, 0), (9, 1)],
        ] {
            assert!(!shadow_matches(input, native, 2, |batch| {
                if batch[0].id == 8 {
                    Some(bad.clone())
                } else {
                    golden(batch)
                }
            }));
        }
    }

    #[test]
    fn paid_snapshot_reads_the_private_fifo_overlay_and_releases_rows() {
        use super::super::{super::build_factory::tests::with_frame_owner, tests::transfer};
        let mut source = fixture();
        source.submit_action(transfer(
            MaterialLedgerId::site("target"),
            100,
            Some("a-route"),
            false,
        ));
        let (owner, ()) = with_frame_owner(
            source,
            || false,
            |frame, memory| {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let _bodies = frame
                    .contribute_material_transfer(&front, MAX, |_, _| Ok(true))
                    .unwrap()
                    .unwrap();
                assert_eq!(frame.transit.pending.len(), 1);
                let now = frame.clock.time();
                let before = memory.used();
                let id = *frame.transit.pending.keys().next().unwrap();
                assert!(
                    !frame
                        .transit
                        .base
                        .pending_material_transits
                        .contains_key(&id)
                );
                // The real FIFO transfer is in flight. Exercise the exact due
                // boundary on the same private row without publishing a Tick.
                assert!(frame.transit.pending[&id].ready_at > now);
                assert!(
                    frame
                        .freeze_due_transit_jobs(1, MAX)
                        .unwrap()
                        .unwrap()
                        .is_empty()
                );
                frame.transit.pending.get_mut(&id).unwrap().ready_at = now;
                assert!(frame.freeze_due_transit_jobs(0, MAX).unwrap().is_none());
                assert_eq!(memory.used(), before);
                let native = frame
                    .contribute(|ctx| frame.transit.due_job(id, MAX, ctx))
                    .unwrap();
                let one_job = memory.used() - before;
                drop(native);
                let snapshot = frame.freeze_due_transit_jobs(1, MAX).unwrap().unwrap();
                assert_eq!(snapshot.len(), 1);
                assert_eq!(snapshot[0].job_id, id);
                assert_eq!(
                    memory.used() - before,
                    one_job + size_of::<Vec<MaterialTransitJobState>>()
                );
                frame.transit.pending.get_mut(&id).unwrap().ready_at = now + 1;
                assert_eq!(snapshot[0].ready_at, now);
                drop(snapshot);
                assert_eq!(memory.used(), before);
                assert!(frame.transit.industry.settlements.is_empty());
            },
        );
        assert!(
            owner
                .state()
                .world
                .state
                .pending_material_transits
                .is_empty()
        );
    }

    #[test]
    fn paid_snapshot_drops_earlier_rows_when_the_last_lookup_exceeds_the_cap() {
        use super::super::super::build_factory::tests::with_frame_owner;
        let mut source = world();
        // Due order is 8, 9, 3. Only the final job exceeds the per-value cap.
        source
            .state
            .pending_material_transits
            .get_mut(&3)
            .unwrap()
            .kind = "x".repeat(8192);
        let (owner, ()) = with_frame_owner(
            source,
            || false,
            |frame, memory| {
                let before = memory.used();
                assert!(frame.freeze_due_transit_jobs(3, 4096).is_err());
                assert_eq!(memory.used(), before);
                frame
                    .control
                    .with_io(|_, _, _, ctx| assert!(ctx.is_poisoned()));
                assert!(frame.transit.industry.settlements.is_empty());
            },
        );
        assert!(owner.state().world.journal.events.is_empty());
    }

    #[test]
    fn transit_loss_projection_rejects_an_underfunded_last_row_without_publication() {
        use super::super::super::build_factory::tests::with_frame_owner;
        let (owner, ()) = with_frame_owner(
            world(),
            || false,
            |frame, memory| {
                let now = frame.clock.time();
                let due = frame
                    .contribute(|ctx| frame.transit.census(now, MAX, ctx))
                    .unwrap();
                assert_eq!(due.len(), 3);
                let before = memory.used();
                for (index, &(_, _, id)) in due.iter().enumerate() {
                    let maximum = if index == 2 {
                        size_of::<MaterialTransitJobState>() - 1
                    } else {
                        MAX
                    };
                    let row = frame.contribute(|ctx| frame.transit.due_job(id, maximum, ctx));
                    assert_eq!(row.is_err(), index == 2);
                    drop(row);
                    assert_eq!(memory.used(), before);
                }
                frame
                    .control
                    .with_io(|_, _, _, ctx| assert!(ctx.is_poisoned()));
                assert!(frame.transit.industry.settlements.is_empty());
            },
        );
        assert!(owner.state().world.journal.events.is_empty());
        assert_eq!(owner.state().world.state.pending_material_transits.len(), 4);
    }

    #[test]
    fn transit_loss_shadow_binds_each_batch_to_the_paid_due_order_without_publication() {
        use super::super::super::build_factory::tests::with_frame_owner;
        let mut source = world();
        // Two split shipments and one whole shipment. All three are due,
        // while job 6 must remain outside the projection.
        for (id, amount) in [(8, 2), (9, 3), (3, 5)] {
            let job = source.state.pending_material_transits.get_mut(&id).unwrap();
            job.amount = amount;
            job.tariff_electricity_total = amount * 3;
        }
        for route in source.state.logistics_routes.values_mut() {
            route.reserved_capacity_units = 15;
        }
        let (owner, (now, input)) = with_frame_owner(
            source.clone(),
            || false,
            |frame, memory| {
                let now = frame.clock.time();
                let before = memory.used();
                let mut input = Vec::new();
                {
                    let jobs = frame.freeze_due_transit_jobs(3, MAX).unwrap().unwrap();
                    for job in jobs.iter() {
                        input.push(LossInput {
                            id: job.job_id,
                            amount: job.amount,
                            distance_km: job.distance_km,
                            loss_bps: job.loss_bps,
                        });
                    }
                }
                assert_eq!(memory.used(), before);
                (now, input)
            },
        );
        let native = source.prepare_due_material_transits_at(now).bodies;
        check_loss_batches(&input, &native);
        assert!(owner.state().world.journal.events.is_empty());
        assert_eq!(owner.state().world.state.pending_material_transits.len(), 4);

        // Settle independently on fresh native hot and paid frames. The shadow
        // callback cannot supply ledger credits or mutate either receipt.
        let mut hot = source.clone();
        with_frame(
            source,
            || false,
            |frame, _| {
                hot.state.time = frame.clock.time();
                let events = hot.process_due_material_transits().unwrap();
                assert!(events.iter().map(|e| &e.body).eq(native.iter()));
                assert_eq!(frame.contribute_due_material_transits(MAX).unwrap(), 3);
                let stage = frame.commands.stage.as_ref().unwrap();
                assert_eq!(
                    stage.indexed_lifecycle_fields_for_test().2,
                    events.as_slice()
                );
                assert_eq!(
                    &*frame.prefix_state_root(MAX).unwrap(),
                    &hot.current_state_root_hash().unwrap()
                );
            },
        );
    }

    #[test]
    fn latest_receipts_capacity_payouts_and_sla_match_hot() {
        let source = world();
        let mut hot = source.clone();
        with_frame(
            source,
            || false,
            |frame, _| {
                hot.state.time = frame.clock.time();
                let events = hot.process_due_material_transits().unwrap();
                let ids: Vec<_> = events
                    .iter()
                    .map(|e| match &e.body {
                        WorldEventBody::Domain(DomainEvent::MaterialTransitCompleted {
                            job_id,
                            ..
                        }) => *job_id,
                        _ => panic!("unexpected arrival"),
                    })
                    .collect();
                assert_eq!(ids, [8, 9, 3]);
                assert_eq!(frame.contribute_due_material_transits(MAX).unwrap(), 3);
                assert_eq!(
                    frame.transit.completion.metrics.as_ref(),
                    Some(hot.logistics_sla_metrics())
                );
                assert_eq!(
                    hot.state.completed_logistics_paths["path"].remaining_recipe_amount,
                    12
                );
                assert_eq!(
                    hot.state.logistics_routes["a-route"].reserved_capacity_units,
                    5
                );
                assert_eq!(hot.state.agents["passive"].last_active, 0);
                let stage = frame.commands.stage.as_ref().unwrap();
                assert_eq!(
                    stage.indexed_lifecycle_fields_for_test().2,
                    events.as_slice()
                );
                assert_eq!(
                    &*frame.prefix_state_root(MAX).unwrap(),
                    &hot.current_state_root_hash().unwrap()
                );
            },
        );
    }
    #[test]
    fn late_destination_overflow_and_short_census_poison_the_transaction() {
        for short in [false, true] {
            let mut source = world();
            source
                .state
                .material_ledgers
                .get_mut(&MaterialLedgerId::site("target"))
                .unwrap()
                .insert("ore".into(), i64::MAX - 5);
            with_frame(
                source,
                || false,
                |frame, _| {
                    assert!(
                        frame
                            .contribute_due_material_transits(if short { 1 } else { MAX })
                            .is_err()
                    );
                    assert_eq!(
                        frame.transit.industry.settlements.len(),
                        usize::from(!short)
                    );
                    frame
                        .control
                        .with_io(|_, _, _, ctx| assert!(ctx.is_poisoned()));
                },
            );
        }
    }
    #[test]
    fn due_source_range_precedes_its_first_real_post_event_failure() {
        use super::super::{
            super::build_factory::tests::with_frame_owner,
            tests::{NoModuleWorker, missing_post_event, worker},
        };
        use std::sync::atomic::AtomicBool;
        let mut source = world();
        missing_post_event(&mut source, "domain.material_transit_completed");
        let mut hot = source.clone();
        let cancelled = AtomicBool::new(false);
        let (owner, ()) = with_frame_owner(
            source,
            || false,
            |frame, _| {
                hot.state.time = frame.clock.time();
                let events = hot.process_due_material_transits().unwrap();
                assert_eq!(events.len(), 3);
                assert!(matches!(
                    hot.route_event_to_modules(&events[0], &mut NoModuleWorker),
                    Err(WorldError::ModuleCallFailed { .. })
                ));
                let Err(EventRouteFailure::Vm(actual)) =
                    frame.run_due_material_transits(&mut worker(&cancelled), MAX)
                else {
                    panic!("expected failed first completion subscription");
                };
                assert_eq!(Some(actual.audit.value()), hot.journal.events.last());
                assert!(frame.prefix_state_root(MAX).is_err());
            },
        );
        assert!(owner.state().world.journal.events.is_empty());
        assert_eq!(owner.state().world.state.pending_material_transits.len(), 4);
    }

    #[test]
    fn invalid_tariff_balance_keeps_hot_stock_diagnostic() {
        for value in [i64::MAX, -100] {
            let mut source = world();
            source
                .state
                .agents
                .get_mut("passive")
                .unwrap()
                .state
                .resources
                .amounts
                .insert(ResourceKind::Electricity, value);
            let mut hot = source.clone();
            with_frame(
                source,
                || false,
                |frame, _| {
                    hot.state.time = frame.clock.time();
                    let err = hot.process_due_material_transits().unwrap_err();
                    let Err(PagedActionError::Effects(actual)) =
                        frame.contribute_due_material_transits(MAX)
                    else {
                        panic!("expected paid stock diagnostic")
                    };
                    assert_eq!(
                        format!("{:?}", actual.world_error().unwrap()),
                        format!("{err:?}")
                    );
                    assert!(frame.prefix_state_root(MAX).is_err());
                },
            );
        }
    }
}
