//! Native action selection and recorded replay preflight for direct estate deposits.
use crate::world::industrial_control::{
    IndustrialIdentityWorkMeter, manufactured_identity_from_owner,
};
use crate::world::paged_actions::PagedActionError;
use crate::world::{World, paid_diagnostic};
use crate::{Action, ActionEnvelope, DomainEvent, WorldError};
use oasis7_agent_api::world_action::WorldRuleCommandV1;
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, ReservedValue};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, DomainEventParts, OwnedTickDomainEvent, RejectReasonParts, TickTextList,
};
use oasis7_world_state::util::{
    JsonHashWorkErrorV1, hash_json_with_work_v1, measure_json_with_work_v1,
};
use oasis7_world_state::world_rules::{
    OrganizationAvailabilityError, OrganizationAvailabilityRead, OwnedOrganizationDepositDelta,
    WorldRuleReceiptV1, invalid as rule_denied, request_key,
};

type Result<T> = std::result::Result<T, PagedActionError>;

#[derive(Clone, Copy)]
pub(super) struct DepositActionLimits {
    pub(super) event_bytes: usize,
    pub(super) delta_bytes: usize,
}

pub(super) struct DepositActionPlan<T = OwnedOrganizationDepositDelta> {
    pub(super) body: OwnedTickDomainEvent,
    pub(super) delta: Option<T>,
}

pub(super) type RecordedDepositPlan =
    std::result::Result<Option<OwnedOrganizationDepositDelta>, ReservedValue<WorldError>>;

/// The writer owns both sources. `organization` is the latest paid
/// WorldState view over this same world, including accepted prior effects.
#[derive(Clone, Copy)]
pub(super) struct DepositActionRead<'a> {
    pub(super) world: &'a World,
    pub(super) organization: OrganizationAvailabilityRead<'a>,
}

const LABEL: &str = "tick organization deposit action";
const CURRENT_ACTOR_REQUIRED: &str = "manufactured_actor_current_authority_unavailable";
const BINDING_MISMATCH: &str = "world_rule_binding_mismatch";

