//! Borrowed validation and funded construction shared with the event reducer.
use super::*;
use crate::world::{ResolvedAgentOwnerSourceId, ResolvedAgentOwnerView};
use crate::{AllianceState, EconomicContractFulfillmentKind, EconomicContractStatus};
use availability::binding_matches;
use availability_manifest::read_manifest;
use oasis7_proto::memory_budget::requested_btree_bytes;
use std::fmt::Write as _;

type Result<T> = availability_work::Result<T>;
type Owners<'a> = BTreeMap<&'a str, ResolvedAgentOwnerView<'a>>;

#[derive(Clone, Copy)]
pub(in super::super) struct RegistrationRequest<'a> {
    pub(in super::super) actor: &'a str,
    pub(in super::super) key: &'a str,
    pub(in super::super) command: &'a WorldRuleCommandV1,
    pub(in super::super) now: u64,
    pub(in super::super) world_binding: &'a str,
}

fn tree_bytes<K, V>(count: usize) -> std::result::Result<usize, ControlPageError> {
    requested_btree_bytes::<K, V>(count).ok_or_else(allocation_limit)
}

fn borrowed_owner<'a>(
    read: OrganizationAvailabilityRead<'a>,
    id: &str,
    meter: &mut Meter<'_>,
) -> Result<ResolvedAgentOwnerView<'a>> {
    let owner = read
        .world
        .resolved_agent_owner_view_with_rules(read.rules, id, &mut meter.work)?
        .ok_or_else(|| invalid("organization_controller_binding_unavailable"))?;
    let source_bytes = owner
        .source_id
        .formatted_len()
        .ok_or_else(allocation_limit)?;
    if owner.primary_agent_id.is_empty()
        || owner.player_id.is_empty()
        || source_bytes == 0
        || owner.generation == 0
    {
        return Err(invalid("organization_controller_binding_incomplete").into());
    }
    Ok(owner)
}

fn own_owner(
    owner: ResolvedAgentOwnerView<'_>,
    meter: &mut Meter<'_>,
    funding: &mut Funding,
) -> Result<OrganizationControllerBindingV1> {
    let source_bytes = owner
        .source_id
        .formatted_len()
        .ok_or_else(allocation_limit)?;
    funding.add(
        meter,
        checked_sum(&[
            owner.primary_agent_id.len(),
            owner.player_id.len(),
            source_bytes,
        ])?,
    )?;
    let mut source_id = String::with_capacity(source_bytes);
    match owner.source_id {
        ResolvedAgentOwnerSourceId::Manufactured {
            acquired_event_digest,
        } => {
            write!(source_id, "manufactured_claim:{acquired_event_digest}").expect("String writer");
        }
        ResolvedAgentOwnerSourceId::Starter {
            agent_id,
            claimed_at,
        } => {
            write!(source_id, "starter_claim:{agent_id}:{claimed_at}").expect("String writer");
        }
    }
    Ok(OrganizationControllerBindingV1 {
        root_agent_id: owner.primary_agent_id.to_owned(),
        player_id: owner.player_id.to_owned(),
        source_id,
        generation: owner.generation,
    })
}

fn clone_binding(
    binding: &OrganizationControllerBindingV1,
    meter: &mut Meter<'_>,
    funding: &mut Funding,
) -> Result<OrganizationControllerBindingV1> {
    funding.add(
        meter,
        checked_sum(&[
            binding.root_agent_id.len(),
            binding.player_id.len(),
            binding.source_id.len(),
        ])?,
    )?;
    Ok(binding.clone())
}

