//! Controller-binding validation and request commit-key preparation for organization rules.
use super::*;

pub(in super::super) fn binding_matches(
    read: OrganizationAvailabilityRead<'_>,
    binding: Option<&OrganizationControllerBindingV1>,
    actor: &str,
    meter: &mut Meter<'_>,
) -> Result<bool, ControlPageError> {
    let actual = read.owner(read.rules, actor, meter)?;
    if let Some((binding, actual)) = binding.zip(actual) {
        meter.charge(
            1,
            binding
                .root_agent_id
                .len()
                .saturating_add(binding.player_id.len())
                .saturating_add(binding.source_id.len()),
        )?;
        return Ok(!binding.root_agent_id.is_empty()
            && !binding.player_id.is_empty()
            && !binding.source_id.is_empty()
            && binding.generation > 0
            && actual.primary_agent_id == binding.root_agent_id
            && actual.player_id == binding.player_id
            && actual.source_id_matches(&binding.source_id)
            && actual.generation == binding.generation);
    }
    Ok(false)
}

fn controller_matches(
    read: OrganizationAvailabilityRead<'_>,
    continuity: Option<&OrganizationContinuityStateV1>,
    registration: &OrganizationRegistrationV1,
    actor: &str,
    meter: &mut Meter<'_>,
) -> Result<bool, ControlPageError> {
    meter.lookup(registration.controller_bindings.len(), actor.len())?;
    let Some(binding) = registration.controller_bindings.get(actor) else {
        return Ok(true);
    };
    if binding_matches(read, Some(binding), actor, meter)? {
        return Ok(true);
    }
    member_matches(read, continuity, registration, actor, meter)
}

pub(in super::super) fn member_matches(
    read: OrganizationAvailabilityRead<'_>,
    continuity: Option<&OrganizationContinuityStateV1>,
    registration: &OrganizationRegistrationV1,
    actor: &str,
    meter: &mut Meter<'_>,
) -> Result<bool, ControlPageError> {
    let state = read.world;
    meter.charge(1, actor.len())?;
    if actor == registration.founder_id {
        return Ok(false);
    }
    meter.lookup(state.alliances.len(), registration.organization_id.len())?;
    let Some(alliance) = state.alliances.get(&registration.organization_id) else {
        return Ok(false);
    };
    meter.charge(
        alliance.members.len(),
        alliance.members.len().saturating_mul(actor.len()),
    )?;
    if !alliance.members.iter().any(|member| member == actor) {
        return Ok(false);
    }
    let mut active_staged_member = false;
    for delta in read.staged_registrations(meter)?.rev() {
        meter.charge(1, registration.organization_id.len())?;
        if delta.organization_id == registration.organization_id
            && let OrganizationRegistrationChange::Enable { members, .. } = &delta.change
        {
            for member in members {
                meter.charge(1, actor.len())?;
                if member.member_id == actor {
                    active_staged_member = true;
                    break;
                }
            }
            break;
        }
    }
    if !active_staged_member {
        let Some(continuity) = continuity else {
            return Ok(false);
        };
        meter.lookup(
            continuity.membership_history.len(),
            registration.organization_id.len(),
        )?;
        let Some(members) = continuity
            .membership_history
            .get(&registration.organization_id)
        else {
            return Ok(false);
        };
        meter.lookup(members.len(), actor.len())?;
        if !members
            .get(actor)
            .and_then(|rows| rows.last())
            .is_some_and(|(_, left, _)| left.is_none())
        {
            return Ok(false);
        }
    }
    meter.lookup(
        registration.membership_controller_bindings.len(),
        actor.len(),
    )?;
    binding_matches(
        read,
        registration.membership_controller_bindings.get(actor),
        actor,
        meter,
    )
}

pub(in super::super) struct CommitKey {
    pub(in super::super) key: String,
    pub(in super::super) fee: Option<MemoryReservation>,
}