impl DepositActionRead<'_> {
    /// Match the native Action planner: business errors become a rejected
    /// action before current-actor authority is evaluated. The Tick caller
    /// has already run common action, safe-alternative and delegation gates.
    // dark: #8600
    #[cfg(test)]
    pub(super) fn prepare_action<C: FnMut() -> bool>(
        self,
        envelope: &ActionEnvelope,
        now: u64,
        limits: DepositActionLimits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<DepositActionPlan> {
        self.prepare_with(envelope, now, limits, ctx, |event, max, ctx| {
            ctx.prepare_organization_deposit(self.organization, event, now, max)
        })
    }
    pub(super) fn prepare_with<C: FnMut() -> bool, T>(
        self,
        envelope: &ActionEnvelope,
        now: u64,
        limits: DepositActionLimits,
        ctx: &mut ControlPageContext<'_, C>,
        prepare: impl FnOnce(
            &DomainEvent,
            usize,
            &mut ControlPageContext<'_, C>,
        ) -> std::result::Result<Option<T>, OrganizationAvailabilityError>,
    ) -> Result<DepositActionPlan<T>> {
        ctx.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, 0)?;
            let Action::WorldRule {
                actor_id,
                request_id,
                command,
            } = &envelope.action
            else {
                return Err(PagedActionError::Invalid(LABEL));
            };
            let terminal = oasis7_world_state::world_rules::terminal_world_rule(command);
            if !supported(command) {
                return Err(PagedActionError::Invalid(LABEL));
            }
            let (binding, _binding_fee) = paid_binding(self.world, ctx)?;
            let body = ctx.construct_tick_domain_event_body(
                DomainEventParts::WorldRuleCommitted {
                    action_id: envelope.id,
                    actor_id,
                    request_id,
                    command,
                    governance_epoch: self.world.governance_epoch_for_time(now),
                    world_binding: binding.as_deref(),
                },
                limits.event_bytes,
            )?;
            if terminal {
                return match ctx.verify_terminal_rule_replay(self.organization, body.value()) {
                    Ok(()) => Ok(DepositActionPlan { body, delta: None }),
                    Err(OrganizationAvailabilityError::Rejected(error)) => {
                        reject_action(envelope.id, &error, limits.event_bytes, ctx)
                    }
                    Err(OrganizationAvailabilityError::Control(error)) => Err(error.into()),
                };
            }
            let delta = match prepare(body.value(), limits.delta_bytes, ctx) {
                Ok(delta) => delta,
                Err(OrganizationAvailabilityError::Rejected(error)) => {
                    drop(body);
                    return reject_action(envelope.id, &error, limits.event_bytes, ctx);
                }
                Err(OrganizationAvailabilityError::Control(error)) => return Err(error.into()),
            };
            if delta.is_some()
                && let Action::WorldRule {
                    command: WorldRuleCommandV1::OrdinaryStarter { command },
                    ..
                } = &envelope.action
                && let oasis7_agent_api::world_action::OrdinaryStarterCommandV1::Claim {
                    owner_binding,
                    owner_generation,
                    ..
                } = command.as_ref()
                && let Some(reason) = super::safe_binding::owner::starter_denial(
                    self.world,
                    actor_id,
                    owner_binding,
                    *owner_generation,
                    ctx,
                )?
            {
                drop(delta);
                drop(body);
                let error = paid_rule_error(reason, ctx)?;
                return reject_action(envelope.id, &error, limits.event_bytes, ctx);
            }
            if delta.is_some()
                && envelope.id != 0
                && !self.current_actor(actor_id, binding.as_deref(), ctx)?
            {
                drop(delta);
                drop(body);
                let error = paid_rule_error(CURRENT_ACTOR_REQUIRED, ctx)?;
                return reject_action(envelope.id, &error, limits.event_bytes, ctx);
            }
            Ok(DepositActionPlan { body, delta })
        })
    }

    /// Match recorded event publication: current actor, binding, then
    /// WorldState business replay. The writer lends any previously accepted
    /// receipt at its authoritative outer request key.
    // dark: #8600
    pub(super) fn prepare_recorded<C: FnMut() -> bool>(
        self,
        event: &DomainEvent,
        accepted_receipt: Option<(&str, &WorldRuleReceiptV1)>,
        now: u64,
        maximum_delta_bytes: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<RecordedDepositPlan> {
        ctx.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, 0)?;
            let DomainEvent::WorldRuleCommitted {
                action_id,
                actor_id,
                request_id,
                command,
                world_binding,
                ..
            } = event
            else {
                return Err(PagedActionError::Invalid(LABEL));
            };
            require_deposit(command)?;
            let (binding, _binding_fee) = paid_binding(self.world, ctx)?;
            if *action_id != 0
                && !self.exact_request(actor_id, request_id, command, accepted_receipt, ctx)?
                && !self.current_actor(actor_id, binding.as_deref(), ctx)?
            {
                return Ok(Err(paid_rule_error(CURRENT_ACTOR_REQUIRED, ctx)?));
            }
            ctx.charge_work(
                1,
                (binding
                    .as_ref()
                    .map_or(0, String::len)
                    .saturating_add(world_binding.as_ref().map_or(0, String::len)))
                    as u64,
            )?;
            if &binding != world_binding {
                return Ok(Err(paid_rule_error(BINDING_MISMATCH, ctx)?));
            }
            match ctx.prepare_organization_deposit(
                self.organization,
                event,
                now,
                maximum_delta_bytes,
            ) {
                Ok(delta) => Ok(Ok(delta)),
                Err(OrganizationAvailabilityError::Rejected(error)) => Ok(Err(error)),
                Err(OrganizationAvailabilityError::Control(error)) => Err(error.into()),
            }
        })
    }

    fn exact_request<C: FnMut() -> bool>(
        self,
        actor: &str,
        request: &str,
        command: &WorldRuleCommandV1,
        accepted: Option<(&str, &WorldRuleReceiptV1)>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool> {
        // The request key is a 5-byte prefix and 64 hexadecimal bytes.
        let _key_fee = ctx.memory_budget().reserve(128, MemoryClass::Ordinary)?;
        ctx.charge_work(
            3,
            actor.len().saturating_add(request.len()).saturating_add(69) as u64,
        )?;
        let key = request_key(actor, request);
        let existing = if let Some((candidate, receipt)) = accepted {
            ctx.charge_work(1, key.len().saturating_add(candidate.len()) as u64)?;
            if candidate != key {
                return Err(PagedActionError::Invalid(LABEL));
            }
            Some(receipt)
        } else if let Some(rules) = &self.world.state.world_rules {
            super::agents::pay_lookup(rules.requests.len(), &key, ctx)?;
            rules.requests.get(&key)
        } else {
            None
        };
        let Some(existing) = existing else {
            return Ok(false);
        };
        ctx.charge_work(
            1,
            actor.len().saturating_add(existing.actor_id.len()) as u64,
        )?;
        if actor != existing.actor_id {
            return Ok(false);
        }
        let mut work = |visits, bytes| ctx.charge_work(visits, bytes);
        measure_json_with_work_v1(command, &mut work).map_err(hash_error)?;
        measure_json_with_work_v1(&existing.command, &mut work).map_err(hash_error)?;
        Ok(&existing.command == command)
    }

    fn current_actor<C: FnMut() -> bool>(
        self,
        actor: &str,
        binding: Option<&str>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool> {
        let files = ctx.read_organization_actor_files(self.organization, actor)?;
        if files.first_order_binding.is_none() {
            return Ok(true);
        }
        let mut meter = CurrentActorWork(ctx);
        let revocation = &self.world.capability_revocation_state;
        for receipt in revocation.participants.bindings.values() {
            if meter.text_eq(&receipt.agent_id, actor)? {
                // The native owner refuses participant authority for a
                // manufactured agent even if that participant has a receipt.
                return Ok(false);
            }
        }
        let (Some(owner), Some(delivered_binding)) =
            (files.owner, files.delivered_identity_binding)
        else {
            return Ok(false);
        };
        meter.work(
            1,
            delivered_binding
                .map_or(0, str::len)
                .saturating_add(binding.map_or(0, str::len)) as u64,
        )?;
        if binding != delivered_binding {
            return Ok(false);
        }
        match manufactured_identity_from_owner(revocation, actor, owner, &mut meter)? {
            Some((root_owner, _)) => meter.text_eq(owner.player_id, root_owner),
            None => Ok(false),
        }
    }
}

pub(super) fn availability(command: &WorldRuleCommandV1) -> bool {
    matches!(command,WorldRuleCommandV1::OrganizationContinuity{command:oasis7_agent_api::world_action::OrganizationContinuityCommandV1::RecordAvailability{..}})
}
pub(super) fn supported(command: &WorldRuleCommandV1) -> bool {
    if let WorldRuleCommandV1::RecipeSubstitution { command } = command {
        return matches!(
            command.as_ref(),
            oasis7_agent_api::world_action::RecipeSubstitutionCommandV1::PublishAuthority { .. }
        );
    }
    if let WorldRuleCommandV1::IndustrialWork { command } = command {
        return oasis7_world_state::world_rules::escrow_command(command);
    }
    matches!(
        command,
        WorldRuleCommandV1::OrganizationContinuity { .. }
            | WorldRuleCommandV1::OrdinaryStarter { .. }
            | WorldRuleCommandV1::EmergencySupply { .. }
            | WorldRuleCommandV1::MinimumService { .. }
            | WorldRuleCommandV1::SettleSupply { .. }
            | WorldRuleCommandV1::CloseSupply { .. }
    ) || matches!(
        command,
        WorldRuleCommandV1::DepositOrganizationEstate { .. }
    ) || oasis7_world_state::world_rules::terminal_world_rule(command)
}
fn require_deposit(command: &WorldRuleCommandV1) -> Result<()> {
    if matches!(
        command,
        WorldRuleCommandV1::DepositOrganizationEstate { .. }
    ) {
        Ok(())
    } else {
        Err(PagedActionError::Invalid(LABEL))
    }
}

struct CurrentActorWork<'a, 'ctx, C>(&'a mut ControlPageContext<'ctx, C>);

impl<C: FnMut() -> bool> IndustrialIdentityWorkMeter for CurrentActorWork<'_, '_, C> {
    type Error = PagedActionError;

    fn work(&mut self, visits: u64, bytes: u64) -> Result<()> {
        Ok(self.0.charge_work(visits, bytes)?)
    }
}

pub(super) fn paid_binding<C: FnMut() -> bool>(
    world: &World,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(Option<String>, Option<MemoryReservation>)> {
    ctx.charge_work(1, 0)?;
    let Some(preimage) = world.world_rule_binding_preimage() else {
        return Ok((None, None));
    };
    let fee = ctx.memory_budget().reserve(64, MemoryClass::Ordinary)?;
    let digest = match hash_json_with_work_v1(&preimage, &mut |visits, bytes| {
        ctx.charge_work(visits, bytes)
    }) {
        Ok(digest) => Some(digest),
        Err(JsonHashWorkErrorV1::Codec(_)) => None,
        Err(error) => return Err(hash_error(error)),
    };
    Ok((digest, Some(fee)))
}

fn hash_error(
    error: JsonHashWorkErrorV1<oasis7_world_state::control_page_cbor::ControlPageError>,
) -> PagedActionError {
    match error {
        JsonHashWorkErrorV1::Work(error) => error.into(),
        JsonHashWorkErrorV1::Codec(_) => PagedActionError::Invalid(LABEL),
    }
}

fn paid_rule_error<C: FnMut() -> bool>(
    reason: &'static str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<WorldError>> {
    ctx.charge_work(1, reason.len() as u64)?;
    let fee = ctx.memory_budget().reserve(
        std::mem::size_of::<WorldError>() + reason.len(),
        MemoryClass::Ordinary,
    )?;
    Ok(fee.retain(rule_denied(reason)))
}

fn reject_action<T, C: FnMut() -> bool>(
    action_id: u64,
    error: &WorldError,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<DepositActionPlan<T>> {
    let (text, _text_fee) =
        paid_diagnostic::prepare(format_args!("{error:?}"), 0, maximum, LABEL, ctx)?;
    let event = ctx.construct_tick_domain_event_body(
        DomainEventParts::ActionRejected {
            action_id,
            reason: RejectReasonParts::RuleDenied {
                notes: TickTextList::Texts(&[&text]),
            },
        },
        maximum,
    )?;
    Ok(DepositActionPlan {
        body: event,
        delta: None,
    })
}

#[cfg(test)]
#[path = "paged_tick_organization_deposit_action_tests.rs"]
pub(super) mod tests;