fn validate_owners<'a>(
    read: OrganizationAvailabilityRead<'a>,
    alliance: &'a AllianceState,
    charter: &'a OrganizationContinuityCharterV1,
    meter: &mut Meter<'_>,
) -> Result<(Owners<'a>, Option<MemoryReservation>)> {
    let charter_ids = charter
        .designated_successors
        .iter()
        .chain(&charter.neutral_maintainers)
        .chain(&charter.appointment_authorities)
        .chain(&charter.remedy_adjudicators)
        .chain(charter.residual_share_bps.keys());
    let role_count = checked_sum(&[
        charter.designated_successors.len(),
        charter.neutral_maintainers.len(),
        charter.appointment_authorities.len(),
        charter.remedy_adjudicators.len(),
        charter.residual_share_bps.len(),
    ])?;
    let count = checked_sum(&[1, alliance.members.len(), role_count])?;
    let shape_bytes = checked_sum(&[
        tree_bytes::<&str, ()>(alliance.members.len())?,
        tree_bytes::<&str, ()>(charter.residual_share_bps.len())?,
    ])?;
    let role_shape_fee = meter.reserve(shape_bytes)?;
    // The original shape validator builds two reference sets and checks
    // indexed membership. Admit their full scan and comparison work first.
    let height = (usize::BITS - count.max(1).leading_zeros()) as usize;
    for id in alliance.members.iter().chain(charter_ids.clone()) {
        meter.lookup(read.world.agents.len(), id.len())?;
        meter.charge(48 * height, id.len().saturating_mul(48 * height))?;
    }
    validate_charter_role_shape(read.world, alliance, charter)?;
    drop(role_shape_fee);

    let _roster_fee = meter.reserve(tree_bytes::<&str, ()>(count)?)?;
    let fee = meter.reserve(tree_bytes::<&str, ResolvedAgentOwnerView<'_>>(count)?)?;
    let mut roster = BTreeSet::new();
    for id in std::iter::once(&alliance.formed_by_agent_id)
        .chain(&alliance.members)
        .chain(charter_ids)
    {
        meter.lookup(roster.len(), id.len())?;
        roster.insert(id.as_str());
    }
    let mut owners = BTreeMap::new();
    for id in roster {
        meter.lookup(owners.len(), id.len())?;
        owners.insert(id, borrowed_owner(read, id, meter)?);
    }
    Ok((owners, fee))
}

fn check_approval(
    read: OrganizationAvailabilityRead<'_>,
    request: RegistrationRequest<'_>,
    proposal: &str,
    meter: &mut Meter<'_>,
) -> Result<()> {
    // Missing proposals precede canonical binding work on the original path.
    let proposal = read
        .governance_proposal(proposal, meter)?
        .ok_or_else(|| invalid("governance_proposal_missing"))?;
    let wire = crate::util::measure_json_with_work_v1(request.command, meter.work)?;
    // The closed native binding clones the command, clears the proposal key,
    // constructs typed JSON and prefixes its String. The source JSON bounds
    // string payloads and token counts for this allocation profile.
    let scratch = wire
        .checked_mul(128)
        .and_then(|bytes| bytes.checked_add(1024))
        .ok_or_else(allocation_limit)?;
    let _fee = meter.reserve(scratch)?;
    meter.charge(
        wire.saturating_mul(12),
        scratch
            .saturating_add(proposal.description.len())
            .saturating_add(request.actor.len()),
    )?;
    crate::world_rules::require_governance_binding(proposal, request.actor, request.command)?;
    Ok(())
}

fn charter_storage(
    charter: &OrganizationContinuityCharterV1,
    meter: &mut Meter<'_>,
    funding: &mut Funding,
) -> Result<()> {
    for rows in [&charter.designated_successors, &charter.neutral_maintainers] {
        funding.add(
            meter,
            size_of::<String>()
                .checked_mul(rows.capacity())
                .ok_or_else(allocation_limit)?,
        )?;
        for id in rows {
            funding.add(meter, id.capacity())?;
        }
    }
    for rows in [
        &charter.appointment_authorities,
        &charter.remedy_adjudicators,
    ] {
        funding.add(meter, tree_bytes::<String, ()>(rows.len())?)?;
        for id in rows {
            funding.add(meter, id.capacity())?;
        }
    }
    funding.add(
        meter,
        tree_bytes::<String, u16>(charter.residual_share_bps.len())?,
    )?;
    for id in charter.residual_share_bps.keys() {
        funding.add(meter, id.capacity())?;
    }
    Ok(())
}

fn enable(
    read: OrganizationAvailabilityRead<'_>,
    request: RegistrationRequest<'_>,
    command: &Command,
    meter: &mut Meter<'_>,
    funding: &mut Funding,
) -> Result<OrganizationRegistrationChange> {
    let Command::Enable {
        organization_id,
        expected_charter_hash,
        governance_proposal_key,
        designated_successors,
        neutral_maintainers,
        appointment_authorities,
        remedy_adjudicators,
        residual_share_bps,
    } = command
    else {
        unreachable!("Enable command")
    };
    meter.lookup(read.world.alliances.len(), organization_id.len())?;
    let alliance = read
        .world
        .alliances
        .get(organization_id)
        .ok_or_else(|| invalid("organization_missing"))?;
    meter.charge(1, request.actor.len())?;
    if request.actor != alliance.formed_by_agent_id {
        return Err(invalid("organization_founder_confirmation_required").into());
    }
    let mut exists = read.registration(organization_id, meter)?.is_some();
    if !exists && let Some(rules) = read.rules {
        meter.scan(rules.organization_cases.len())?;
        for case in rules.organization_cases.values() {
            meter.charge(1, organization_id.len())?;
            if case.organization_id == *organization_id
                && case.phase != super::super::super::OrganizationProtectionPhaseV1::Resolved
            {
                exists = true;
                break;
            }
        }
    }
    if exists {
        return Err(invalid("organization_continuity_already_enabled_or_legacy_case_open").into());
    }
    // Original pinned typed parser, including set/vector growth, escaping,
    // duplicate checks and diagnostic scratch. No raw Strings are retained.
    let source_len = alliance.charter.len();
    let parser_bytes = source_len
        .checked_mul(128)
        .and_then(|bytes| bytes.checked_add(4096))
        .ok_or_else(allocation_limit)?;
    let charter_fee = meter.reserve(parser_bytes)?;
    // Collection limits are checked after the native parser. Bound the
    // pre-limit key and duplicate comparisons using the maximum tree height
    // implied by the entire input, including malformed charters.
    let height = (usize::BITS - source_len.max(1).leading_zeros()) as usize;
    let parse_work = source_len.saturating_mul(32 + 24 * height);
    meter.charge(parse_work, parse_work)?;
    let parsed = parse_charter(&alliance.charter)?;
    let _charter_hash_fee = meter.reserve(64)?;
    meter.charge(source_len.div_ceil(64).saturating_add(1), source_len)?;
    let charter_hash = crate::util::sha256_hex(alliance.charter.as_bytes());
    if &charter_hash != expected_charter_hash
        || parsed.designated_successors != *designated_successors
        || parsed.neutral_maintainers != *neutral_maintainers
        || parsed.appointment_authorities != *appointment_authorities
        || parsed.remedy_adjudicators != *remedy_adjudicators
        || parsed.residual_share_bps != *residual_share_bps
    {
        return Err(invalid("organization_charter_binding_mismatch").into());
    }
    let (owners, _owner_scratch_fee) = validate_owners(read, alliance, &parsed, meter)?;
    check_approval(read, request, governance_proposal_key, meter)?;
    let manifest = read_manifest(read.world, read.rules, organization_id, meter)?;
    let asset_count = manifest.rows().len();
    if asset_count > MAX_ASSETS_PER_REGISTRATION {
        return Err(invalid("organization_manifest_over_limit").into());
    }
    let (manifest_root, _manifest_root_fee) = meter.hash_json(&manifest)?;

    funding.add(
        meter,
        checked_sum(&[
            size_of::<OrganizationRegistrationV1>(),
            organization_id.len(),
            alliance.formed_by_agent_id.len(),
            request.key.len(),
            request.world_binding.len(),
            charter_hash.capacity(),
            manifest_root.capacity(),
            "activity_evidence_unavailable".len(),
            "availability_unknown".len(),
            tree_bytes::<String, ()>(asset_count)?,
            tree_bytes::<String, OrganizationControllerBindingV1>(owners.len())?,
            tree_bytes::<String, OrganizationControllerBindingV1>(alliance.members.len())?,
        ])?,
    )?;
    charter_storage(&parsed, meter, funding)?;

    let mut asset_refs = BTreeSet::new();
    let mut assets = funding.list(meter, asset_count)?;
    let mut effect_count = 0;
    for row in manifest.rows() {
        meter.charge(1, 0)?;
        effect_count += usize::from(row.effect_receipt.is_some());
    }
    let mut effects = funding.list(meter, effect_count)?;
    for row in manifest.rows() {
        funding.add(
            meter,
            checked_sum(&[
                row.id.len().checked_mul(4).ok_or_else(allocation_limit)?,
                organization_id.len(),
                row.contributor_id.len(),
                row.material.len(),
                row.effect_receipt.as_ref().map_or(0, String::len),
            ])?,
        )?;
        meter.lookup(asset_refs.len(), row.id.len())?;
        asset_refs.insert(row.id.clone());
        assets.push((
            row.id.clone(),
            OrganizationManifestAssetV1 {
                asset_ref: row.id.clone(),
                source_receipt: row.id.clone(),
                organization_id: organization_id.clone(),
                contributor_id: row.contributor_id.clone(),
                material: row.material.clone(),
                amount: row.amount,
                held_in_trust: row.held_in_trust,
                version: 1,
                disposed: row.disposed,
                effect_receipt: row.effect_receipt.clone(),
            },
        ));
        if let Some(effect) = &row.effect_receipt {
            funding.add(meter, checked_sum(&[effect.len(), row.id.len()])?)?;
            effects.push((effect.clone(), row.id.clone()));
        }
    }
    let mut controller_bindings = BTreeMap::new();
    for (id, owner) in owners {
        funding.add(meter, id.len())?;
        meter.lookup(controller_bindings.len(), id.len())?;
        controller_bindings.insert(id.to_owned(), own_owner(owner, meter, funding)?);
    }
    let mut members = funding.list(meter, alliance.members.len())?;
    let mut membership_controller_bindings = BTreeMap::new();
    for id in &alliance.members {
        funding.add(
            meter,
            checked_sum(&[id.len(), id.len(), request.key.len()])?,
        )?;
        meter.lookup(controller_bindings.len(), id.len())?;
        meter.lookup(membership_controller_bindings.len(), id.len())?;
        let binding = controller_bindings
            .get(id)
            .expect("validated charter roster");
        membership_controller_bindings.insert(id.clone(), clone_binding(binding, meter, funding)?);
        members.push(OrganizationRegistrationMember {
            member_id: id.clone(),
            interval: (request.now, None, request.key.to_owned()),
        });
    }

    let registration = Box::new(OrganizationRegistrationV1 {
        organization_id: organization_id.clone(),
        founder_id: alliance.formed_by_agent_id.clone(),
        policy_version: ORGANIZATION_CONTINUITY_POLICY_VERSION_V1,
        enabled_at_world_tick: request.now,
        last_accounted_world_tick: request.now,
        activity_evidence_complete_through_world_tick: request.now,
        activity_evidence_paused_reason: Some("activity_evidence_unavailable".into()),
        availability_paused_reason: Some("availability_unknown".into()),
        world_binding: request.world_binding.to_owned(),
        charter_hash,
        registration_receipt: request.key.to_owned(),
        manifest_root,
        manifest_asset_refs: asset_refs,
        designated_successors: parsed.designated_successors,
        neutral_maintainers: parsed.neutral_maintainers,
        appointment_authorities: parsed.appointment_authorities,
        remedy_adjudicators: parsed.remedy_adjudicators,
        residual_share_bps: parsed.residual_share_bps,
        membership_controller_bindings,
        controller_bindings,
        activity_sources: BTreeMap::new(),
        activity_observation_started_at_world_tick: None,
        activity_close_cursor_world_tick: request.now,
        activity_close_hash: None,
        activity_last_closed_event_id: None,
        activity_last_closed_event_hash: None,
    });
    drop(parsed.schema);
    drop(parsed.activity_source_policy);
    drop(charter_fee);
    Ok(OrganizationRegistrationChange::Enable {
        registration,
        members,
        assets,
        effects,
    })
}

#[derive(Default)]
struct StagedSources<'a> {
    duplicate: bool,
    foreign_conflict: bool,
    observation_started: bool,
    pause: Option<&'a str>,
}