#[derive(Clone, Copy)]
pub(in super::super) struct RuleCommitInput<'a> {
    pub(in super::super) action_id: u64,
    pub(in super::super) actor: &'a str,
    pub(in super::super) request_id: &'a str,
    pub(in super::super) command: &'a WorldRuleCommandV1,
    pub(in super::super) world_binding: Option<&'a str>,
}

impl<'a> RuleCommitInput<'a> {
    pub(in super::super) fn read(event: &'a DomainEvent) -> Option<Self> {
        let DomainEvent::WorldRuleCommitted {
            action_id,
            actor_id,
            request_id,
            command,
            world_binding,
            ..
        } = event
        else {
            return None;
        };
        Some(Self {
            action_id: *action_id,
            actor: actor_id,
            request_id,
            command,
            world_binding: world_binding.as_deref(),
        })
    }
}

pub(in super::super) fn prepare_commit(
    read: OrganizationAvailabilityRead<'_>,
    event: Event<'_>,
    meter: &mut Meter<'_>,
) -> availability_work::Result<Option<CommitKey>> {
    prepare_rule_commit(
        read,
        RuleCommitInput {
            action_id: event.action_id,
            actor: event.actor,
            request_id: event.request_id,
            command: event.command,
            world_binding: event.world_binding,
        },
        meter,
    )
}

