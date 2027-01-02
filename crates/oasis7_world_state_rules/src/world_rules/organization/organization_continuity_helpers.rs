use super::*;

pub fn parse_charter(raw: &str) -> Result<OrganizationContinuityCharterV1, WorldError> {
    let parsed: OrganizationContinuityCharterV1 = serde_json::from_str(raw)
        .map_err(|_| invalid("organization_charter_adapter_unavailable"))?;
    if parsed.schema != "organization-continuity-v1"
        || parsed.activity_source_policy != ORGANIZATION_ACTIVITY_SOURCE_POLICY_V1
        || parsed.designated_successors.len() > 64
        || parsed.neutral_maintainers.len() > 64
        || parsed.appointment_authorities.len() > 128
        || parsed.remedy_adjudicators.len() > 128
        || parsed.residual_share_bps.len() > 128
    {
        return Err(invalid("organization_charter_invalid"));
    }
    ensure_unique_ids(parsed.designated_successors.iter().map(String::as_str))?;
    ensure_unique_ids(parsed.neutral_maintainers.iter().map(String::as_str))?;
    Ok(parsed)
}

pub(super) fn validate_charter_role_shape(
    alliance: &crate::AllianceState,
    charter: &OrganizationContinuityCharterV1,
    mut actor_present: impl FnMut(&str) -> crate::world_rules::availability_work::Result<bool>,
) -> crate::world_rules::availability_work::Result<()> {
    let members = alliance
        .members
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    let invalid_shape = || invalid("organization_charter_authority_or_residual_rule_invalid");
    if alliance.members.is_empty()
        || members.len() != alliance.members.len()
        || charter.appointment_authorities.is_empty()
        || charter.remedy_adjudicators.is_empty()
        || charter.activity_source_policy != ORGANIZATION_ACTIVITY_SOURCE_POLICY_V1
        || charter
            .appointment_authorities
            .iter()
            .any(|id| !members.contains(id.as_str()))
    {
        return Err(invalid_shape().into());
    }
    for id in charter
        .remedy_adjudicators
        .iter()
        .chain(&charter.designated_successors)
        .chain(&charter.neutral_maintainers)
    {
        if !actor_present(id)? {
            return Err(invalid_shape().into());
        }
    }
    if charter
        .residual_share_bps
        .keys()
        .map(String::as_str)
        .collect::<BTreeSet<_>>()
        != members
        || charter
            .residual_share_bps
            .values()
            .copied()
            .map(u32::from)
            .sum::<u32>()
            != 10_000
    {
        return Err(invalid_shape().into());
    }
    Ok(())
}

pub fn controller_binding_for<'a>(
    state: impl Into<OrganizationWorldView<'a>>,
    agent_id: &str,
) -> Result<OrganizationControllerBindingV1, WorldError> {
    let state = state.into();
    let owner = state
        .resolved_agent_owner(agent_id)
        .ok_or_else(|| invalid("organization_controller_binding_unavailable"))?;
    if owner.primary_agent_id.is_empty()
        || owner.player_id.is_empty()
        || owner.source_id.is_empty()
        || owner.generation == 0
    {
        return Err(invalid("organization_controller_binding_incomplete"));
    }
    Ok(OrganizationControllerBindingV1 {
        root_agent_id: owner.primary_agent_id,
        player_id: owner.player_id,
        source_id: owner.source_id,
        generation: owner.generation,
    })
}

pub fn controller_binding_matches<'a>(
    state: impl Into<OrganizationWorldView<'a>>,
    registration: &OrganizationRegistrationV1,
    agent_id: &str,
) -> bool {
    let state = state.into();
    registration
        .controller_bindings
        .get(agent_id)
        .zip(state.resolved_agent_owner(agent_id))
        .is_some_and(|(binding, owner)| {
            !binding.root_agent_id.is_empty()
                && !binding.player_id.is_empty()
                && !binding.source_id.is_empty()
                && binding.generation > 0
                && owner.primary_agent_id == binding.root_agent_id
                && owner.player_id == binding.player_id
                && owner.source_id == binding.source_id
                && owner.generation == binding.generation
        })
}

