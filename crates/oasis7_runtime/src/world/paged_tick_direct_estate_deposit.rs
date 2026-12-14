//! Atomically admit the original user estate-deposit result into Tick.
use super::super::{
    FrontData, OwnedTickEnvelope, TickFrame,
    agents::{PreparedAgentMailbox, PreparedBuildActor},
    materials::PreparedBuildMaterials,
    organization_deposit_action::{DepositActionLimits, DepositActionPlan, DepositActionRead},
};
use super::*;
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
    if matches!(
        command,
        WorldRuleCommandV1::OrdinaryStarter { .. }
            | WorldRuleCommandV1::RecipeSubstitution { .. }
            | WorldRuleCommandV1::IndustrialWork { .. }
            | WorldRuleCommandV1::EmergencySupply { .. }
            | WorldRuleCommandV1::MinimumService { .. }
            | WorldRuleCommandV1::SettleSupply { .. }
            | WorldRuleCommandV1::CloseSupply { .. }
    ) {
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
struct DepositState<'a> {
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
                && let Some(g) = &row.starter
                && g.location.0 == actor
            {
                return Ok(Some(&g.location.1));
            }
        }
        Ok(None)
    }
    pub(in super::super) fn latest_supply(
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
        let material = if let Some(g) = grant {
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

    fn plan_current_rule(
        &self,
        envelope: &crate::ActionEnvelope,
        loans: &[OrganizationInputLoan<'_>],
        maximum: usize,
        state_digest: Option<&str>,
        request_digest: &std::cell::Cell<bool>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<DepositActionPlan<Update>>> {
        let now = self.clock.time();
        use oasis7_agent_api::world_action::IndustrialWorkCommandV1 as Industrial;
        let root_factory = match &envelope.action {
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
                Industrial::AcceptRoot { factory_id, .. } => Some(factory_id.as_str()),
                _ => None,
            },
            _ => None,
        };
        let Action::WorldRule {
            command, actor_id, ..
        } = &envelope.action
        else {
            return Ok(None);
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
        let electricity = if matches!(
            command,
            WorldRuleCommandV1::OrdinaryStarter { .. }
                | WorldRuleCommandV1::EmergencySupply {
                    command: oasis7_agent_api::world_action::EmergencySupplyCommandV1::Authorize { .. }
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
        let mut views = self.organization.views_with_tail(
            Some(&self.agents),
            loans,
            usize::from(contract.is_some()),
            remaining,
            ctx,
        )?;
        views.append_contract_observations(contract.into_iter(), ctx)?;
        let read = OrganizationAvailabilityRead::from_world(base)
            .with_settlement_alliances(alliances.as_ref().map_or(&[], |r| r.settlement_edits()))
            .with_staged(&views.availability)
            .with_staged_activity(&views.activity)
            .with_staged_governance(&views.governance)
            .with_latest_material_edits(edits);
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
        if let Some(mailbox) = mailbox {
            mailbox.apply(&mut self.agents);
        }
        if let Some(state) = state {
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