pub(in super::super) fn prepare_rule_commit(
    read: OrganizationAvailabilityRead<'_>,
    event: RuleCommitInput<'_>,
    meter: &mut Meter<'_>,
) -> availability_work::Result<Option<CommitKey>> {
    meter.charge(2, event.actor.len().saturating_add(event.request_id.len()))?;
    validate_id(event.actor)?;
    validate_id(event.request_id)?;
    if !read.actor_present(event.actor, meter)? {
        return Err(invalid("actor_not_found").into());
    }
    // Stable request key is the fixed 5-byte prefix and 64 hexadecimal bytes.
    let key_fee = meter.reserve(128)?;
    meter.charge(2, event.actor.len() + event.request_id.len() + 69)?;
    let key = request_key(event.actor, event.request_id);
    if let Some(receipt) = read.receipt(&key, meter)? {
        meter.charge(1, event.actor.len())?;
        if receipt.actor_id != event.actor
            || std::mem::discriminant(&receipt.command) != std::mem::discriminant(event.command)
            || matches!((&receipt.command, event.command),
                (WorldRuleCommandV1::OrganizationContinuity { command: prior },
                 WorldRuleCommandV1::OrganizationContinuity { command: current })
                    if std::mem::discriminant(prior) != std::mem::discriminant(current))
        {
            return Err(invalid("request_content_conflict").into());
        }
        // Meter the actual typed comparison inputs before derived Eq.
        measure_json_with_work_v1(event.command, meter.work)?;
        measure_json_with_work_v1(&receipt.command, meter.work)?;
        if receipt.command != *event.command {
            return Err(invalid("request_content_conflict").into());
        }
        return Ok(None);
    }
    let scope = read.scope_for_actor(event.actor, meter)?;
    meter.charge(1, event.world_binding.map_or(0, str::len))?;
    if scope.is_some_and(|binding| binding != event.world_binding) {
        return Err(invalid("manufactured_actor_world_binding_mismatch").into());
    }
    if event.action_id != 0 {
        let base_starter = read.rules.map(|r| &r.ordinary_starter);
        let total_claims = base_starter.map_or(0, |s| s.claims.len()) + read.recovery.len();
        if total_claims > 0 {
            let btree_bytes = oasis7_proto::memory_budget::requested_btree_bytes::<
                &str,
                &oasis7_agent_api::world_action::OrdinaryStarterClaimV1,
            >(total_claims)
            .ok_or_else(allocation_limit)?;
            let _scratch = meter.reserve(btree_bytes)?;
            meter.charge(
                total_claims.saturating_add(1),
                total_claims.saturating_mul(event.actor.len().saturating_add(64)),
            )?;
            let merged = crate::world_rules::ordinary_starter::effective_starter_claims(
                base_starter,
                read.recovery,
            );
            for claim in merged.values() {
                meter.charge(1, event.actor.len().saturating_add(claim.agent_id.len()))?;
                if claim.agent_id == event.actor
                    && crate::world_rules::is_pioneer_claim_in_unbuilt_escrow(read.world, claim)
                {
                    return Err(
                        invalid("pioneer_lease_escrow_requires_starter_factory_built").into(),
                    );
                }
            }
        }
    }
    if measure_json_with_work_v1(event.command, meter.work)? > 65_536 {
        return Err(invalid("world_rule_command_too_large").into());
    }
    if crate::world_rules::retired_organization_command(event.command) {
        return Err(invalid("organization_continuity_upgrade_required").into());
    }
    if let Some(proposal) = event.command.governance_proposal() {
        if let Some(rules) = read.rules {
            meter.lookup(rules.governance_effects.len(), proposal.len())?;
            if rules.governance_effects.contains_key(proposal) {
                return Err(invalid("governance_proposal_already_consumed").into());
            }
        }
        for delta in read.staged_registrations(meter)?.rev() {
            meter.charge(1, proposal.len())?;
            if delta
                .governance_effect
                .as_ref()
                .is_some_and(|(id, _)| id == proposal)
            {
                return Err(invalid("governance_proposal_already_consumed").into());
            }
        }
        for stage in read.activity.iter().rev() {
            meter.charge(1, proposal.len())?;
            let consumed = match stage {
                OrganizationActivityStage::Case(delta) => delta
                    .governance_effect
                    .as_ref()
                    .is_some_and(|(id, _)| id == proposal),
                OrganizationActivityStage::RuleReceipt { row, .. } => {
                    row.command.governance_proposal() == Some(proposal)
                }
                _ => false,
            };
            if consumed {
                return Err(invalid("governance_proposal_already_consumed").into());
            }
        }
    }
    let system = event.action_id == 0;
    let observation = event.command.is_runtime_observation();
    let starter_reclaim = matches!(event.command, WorldRuleCommandV1::OrdinaryStarter { .. });
    let case_lifecycle = matches!(
        event.command,
        WorldRuleCommandV1::OrganizationContinuity {
            command: Command::OpenDormancyCase { .. }
                | Command::PublishNotice { .. }
                | Command::AdvancePhase { .. }
        }
    );
    if !(system && (observation || case_lifecycle || starter_reclaim)
        || matches!(
            event.command,
            WorldRuleCommandV1::CloseSupply { .. } | WorldRuleCommandV1::SettleSupply { .. }
        ))
    {
        let blocked = read.blocked;
        meter.charge(
            blocked.len(),
            blocked.len().saturating_mul(event.actor.len()),
        )?;
        if blocked.iter().any(|id| id == event.actor) {
            return Err(invalid("actor_blocked").into());
        }
    }
    if observation && !system {
        return Err(invalid("runtime_observation_is_system_only").into());
    }
    crate::world_rules::supply::check_terminal_supply(read.rules, event.command, meter)?;
    Ok(Some(CommitKey { key, fee: key_fee }))
}

pub(in super::super) fn check_organization_binding(
    read: OrganizationAvailabilityRead<'_>,
    event: Event<'_>,
    organization_id: Option<&str>,
    meter: &mut Meter<'_>,
) -> availability_work::Result<()> {
    let world_binding = event.world_binding.unwrap_or("");
    meter.charge(1, world_binding.len())?;
    if world_binding.trim().is_empty() {
        return Err(invalid("world_binding_required").into());
    }
    if let Some(organization_id) = organization_id
        && let Some(row) = read.registration(organization_id, meter)?
    {
        meter.charge(1, world_binding.len())?;
        if row.policy_version != ORGANIZATION_CONTINUITY_POLICY_VERSION_V1
            || row.world_binding != world_binding
        {
            return Err(invalid("organization_world_binding_or_policy_changed").into());
        }
        let continuity = read.rules.map(|rules| &rules.organization_continuity);
        if event.action_id != 0 && !controller_matches(read, continuity, row, event.actor, meter)? {
            return Err(invalid("organization_actor_controller_binding_changed").into());
        }
    }
    Ok(())
}
