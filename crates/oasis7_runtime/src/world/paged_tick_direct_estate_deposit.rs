//! Atomically admit the original user estate-deposit result into Tick.
use super::super::{
    FrontData, OwnedTickEnvelope, TickFrame,
    agents::{PreparedAgentMailbox, PreparedBuildActor},
    materials::PreparedBuildMaterials,
    organization_deposit_action::{DepositActionLimits, DepositActionPlan, DepositActionRead},
};
use super::*;
#[path = "paged_tick_system_rules.rs"]
mod system_rules;
use crate::Action;
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_world_state::world_rules::OwnedOrganizationDepositDelta;

pub(super) struct SharedMaterialEntry<'a> {
    entry: Entry<'a>,
    growth: Option<EntryGrowth<'a>>,
}

impl<'a> SharedMaterialEntry<'a> {
    pub(super) fn apply(self, rows: &mut OrganizationRows<'a>) {
        if let Some(growth) = self.growth {
            growth.apply(rows);
        }
        rows.entries.push(self.entry);
    }
}

// Keep funded delta owners on the stack until admission. Boxing would
// require a second reservation before the acceptance check.
#[allow(clippy::large_enum_variant)]
enum Update {
    Recovery(oasis7_world_state::world_rules::OwnedSupplyRecovery),
    Registration(oasis7_world_state::world_rules::OwnedOrganizationRegistrationDelta),
    Case(oasis7_world_state::world_rules::OwnedOrganizationCaseDelta),
    Deposit(OwnedOrganizationDepositDelta),
    Availability(oasis7_world_state::world_rules::OwnedOrganizationAvailabilityDelta),
}
fn prepare_delta(
    read: OrganizationAvailabilityRead<'_>,
    supply: oasis7_world_state::world_rules::SupplyInputs<'_>,
    event: &crate::DomainEvent,
    now: u64,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> std::result::Result<
    Option<Update>,
    oasis7_world_state::world_rules::OrganizationAvailabilityError,
> {
    let crate::DomainEvent::WorldRuleCommitted { command, .. } = event else {
        return Err(
            oasis7_world_state::world_rules::OrganizationAvailabilityError::Control(
                oasis7_world_state::control_page_cbor::ControlPageError::Invalid(
                    "world rule commit",
                ),
            ),
        );
    };
    if order_command(command)
        || matches!(
            command,
            WorldRuleCommandV1::OrdinaryStarter { .. }
                | WorldRuleCommandV1::RecipeSubstitution { .. }
                | WorldRuleCommandV1::IndustrialWork { .. }
                | WorldRuleCommandV1::EmergencySupply { .. }
                | WorldRuleCommandV1::MinimumService { .. }
                | WorldRuleCommandV1::SettleSupply { .. }
                | WorldRuleCommandV1::CloseSupply { .. }
        )
    {
        ctx.prepare_supply_recovery(read, supply, event, now, maximum)
            .map(|v| v.map(Update::Recovery))
    } else if matches!(
        command,
        WorldRuleCommandV1::OrganizationContinuity {
            command: Command::Enable { .. } | Command::RegisterActivityContract { .. }
        }
    ) {
        ctx.prepare_organization_registration(read, event, now, maximum)
            .map(|v| v.map(Update::Registration))
    } else if super::super::organization_deposit_action::availability(command) {
        ctx.prepare_organization_availability(read, event, now, maximum)
            .map(|v| v.map(Update::Availability))
    } else if matches!(command, WorldRuleCommandV1::OrganizationContinuity { .. }) {
        ctx.prepare_organization_case(read, event, now, maximum)
            .map(|v| v.map(Update::Case))
    } else {
        ctx.prepare_organization_deposit(read, event, now, maximum)
            .map(|v| v.map(Update::Deposit))
    }
}
pub(in super::super) fn order_command(c: &WorldRuleCommandV1) -> bool {
    use WorldRuleCommandV1 as R;
    matches!(
        c,
        R::ConfirmAgentOrder { .. }
            | R::AdvanceAgentOrder { .. }
            | R::CancelAgentOrder { .. }
            | R::DisposeAgentOrder { .. }
            | R::DeliverAgentOrder { .. }
    )
}
struct DepositState<'a> {
    payment: Option<super::super::starter_claims::PreparedTokens>,
    delivery: Option<super::super::claims::PreparedAcquiredClaim>,
    terminal: Option<super::super::recipe_rows::TerminalWrites>,
    recipe: Option<super::super::recipe_rows::PreparedRecipeRows>,
    starter: Option<super::super::agents::PreparedActivityBatch>,
    absorbed_power: bool,
    debits_power: bool,
    organization: SharedMaterialEntry<'a>,
    material: Option<PreparedBuildMaterials>,
    actor: Option<PreparedBuildActor>,
}