pub fn member_controller_binding_matches<'a>(
    state: impl Into<OrganizationWorldView<'a>>,
    continuity: &OrganizationContinuityStateV1,
    registration: &OrganizationRegistrationV1,
    agent_id: &str,
) -> bool {
    let state = state.into();
    if agent_id == registration.founder_id
        || !state
            .alliances
            .get(&registration.organization_id)
            .is_some_and(|alliance| alliance.members.iter().any(|member| member == agent_id))
        || !continuity
            .membership_history
            .get(&registration.organization_id)
            .and_then(|members| members.get(agent_id))
            .and_then(|intervals| intervals.last())
            .is_some_and(|(_, left_at, _)| left_at.is_none())
    {
        return false;
    }
    registration
        .membership_controller_bindings
        .get(agent_id)
        .zip(state.resolved_agent_owner(agent_id))
        .is_some_and(|(binding, owner)| {
            !binding.root_agent_id.is_empty()
                && !binding.player_id.is_empty()
                && !binding.source_id.is_empty()
                && binding.generation > 0
                && owner.primary_agent_id == binding.root_agent_id
                && owner.player_id == binding.player_id
                && owner.source_id == binding.source_id
                && owner.generation == binding.generation
        })
}

pub fn economic_contract_terms_hash(
    contract: &crate::EconomicContractState,
) -> Result<String, WorldError> {
    crate::util::hash_json(&economic_contract_terms_preimage(contract))
}

pub(super) fn economic_contract_terms_preimage(
    contract: &crate::EconomicContractState,
) -> impl Serialize + '_ {
    (
        "oasis7.organization-continuity.atomic-exchange-terms.v1",
        &contract.contract_id,
        &contract.creator_agent_id,
        &contract.counterparty_agent_id,
        contract.fulfillment_kind,
        contract.settlement_kind,
        contract.settlement_amount,
        contract.reputation_stake,
        contract.expires_at,
        &contract.description,
    )
}

pub fn activity_catalog_root(
    registration: &OrganizationRegistrationV1,
) -> Result<String, WorldError> {
    crate::util::hash_json(&activity_catalog_preimage(
        registration,
        &registration.activity_sources,
    ))
}

pub(super) fn activity_catalog_preimage<'a>(
    registration: &'a OrganizationRegistrationV1,
    sources: &'a (impl Serialize + ?Sized),
) -> impl Serialize + 'a {
    (
        "oasis7.organization-continuity.activity-catalog.v1",
        &registration.organization_id,
        &registration.world_binding,
        &registration.registration_receipt,
        sources,
    )
}

fn ensure_unique_ids<'a>(ids: impl Iterator<Item = &'a str>) -> Result<(), WorldError> {
    let mut seen = BTreeSet::new();
    for id in ids {
        if id.is_empty() || id.trim() != id || id.len() > 128 || !seen.insert(id) {
            return Err(invalid("organization_charter_ids_invalid_or_duplicate"));
        }
    }
    Ok(())
}

/// Every availability channel and interval is independently bound by this preimage.
pub(super) fn availability_certificate_preimage<'a>(
    registration: &'a OrganizationRegistrationV1,
    world_binding: &'a str,
    (from, through): (u64, u64),
    (world_writes, notice, remedy): (bool, bool, bool),
) -> impl Serialize + 'a {
    (
        "oasis7.organization-continuity.availability.v1",
        world_binding,
        &registration.registration_receipt,
        &registration.organization_id,
        &registration.charter_hash,
        &registration.world_binding,
        from,
        through,
        world_writes,
        notice,
        remedy,
    )
}

pub(super) fn manifest_source_receipt_matches(
    receipt: &crate::world_rules::WorldRuleReceiptV1,
    organization_id: &str,
    deposit: &crate::world_rules::OrganizationEstateDepositV1,
) -> bool {
    receipt.result_id == deposit.id
        && matches!(
            &receipt.command,
            WorldRuleCommandV1::DepositOrganizationEstate {
                organization_id: id,
                material,
                amount,
                held_in_trust,
            } if id == organization_id
                && material == &deposit.material
                && *amount == deposit.amount
                && *held_in_trust == deposit.held_in_trust
        )
}

