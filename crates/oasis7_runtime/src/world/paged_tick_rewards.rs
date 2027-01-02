//! Paid node reward writes share balances with redemption, industry and OC.
use super::super::resource_transfer::{power_input, reward_electricity};
use super::*;
use crate::{
    MAIN_TOKEN_TREASURY_BUCKET_NODE_SERVICE_REWARD as BUCKET,
    MainTokenNodePointsBridgeDistribution as Credit,
    MainTokenNodePointsBridgeEpochRecord as Bridge, NodeAssetBalance as Node,
    NodeRewardMintRecord as Mint, NodeSettlement, ProtocolPowerReserve as Reserve,
    SystemOrderPoolBudget as Budget, World,
};
use oasis7_proto::memory_budget::requested_btree_bytes;
use oasis7_world_state::world::{
    node_points_settlement_publication::{SettlementDelta, SettlementRead},
    power_redemption_publication::PowerRead,
};
fn add(x: usize, y: usize) -> Result<usize> {
    x.checked_add(y).ok_or_else(invalid)
}
fn mul(x: usize, y: usize) -> Result<usize> {
    x.checked_mul(y).ok_or_else(invalid)
}
fn tree<K, V>(n: usize) -> Result<usize> {
    requested_btree_bytes::<K, V>(n).ok_or_else(invalid)
}
fn strings<'a>(items: impl IntoIterator<Item = &'a String>) -> Result<usize> {
    items.into_iter().try_fold(0, |n, v| add(n, v.capacity()))
}
fn mint_size(m: &Mint) -> Result<usize> {
    strings([
        &m.node_id,
        &m.signer_node_id,
        &m.signature,
        &m.settlement_hash,
    ])
}

