//! Freeze the autonomous WorldRule work list before applying any of it.
//! Internal envelopes have neither a pending-queue slot nor an action cause.
use super::*;
use crate::world::capability_authorization_command_stage::{
    RawCommandWorker, event_route::EventRouteFailure,
};
use oasis7_agent_api::world_action::{
    EmergencySupplyCommandV1 as EmergencyOp, WorldRuleCommandV1 as Op,
};
use oasis7_proto::memory_budget::requested_btree_bytes;
use oasis7_world_state::{
    util::{JsonHashWorkErrorV1, hash_json_with_work_v1, measure_json_with_work_v1},
    world_rules::{
        AgentIndustrialPhaseV1 as Phase, EmergencySupplyStateV1 as Supply,
        MinimumServiceContractV1 as Service,
    },
};
use std::{cell::Cell, collections::BTreeMap};

fn add(a: usize, b: usize) -> Result<usize> {
    a.checked_add(b).ok_or_else(invalid)
}
fn mul(a: usize, b: usize) -> Result<usize> {
    a.checked_mul(b).ok_or_else(invalid)
}
fn tree<K, V>(n: usize) -> Result<usize> {
    requested_btree_bytes::<K, V>(n).ok_or_else(invalid)
}
fn hash_error(e: JsonHashWorkErrorV1<ControlPageError>) -> PagedActionError {
    match e {
        JsonHashWorkErrorV1::Work(e) => e.into(),
        _ => invalid(),
    }
}