pub fn manifest_for_organization<'a>(
    state: impl Into<OrganizationWorldView<'a>>,
    rules: &WorldRulesStateV1,
    organization_id: &str,
) -> Result<Vec<OrganizationManifestAssetV1>, WorldError> {
    let state = state.into();
    let mut assets = Vec::new();
    for deposit in rules
        .organization_estate
        .values()
        .filter(|deposit| deposit.organization_id == organization_id)
    {
        if !rules
            .requests
            .values()
            .any(|receipt| manifest_source_receipt_matches(receipt, organization_id, deposit))
        {
            return Err(invalid("organization_manifest_source_receipt_missing"));
        }
        if deposit.id.is_empty()
            || deposit.material.is_empty()
            || deposit.amount <= 0
            || !state.agents.contains_key(&deposit.contributor_id)
        {
            return Err(invalid("organization_manifest_asset_source_invalid"));
        }
        assets.push(OrganizationManifestAssetV1 {
            asset_ref: deposit.id.clone(),
            source_receipt: deposit.id.clone(),
            organization_id: organization_id.to_owned(),
            contributor_id: deposit.contributor_id.clone(),
            material: deposit.material.clone(),
            amount: deposit.amount,
            held_in_trust: deposit.held_in_trust,
            version: 1,
            disposed: deposit.disposed,
            effect_receipt: deposit.effect_receipt.clone(),
        });
    }
    assets.sort_by(|left, right| left.asset_ref.cmp(&right.asset_ref));
    Ok(assets)
}

pub fn manifest_root_for_organization<'a>(
    state: impl Into<OrganizationWorldView<'a>>,
    registration: &OrganizationRegistrationV1,
) -> Result<String, WorldError> {
    let state = state.into();
    let empty = WorldRulesStateV1::default();
    let rules = state.world_rules.unwrap_or(&empty);
    let assets = manifest_for_organization(state, rules, &registration.organization_id)?;
    manifest_commitment_root(&assets)
}

pub fn manifest_commitment_root(
    assets: &[OrganizationManifestAssetV1],
) -> Result<String, WorldError> {
    let immutable = assets
        .iter()
        .map(|asset| {
            (
                asset.asset_ref.as_str(),
                asset.source_receipt.as_str(),
                asset.organization_id.as_str(),
                asset.contributor_id.as_str(),
                asset.material.as_str(),
                asset.amount,
                asset.held_in_trust,
            )
        })
        .collect::<Vec<_>>();
    crate::util::hash_json(&immutable)
}

#[doc(hidden)]
pub fn new_case(
    case_id: &str,
    organization_id: &str,
    registration: &OrganizationRegistrationV1,
    origin: OrganizationCaseOriginV1,
    trigger_activity_receipt: Option<String>,
    now: u64,
    clock: u64,
) -> Result<OrganizationContinuityCaseV1, WorldError> {
    Ok(new_case_with_manifest(
        case_id,
        organization_id,
        &registration.registration_receipt,
        deposit::ManifestView {
            root: &registration.manifest_root,
            refs: &registration.manifest_asset_refs,
        },
        origin,
        trigger_activity_receipt,
        now,
        clock,
    ))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn new_case_with_manifest(
    case_id: &str,
    organization_id: &str,
    registration_receipt: &str,
    manifest: deposit::ManifestView<'_>,
    origin: OrganizationCaseOriginV1,
    trigger_activity_receipt: Option<String>,
    now: u64,
    clock: u64,
) -> OrganizationContinuityCaseV1 {
    OrganizationContinuityCaseV1 {
        case_id: case_id.to_owned(),
        organization_id: organization_id.to_owned(),
        registration_receipt: registration_receipt.to_owned(),
        policy_version: ORGANIZATION_CONTINUITY_POLICY_VERSION_V1,
        origin,
        revision: 1,
        phase: OrganizationContinuityPhaseV1::AwaitingNotice,
        disposition_stage: OrganizationDispositionStageV1::None,
        manifest_root: manifest.root.to_owned(),
        manifest_asset_refs: manifest.refs.clone(),
        recipients: BTreeSet::new(),
        trigger_activity_receipt,
        opened_at_world_tick: now,
        opened_at_clock: clock,
        notice_receipt: None,
        notified_at_clock: None,
        notified_at_world_tick: None,
        protection_started_at_clock: None,
        protection_ends_at_clock: None,
        candidate_window_starts_at_clock: None,
        disposition_started_at_clock: None,
        candidates: BTreeMap::new(),
        remedies: BTreeMap::new(),
        quarantined_scope_refs: BTreeSet::new(),
        handoff_candidate_id: None,
        handoff_scope_refs: BTreeSet::new(),
        handoff_expires_at_clock: None,
        stage_receipts: vec![case_id.to_owned()],
    }
}

pub fn activity_clock(
    continuity: &OrganizationContinuityStateV1,
    organization_id: &str,
    world_tick: u64,
) -> Option<u64> {
    let registration = continuity.registrations.get(organization_id)?;
    if world_tick > registration.activity_evidence_complete_through_world_tick {
        return None;
    }
    continuity
        .availability
        .get(organization_id)?
        .iter()
        .any(|interval| {
            interval.evidence_status == OrganizationAvailabilityEvidenceStatusV1::Certified
                && interval.world_binding == registration.world_binding
                && interval.registration_receipt == registration.registration_receipt
                && interval.world_writes_available
                && interval.notice_available
                && interval.remedy_available
                && interval.from_world_tick <= world_tick
                && interval.through_world_tick >= world_tick
        })
        .then(|| continuity.continuity_clock_at(organization_id, world_tick))
}

pub fn latest_activity_after_notice(
    continuity: &OrganizationContinuityStateV1,
    organization_id: &str,
    notice_clock: u64,
) -> Option<OrganizationActivityReceiptV1> {
    continuity
        .activity_receipts
        .get(organization_id)?
        .values()
        .filter(|activity| {
            activity_clock(continuity, organization_id, activity.world_tick)
                .is_some_and(|clock| clock > notice_clock)
        })
        .max_by_key(|activity| (activity.world_tick, activity.source_ref.clone()))
        .cloned()
}

pub fn expected_recipients<'a>(
    state: impl Into<OrganizationWorldView<'a>>,
    continuity: &OrganizationContinuityStateV1,
    organization_id: &str,
) -> Result<BTreeSet<String>, WorldError> {
    let state = state.into();
    let alliance = state
        .alliances
        .get(organization_id)
        .ok_or_else(|| invalid("organization_missing"))?;
    let mut recipients = alliance.members.iter().cloned().collect::<BTreeSet<_>>();
    for asset in continuity.assets.values().filter(|asset| {
        asset.organization_id == organization_id && asset.held_in_trust && !asset.disposed
    }) {
        recipients.insert(asset.contributor_id.clone());
    }
    Ok(recipients)
}