enum Change {
    Settlement(Box<SettlementDelta>),
    Burn {
        balance: Node,
        reserve: Reserve,
        electricity: i64,
    },
    Touch,
    Reject,
}
impl StarterRows<'_> {
    pub(super) fn project_rewards<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&RewardRows>> {
        use super::super::state_root::pay_string_map;
        let Some(fee) = &self.reward_fee else {
            return Ok(None);
        };
        if !fee.uses_budget(ctx.memory_budget()) {
            return Err(invalid());
        }
        let rows = &self.rewards;
        let state = self.base;
        pay_string_map(&state.node_asset_balances, &rows.nodes, ctx)?;
        pay_string_map(&state.node_redeem_nonces, &rows.nonces, ctx)?;
        let total = add(
            add(state.system_order_pool_budgets.len(), rows.budgets.len())?,
            add(
                state.main_token_node_points_bridge_records.len(),
                rows.bridges.len(),
            )?,
        )?;
        let visits = mul(total, 64 * 12)?;
        ctx.charge_work(visits as u64, mul(visits, 8)? as u64)?;
        ctx.charge_work(
            rows.mints.len() as u64,
            mul(rows.mints.len(), size_of::<Vec<Mint>>())? as u64,
        )?;
        for batch in rows.mints.values() {
            ctx.charge_work(
                batch.len() as u64,
                mul(batch.len(), size_of::<Mint>())? as u64,
            )?;
        }
        Ok(Some(rows))
    }
    fn reward_scratch<C: FnMut() -> bool>(
        &self,
        action: &Action,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<MemoryReservation> {
        self.qualify(ctx)?;
        if self
            .reward_fee
            .as_ref()
            .is_some_and(|f| !f.uses_budget(ctx.memory_budget()))
        {
            return Err(invalid());
        }
        let state = self.base;
        let rows = &self.rewards;
        let mut bytes = 16384 + size_of::<SettlementDelta>();
        let mut text = 0;
        let mut n = 1;
        ctx.charge_work(128, size_of::<Action>() as u64)?;
        match action {
            Action::ApplyNodePointsSettlementSigned {
                report,
                signer_node_id,
                mint_records,
            } => {
                let epoch = report.epoch_index;
                n = add(add(n, report.settlements.len())?, mint_records.len())?;
                text = add(text, signer_node_id.len())?;
                pay_lookup(state.node_identity_bindings.len(), signer_node_id, ctx)?;
                if let Some(key) = state.node_identity_bindings.get(signer_node_id) {
                    text = add(text, mul(key.len(), add(mint_records.len(), 1)?)?)?;
                }
                ctx.charge_work(16 * 64 * 12, 16 * 64 * 12 * 8)?;
                pay_lookup(state.main_token_treasury_balances.len(), BUCKET, ctx)?;
                self.accepted_terminal_treasury(BUCKET, ctx)?;
                if let Some(b) = state.system_order_pool_budgets.get(&epoch) {
                    for map in [&b.node_credit_allocated, &b.node_credit_caps] {
                        n = add(n, map.len())?;
                        for id in map.keys() {
                            ctx.charge_work(1, id.len() as u64)?;
                            text = add(text, id.len())?;
                        }
                    }
                }
                for row in &report.settlements {
                    let id = &row.node_id;
                    ctx.charge_work(8, id.len() as u64)?;
                    text = add(text, add(id.len(), 128)?)?;
                    pay_lookup(state.node_identity_bindings.len(), id, ctx)?;
                    pay_lookup(state.node_main_token_account_bindings.len(), id, ctx)?;
                    if let Some(key) = state.node_identity_bindings.get(id) {
                        text = add(text, key.len())?;
                    }
                    let derived;
                    let _temporary;
                    let key = if let Some(key) = state.node_main_token_account_bindings.get(id) {
                        text = add(text, key.len())?;
                        ctx.charge_work(1, key.len() as u64)?;
                        key.trim()
                    } else if let Some(public) = state.node_identity_bindings.get(id) {
                        let bytes = mul(4, add(public.len(), 128)?)?;
                        if bytes > maximum {
                            return Err(invalid());
                        }
                        ctx.charge_work(4, bytes as u64)?;
                        _temporary = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
                        derived =
                            crate::main_token::main_token_account_id_from_node_public_key(public);
                        &derived
                    } else {
                        continue;
                    };
                    if let Some(a) = self.account(key, ctx)? {
                        text = add(text, a.account_id.len())?;
                    }
                }
                for m in mint_records {
                    let id = &m.node_id;
                    ctx.charge_work(16, id.len() as u64)?;
                    text = add(text, mint_size(m)?)?;
                    pay_lookup(state.node_asset_balances.len(), id, ctx)?;
                    pay_lookup(rows.nodes.len(), id, ctx)?;
                    if let Some(node) = rows
                        .nodes
                        .get(id)
                        .or_else(|| state.node_asset_balances.get(id))
                    {
                        text = add(text, node.node_id.len())?;
                    }
                    // Legacy mint uniqueness is an ordered vector scan per submitted record.
                    let old = state.reward_mint_records.len();
                    ctx.charge_work(
                        old as u64,
                        mul(old, add(size_of::<Mint>(), id.len())?)? as u64,
                    )?;
                }
                for size in [
                    tree::<String, Node>(n)?,
                    tree::<String, MainTokenAccountBalance>(n)?,
                    mul(tree::<String, u64>(n)?, 5)?,
                    mul(tree::<String, ()>(n)?, 3)?,
                    mul(
                        n,
                        4 * size_of::<Mint>()
                            + 3 * size_of::<NodeSettlement>()
                            + 6 * size_of::<Credit>()
                            + 4096,
                    )?,
                ] {
                    bytes = add(bytes, size)?;
                }
            }
            Action::RedeemPower {
                node_id,
                target_agent_id,
                ..
            }
            | Action::RedeemPowerSigned {
                node_id,
                target_agent_id,
                ..
            } => {
                text = strings([node_id, target_agent_id])?;
                pay_lookup(state.node_identity_bindings.len(), node_id, ctx)?;
                pay_lookup(state.node_asset_balances.len(), node_id, ctx)?;
                pay_lookup(rows.nodes.len(), node_id, ctx)?;
                pay_lookup(state.node_redeem_nonces.len(), node_id, ctx)?;
                pay_lookup(rows.nonces.len(), node_id, ctx)?;
                if let Some(node) = rows
                    .nodes
                    .get(node_id)
                    .or_else(|| state.node_asset_balances.get(node_id))
                {
                    text = add(text, node.node_id.len())?;
                }
                if let Action::RedeemPowerSigned {
                    signature,
                    signer_node_id,
                    ..
                } = action
                {
                    text = add(text, strings([signature, signer_node_id])?)?;
                    pay_lookup(state.node_identity_bindings.len(), signer_node_id, ctx)?;
                    if let Some(key) = state.node_identity_bindings.get(signer_node_id) {
                        text = add(text, key.len())?;
                    }
                }
            }
            _ => return Err(invalid()),
        }
        bytes = add(bytes, mul(32, text)?)?;
        if bytes > maximum {
            return Err(invalid());
        }
        ctx.charge_work(
            mul(n, 16 * 64 * 12)? as u64,
            add(mul(16 * 64 * 12, text)?, bytes)? as u64,
        )?;
        Ok(ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?)
    }
    fn reward_decision<C: FnMut() -> bool>(
        &self,
        selected: &ActionEnvelope,
        world: &World,
        agents: &AgentRows<'_>,
        commanded: &BTreeMap<String, oasis7_world_state::state::CommandAgentResourceUpdate>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(OwnedTickDomainEvent, Change, MemoryReservation)> {
        let fee = self.reward_scratch(&selected.action, maximum, ctx)?;
        let rows = &self.rewards;
        let state = self.base;
        let (event, change) = match &selected.action {
            Action::ApplyNodePointsSettlementSigned {
                report,
                signer_node_id,
                mint_records,
            } => {
                let read = SettlementRead {
                    state: oasis7_world_state::AsPublicationWorldView::as_publication_world_view(
                        state,
                    ),
                    rows,
                    issuance: &self.monetary.issuance,
                    supply: self.supply(ctx)?,
                    treasury: self
                        .accepted_terminal_treasury(BUCKET, ctx)?
                        .or_else(|| state.main_token_treasury_balances.get(BUCKET).copied())
                        .unwrap_or_default(),
                    account: &|key| match self.accounts.get(key) {
                        Some(r) => r.value.as_ref(),
                        None => state.main_token_balances.get(key),
                    },
                };
                let mut delta = None;
                let event = world.decide_settlement(
                    &read,
                    selected.id,
                    report,
                    signer_node_id,
                    mint_records,
                    &mut delta,
                );
                (
                    event,
                    delta.map_or(Change::Reject, |d| Change::Settlement(Box::new(d))),
                )
            }
            Action::RedeemPower {
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
            }
            | Action::RedeemPowerSigned {
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                ..
            } => {
                let signed = match &selected.action {
                    Action::RedeemPowerSigned {
                        signer_node_id,
                        signature,
                        ..
                    } => Some((signer_node_id.as_str(), signature.as_str())),
                    _ => None,
                };
                let read = PowerRead {
                    state: oasis7_world_state::AsPublicationWorldView::as_publication_world_view(
                        state,
                    ),
                    balance: rows
                        .nodes
                        .get(node_id)
                        .or_else(|| state.node_asset_balances.get(node_id)),
                    reserve: rows
                        .reserve
                        .as_ref()
                        .unwrap_or(&state.protocol_power_reserve),
                    last_nonce: rows
                        .nonces
                        .get(node_id)
                        .or_else(|| state.node_redeem_nonces.get(node_id)),
                    electricity: reward_electricity(agents, commanded, target_agent_id, ctx)?,
                };
                let event = world.decide_power(
                    &read,
                    node_id,
                    target_agent_id,
                    *redeem_credits,
                    *nonce,
                    signed,
                );
                let change = if let DomainEvent::PowerRedeemed {
                    burned_credits,
                    granted_power_units,
                    reserve_remaining,
                    ..
                } = &event
                {
                    let (balance, reserve, electricity) = read.redeem(
                        node_id,
                        target_agent_id,
                        *burned_credits,
                        *granted_power_units,
                        *reserve_remaining,
                        *nonce,
                    )?;
                    Change::Burn {
                        balance,
                        reserve,
                        electricity,
                    }
                } else {
                    Change::Touch
                };
                (event, change)
            }
            _ => return Err(invalid()),
        };
        Ok((
            ctx.clone_tick_domain_event_graph(&event, maximum)?,
            change,
            fee,
        ))
    }
    fn retain_rewards<C: FnMut() -> bool>(
        &mut self,
        bytes: usize,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        if bytes > maximum {
            return Err(invalid());
        }
        ctx.charge_work(8 * 64 * 12, bytes as u64)?;
        let mut fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        if let Some(f) = &mut self.reward_fee {
            f.merge(&mut fee).map_err(|_| invalid())?;
        } else {
            self.reward_fee = Some(fee);
        }
        Ok(())
    }
    fn install_settlement<C: FnMut() -> bool>(
        &mut self,
        d: SettlementDelta,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        let mut bytes = add(
            tree::<u64, Bridge>(1)?,
            d.bridge.1.settlement_hash.capacity(),
        )?;
        bytes = add(
            bytes,
            mul(d.bridge.1.distributions.capacity(), size_of::<Credit>())?,
        )?;
        for c in &d.bridge.1.distributions {
            ctx.charge_work(1, 0)?;
            bytes = add(bytes, strings([&c.node_id, &c.account_id])?)?;
        }
        if let Some((_, b)) = &d.budget {
            bytes = add(bytes, tree::<u64, Budget>(1)?)?;
            for map in [&b.node_credit_caps, &b.node_credit_allocated] {
                ctx.charge_work(map.len() as u64, 0)?;
                bytes = add(
                    bytes,
                    add(tree::<String, u64>(map.len())?, strings(map.keys())?)?,
                )?;
            }
        }
        if !d.mints.is_empty() {
            bytes = add(
                bytes,
                add(
                    tree::<usize, Vec<Mint>>(1)?,
                    mul(d.mints.capacity(), size_of::<Mint>())?,
                )?,
            )?;
            for m in &d.mints {
                ctx.charge_work(1, 0)?;
                bytes = add(bytes, mint_size(m)?)?;
            }
        }
        for (k, node) in &d.nodes {
            pay_lookup(add(self.rewards.nodes.len(), d.nodes.len())?, k, ctx)?;
            pay_lookup(self.rewards.nodes.len(), k, ctx)?;
            if !self.rewards.nodes.contains_key(k) {
                bytes = add(
                    bytes,
                    add(tree::<String, Node>(1)?, strings([k, &node.node_id])?)?,
                )?;
            }
        }
        self.retain_rewards(bytes, maximum, ctx)?;
        self.install_money(d.money, maximum, ctx)?;
        let r = &mut self.rewards;
        for (key, value) in d.nodes {
            r.nodes.insert(key, value);
        }
        if !d.mints.is_empty() {
            r.mints.insert(r.mints.len(), d.mints);
        }
        if let Some((epoch, budget)) = d.budget {
            r.budgets.insert(epoch, budget);
        }
        r.bridges.insert(d.bridge.0, d.bridge.1);
        Ok(())
    }
    fn burn<C: FnMut() -> bool>(
        &mut self,
        id: &str,
        nonce: u64,
        node: Node,
        reserve: Reserve,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        let mut bytes = 0;
        pay_lookup(self.rewards.nodes.len(), id, ctx)?;
        pay_lookup(self.rewards.nonces.len(), id, ctx)?;
        if !self.rewards.nodes.contains_key(id) {
            bytes = add(
                tree::<String, Node>(1)?,
                add(id.len(), node.node_id.capacity())?,
            )?;
        }
        if !self.rewards.nonces.contains_key(id) {
            bytes = add(bytes, add(tree::<String, u64>(1)?, id.len())?)?;
        }
        self.retain_rewards(bytes, maximum, ctx)?;
        pay_lookup(add(self.rewards.nodes.len(), 1)?, id, ctx)?;
        pay_lookup(add(self.rewards.nonces.len(), 1)?, id, ctx)?;
        self.rewards.reserve = Some(reserve);
        self.rewards.nodes.insert(id.to_owned(), node);
        self.rewards.nonces.insert(id.to_owned(), nonce);
        Ok(())
    }
}
impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(in super::super) fn publish_reward<'front>(
        &mut self,
        front: &FrontData,
        settled: SettledRuleAction<'front>,
        maximum: usize,
    ) -> Result<Option<(PublishedActionResult, RuleActionOrigin<'front>)>> {
        let selected = self.admitted_rule_action(front, &settled)?;
        self.ensure_tick_journal_stage()?;
        let commanded = self
            .commands
            .stage
            .as_ref()
            .ok_or_else(invalid)?
            .indexed_state_root_fields(self.control)?
            .agent_resources;
        let (body, change, _fee) = self.contribute(|ctx| {
            self.starter_claims.reward_decision(
                selected,
                self.base,
                &self.agents,
                commanded,
                maximum,
                ctx,
            )
        })?;
        if let Some(accepted) = self.prepare_front_accepted(front, maximum)? {
            self.publish_action_outcome(front, accepted, maximum)?;
        }
        self.ensure_tick_journal_stage()?;
        if matches!(change, Change::Reject) {
            let result = self.publish_industry_denial(front, body, maximum)?;
            return Ok(Some((result, settled.into_origin())));
        }
        let now = self.clock.time();
        let stage = self.commands.stage.as_mut().ok_or_else(invalid)?;
        let stocks = if let Change::Burn { electricity, .. } = &change {
            let commanded = stage
                .indexed_state_root_fields(self.control)?
                .agent_resources;
            Some(self.control.with_io(|tx, _, _, ctx| {
                tx.contribute(|tx| {
                    ctx.charge_work(
                        8,
                        size_of::<oasis7_formal_protocol::incremental_execution::PreparedGuard>()
                            as u64,
                    )?;
                    let input = power_input(
                        &self.agents,
                        commanded,
                        (front.original.id, tx.guard()),
                        body.value(),
                        now,
                        *electricity,
                        ctx,
                    )?;
                    stage.prepare_native_power_stock(input, maximum, ctx)
                })
            })?)
        } else {
            None
        };
        let index = stage.private_event_count();
        let cause = CausedBy::Action(front.original.id);
        let meta = TickEventMeta {
            caused_by: Some(&cause),
            ..stage.module_event_metadata()
        };
        let control = self.control;
        let materials = &mut self.materials;
        let (event, normalize) = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                let event = ctx.wrap_tick_domain_event(meta, body, maximum)?;
                Ok::<_, PagedActionError>((event, materials.prepare_normalization(maximum, ctx)?))
            })
        })?;
        let agents = &mut self.agents;
        let id = stage.append_indexed_reward_using(
            control,
            front.original.id,
            event,
            stocks,
            |body| {
                control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| agents.route_mailbox_data(body, maximum, ctx))
                })
            },
        )?;
        normalize.apply();
        let tokens = &mut self.starter_claims;
        control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                match (&selected.action, change) {
                    (_, Change::Settlement(delta)) => {
                        tokens.install_settlement(*delta, maximum, ctx)?
                    }
                    (
                        Action::RedeemPower {
                            node_id,
                            target_agent_id,
                            nonce,
                            ..
                        }
                        | Action::RedeemPowerSigned {
                            node_id,
                            target_agent_id,
                            nonce,
                            ..
                        },
                        outcome,
                    ) => {
                        let activity = agents.prepare_activity_batch(
                            [node_id.as_str(), target_agent_id.as_str()].into_iter(),
                            now,
                            maximum,
                            ctx,
                        )?;
                        activity.apply(agents);
                        if let Change::Burn {
                            balance,
                            reserve,
                            electricity,
                        } = outcome
                        {
                            tokens.burn(node_id, *nonce, balance, reserve, maximum, ctx)?;
                            agents
                                .prepare_build_actor(target_agent_id, Some(electricity), now, ctx)?
                                .apply(agents);
                        }
                    }
                    _ => return Err(invalid()),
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
