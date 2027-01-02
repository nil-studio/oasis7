//! Atomically admit the original user estate-deposit result into Tick.
use super::super::{
    FrontData, OwnedTickEnvelope, TickFrame,
    agents::{PreparedAgentMailbox, PreparedBuildActor},
    materials::PreparedBuildMaterials,
    organization_deposit_action::{DepositActionLimits, DepositActionPlan, DepositActionRead},
};
use super::*;
#[path = "paged_tick_direct_estate_deposit_plan.rs"]
mod plan;
#[path = "paged_tick_direct_estate_deposit_rows.rs"]
mod rows;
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
pub(super) enum Update {
    Recovery(oasis7_world_state::world_rules::OwnedSupplyRecovery),
    Registration(oasis7_world_state::world_rules::OwnedOrganizationRegistrationDelta),
    Case(oasis7_world_state::world_rules::OwnedOrganizationCaseDelta),
    Deposit(OwnedOrganizationDepositDelta),
    Availability(oasis7_world_state::world_rules::OwnedOrganizationAvailabilityDelta),
}
pub(super) fn prepare_delta(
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
                    key: &a.account_id,
                    account_id: &a.account_id,
                    liquid: a.liquid_balance,
                    vested: a.vested_balance,
                    restricted: a.restricted_starter_claim_balance,
                    fee_grant: a.restricted_fee_grant_balance,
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
    pub(super) fn current_supply_power(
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
        if front.original.id != 0
            && let Some(Update::Recovery(row)) = &plan.delta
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

#[cfg(all(test, feature = "test_tier_full"))]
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