fn find_staged_activity_source<'a>(
    read: OrganizationAvailabilityRead<'a>,
    organization_id: &str,
    contract_id: &str,
    meter: &mut Meter<'_>,
) -> Result<StagedSources<'a>> {
    let mut facts = StagedSources::default();
    for prior in read.registrations.iter().rev() {
        meter.charge(1, organization_id.len().saturating_add(contract_id.len()))?;
        if let OrganizationRegistrationChange::RegisterActivityContract {
            contract_id: previous,
            start_observation,
            pause,
            ..
        } = &prior.change
        {
            if prior.organization_id == organization_id {
                if previous == contract_id {
                    facts.duplicate = true;
                    break;
                }
                facts.observation_started |= start_observation.is_some();
                facts.pause = facts.pause.or(pause.as_deref());
            } else if previous == contract_id
                && let Some(registration) = read.registration(&prior.organization_id, meter)?
            {
                meter.charge(1, organization_id.len())?;
                facts.foreign_conflict |= registration.organization_id != organization_id;
            }
        }
    }
    Ok(facts)
}

fn register_activity(
    read: OrganizationAvailabilityRead<'_>,
    request: RegistrationRequest<'_>,
    command: &Command,
    meter: &mut Meter<'_>,
    funding: &mut Funding,
) -> Result<OrganizationRegistrationChange> {
    let Command::RegisterActivityContract {
        organization_id,
        contract_id,
        expected_terms_hash,
        governance_proposal_key,
    } = command
    else {
        unreachable!("activity source command")
    };
    let registration = read
        .registration(organization_id, meter)?
        .ok_or_else(|| invalid("organization_continuity_not_enabled"))?;
    let denied = || invalid("organization_activity_source_registration_denied");
    meter.charge(1, request.actor.len())?;
    meter.lookup(registration.controller_bindings.len(), request.actor.len())?;
    let founder = registration.controller_bindings.get(request.actor);
    if request.actor != registration.founder_id
        || !binding_matches(read, founder, request.actor, meter)?
    {
        return Err(denied().into());
    }
    let staged = find_staged_activity_source(read, organization_id, contract_id, meter)?;
    meter.lookup(registration.activity_sources.len(), contract_id.len())?;
    if staged.duplicate || registration.activity_sources.contains_key(contract_id) {
        return Err(denied().into());
    }
    let continuity = read.rules.map(|rules| &rules.organization_continuity);
    if let Some(continuity) = continuity {
        meter.scan(continuity.cases.len())?;
        for case in continuity.cases.values() {
            meter.charge(1, organization_id.len())?;
            if case.organization_id == *organization_id
                && !matches!(
                    case.phase,
                    OrganizationContinuityPhaseV1::Resolved
                        | OrganizationContinuityPhaseV1::Cancelled
                )
            {
                return Err(denied().into());
            }
        }
    }
    meter.lookup(read.world.economic_contracts.len(), contract_id.len())?;
    let contract = read
        .world
        .economic_contracts
        .get(contract_id)
        .ok_or_else(|| invalid("organization_activity_contract_missing"))?;
    let inadmissible = || invalid("organization_activity_contract_not_admissible");
    meter.charge(
        2,
        contract_id
            .len()
            .saturating_add(request.actor.len().saturating_mul(2)),
    )?;
    if contract.contract_id != *contract_id
        || contract.creator_agent_id != request.actor
        || contract.counterparty_agent_id == request.actor
        || contract.fulfillment_kind != EconomicContractFulfillmentKind::AtomicExchange
        || contract.status != EconomicContractStatus::Accepted
        || contract.expires_at < request.now
        || contract.settlement_amount <= 0
        || contract.reputation_stake < 0
    {
        return Err(inadmissible().into());
    }
    let (terms, _terms_fee) = meter.hash_json(&economic_contract_terms_preimage(contract))?;
    meter.charge(1, expected_terms_hash.len())?;
    if terms != *expected_terms_hash || staged.foreign_conflict {
        return Err(inadmissible().into());
    }
    if let Some(continuity) = continuity {
        meter.scan(continuity.registrations.len())?;
        for other in continuity.registrations.values() {
            meter.charge(1, organization_id.len())?;
            if other.organization_id != *organization_id {
                meter.lookup(other.activity_sources.len(), contract_id.len())?;
                if other.activity_sources.contains_key(contract_id) {
                    return Err(inadmissible().into());
                }
            }
        }
    }

    let founder =
        founder.ok_or_else(|| invalid("organization_founder_controller_binding_missing"))?;
    let counterparty = borrowed_owner(read, &contract.counterparty_agent_id, meter)?;
    if !counterparty_external(read, organization_id, counterparty, meter)?
        || counterparty.player_id == founder.player_id
        || counterparty.primary_agent_id == founder.root_agent_id
    {
        return Err(invalid("organization_activity_counterparty_not_external").into());
    }
    check_approval(read, request, governance_proposal_key, meter)?;

    let start_observation = (registration
        .activity_observation_started_at_world_tick
        .is_none()
        && !staged.observation_started)
        .then_some(request.now);
    let pause = (!matches!(
        staged
            .pause
            .or(registration.activity_evidence_paused_reason.as_deref()),
        Some("activity_evidence_gap" | "activity_source_integrity_failed")
    ))
    .then_some("activity_close_pending");
    funding.add(
        meter,
        checked_sum(&[
            size_of::<OrganizationActivityContractSourceV1>(),
            contract_id.len(),
            contract_id.len(),
            expected_terms_hash.len(),
            request.key.len(),
            registration.world_binding.len(),
            pause.map_or(0, str::len),
        ])?,
    )?;
    let source = Box::new(OrganizationActivityContractSourceV1 {
        contract_id: contract_id.clone(),
        terms_hash: expected_terms_hash.clone(),
        creator_binding: clone_binding(founder, meter, funding)?,
        counterparty_binding: own_owner(counterparty, meter, funding)?,
        registered_at_world_tick: request.now,
        registration_receipt: request.key.to_owned(),
        world_binding: registration.world_binding.clone(),
    });
    Ok(OrganizationRegistrationChange::RegisterActivityContract {
        contract_id: contract_id.clone(),
        source,
        start_observation,
        pause: pause.map(str::to_owned),
    })
}