impl<'a> OrganizationRows<'a> {
    pub(in super::super) fn starter_location(
        &self,
        actor: &str,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<Option<&oasis7_world_state::state::AgentLocationAuthorityV1>> {
        for entry in self.entries.iter().rev() {
            ctx.charge_work(1, actor.len() as u64)?;
            if let Entry::Effect(effect, _) = entry
                && let OrganizationEffect::Recovery(row) = &effect.delta
            {
                if let Some(d) = row.order.as_ref().and_then(|o| o.delivery.as_ref())
                    && d.claim.target_agent_id == actor
                {
                    return Ok(Some(&d.location));
                }
                if let Some(g) = &row.starter
                    && g.location.0 == actor
                {
                    return Ok(Some(&g.location.1));
                }
            }
        }
        Ok(None)
    }
    pub(in super::super) fn order(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<Option<&oasis7_world_state::world_rules::AgentIndustrialOrderV1>> {
        self.qualify(ctx)?;
        for entry in self.entries.iter().rev() {
            ctx.charge_work(1, key.len() as u64)?;
            if let Entry::Effect(effect, _) = entry
                && let OrganizationEffect::Recovery(row) = &effect.delta
                && let Some(o) = &row.order
                && o.key == key
            {
                return Ok(Some(&o.row));
            }
        }
        let Some(rules) = &self.base.state.world_rules else {
            return Ok(None);
        };
        pay_lookup(rules.agent_orders.len(), key, ctx)?;
        Ok(rules.agent_orders.get(key))
    }
    fn operation_factory(
        &self,
        op: &oasis7_agent_api::world_action::RecipeSubstitutionCommandV1,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<Option<&str>> {
        use oasis7_agent_api::world_action::RecipeSubstitutionCommandV1 as Op;
        self.qualify(ctx)?;
        let base = self.base.state.world_rules.as_ref();
        let id = match op {
            Op::PublishAuthority { .. } => return Ok(None),
            Op::Confirm { confirmation } => &confirmation.preview.request.root_ref.id,
            Op::Convert { decision_ref }
            | Op::ApplyBinding { decision_ref }
            | Op::Cutover { decision_ref, .. } => {
                for entry in self.entries.iter().rev() {
                    ctx.charge_work(1, 0)?;
                    if let Entry::Effect(effect, _) = entry
                        && let OrganizationEffect::Recovery(row) = &effect.delta
                        && let Some(sub) = row.execution.as_deref()
                    {
                        pay_lookup(sub.decisions.len(), &decision_ref.id, ctx)?;
                        if let Some(d) = sub.decisions.get(&decision_ref.id) {
                            return self.root_factory(&d.intent.preview.request.root_ref.id, ctx);
                        }
                    }
                }
                let Some(sub) = base.map(|r| &r.substitution) else {
                    return Ok(None);
                };
                pay_lookup(sub.decisions.len(), &decision_ref.id, ctx)?;
                let Some(d) = sub.decisions.get(&decision_ref.id) else {
                    return Ok(None);
                };
                &d.intent.preview.request.root_ref.id
            }
        };
        self.root_factory(id, ctx)
    }
    fn root_factory(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<Option<&str>> {
        for entry in self.entries.iter().rev() {
            ctx.charge_work(1, 0)?;
            if let Entry::Effect(effect, _) = entry
                && let OrganizationEffect::Recovery(row) = &effect.delta
                && let Some(work) = row.work.as_deref()
            {
                pay_lookup(work.roots.len(), id, ctx)?;
                if let Some(root) = work.roots.get(id) {
                    return Ok(Some(&root.factory_id));
                }
            }
        }
        let Some(rules) = &self.base.state.world_rules else {
            return Ok(None);
        };
        pay_lookup(rules.industrial_work.roots.len(), id, ctx)?;
        Ok(rules
            .industrial_work
            .roots
            .get(id)
            .map(|r| r.factory_id.as_str()))
    }
    fn lot_factory(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<Option<&str>> {
        self.qualify(ctx)?;
        let mut work = self
            .base
            .state
            .world_rules
            .as_ref()
            .map(|r| &r.industrial_work);
        for entry in self.entries.iter().rev() {
            ctx.charge_work(1, 0)?;
            if let Entry::Effect(effect, _) = entry
                && let OrganizationEffect::Recovery(row) = &effect.delta
                && let Some(w) = row.work.as_deref()
            {
                pay_lookup(w.lots.len(), id, ctx)?;
                if w.lots.contains_key(id) {
                    work = Some(w);
                    break;
                }
            }
        }
        let Some(w) = work else { return Ok(None) };
        pay_lookup(w.lots.len(), id, ctx)?;
        Ok(w.lots.get(id).and_then(|lot| match &lot.source_ledger {
            crate::MaterialLedgerId::Factory(f) => Some(f.as_str()),
            _ => None,
        }))
    }
    fn prepare_deposit_entry(
        &self,
        owned: OwnedOrganizationDepositDelta,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<SharedMaterialEntry<'a>> {
        self.qualify(ctx)?;
        let mut fee = reserve(0, maximum, ctx)?;
        // The WorldState owner has already paid for the separately boxed
        // delta and all of its retained children.
        let delta = OrganizationEffect::Deposit(Box::new(owned.transfer_into(&mut fee)?));
        self.prepare_shared_material_entry(delta, fee, false, maximum, ctx)
    }

    pub(super) fn prepare_shared_material_entry(
        &self,
        delta: OrganizationEffect,
        mut fee: MemoryReservation,
        shared_custody: bool,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<SharedMaterialEntry<'a>> {
        self.qualify(ctx)?;
        let mut structural = delta.install_backing(
            &self.base.state,
            &self.entries,
            shared_custody,
            maximum,
            ctx,
        )?;
        let mut strings = delta.install_strings(maximum, ctx)?;
        let storage = reserve(size_of::<InstallEffect>(), maximum, ctx)?;
        let growth = self.prepare_next(maximum, ctx)?;
        fee.merge(&mut structural)
            .expect("same-pool organization backing");
        fee.merge(&mut strings._fee)
            .expect("same-pool organization keys");
        let effect = InstallEffect {
            delta,
            strings,
            // This writer uses the shared ActorRows mailbox in action order.
            mailbox: Publication::empty(maximum, ctx)?,
            shared_custody,
            fee,
        };
        Ok(SharedMaterialEntry {
            entry: Entry::Effect(Box::new(effect), storage),
            growth,
        })
    }
}

impl<'frame, R, W, C> TickFrame<'frame, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    fn prepare_rule_update(
        &self,
        update: Update,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<DepositState<'frame>> {
        let (absorbed_power, electricity) = match &update {
            Update::Recovery(row) => (row.change().emergency.is_some(), row.change().electricity),
            _ => (false, None),
        };
        let activity = match &update {
            Update::Recovery(row) => &row.change().activity,
            Update::Registration(row) => &row.change().activity,
            Update::Case(row) => &row.change().activity,
            Update::Availability(row) => &row.change().activity,
            Update::Deposit(row) => &row.change().activity,
        };
        let grant = match &update {
            Update::Recovery(row) => row.change().starter.as_deref(),
            _ => None,
        };
        let starter = grant
            .map(|g| self.agents.starter_power(g, maximum, ctx))
            .transpose()?;
        let actor = activity
            .as_ref()
            .filter(|_| starter.is_none())
            .map(|(actor, at)| {
                self.agents
                    .prepare_build_actor(actor, electricity, *at, ctx)
            })
            .transpose()?;
        let actor = match (&update, actor, electricity) {
            (Update::Recovery(row), None, Some(amount)) if activity.is_none() => {
                Some(self.agents.prepare_actor_stock(
                    &row.change().receipt.1.actor_id,
                    Some((
                        oasis7_agent_api::world_action::ResourceKind::Electricity,
                        amount,
                    )),
                    None,
                    ctx,
                )?)
            }
            (_, actor, _) => actor,
        };
        let balance = match &update {
            Update::Recovery(row) => row
                .change()
                .credit
                .as_ref()
                .map(|(ledger, kind, value)| (ledger, kind, *value)),
            Update::Case(row) => match &row.change().change {
                oasis7_world_state::world_rules::OrganizationCaseChange::Custody(change) => {
                    let credit = &change.credit;
                    Some((&credit.ledger, &credit.material, credit.balance))
                }
                _ => None,
            },
            Update::Deposit(row) => {
                let debit = &row.change().debit;
                Some((&debit.ledger, &debit.material, debit.balance))
            }
            Update::Registration(_) | Update::Availability(_) => None,
        };
        let conversion = match &update {
            Update::Recovery(r) => r.change().conversion.as_ref(),
            _ => None,
        };
        let order = match &update {
            Update::Recovery(row) => row.change().order.as_deref(),
            _ => None,
        };
        let delivered = order.and_then(|o| o.delivery.as_deref());
        let payment = if let Some(o) = order
            && let Some(a) = &o.payment
        {
            let supply = match delivered {
                Some(d) => d.supply.clone(),
                None => self.starter_claims.supply(ctx)?.clone(),
            };
            Some(self.starter_claims.prepare_token_write(
                super::super::starter_claims::ClaimTokenWrite {
                    key: &o.row.owner_id,
                    account_id: &a.account_id,
                    liquid: a.liquid_balance,
                    vested: a.vested_balance,
                    restricted: a.restricted_starter_claim_balance,
                    supply,
                    ecosystem: delivered.map(|d| d.ecosystem),
                    // Manufacturing reserves liquid only. Preserve an absent LiveOps bucket.
                    liveops: None,
                },
                maximum,
                ctx,
            )?)
        } else {
            None
        };
        let delivery = if let Some(d) = delivered {
            let fee = reserve(d.claim_bytes, maximum, ctx)?;
            Some(self.claims.prepare_acquired(
                &d.claim.target_agent_id,
                d.claim.clone(),
                fee,
                d.sequence,
                None,
                ctx,
            )?)
        } else {
            None
        };
        let terminal = match &update {
            Update::Recovery(r) => r
                .change()
                .stop
                .as_deref()
                .map(|stop| {
                    self.factories.service.get(&stop.failure.factory_id, ctx)?;
                    self.factories.recipes.terminate(stop, maximum, ctx)
                })
                .transpose()?,
            _ => None,
        };
        let start = match &update {
            Update::Recovery(r) => r.change().start.as_deref(),
            _ => None,
        };
        let recipe = start
            .map(|s| self.factories.recipes.industrial_start(s, maximum, ctx))
            .transpose()?;
        let material = if let Some(start) = start {
            Some(self.materials.prepare_ledger_writes(
                &start.job.consume_ledger,
                || start.consumed.iter().map(|(k, v)| (k.as_str(), *v)),
                false,
                maximum,
                ctx,
            )?)
        } else if delivered.is_some() {
            Some(self.materials.prepare_ledger_writes(
                &crate::MaterialLedgerId::World,
                std::iter::empty,
                false,
                maximum,
                ctx,
            )?)
        } else if let Some((ledger, values)) = conversion {
            Some(
                self.materials
                    .prepare_conversion(ledger, values, maximum, ctx)?,
            )
        } else if let Some(g) = grant {
            Some(self.materials.prepare_starter_materials(g, maximum, ctx)?)
        } else {
            balance
                .map(|(ledger, kind, value)| {
                    self.materials
                        .prepare_raw_rule_material_write(ledger, kind, value, maximum, ctx)
                })
                .transpose()?
        };
        let mut fee = reserve(0, maximum, ctx)?;
        let organization = match update {
            Update::Recovery(row) => self.organization.prepare_shared_material_entry(
                OrganizationEffect::Recovery(Box::new(row.transfer_into(&mut fee)?)),
                fee,
                true,
                maximum,
                ctx,
            )?,
            Update::Deposit(row) => self.organization.prepare_deposit_entry(row, maximum, ctx)?,
            Update::Case(row) => self.organization.prepare_shared_material_entry(
                OrganizationEffect::Case(row.transfer_into(&mut fee)?),
                fee,
                true,
                maximum,
                ctx,
            )?,
            Update::Registration(row) => self.organization.prepare_shared_material_entry(
                OrganizationEffect::Registration(row.transfer_into(&mut fee)?),
                fee,
                true,
                maximum,
                ctx,
            )?,
            Update::Availability(row) => self.organization.prepare_shared_material_entry(
                OrganizationEffect::Availability(row.transfer_into(&mut fee)?),
                fee,
                true,
                maximum,
                ctx,
            )?,
        };
        Ok(DepositState {
            payment,
            delivery,
            terminal,
            recipe,
            starter,
            absorbed_power,
            debits_power: electricity.is_some(),
            organization,
            material,
            actor,
        })
    }

    fn starter_denial(
        &self,
        claim: &oasis7_agent_api::world_action::OrdinaryStarterClaimV1,
        maximum: usize,
    ) -> Result<Option<&'static str>> {
        let actor = &claim.agent_id;
        let member = self.contribute(|ctx| {
            for receipt in self
                .base
                .capability_revocation_state()
                .participants
                .bindings
                .values()
            {
                ctx.charge_work(1, actor.len() as u64)?;
                if receipt.agent_id == *actor {
                    return Ok(true);
                }
            }
            Ok(false)
        })?;
        if !member {
            return Ok(Some("ordinary_starter_participant_required"));
        }
        let Some(owner) = self.safe_retained_owner(actor, maximum)? else {
            return Ok(Some("ordinary_starter_current_owner_unavailable"));
        };
        self.contribute(|ctx| {
            ctx.charge_work(3, (actor.len() + claim.owner_binding.len()) as u64)?;
            Ok((owner.primary_agent_id != *actor
                || owner.player_id != claim.owner_binding
                || owner.generation != claim.owner_generation)
                .then_some("ordinary_starter_current_owner_mismatch"))
        })
    }
    fn current_supply_power(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<i64>> {
        if let Some(stage) = self.commands.stage.as_ref()
            && let Some(value) = stage.supply_power(id, ctx)?
        {
            return Ok(Some(value));
        }
        self.agents.latest_actor_stock(
            id,
            oasis7_agent_api::world_action::ResourceKind::Electricity,
            ctx,
        )
    }

    fn install_supply_power(&mut self, state: &DepositState<'_>, maximum: usize) -> Result<()> {
        use crate::world::capability_authorization_command_stage::module_charge::NativeActorStock;
        use oasis7_agent_api::world_action::ResourceKind;
        let Some(stage) = self.commands.stage.as_mut() else {
            return Ok(());
        };
        let debit = state
            .actor
            .as_ref()
            .filter(|_| state.debits_power)
            .and_then(PreparedBuildActor::supply_debit);
        let grants = state.starter.iter().flat_map(|batch| batch.supply_edits());
        let agents = &self.agents;
        for (id, amount) in debit.into_iter().chain(grants) {
            self.control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    ctx.contribute(|ctx| {
                        let stock = agents.resources(id, ctx)?.ok_or_else(invalid)?;
                        let data = agents.actor_stock_override(id, ResourceKind::Data, ctx)?;
                        let last_active = agents.read(id, ctx)?.ok_or_else(invalid)?.last_active();
                        stage.apply_supply_power(
                            NativeActorStock {
                                id,
                                stock,
                                kind: ResourceKind::Electricity,
                                amount,
                                other_edit: data.map(|v| (ResourceKind::Data, v)),
                                last_active,
                            },
                            maximum,
                            ctx,
                        )
                    })
                })
            })?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn plan_current_rule(
        &self,
        envelope: &crate::ActionEnvelope,
        loans: &[OrganizationInputLoan<'_>],
        maximum: usize,
        state_digest: Option<&str>,
        request_digest: &std::cell::Cell<bool>,
        delivery_probe: Option<&std::cell::Cell<bool>>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<DepositActionPlan<Update>>> {
        let now = self.clock.time();
        use oasis7_agent_api::world_action::IndustrialWorkCommandV1 as Industrial;
        let Action::WorldRule {
            command, actor_id, ..
        } = &envelope.action
        else {
            return Ok(None);
        };
        use WorldRuleCommandV1 as R;
        let order = match command {
            R::AdvanceAgentOrder { order_id }
            | R::CancelAgentOrder { order_id }
            | R::DisposeAgentOrder { order_id }
            | R::DeliverAgentOrder { order_id } => self.organization.order(order_id, ctx)?,
            _ => None,
        };
        let root_factory = match &envelope.action {
            Action::WorldRule {
                command: R::ConfirmAgentOrder { factory_id, .. },
                ..
            } => Some(factory_id.as_str()),
            Action::WorldRule {
                command: WorldRuleCommandV1::RecipeSubstitution { command },
                ..
            } => self.organization.operation_factory(command, ctx)?,
            Action::WorldRule {
                command: WorldRuleCommandV1::IndustrialWork { command },
                ..
            } => match command.as_ref() {
                Industrial::ImportQualifiedLot { facts, .. } => match &facts.source_ledger {
                    crate::MaterialLedgerId::Factory(id) => Some(id.as_str()),
                    _ => None,
                },
                Industrial::ReleaseLot { lot_ref } => {
                    self.organization.lot_factory(&lot_ref.id, ctx)?
                }
                Industrial::StartRoot { root_ref, .. } | Industrial::TerminateRoot { root_ref } => {
                    self.organization.root_factory(&root_ref.id, ctx)?
                }
                Industrial::AcceptRoot { factory_id, .. } => Some(factory_id.as_str()),
            },
            _ => order.map(|o| o.factory_id.as_str()),
        };
        if !super::super::organization_deposit_action::supported(command) {
            return Ok(None);
        }
        let supplier = if let WorldRuleCommandV1::OrdinaryStarter { command } = command
            && let oasis7_agent_api::world_action::OrdinaryStarterCommandV1::Claim {
                offer_id, ..
            } = command.as_ref()
            && let Some(rules) = &self.organization.base.state.world_rules
        {
            let offers = &rules.ordinary_starter.offers;
            pay_lookup(offers.len(), offer_id, ctx)?;
            if let Some(offer) = offers.get(offer_id) {
                self.current_supply_power(&offer.supplier_agent_id, ctx)?
            } else {
                None
            }
        } else {
            None
        };
        let electricity = if order_command(command)
            || matches!(
                command,
                WorldRuleCommandV1::OrdinaryStarter { .. }
                    | WorldRuleCommandV1::RecipeSubstitution { .. }
                    | WorldRuleCommandV1::IndustrialWork { .. }
                    | WorldRuleCommandV1::EmergencySupply {
                        command:
                            oasis7_agent_api::world_action::EmergencySupplyCommandV1::Authorize { .. }
                                | oasis7_agent_api::world_action::EmergencySupplyCommandV1::Close { .. }
                    }
            ) {
            self.current_supply_power(actor_id, ctx)?
        } else {
            None
        };
        let factory = if let Some(id) = root_factory {
            self.factories.industrial_factory(id, ctx)?
        } else {
            None
        };

        let edits = self.materials.organization_material_edits(ctx)?;
        let base = &self.organization.base.state;
        let alliances = self.alliances.settlement_rows(base, maximum, ctx)?;
        let remaining = maximum
            .checked_sub(alliances.as_ref().map_or(0, |rows| rows.bytes()))
            .ok_or_else(invalid)?;
        let contract = if let WorldRuleCommandV1::OrganizationContinuity {
            command: Command::RegisterActivityContract { contract_id, .. },
        } = command
        {
            self.contracts.registration_stage(contract_id, ctx)?
        } else {
            None
        };
        let num = self.claims.claim_stage_count();
        let cost = bytes::<(
            &str,
            Option<&oasis7_world_state::gameplay_state::AgentClaimState>,
        )>(num)?;
        let _fee = reserve(cost, remaining, ctx)?;
        let mut claims = Vec::with_capacity(num);
        self.claims.append_claim_stages(&mut claims, ctx)?;
        let prior = self.contracts.prior_observations(remaining - cost, ctx)?;
        let mut views = self.organization.views_with_tail(
            Some(&self.agents),
            loans,
            Some(&prior),
            num.checked_mul(2)
                .and_then(|n| n.checked_add(usize::from(contract.is_some())))
                .ok_or_else(invalid)?,
            remaining
                .checked_sub(cost)
                .and_then(|n| n.checked_sub(prior.fee.bytes()))
                .ok_or_else(invalid)?,
            ctx,
        )?;
        views.append_contract_observations(contract.into_iter(), ctx)?;
        for (key, row) in claims {
            ctx.charge_work(2, 0)?;
            views
                .activity
                .push(OrganizationActivityStage::AgentClaim { key, row });
            if let Some(value) = self.claims.accepted_sequence(key, ctx)? {
                views
                    .activity
                    .push(OrganizationActivityStage::ClaimSequence {
                        key,
                        value: Some(value),
                    });
            }
        }
        let read = OrganizationAvailabilityRead::from_world(base)
            .with_blocked_agents(&self.latest_gameplay_policy(ctx)?.blocked_agents)
            .with_settlement_alliances(alliances.as_ref().map_or(&[], |r| r.settlement_edits()))
            .with_staged(&views.availability)
            .with_staged_activity(&views.activity)
            .with_staged_governance(&views.governance)
            .with_latest_material_edits(edits);
        let jobs = &self.factories.recipes;
        let coupled = order_command(command)
            || matches!(command,WorldRuleCommandV1::RecipeSubstitution{command} if !matches!(command.as_ref(),oasis7_agent_api::world_action::RecipeSubstitutionCommandV1::PublishAuthority{..}))
            || matches!(command,WorldRuleCommandV1::IndustrialWork{command} if !oasis7_world_state::world_rules::escrow_command(command));
        let mut other_factories = Vec::new();
        let _factory_fee = if coupled && let Some(f) = &factory {
            let payment = reserve(
                2 * std::mem::size_of::<oasis7_world_state::state::TickFactoryFields<'_>>(),
                maximum,
                ctx,
            )?;
            other_factories.reserve_exact(2);
            for ledger in [&f.factory.input_ledger, &f.factory.output_ledger] {
                if let crate::MaterialLedgerId::Factory(id) = ledger
                    && id != f.id
                    && let Some(row) = self.factories.industrial_factory(id, ctx)?
                {
                    other_factories.push(row);
                }
            }
            Some(payment)
        } else {
            None
        };
        let ids = match command {
            WorldRuleCommandV1::IndustrialWork { command } => match command.as_ref() {
                Industrial::StartRoot {
                    logistics_path_ids, ..
                } => logistics_path_ids.as_slice(),
                _ => &[],
            },
            _ => &[],
        };
        let _path_fee = reserve(
            ids.len()
                .checked_mul(std::mem::size_of::<(&str, i64)>())
                .ok_or_else(invalid)?,
            maximum,
            ctx,
        )?;
        let mut paths = Vec::with_capacity(ids.len());
        for id in ids {
            pay_lookup(base.completed_logistics_paths.len(), id, ctx)?;
            if let Some(path) = base.completed_logistics_paths.get(id) {
                paths.push((
                    id.as_str(),
                    jobs.remaining(id, path.remaining_recipe_amount, ctx)?,
                ));
            }
        }
        let count = if coupled { jobs.pending_len() } else { 0 };
        let _pending = reserve(
            count
                .checked_mul(std::mem::size_of::<usize>())
                .ok_or_else(invalid)?,
            maximum,
            ctx,
        )?;
        ctx.charge_work(count as u64, 0)?;
        let pending: Vec<_> = jobs.pending_jobs().take(count).collect();
        let files = if order_command(command) {
            let principal = if let Some(o) = order {
                Some((o.owner_id.as_str(), o.quote.owner_player_id.as_str()))
            } else if matches!(command, R::ConfirmAgentOrder { .. }) {
                ctx.read_organization_actor_files(read, actor_id)?
                    .owner
                    .map(|o| (actor_id.as_str(), o.player_id))
            } else {
                None
            };
            let conflict = if let Some((owner, player)) = principal {
                super::super::factory_depreciation::order_identity_conflict(
                    &self.factories,
                    owner,
                    player,
                    ctx,
                )?
            } else {
                false
            };
            let token = &self.starter_claims;
            pay_lookup(base.restricted_starter_claim_grants.len(), actor_id, ctx)?;
            Some(oasis7_world_state::world_rules::OrderFiles {
                reputation: self.contracts.reputation_entry(actor_id, ctx)?,
                account: token.account(actor_id, ctx)?,
                supply: token.supply(ctx)?,
                ecosystem: token.treasury(crate::MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL, ctx)?,
                grant: token
                    .accepted_grant(actor_id, ctx)?
                    .or_else(|| base.restricted_starter_claim_grants.get(actor_id)),
                position: self
                    .agents
                    .read(actor_id, ctx)?
                    .map_or(oasis7_agent_api::world_action::GeoPos::new(0, 0, 0), |r| {
                        r.position()
                    }),
                conflict,
            })
        } else {
            None
        };
        let observation = if matches!(
            command,
            R::EmergencySupply {
                command: oasis7_agent_api::world_action::EmergencySupplyCommandV1::Observe { .. }
            }
        ) {
            Some(self.observation_power(&views.recovery, maximum, ctx)?)
        } else {
            None
        };
        let plan = DepositActionRead {
            world: self.organization.base,
            organization: read,
        }
        .prepare_with(
            envelope,
            now,
            DepositActionLimits {
                event_bytes: maximum,
                delta_bytes: maximum,
            },
            ctx,
            |event, maximum, ctx| {
                prepare_delta(
                    read,
                    oasis7_world_state::world_rules::SupplyInputs {
                        order: files,
                        delivery_probe,
                        observation: observation.as_deref(),
                        stage: self.factories.industry_stage(),
                        industry: &self.transit.industry,
                        paths: &paths,
                        other_factories: &other_factories,
                        pending: &pending,
                        supplier,
                        request_digest,
                        state_digest,
                        factory,
                        prior: &views.recovery,
                        electricity,
                        restricted: &self.factories.recipes.power.values,
                    },
                    event,
                    now,
                    maximum,
                    ctx,
                )
            },
        )?;
        Ok(Some(plan))
    }
    /// Prepare the typed domain event and all of its fields before the
    /// caller's normal event/audit admission. The final cancellation check
    /// happens before any source can observe an accepted effect.
    // dark: #8600
    pub(in super::super) fn contribute_direct_estate_deposit(
        &mut self,
        front: &FrontData,
        rewritten: Option<&OwnedTickEnvelope>,
        loans: &[OrganizationInputLoan<'_>],
        maximum: usize,
        admit: impl FnOnce(&OwnedTickDomainEvent, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        // A retry or an earlier business guard must never walk the whole world.
        // The pure first pass can request a digest before admitting any body.
        let mut state_digest: Option<oasis7_proto::memory_budget::ReservedValue<String>> = None;

        let planned = loop {
            let request_digest = std::cell::Cell::new(false);
            let planned = self.contribute(|ctx| {
                ctx.qualify_owned_control_allocations()?;
                ctx.charge_work(1, 0)?;
                if !front.original.uses_budget(ctx.memory_budget())
                    || rewritten.is_some_and(|envelope| {
                        !envelope.uses_budget(ctx.memory_budget())
                            || envelope.envelope().id != front.original.id
                    })
                {
                    return Err(invalid());
                }
                let envelope = rewritten.map_or(&*front.original, OwnedTickEnvelope::envelope);
                self.plan_current_rule(
                    envelope,
                    loans,
                    maximum,
                    state_digest.as_deref().map(String::as_str),
                    &request_digest,
                    None,
                    ctx,
                )
            })?;
            if !request_digest.get() {
                break planned;
            }
            if state_digest.is_some() {
                return Err(invalid());
            }
            state_digest = Some(self.prefix_state_digest(maximum)?);
        };
        let Some(mut plan) = planned else {
            return Ok(None);
        };
        if let Some(Update::Recovery(row)) = &plan.delta
            && let Some(grant) = &row.change().starter
            && let Some(reason) = self.starter_denial(&grant.claim, maximum)?
        {
            drop(plan);
            plan = self.contribute(|ctx| {
                use super::super::organization_deposit_action::{paid_rule_error, reject_action};
                let error = paid_rule_error(reason, ctx)?;
                reject_action(front.original.id, &error, maximum, ctx)
            })?;
        }
        let DepositActionPlan { body, delta } = plan;
        if front.original.id == 0
            && !matches!(body.value(), crate::DomainEvent::WorldRuleCommitted { .. })
        {
            return Ok(None);
        }
        let manufactured = match &delta {
            Some(Update::Recovery(r)) => r
                .change()
                .order
                .as_ref()
                .and_then(|o| o.delivery.as_deref()),
            _ => None,
        };
        let target = if let Some(d) = manufactured {
            Some(self.contribute(|ctx| {
                let id = &d.claim.target_agent_id;
                let fee = reserve(id.len(), maximum, ctx)?;
                Ok((fee.retain(id.clone()), d.position))
            })?)
        } else {
            None
        };
        let planned = self.contribute(|ctx| {
            let mailbox: Option<PreparedAgentMailbox> = if let Some(actor) = body.value().agent_id()
            {
                Some(
                    self.agents
                        .prepare_mailbox_data(actor, body.value(), maximum, ctx)?
                        .ok_or_else(invalid)?,
                )
            } else {
                None
            };
            let state = delta
                .map(|update| self.prepare_rule_update(update, maximum, ctx))
                .transpose()?;
            Ok(admit(&body, ctx)?.then_some((body, mailbox, state)))
        })?;
        let Some((body, mailbox, state)) = planned else {
            return Ok(None);
        };
        if let Some(change) = state.as_ref() {
            self.install_supply_power(change, maximum)?;
        }
        if let Some((id, pos)) = target {
            let now = self.clock.time();
            self.control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| self.agents.manufactured(&id, pos, now, maximum, ctx))
            })?;
        }
        if let Some(mailbox) = mailbox {
            mailbox.apply(&mut self.agents);
        }
        if let Some(state) = state {
            if let Some(payment) = state.payment {
                payment.apply(&mut self.starter_claims);
            }
            if let Some(claim) = state.delivery {
                claim.apply(&mut self.claims);
            }
            if let Some(terminal) = state.terminal {
                terminal.apply(&mut self.factories);
            }
            if let Some(recipe) = state.recipe {
                recipe.apply(&mut self.factories.recipes);
            }
            if let Some(starter) = state.starter {
                starter.apply(&mut self.agents);
            }
            if let Some(actor) = state.actor {
                actor.apply(&mut self.agents);
            }
            if let Some(material) = state.material {
                material.apply(&mut self.materials);
            }
            if state.absorbed_power {
                self.factories.recipes.power = Default::default();
            }
            state.organization.apply(&mut self.organization);
        }
        Ok(Some(body))
    }
}

#[cfg(test)]
#[path = "paged_tick_direct_estate_deposit_tests.rs"]
mod tests;

pub(super) fn count_evidence(
    evidence: &OrganizationEvidence<'_>,
    counts: &mut [usize; 4],
) -> Result<()> {
    let slot = if matches!(evidence, OrganizationEvidence::Proposal { .. }) {
        2
    } else {
        1
    };
    counts[slot] = counts[slot].checked_add(1).ok_or_else(invalid)?;
    if matches!(
        evidence,
        OrganizationEvidence::Activity(OrganizationActivityStage::RuleReceipt { .. })
    ) {
        counts[3] = counts[3].checked_add(1).ok_or_else(invalid)?;
    }
    Ok(())
}

impl OrganizationRows<'_> {
    pub(in super::super) fn append_orders<'a>(
        &'a self,
        rows: &mut Vec<(
            &'a str,
            Option<&'a oasis7_world_state::world_rules::AgentIndustrialOrderV1>,
        )>,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<()> {
        self.qualify(ctx)?;
        if rows.capacity() - rows.len() < self.entries.len() {
            return Err(invalid());
        }
        for entry in &self.entries {
            ctx.charge_work(1, 0)?;
            if let Entry::Effect(effect, _) = entry
                && let OrganizationEffect::Recovery(row) = &effect.delta
                && let Some(o) = &row.order
            {
                rows.push((&o.key, Some(&o.row)));
            }
        }
        Ok(())
    }
    pub(in super::super) fn reserved_slots(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<usize> {
        use oasis7_world_state::world_rules::AgentIndustrialPhaseV1::{
            Producing, ProductionBlocked, Reserved,
        };
        self.qualify(ctx)?;
        let mut count = 0;
        let retained = self
            .base
            .state
            .world_rules
            .iter()
            .flat_map(|rules| rules.agent_orders.iter());
        ctx.charge_work(self.entries.len() as u64, 0)?;
        let staged = self.entries.iter().filter_map(|entry| {
            if let Entry::Effect(effect, _) = entry
                && let OrganizationEffect::Recovery(row) = &effect.delta
                && let Some(o) = &row.order
            {
                Some((&o.key, &o.row))
            } else {
                None
            }
        });
        for (key, row) in retained.chain(staged) {
            ctx.charge_work(1, id.len().saturating_add(row.factory_id.len()) as u64)?;
            if row.factory_id == id
                && matches!(row.phase, Reserved | Producing | ProductionBlocked)
                && self
                    .order(key, ctx)?
                    .is_some_and(|latest| std::ptr::eq(latest, row))
            {
                count += 1;
            }
        }
        Ok(count)
    }
}

impl OrganizationRows<'_> {
    pub(in super::super) fn contract_views<'r>(
        &'r self,
        base: &WorldState,
        actors: &'r AgentRows<'_>,
        prior: &PriorObservations<'r>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<OrganizationViews<'r>> {
        ctx.charge_work(2, 0)?;
        if !std::ptr::eq(&self.base.state, base) {
            return Err(invalid());
        }
        self.views_with_tail(Some(actors), &[], Some(prior), 0, maximum, ctx)
    }
}

#[cfg(test)]
impl OrganizationViews<'_> {
    pub(in super::super) fn settlement_order_for_test(&self) -> Vec<&'static str> {
        self.activity
            .iter()
            .filter_map(|row| match row {
                OrganizationActivityStage::Settlement { .. } => Some("settlement"),
                OrganizationActivityStage::Registration(_) => Some("registration"),
                _ => None,
            })
            .collect()
    }
}