struct Schedule {
    jobs: Vec<FrontData>,
    _fee: MemoryReservation,
    remaining: usize,
}
impl Schedule {
    fn new(
        count: usize,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<Self> {
        let n = bytes::<FrontData>(count)?;
        let fee = reserve(n, maximum, ctx)?;
        let mut jobs = Vec::new();
        jobs.try_reserve_exact(count).map_err(|_| invalid())?;
        if jobs.capacity() != count {
            return Err(invalid());
        }
        Ok(Self {
            jobs,
            _fee: fee,
            remaining: maximum - n,
        })
    }
    fn push(
        &mut self,
        actor: &str,
        key: &str,
        prefix: &str,
        time: Option<u64>,
        command: impl FnOnce() -> Op,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<()> {
        if self.jobs.len() == self.jobs.capacity() {
            return Err(invalid());
        }
        let n = add(
            size_of::<crate::ActionEnvelope>() + 512,
            add(actor.len(), key.len())?,
        )?;
        let fee = reserve(n, self.remaining, ctx)?;
        self.remaining -= n;
        ctx.charge_work(12, n as u64)?;
        let request_id = if prefix == "settle" {
            format!("settle:{key}")
        } else {
            let digest = hash_json_with_work_v1(&key, &mut |v, b| ctx.charge_work(v, b))
                .map_err(hash_error)?;
            match time {
                Some(t) => format!("{prefix}:{digest}:{t}"),
                None => format!("{prefix}:{digest}"),
            }
        };
        let action = Action::WorldRule {
            actor_id: actor.to_owned(),
            request_id,
            command: command(),
        };
        let original = fee.retain(crate::ActionEnvelope {
            id: 0,
            action,
            governance_authorization: None,
            committed_recipe_origin: None,
        });
        self.jobs.push(FrontData { original });
        Ok(())
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(super) fn observation_power<'a>(
        &'a self,
        prior: &[&'a SupplyRecovery],
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReservedValue<BTreeMap<&'a str, i64>>> {
        ctx.charge_work(prior.len() as u64, 0)?;
        let retained = prior
            .iter()
            .rev()
            .find_map(|r| r.emergency.as_deref())
            .or_else(|| {
                self.base
                    .state
                    .world_rules
                    .as_ref()
                    .map(|r| &r.emergency_supply)
            });
        let count = add(
            prior.len(),
            retained.map_or(0, |s| s.minimum_services.len()),
        )?;
        let fee = reserve(tree::<&str, i64>(count)?, maximum, ctx)?;
        let mut balances = BTreeMap::new();
        for service in retained
            .into_iter()
            .flat_map(|s| s.minimum_services.values())
            .chain(
                prior
                    .iter()
                    .filter_map(|d| d.minimum.as_ref().map(|m| &m.contract)),
            )
        {
            let id = service.registration.beneficiary_id.as_str();
            pay_lookup(count, id, ctx)?;
            let value = self.current_supply_power(id, ctx)?.unwrap_or_default();
            balances.insert(id, value);
        }
        Ok(fee.retain(balances))
    }

    fn system_schedule(
        &self,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Schedule> {
        let state = &self.base.state;
        let now = self.clock.time();
        let edits = self
            .organization
            .project_debits(&self.factories.recipes, maximum, ctx)?;
        let latest = &edits.recovery;
        let base = state.world_rules.as_ref();
        let supply = latest
            .emergency
            .or_else(|| base.map(|b| &b.emergency_supply));
        let auths = base.map_or(0, |b| b.supply_authorizations.len());
        let ships = base.map_or(0, |b| b.supply_shipments.len());
        let orders = add(
            base.map_or(0, |b| b.agent_orders.len()),
            latest.manufacturing.len(),
        )?;
        let services = add(
            supply.map_or(0, |s| s.minimum_services.len()),
            latest.minimum.len(),
        )?;
        let closes = supply.map_or(0, |s| s.authorizations.len());
        let starter_claims = add(
            base.map_or(0, |b| b.ordinary_starter.claims.len()),
            latest.claims.len(),
        )?;
        let mut tasks = Schedule::new(
            add(
                add(auths, ships)?,
                add(orders, add(services, add(closes, starter_claims)?)?)?,
            )?,
            maximum,
            ctx,
        )?;
        if let Some(rules) = base {
            for (key, auth) in &rules.supply_authorizations {
                ctx.charge_work(1, std::mem::size_of_val(auth) as u64)?;
                pay_lookup(latest.authorizations.len(), key, ctx)?;
                let auth = latest.authorizations.get(key).copied().unwrap_or(auth);
                if auth.active && !auth.is_valid(state, now) {
                    tasks.push(
                        &auth.provider_id,
                        &auth.id,
                        "close",
                        None,
                        || Op::CloseSupply {
                            authorization_id: auth.id.clone(),
                        },
                        ctx,
                    )?;
                }
            }
            for (&id, row) in &rules.supply_shipments {
                for n in [
                    latest.shipments.len(),
                    state.logistics_settlement_receipts.len(),
                    self.transit.industry.settlements.len(),
                ] {
                    super::super::super::recipe_rows::pay_id_lookup(n, ctx)?;
                }
                let row = latest.shipments.get(&id).copied().unwrap_or(row);
                if !row.settled
                    && (state.logistics_settlement_receipts.contains_key(&id)
                        || self.transit.industry.settlements.contains_key(&id))
                {
                    pay_lookup(auths, &row.authorization_id, ctx)?;
                    let actor = &rules
                        .supply_authorizations
                        .get(&row.authorization_id)
                        .ok_or_else(invalid)?
                        .provider_id;
                    tasks.push(
                        actor,
                        &id.to_string(),
                        "settle",
                        None,
                        || Op::SettleSupply { job_id: id },
                        ctx,
                    )?;
                }
            }
        }
        if services != 0 && now.is_multiple_of(60) && now >= 660 {
            let n = measure_json_with_work_v1(&(supply, &latest.minimum), &mut |v, b| {
                ctx.charge_work(v, b)
            })
            .map_err(hash_error)?;
            let bytes = add(mul(n, 32)?, tree::<String, Service>(services)?)?;
            let _fee = reserve(bytes, maximum, ctx)?;
            ctx.charge_work(services as u64, mul(bytes, services)? as u64)?;
            let mut current = supply.cloned().unwrap_or_default();
            for (&id, &row) in &latest.minimum {
                current.minimum_services.insert(id.into(), row.clone());
            }
            for region in current.due_observation_regions(now) {
                if let Some(source) = current
                    .minimum_services
                    .values()
                    .find(|s| s.registration.region_id == region)
                {
                    tasks.push(
                        &source.operator_agent_id,
                        &region,
                        "observe",
                        Some(now),
                        || Op::EmergencySupply {
                            command: EmergencyOp::Observe {
                                region_id: region.clone(),
                            },
                        },
                        ctx,
                    )?;
                }
            }
        }
        if orders != 0 {
            let _fee = reserve(
                tree::<&str, &oasis7_world_state::world_rules::AgentIndustrialOrderV1>(orders)?,
                maximum,
                ctx,
            )?;
            let mut current = BTreeMap::new();
            for (id, row) in base
                .into_iter()
                .flat_map(|b| b.agent_orders.iter())
                .map(|(k, v)| (k.as_str(), v))
                .chain(latest.manufacturing.iter().map(|(&k, &v)| (k, v)))
            {
                pay_lookup(orders, id, ctx)?;
                current.insert(id, row);
            }
            ctx.charge_work(current.len() as u64, 0)?;
            for row in current
                .values()
                .filter(|o| !o.is_terminal() || o.refund_pending)
            {
                let id = &row.order_id;
                tasks.push(
                    &row.owner_id,
                    id,
                    "progress",
                    Some(now),
                    || Op::AdvanceAgentOrder {
                        order_id: id.clone(),
                    },
                    ctx,
                )?;
                if row.phase == Phase::AwaitingDelivery {
                    let probe = Cell::new(false);
                    let front = tasks.jobs.last().ok_or_else(invalid)?;
                    self.plan_current_rule(
                        &front.original,
                        &[],
                        maximum,
                        None,
                        &Cell::new(false),
                        Some(&probe),
                        ctx,
                    )?;
                    if probe.get() {
                        let old = tasks.jobs.pop().ok_or_else(invalid)?;
                        tasks.remaining = add(tasks.remaining, old.original.reserved_bytes())?;
                        drop(old);
                        tasks.push(
                            &row.owner_id,
                            id,
                            "progress",
                            Some(now),
                            || Op::DeliverAgentOrder {
                                order_id: id.clone(),
                            },
                            ctx,
                        )?;
                    }
                }
            }
        }
        if let Some(s) = supply {
            self.schedule_closes(s, &mut tasks, maximum, ctx)?;
        }
        if starter_claims != 0 {
            let _fee = reserve(
                tree::<&str, &oasis7_agent_api::world_action::OrdinaryStarterClaimV1>(
                    starter_claims,
                )?,
                maximum,
                ctx,
            )?;
            let mut current = BTreeMap::new();
            for (id, claim) in base
                .into_iter()
                .flat_map(|b| b.ordinary_starter.claims.iter())
                .map(|(k, v)| (k.as_str(), v))
                .chain(latest.claims.iter().map(|(&k, &v)| (k, v)))
            {
                pay_lookup(starter_claims, id, ctx)?;
                current.insert(id, claim);
            }
            ctx.charge_work(current.len() as u64, 0)?;
            for claim in current.values() {
                if claim.reclaimed_at.is_some()
                    || !claim.lease_until_tick.is_some_and(|until| now > until)
                {
                    continue;
                }
                if self.factories.read(&claim.factory_id, ctx)?.is_some()
                    || self.factories.service_retired(&claim.factory_id, ctx)?
                    || self
                        .pending_builds
                        .has_pending_factory(&claim.factory_id, ctx)?
                {
                    continue;
                }
                tasks.push(
                    &claim.agent_id,
                    &claim.receipt.receipt_key,
                    "starter-reclaim",
                    Some(now),
                    || Op::OrdinaryStarter {
                        command: Box::new(
                            oasis7_agent_api::world_action::OrdinaryStarterCommandV1::Claim {
                                offer_id: claim.offer_id.clone(),
                                offer_revision: claim.offer_revision,
                                slot_id: claim.slot_id.clone(),
                                offer_digest: claim.offer_digest.clone(),
                                owner_binding: claim.owner_binding.clone(),
                                owner_generation: claim.owner_generation,
                            },
                        ),
                    },
                    ctx,
                )?;
            }
        }
        Ok(tasks)
    }
    fn schedule_closes(
        &self,
        supply: &Supply,
        tasks: &mut Schedule,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        if supply.authorizations.is_empty() {
            return Ok(());
        }
        let now = self.clock.time();
        let state = &self.base.state;
        let blocked = &self.latest_gameplay_policy(ctx)?.blocked_agents;
        let count = self.claims.claim_stage_count();
        let _fee = reserve(
            bytes::<(
                &str,
                Option<&oasis7_world_state::gameplay_state::AgentClaimState>,
            )>(count)?,
            maximum,
            ctx,
        )?;
        let mut claims = Vec::with_capacity(count);
        self.claims.append_claim_stages(&mut claims, ctx)?;
        let mut views = self.organization.views_with_tail(
            Some(&self.agents),
            &[],
            None,
            count,
            maximum,
            ctx,
        )?;
        for (key, row) in claims {
            ctx.charge_work(1, 0)?;
            views
                .activity
                .push(OrganizationActivityStage::AgentClaim { key, row });
        }
        let read = OrganizationAvailabilityRead::from_world(state)
            .with_blocked_agents(blocked)
            .with_staged_activity(&views.activity);
        let n = measure_json_with_work_v1(supply, &mut |v, b| ctx.charge_work(v, b))
            .map_err(hash_error)?;
        let _scratch = reserve(mul(n, 16)?, maximum, ctx)?;
        let per = mul(n, add(32, add(blocked.len(), views.recovery.len())?)?)?;
        for row in supply.authorizations.values() {
            ctx.charge_work(1, std::mem::size_of_val(row) as u64)?;
            if !row.active || row.starts_at > now {
                continue;
            }
            ctx.charge_work(per as u64, per as u64)?;
            if supply.authorization_is_valid(&row.id, now) {
                let evidence = supply
                    .authorizations
                    .get(&row.id)
                    .and_then(|a| supply.evidence.get(&a.evidence_id))
                    .ok_or_else(invalid)?;
                let mut failure = None;
                let valid = supply
                    .validate_sources_at(
                        state,
                        &views.recovery,
                        blocked,
                        &mut |s| {
                            let r = &s.registration;
                            match ctx.read_organization_actor_files(read, &r.beneficiary_id) {
                                Ok(files) => files.owner.is_some_and(|o| {
                                    o.primary_agent_id == s.operator_agent_id
                                        && o.player_id == r.controller_id
                                        && o.source_id_matches(&s.owner_source_id)
                                        && s.owner_source_id == r.source_ref
                                }),
                                Err(e) => {
                                    failure = Some(e);
                                    false
                                }
                            }
                        },
                        evidence,
                        now,
                    )
                    .is_ok();
                if let Some(e) = failure {
                    return Err(e.into());
                }
                if valid {
                    continue;
                }
            }
            tasks.push(
                &row.provider_id,
                &row.id,
                "es-close",
                None,
                || Op::EmergencySupply {
                    command: EmergencyOp::Close {
                        authorization_id: row.id.clone(),
                    },
                },
                ctx,
            )?;
        }
        Ok(())
    }

    pub(in super::super::super) fn run_world_rule_lifecycle(
        &mut self,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
    ) -> std::result::Result<usize, EventRouteFailure> {
        let plan = self.contribute(|ctx| self.system_schedule(maximum, ctx))?;
        if plan.jobs.is_empty() {
            return Ok(0);
        }
        self.ensure_tick_journal_stage()?;
        let start = self
            .commands
            .stage
            .as_ref()
            .ok_or_else(invalid)?
            .private_event_count();
        for front in plan.jobs {
            let Some(body) =
                self.contribute_direct_estate_deposit(&front, None, &[], maximum, |_, _| Ok(true))?
            else {
                // As in Hot, an earlier transition may have made a scheduled
                // command ineligible. Leave it pending without a denial event.
                continue;
            };
            let meta = self
                .commands
                .stage
                .as_ref()
                .ok_or_else(invalid)?
                .module_event_metadata();
            let event =
                self.contribute(|ctx| Ok(ctx.wrap_tick_domain_event(meta, body, maximum)?))?;
            self.commands
                .stage
                .as_mut()
                .ok_or_else(invalid)?
                .append_indexed_system_rule(self.control, event)?;
        }
        self.route_system_tail(start, worker, maximum)
    }
}
impl OrganizationRows<'_> {
    pub(in super::super::super) fn latest_supply(
        &self,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<Option<&oasis7_world_state::world_rules::EmergencySupplyStateV1>> {
        self.qualify(ctx)?;
        for entry in self.entries.iter().rev() {
            ctx.charge_work(1, 0)?;
            if let Entry::Effect(effect, _) = entry
                && let OrganizationEffect::Recovery(row) = &effect.delta
                && let Some(s) = row.emergency.as_deref()
            {
                return Ok(Some(s));
            }
        }
        Ok(None)
    }
}