fn counterparty_external(
    read: OrganizationAvailabilityRead<'_>,
    organization_id: &str,
    counterparty: ResolvedAgentOwnerView<'_>,
    meter: &mut Meter<'_>,
) -> Result<bool> {
    meter.lookup(read.world.alliances.len(), organization_id.len())?;
    let Some(alliance) = read.world.alliances.get(organization_id) else {
        return Ok(false);
    };
    meter.scan(alliance.members.len())?;
    for member in &alliance.members {
        let owner = match borrowed_owner(read, member, meter) {
            Ok(owner) => owner,
            Err(Failure::Rule(_)) => return Ok(false),
            Err(error) => return Err(error),
        };
        meter.charge(
            2,
            counterparty
                .player_id
                .len()
                .saturating_add(counterparty.primary_agent_id.len()),
        )?;
        if owner.player_id == counterparty.player_id
            || owner.primary_agent_id == counterparty.primary_agent_id
        {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(in super::super) fn select_registration(
    read: OrganizationAvailabilityRead<'_>,
    request: RegistrationRequest<'_>,
    meter: &mut Meter<'_>,
    funding: &mut Funding,
) -> Result<OrganizationRegistrationChange> {
    let WorldRuleCommandV1::OrganizationContinuity { command } = request.command else {
        unreachable!("organization continuity command")
    };
    match command {
        Command::Enable { .. } => enable(read, request, command, meter, funding),
        Command::RegisterActivityContract { .. } => {
            register_activity(read, request, command, meter, funding)
        }
        _ => unreachable!("registration command"),
    }
}
