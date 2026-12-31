//! Restricted grants and their controller are visible at each FIFO position.
use super::super::claims::ClaimRows;
use super::*;
use crate::world::{claim_acquisition_admission::LIVEOPS, event_processing::evaluate_restricted};
use crate::{
    GovernanceEvent, GovernanceMainTokenControllerRegistry as Registry,
    GovernanceThresholdSignerPolicy as Policy, RestrictedStarterClaimGrantState as Grant,
    RestrictedStarterClaimGrantStatus as Status,
    RestrictedStarterClaimLiveopsPoolTopUpRecord as TopUp, World, WorldEvent, WorldEventBody,
};
use oasis7_proto::memory_budget::{ReservedValue, requested_btree_bytes};
use oasis7_world_state::state::TickPaidRow;
use oasis7_world_state::world::main_token_restricted_claim_publication::{
    RestrictedDelta, RestrictedRead,
};

fn add(a: usize, b: usize) -> Result<usize> {
    a.checked_add(b).ok_or_else(invalid)
}
fn mul(a: usize, b: usize) -> Result<usize> {
    a.checked_mul(b).ok_or_else(invalid)
}
fn tree<V>(n: usize) -> Result<usize> {
    requested_btree_bytes::<String, V>(n).ok_or_else(invalid)
}
fn strings<'a>(items: impl IntoIterator<Item = &'a String>) -> Result<usize> {
    items.into_iter().try_fold(0, |n, s| add(n, s.capacity()))
}
fn grant_size(g: &Grant) -> Result<usize> {
    strings(
        [
            &g.beneficiary_account_id,
            &g.issuer_id,
            &g.issuance_reason,
            &g.spend_scope,
            &g.source_treasury_bucket_id,
        ]
        .into_iter()
        .chain(g.status_reason.iter()),
    )
}
fn registry_size<C: FnMut() -> bool>(
    r: &Registry,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    let mut bytes = add(
        size_of::<Registry>(),
        r.genesis_controller_account_id.capacity(),
    )?;
    let mut item = |s: &String| -> Result<()> {
        ctx.charge_work(64 * 12, (mul(64 * 12, s.len())?) as u64)?;
        Ok(())
    };
    bytes = add(
        bytes,
        tree::<String>(r.treasury_bucket_controller_slots.len())?,
    )?;
    for (key, value) in &r.treasury_bucket_controller_slots {
        item(key)?;
        item(value)?;
        bytes = add(bytes, strings([key, value])?)?;
    }
    bytes = add(
        bytes,
        tree::<()>(r.restricted_starter_claim_admin_account_ids.len())?,
    )?;
    for id in &r.restricted_starter_claim_admin_account_ids {
        item(id)?;
        bytes = add(bytes, id.capacity())?;
    }
    bytes = add(bytes, tree::<Policy>(r.controller_signer_policies.len())?)?;
    for (id, p) in &r.controller_signer_policies {
        item(id)?;
        bytes = add(
            bytes,
            add(id.capacity(), tree::<()>(p.allowed_public_keys.len())?)?,
        )?;
        for key in &p.allowed_public_keys {
            item(key)?;
            bytes = add(bytes, key.capacity())?;
        }
    }
    Ok(bytes)
}
enum Changes {
    Reject,
    Registry(ReservedValue<Registry>),
    Delta(Box<RestrictedDelta>),
}
impl StarterRows<'_> {
    pub(in super::super) fn accepted_grant<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&Grant>> {
        self.qualify(ctx)?;
        pay_lookup(self.restricted.grants.len(), key, ctx)?;
        let Some(row) = self.restricted.grants.get(key) else {
            return Ok(None);
        };
        if !row.0.uses_budget(ctx.memory_budget()) {
            return Err(invalid());
        }
        Ok(Some(&row.0))
    }
    fn decide_restricted<C: FnMut() -> bool>(
        &self,
        selected: &ActionEnvelope,
        claims: &ClaimRows<'_>,
        epoch: u64,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(WorldEventBody, Changes, MemoryReservation)> {
        self.qualify(ctx)?;
        let state = self.base;
        let rows = &self.restricted;
        if rows
            .registry
            .as_ref()
            .is_some_and(|v| !v.uses_budget(ctx.memory_budget()))
        {
            return Err(invalid());
        }
        let registry = rows
            .registry
            .as_deref()
            .or(state.governance_main_token_controller_registry.as_ref());
        let mut owner = None;
        let mut used = false;
        let mut admin = false;
        let mut bytes = 8192;
        ctx.charge_work(128, size_of::<Action>() as u64)?;
        let mut text = match &selected.action {
            Action::UpdateRestrictedStarterClaimAdminRegistry {
                controller_account_id,
                next_admin_account_ids,
            } => {
                admin = true;
                if let Some(r) = registry {
                    bytes = add(bytes, mul(4, registry_size(r, ctx)?)?)?;
                }
                let n = next_admin_account_ids.len();
                bytes = add(
                    bytes,
                    mul(4, add(tree::<()>(n)?, mul(n, size_of::<String>())?)?)?,
                )?;
                for id in next_admin_account_ids {
                    ctx.charge_work(64 * 12, mul(64 * 12, id.len())? as u64)?;
                }
                add(
                    controller_account_id.len(),
                    strings(next_admin_account_ids)?,
                )?
            }
            Action::TopUpRestrictedStarterClaimLiveopsPool {
                controller_account_id,
                top_up_id,
                ..
            } => {
                ctx.charge_work(1, top_up_id.len() as u64)?;
                let key = top_up_id.trim();
                pay_lookup(rows.topups.len(), key, ctx)?;
                pay_lookup(
                    state
                        .restricted_starter_claim_liveops_pool_top_up_records
                        .len(),
                    key,
                    ctx,
                )?;
                used = rows.topups.contains_key(key)
                    || state
                        .restricted_starter_claim_liveops_pool_top_up_records
                        .contains_key(key);
                strings([controller_account_id, top_up_id])?
            }
            Action::IssueRestrictedStarterClaimGrant {
                issuer_account_id,
                beneficiary_account_id,
                issuance_reason: reason,
                ..
            }
            | Action::RevokeRestrictedStarterClaimGrant {
                issuer_account_id,
                beneficiary_account_id,
                revoke_reason: reason,
            } => {
                ctx.charge_work(1, beneficiary_account_id.len() as u64)?;
                owner = Some(beneficiary_account_id.trim());
                if let Some(r) = registry {
                    pay_lookup(
                        r.restricted_starter_claim_admin_account_ids.len(),
                        issuer_account_id,
                        ctx,
                    )?;
                    pay_lookup(r.controller_signer_policies.len(), issuer_account_id, ctx)?;
                }
                strings([issuer_account_id, beneficiary_account_id, reason])?
            }
            _ => return Err(invalid()),
        };
        if let Some(r) = registry {
            pay_lookup(r.treasury_bucket_controller_slots.len(), ECOSYSTEM, ctx)?;
            if let Some(slot) = r.treasury_bucket_controller_slots.get(ECOSYSTEM) {
                text = add(text, slot.len())?;
            }
        }
        let mut account = None;
        let mut grant = None;
        let mut available = true;
        if let Some(key) = owner {
            account = self.account(key, ctx)?;
            if let Some(a) = account {
                text = add(text, a.account_id.len())?;
            }
            pay_lookup(state.restricted_starter_claim_grants.len(), key, ctx)?;
            grant = self
                .accepted_grant(key, ctx)?
                .or_else(|| state.restricted_starter_claim_grants.get(key));
            if let Some(g) = grant {
                text = add(text, grant_size(g)?)?;
                available = g.status != Status::Issued
                    && account.is_none_or(|a| a.restricted_starter_claim_balance == 0)
                    && !claims.locked_restricted(key, ctx)?;
            }
        }
        for key in [
            Some(ECOSYSTEM),
            Some(LIVEOPS),
            grant.map(|g| g.source_treasury_bucket_id.as_str()),
        ]
        .into_iter()
        .flatten()
        {
            for _ in 0..4 {
                self.accepted_terminal_treasury(key, ctx)?;
                pay_lookup(state.main_token_treasury_balances.len(), key, ctx)?;
            }
        }
        for size in [
            tree::<Grant>(1)?,
            tree::<TopUp>(1)?,
            tree::<MainTokenAccountBalance>(1)?,
            tree::<u64>(3)?,
        ] {
            bytes = add(bytes, size)?;
        }
        bytes = add(bytes, mul(text, 20)?)?;
        if bytes > maximum {
            return Err(invalid());
        }
        ctx.charge_work(256, mul(bytes, 3)? as u64)?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        if admin {
            let body = World::restricted_admin_event(registry, selected.id, &selected.action)?;
            let changes = if let WorldEventBody::Governance(
                GovernanceEvent::RestrictedStarterClaimAdminRegistryUpdated {
                    next_admin_account_ids,
                    ..
                },
            ) = &body
            {
                let mut next = registry.ok_or_else(invalid)?.clone();
                next.restricted_starter_claim_admin_account_ids =
                    next_admin_account_ids.iter().cloned().collect();
                let next = World::validate_governance_main_token_controller_registry(next)?;
                let size = registry_size(&next, ctx)?;
                Changes::Registry(
                    ctx.memory_budget()
                        .reserve(size, MemoryClass::Ordinary)?
                        .retain(next),
                )
            } else {
                Changes::Reject
            };
            return Ok((body, changes, fee));
        }
        let read = RestrictedRead {
            supply: self.supply(ctx)?,
            account: &|key| account.filter(|_| owner == Some(key)),
            treasury: &|key| {
                self.accepted_treasury(key)
                    .or_else(|| self.other_treasury.rows.get(key).map(|r| r.value))
                    .or_else(|| state.main_token_treasury_balances.get(key).copied())
            },
            grant: &|key| grant.filter(|_| owner == Some(key)),
            topup: &|_| used,
            can_insert: &|_| available,
        };
        let (event, delta) =
            evaluate_restricted(read, registry, epoch, selected.id, &selected.action)
                .ok_or_else(invalid)?;
        Ok((
            WorldEventBody::Domain(event),
            delta.map_or(Changes::Reject, |d| Changes::Delta(Box::new(d))),
            fee,
        ))
    }
}
fn put<T, C: FnMut() -> bool>(
    rows: &mut BTreeMap<String, TickPaidRow<T>>,
    nodes: &mut Option<MemoryReservation>,
    key: String,
    value: T,
    children: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    pay_lookup(rows.len(), &key, ctx)?;
    let count = add(rows.len(), usize::from(!rows.contains_key(&key)))?;
    pay_lookup(count, &key, ctx)?;
    let growth = MapGrowth::prepare::<String, TickPaidRow<T>, _>(count, nodes.as_ref(), ctx)?;
    let fee = ctx.memory_budget().reserve(
        add(size_of::<T>(), add(key.capacity(), children)?)?,
        MemoryClass::Ordinary,
    )?;
    rows.insert(key, TickPaidRow(fee.retain(value)));
    growth.apply(nodes);
    Ok(())
}
impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(in super::super) fn publish_restricted<'front>(
        &mut self,
        front: &FrontData,
        settled: SettledRuleAction<'front>,
        maximum: usize,
    ) -> Result<Option<(PublishedActionResult, RuleActionOrigin<'front>)>> {
        let selected = self.admitted_rule_action(front, &settled)?;
        let epoch = self.base.governance_epoch_for_time(self.clock.time());
        let (body, changes, _fee) = self.contribute(|ctx| {
            self.starter_claims
                .decide_restricted(selected, &self.claims, epoch, maximum, ctx)
        })?;
        if let Some(accepted) = self.prepare_front_accepted(front, maximum)? {
            self.publish_action_outcome(front, accepted, maximum)?;
        }
        self.ensure_tick_journal_stage()?;
        if matches!(changes, Changes::Reject) {
            let WorldEventBody::Domain(body) = body else {
                return Err(invalid());
            };
            let body =
                self.contribute(|ctx| Ok(ctx.clone_tick_domain_event_graph(&body, maximum)?))?;
            let result = self.publish_industry_denial(front, body, maximum)?;
            return Ok(Some((result, settled.into_origin())));
        }
        let stage = self.commands.stage.as_mut().ok_or_else(invalid)?;
        let index = stage.private_event_count();
        let meta = stage.module_event_metadata();
        let event = WorldEvent {
            id: meta.id,
            time: meta.time,
            caused_by: Some(CausedBy::Action(front.original.id)),
            body,
        };
        let control = self.control;
        let materials = &mut self.materials;
        let (event, normalize) = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                let normalize = matches!(changes, Changes::Delta(_))
                    .then(|| materials.prepare_normalization(maximum, ctx))
                    .transpose()?;
                Ok::<_, PagedActionError>((ctx.clone_tick_event_graph(&event, maximum)?, normalize))
            })
        })?;
        let agents = &mut self.agents;
        let id =
            stage.append_indexed_restricted_using(control, front.original.id, event, |body| {
                control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| agents.route_mailbox_data(body, maximum, ctx))
                })
            })?;
        if let Some(n) = normalize {
            n.apply();
        }
        let tokens = &mut self.starter_claims;
        control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                match changes {
                    Changes::Reject => return Err(invalid()),
                    Changes::Registry(r) => tokens.restricted.registry = Some(r),
                    Changes::Delta(delta) => {
                        tokens.install_money(delta.money, maximum, ctx)?;
                        for (key, g) in delta.grants {
                            let bytes = grant_size(&g)?;
                            put(
                                &mut tokens.restricted.grants,
                                &mut tokens.grant_nodes,
                                key,
                                g,
                                bytes,
                                ctx,
                            )?;
                        }
                        for (key, t) in delta.topups {
                            let bytes = strings([
                                &t.controller_account_id,
                                &t.top_up_id,
                                &t.source_treasury_bucket_id,
                                &t.target_treasury_bucket_id,
                            ])?;
                            put(
                                &mut tokens.restricted.topups,
                                &mut tokens.topup_nodes,
                                key,
                                t,
                                bytes,
                                ctx,
                            )?;
                        }
                    }
                }
                Ok::<_, PagedActionError>(())
            })
        })?;
        Ok(Some((
            PublishedActionResult { id, index },
            settled.into_origin(),
        )))
    }
}
#[path = "paged_tick_grant_expiry.rs"]
mod expiry;