pub(super) const NOTICE_ALLOWED_ACTIONS: &[&str] =
    &["submit_successor", "submit_reclaim", "submit_appeal"];
pub(super) const NOTICE_RESTRICTED_ACTIONS: &[&str] = &[
    "new_long_term_obligation",
    "asset_sale_or_encumbrance",
    "residual_distribution",
    "scope_expansion",
];

pub fn default_notice_allowed_actions() -> BTreeSet<String> {
    NOTICE_ALLOWED_ACTIONS
        .iter()
        .map(|action| (*action).to_owned())
        .collect()
}

pub fn default_notice_restricted_actions() -> BTreeSet<String> {
    NOTICE_RESTRICTED_ACTIONS
        .iter()
        .map(|action| (*action).to_owned())
        .collect()
}

pub fn command_kind(command: &Command) -> &'static str {
    match command {
        Command::PublishNotice { .. } => "notice",
        Command::AdvancePhase { .. } => "phase",
        Command::OpenDormancyCase { .. } => "open",
        _ => "other",
    }
}

pub fn short_id(value: &str) -> String {
    crate::util::sha256_hex(value.as_bytes())[..16].to_owned()
}

/// Resolve the organization addressed by an organization-level or case command.
pub fn command_organization_id<'a>(
    continuity: &'a OrganizationContinuityStateV1,
    command: &'a Command,
) -> Option<&'a str> {
    match command {
        Command::Enable {
            organization_id, ..
        }
        | Command::RecordAvailability {
            organization_id, ..
        }
        | Command::FinalizeAvailabilityUnknown {
            organization_id, ..
        }
        | Command::CloseActivityTick {
            organization_id, ..
        }
        | Command::RegisterActivityContract {
            organization_id, ..
        }
        | Command::OpenDormancyCase {
            organization_id, ..
        }
        | Command::OpenVoluntaryCase {
            organization_id, ..
        } => Some(organization_id.as_str()),
        Command::AdvancePhase { case_id, .. }
        | Command::PublishNotice { case_id, .. }
        | Command::SubmitSuccessor { case_id, .. }
        | Command::CommitHandoff { case_id, .. }
        | Command::SubmitRemedy { case_id, .. }
        | Command::ResolveRemedy { case_id, .. }
        | Command::AdvanceDisposition { case_id, .. }
        | Command::SettleEstateAsset { case_id, .. } => continuity
            .cases
            .get(case_id)
            .map(|case| case.organization_id.as_str()),
    }
}
