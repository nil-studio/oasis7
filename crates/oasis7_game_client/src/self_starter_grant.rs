//! Self-owned (`--self-dir` only) starter status, bounded native delegation grant,
//! and ordinary starter claim primitives. Strictly excluded from human-delegated
//! `broker-call` and `NativeTaskTool` surfaces.

use super::{
    Client, ParticipantClient, ensure_valid_self_session_locked, open_locked_self_state, poll,
};
use crate::identity_client::{DEFAULT_SELF_GRANT_VALID_TICKS, validate_self_grant_params};
use oasis7_agent_api::world_action::{
    Action, OrdinaryStarterCommandV1, OrdinaryStarterStatusV1, WorldRuleCommandV1,
};
use oasis7_agent_api::world_quote::{
    ORDINARY_STARTER_PARCEL_FACILITY_ROLES, ordinary_starter_parcel_facility_id,
    ordinary_starter_slot_index,
};
use oasis7_client_storage::machine_seal;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub(crate) const SELF_STARTER_GRANT_HELP: &str = "\
oasis7_game_client --self-dir <0700-dir> starter-status\n\
oasis7_game_client --self-dir <0700-dir> self-grant --operation <stable-id> --object <id> --action <WorldRule|MoveAgent|BuildFactory|ScheduleRecipe|TransferMaterial|SiteBeacon> --limit <units> [--valid-ticks <N>]\n\
oasis7_game_client --self-dir <0700-dir> starter-claim --context <prepare-id> --offer <offer-id> --slot <slot-id> --request-id <stable-id>";

/// Explicit request parameters for `self-grant`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelfGrantRequest {
    pub state_dir: PathBuf,
    pub operation: String,
    pub object: String,
    pub action: String,
    pub limit: u64,
    pub valid_ticks: u64,
}

/// Explicit request parameters for `starter-claim`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelfStarterClaimRequest {
    pub state_dir: PathBuf,
    pub context: String,
    pub offer: String,
    pub slot: String,
    pub request_id: String,
}

/// Validates an authenticated [`OrdinaryStarterStatusV1`] observation and builds
/// the exact `Action::WorldRule { OrdinaryStarterCommandV1::Claim }` payload,
/// mirroring `oasis7_browser_game_client::ordinary_starter::claim`.
pub fn build_ordinary_starter_claim_action(
    status: &OrdinaryStarterStatusV1,
    agent_id: &str,
    offer_id: &str,
    slot_id: &str,
    request_id: &str,
) -> Result<Action, String> {
    if !status.eligible
        || status.blocker.is_some()
        || status.claim.is_some()
        || agent_id.trim().is_empty()
        || agent_id.len() > 128
        || request_id.trim().is_empty()
        || request_id.len() > 128
        || request_id.trim() != request_id
        || status
            .owner_generation
            .is_none_or(|generation| generation == 0)
        || status
            .owner_binding
            .as_ref()
            .is_none_or(|owner| owner.trim().is_empty())
    {
        return Err("ordinary_starter_not_eligible".into());
    }
    let offered = status
        .offers
        .get(offer_id)
        .ok_or("ordinary_starter_offer_missing")?;
    if offered.blocker.is_some()
        || !offered.offer.slots.contains_key(slot_id)
        || status.world_binding.as_ref() != Some(&offered.offer.world_binding)
    {
        return Err("ordinary_starter_offer_unavailable".into());
    }
    if !offered.available_slots.iter().any(|s| s == slot_id) {
        if offered.unlocked_ring > 0
            && slot_rings(&offered.offer)
                .get(slot_id)
                .is_some_and(|&ring| ring > offered.unlocked_ring)
        {
            return Err("ordinary_starter_ring_locked".into());
        }
        return Err("ordinary_starter_offer_unavailable".into());
    }
    Ok(Action::WorldRule {
        actor_id: agent_id.to_owned(),
        request_id: request_id.to_owned(),
        command: WorldRuleCommandV1::OrdinaryStarter {
            command: Box::new(OrdinaryStarterCommandV1::Claim {
                offer_id: offer_id.to_owned(),
                offer_revision: offered.offer.revision,
                slot_id: slot_id.to_owned(),
                offer_digest: offered.offer_digest.clone(),
                owner_binding: status
                    .owner_binding
                    .clone()
                    .ok_or("ordinary_starter_owner_missing")?,
                owner_generation: status
                    .owner_generation
                    .ok_or("ordinary_starter_owner_missing")?,
            }),
        },
    })
}

fn extract_ordinary_starter_status(value: &Value) -> Option<OrdinaryStarterStatusV1> {
    value
        .get("world_rule_status")
        .and_then(|v| v.get("ordinary_starter"))
        .or_else(|| {
            value
                .get("industry")
                .and_then(|v| v.get("world_rule_status"))
                .and_then(|v| v.get("ordinary_starter"))
        })
        .and_then(|v| serde_json::from_value(v.clone()).ok())
}

fn extract_site_environments(value: &Value) -> Option<&Value> {
    value
        .get("industry")
        .and_then(|v| v.get("site_environments"))
        .or_else(|| value.get("site_environments"))
        .or_else(|| value.get("items").map(|_| value))
}

/// Validates a cached `ClientStateKind::Action` original for `starter-claim`
/// retry reconciliation. Fails closed if the cached original is not a matching
/// `OrdinaryStarterCommandV1::Claim` for `(agent_id, offer_id, slot_id, request_id)`.
pub fn match_cached_starter_claim_action(
    cached: &oasis7_client_api::world_service::SubmitIntentRequest<
        oasis7_client_api::world_service_wire::WorldServicePayloadV1,
    >,
    agent_id: &str,
    offer_id: &str,
    slot_id: &str,
    request_id: &str,
) -> Result<Action, String> {
    let oasis7_client_api::world_service_wire::WorldServicePayloadV1::Cognition(signed) =
        &cached.signed_payload
    else {
        return Err("context already has a non-action original; query its result".into());
    };
    match &signed.request.action {
        Action::WorldRule {
            actor_id,
            request_id: cached_request_id,
            command: WorldRuleCommandV1::OrdinaryStarter { command },
        } => match command.as_ref() {
            OrdinaryStarterCommandV1::Claim {
                offer_id: cached_offer_id,
                slot_id: cached_slot_id,
                ..
            } if actor_id == agent_id
                && cached_offer_id == offer_id
                && cached_slot_id == slot_id
                && cached_request_id == request_id =>
            {
                Ok(signed.request.action.clone())
            }
            _ => Err(
                "context already has a different original starter-claim action; query its result"
                    .into(),
            ),
        },
        _ => Err("context already has a different original action; query its result".into()),
    }
}

fn canonical_slot_sort_key(slot_id: &str) -> (u8, u64, &str) {
    if let Some((_, suffix)) = slot_id.rsplit_once('-')
        && !suffix.is_empty()
        && suffix.bytes().all(|b| b.is_ascii_digit())
        && let Ok(index) = suffix.parse::<u64>()
    {
        return (0, index, slot_id);
    }
    (1, 0, slot_id)
}

fn canonical_offer_sort_key(offer_id: &str) -> (u8, u32, &str) {
    if let Some(ring) = oasis7_agent_api::world_action::ordinary_starter_offer_ring_index(offer_id)
    {
        return (0, ring, offer_id);
    }
    (1, 0, offer_id)
}

fn slot_rings(
    offer: &oasis7_agent_api::world_action::OrdinaryStarterOfferV1,
) -> BTreeMap<String, u32> {
    use oasis7_agent_api::world_action::{
        ORDINARY_STARTER_RING_SLOTS, ordinary_starter_offer_ring_index,
        ordinary_starter_unbounded_parcel_ring,
    };
    let offer_ring = ordinary_starter_offer_ring_index(&offer.offer_id);
    let mut ordered = offer.slots.keys().map(String::as_str).collect::<Vec<_>>();
    ordered.sort_by_key(|slot_id| canonical_slot_sort_key(slot_id));
    ordered
        .into_iter()
        .enumerate()
        .map(|(rank, slot_id)| {
            let ring = if offer_ring.is_some_and(|r| r >= 2) {
                ordinary_starter_slot_index(slot_id)
                    .and_then(ordinary_starter_unbounded_parcel_ring)
                    .or(offer_ring)
                    .unwrap_or(1)
            } else {
                u32::try_from(rank / ORDINARY_STARTER_RING_SLOTS + 1).unwrap_or(1)
            };
            (slot_id.to_owned(), ring)
        })
        .collect()
}

fn summarize_frontier_ring_progress(status: &OrdinaryStarterStatusV1) -> (u32, u32, u64) {
    use oasis7_agent_api::world_action::{
        ORDINARY_STARTER_UNLOCK_THRESHOLD, ordinary_starter_offer_ring_index,
        ordinary_starter_unbounded_parcel_ring,
    };
    let mut by_ring = BTreeMap::new();
    for (offer_id, offered) in &status.offers {
        if let Some(ring) = ordinary_starter_offer_ring_index(offer_id) {
            by_ring.insert(ring, offered);
        }
    }
    let active_offer = by_ring
        .values()
        .copied()
        .find(|o| o.blocker.is_none() && !o.available_slots.is_empty())
        .or_else(|| status.offers.values().find(|o| o.blocker.is_none()))
        .or_else(|| status.offers.values().next());
    let pioneer_lease_ticks = active_offer.map_or(0, |o| o.pioneer_lease_ticks);
    let Some((&max_ring, _)) = by_ring.last_key_value() else {
        return (
            active_offer.map_or(0, |o| o.unlocked_ring),
            active_offer.map_or(0, |o| o.total_rings),
            pioneer_lease_ticks,
        );
    };
    if max_ring <= 1 && by_ring.get(&1).is_some_and(|o| o.total_rings > 1) {
        return (
            active_offer.map_or(0, |o| o.unlocked_ring),
            active_offer.map_or(0, |o| o.total_rings),
            pioneer_lease_ticks,
        );
    }
    let mut unlocked_ring = 1_u32;
    if let Some(claim) = &status.claim {
        let claimed_ring = ordinary_starter_offer_ring_index(&claim.offer_id)
            .or_else(|| {
                ordinary_starter_slot_index(&claim.slot_id)
                    .and_then(ordinary_starter_unbounded_parcel_ring)
            })
            .unwrap_or(1);
        unlocked_ring = unlocked_ring.max(claimed_ring.min(max_ring));
    }
    for (&ring, offered) in &by_ring {
        if offered.available_slots.len() < offered.offer.slots.len() {
            unlocked_ring = unlocked_ring.max(ring);
        }
    }
    while unlocked_ring < max_ring {
        let ready_in_unlocked: usize = (1..=unlocked_ring)
            .map(|r| {
                by_ring
                    .get(&r)
                    .filter(|o| o.blocker.is_none())
                    .map_or(0, |o| o.available_slots.len())
            })
            .sum();
        if ready_in_unlocked < ORDINARY_STARTER_UNLOCK_THRESHOLD {
            unlocked_ring = unlocked_ring.saturating_add(1);
        } else {
            break;
        }
    }
    (unlocked_ring, max_ring, pioneer_lease_ticks)
}

/// Extracts public micro-depot sites (`is_micro_depot == true`) from `site_environments`,
/// sorted deterministically by `site_id` so newly arrived pioneers can locate Ring-0 trade hubs.
pub fn extract_public_micro_depots(site_environments: Option<&Value>) -> Vec<Value> {
    let Some(env_items) = site_environments
        .and_then(extract_site_environments)
        .and_then(|v| v.get("items"))
        .and_then(Value::as_object)
    else {
        return Vec::new();
    };
    let mut entries = env_items
        .iter()
        .filter(|(_, entry)| entry.get("is_micro_depot").and_then(Value::as_bool) == Some(true))
        .collect::<Vec<_>>();
    entries.sort_by_key(|(a, _)| *a);
    entries
        .into_iter()
        .map(|(key, entry)| {
            let site_id = entry
                .get("site_id")
                .and_then(Value::as_str)
                .unwrap_or(key.as_str());
            json!({
                "site_id": site_id,
                "location_id": entry.get("location_id").cloned().unwrap_or(Value::Null),
                "material": entry.get("material").cloned().unwrap_or(Value::Null),
                "chunk_coord": entry.get("chunk_coord").cloned().unwrap_or(Value::Null),
                "pos_cm": entry.get("pos_cm").cloned().unwrap_or(Value::Null),
                "is_micro_depot": true,
            })
        })
        .collect()
}

/// Maps canonical per-parcel ordinary-starter facility roles (`smelter`, `rad_power`,
/// `miner`, `thermal_power`, `assembler`) to their deterministic `factory_id` and `factory_kind`.
pub fn parcel_facilities_for_slot(slot_id: &str) -> Option<Value> {
    let index = ordinary_starter_slot_index(slot_id)?;
    let mut facilities = serde_json::Map::new();
    for &(role, factory_kind) in ORDINARY_STARTER_PARCEL_FACILITY_ROLES {
        facilities.insert(
            role.replace('-', "_"),
            json!({
                "role": role,
                "factory_id": ordinary_starter_parcel_facility_id(role, index),
                "factory_kind": factory_kind,
            }),
        );
    }
    Some(Value::Object(facilities))
}

/// Builds the `ordinary_starter` projection block for `starter-status`, surfacing
/// rolling frontier ring progress, 300-tick pioneer lease metadata, and public micro-depots.
pub fn build_ordinary_starter_projection(
    status: &OrdinaryStarterStatusV1,
    site_environments: Option<&Value>,
) -> Value {
    let available_slots = enrich_ordinary_starter_slots(status, site_environments);
    let public_micro_depots = extract_public_micro_depots(site_environments);
    let (unlocked_ring, total_rings, pioneer_lease_ticks) =
        summarize_frontier_ring_progress(status);
    let lease_until_tick = status.claim.as_ref().and_then(|c| c.lease_until_tick);
    let parcel_facilities = status
        .claim
        .as_ref()
        .and_then(|c| parcel_facilities_for_slot(&c.slot_id));
    json!({
        "world_binding": status.world_binding,
        "eligible": status.eligible,
        "blocker": status.blocker,
        "owner_binding": status.owner_binding,
        "owner_generation": status.owner_generation,
        "unlocked_ring": unlocked_ring,
        "total_rings": total_rings,
        "pioneer_lease_ticks": pioneer_lease_ticks,
        "lease_until_tick": lease_until_tick,
        "claim": status.claim,
        "parcel_facilities": parcel_facilities,
        "available_slots": available_slots,
        "public_micro_depots": public_micro_depots,
        "offers": status.offers,
    })
}

/// Enriches available ordinary starter slots with `site_environments` biome
/// (`material`), `chunk_coord`, derived `pos_cm`, and frontier `ring` metadata.
pub fn enrich_ordinary_starter_slots(
    status: &OrdinaryStarterStatusV1,
    site_environments: Option<&Value>,
) -> Vec<Value> {
    let env_items = site_environments
        .and_then(extract_site_environments)
        .and_then(|v| v.get("items"))
        .and_then(Value::as_object);
    let (agg_unlocked_ring, agg_total_rings, _) = summarize_frontier_ring_progress(status);
    let multi_ring_frontier = status
        .offers
        .keys()
        .filter_map(|id| oasis7_agent_api::world_action::ordinary_starter_offer_ring_index(id))
        .any(|r| r >= 2);
    let mut ordered_offers = status.offers.iter().collect::<Vec<_>>();
    ordered_offers.sort_by_key(|(offer_id, _)| canonical_offer_sort_key(offer_id));
    let mut slots = Vec::new();
    for (offer_id, offered) in ordered_offers {
        if offered.blocker.is_some() {
            continue;
        }
        let rings = slot_rings(&offered.offer);
        let mut ordered_slots = offered
            .available_slots
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>();
        ordered_slots.sort_by_key(|slot_id| canonical_slot_sort_key(slot_id));
        for slot_id in ordered_slots {
            let Some(slot) = offered.offer.slots.get(slot_id) else {
                continue;
            };
            let ring = rings.get(slot_id).copied().unwrap_or(1);
            let (unlocked_ring, total_rings) = if multi_ring_frontier {
                (agg_unlocked_ring, agg_total_rings)
            } else {
                (offered.unlocked_ring, offered.total_rings)
            };
            let site_env = env_items.and_then(|items| items.get(&slot.site_id));
            let biome_material = site_env.and_then(|e| e.get("material")).cloned();
            let chunk_coord = site_env.and_then(|e| e.get("chunk_coord")).cloned();
            let pos_cm = site_env.and_then(|e| e.get("pos_cm")).cloned();
            slots.push(json!({
                "offer_id": offer_id,
                "offer_revision": offered.offer.revision,
                "slot_id": slot.slot_id,
                "ring": ring,
                "unlocked_ring": unlocked_ring,
                "total_rings": total_rings,
                "pioneer_lease_ticks": offered.pioneer_lease_ticks,
                "site_id": slot.site_id,
                "factory_id": slot.factory_id,
                "factory_kind": offered.offer.factory_kind,
                "recipe_id": offered.offer.recipe_id,
                "location_id": slot.location_id,
                "parcel_facilities": parcel_facilities_for_slot(&slot.slot_id),
                "materials": offered.offer.materials,
                "electricity": {
                    "construction_electricity": slot.construction_electricity,
                    "recipe_electricity": offered.offer.recipe_electricity,
                    "total_electricity": slot
                        .construction_electricity
                        .saturating_add(offered.offer.recipe_electricity),
                },
                "material": biome_material,
                "chunk_coord": chunk_coord,
                "pos_cm": pos_cm,
                "site_environment": site_env.cloned(),
            }));
        }
    }
    slots
}

/// Pure read-only status query combining canonical `starter_eligibility` (OC),
/// owner view `ordinary_starter` status, and `site_environments` slot enrichment.
pub fn self_starter_status(state_dir: &Path) -> Result<Value, String> {
    self_starter_status_inner(state_dir, false)
}

fn self_starter_status_inner(state_dir: &Path, test_loopback: bool) -> Result<Value, String> {
    let seal = machine_seal::load_existing(state_dir)?;
    let (orchestration, _lock, mut state) =
        open_locked_self_state(state_dir, &seal, test_loopback, false)?;
    ensure_valid_self_session_locked(state_dir, &orchestration, &mut state, &seal, test_loopback)?;
    let participant =
        ParticipantClient::new(state.participant_config(test_loopback), seal.as_bytes())?;
    let starter_oc = participant.starter_eligibility(
        &state.participant_operation_id,
        &state.active_login_operation_id,
    )?;
    let owner_industry = participant.current_owner_industry(
        &state.participant_operation_id,
        &state.active_login_operation_id,
    )?;
    let site_environments = Client::from_authenticated_config(
        state.executor_device_config(test_loopback),
        seal.as_bytes(),
    )
    .ok()
    .and_then(|client| client.industry().ok())
    .and_then(|ind| {
        ind.get("industry")
            .and_then(|v| v.get("site_environments"))
            .or_else(|| ind.get("site_environments"))
            .cloned()
    });
    let ordinary_starter = build_ordinary_starter_projection(
        &owner_industry.ordinary_starter,
        site_environments.as_ref(),
    );
    Ok(json!({
        "api_revision": 1,
        "agent_id": owner_industry.owner.agent_id,
        "logical_tick": owner_industry.logical_tick,
        "starter_oc": {
            "status": starter_oc["eligibility"]["status"],
            "blocker": starter_oc["eligibility"]["blocker"],
            "eligibility": starter_oc["eligibility"],
            "commit": starter_oc["commit"],
        },
        "ordinary_starter": ordinary_starter,
    }))
}

/// Explicitly signs and submits a bounded native delegation grant using the
/// agent's own local `Owner` vault. Idempotent by `request.operation`.
pub fn self_grant(request: SelfGrantRequest) -> Result<Value, String> {
    self_grant_inner(request, false)
}

fn self_grant_inner(request: SelfGrantRequest, test_loopback: bool) -> Result<Value, String> {
    let (grant_id, period_id) = validate_self_grant_params(
        &request.operation,
        &request.object,
        &request.action,
        request.limit,
        request.valid_ticks,
    )?;
    let seal = machine_seal::load_existing(&request.state_dir)?;
    let (orchestration, _lock, mut state) =
        open_locked_self_state(&request.state_dir, &seal, test_loopback, false)?;
    ensure_valid_self_session_locked(
        &request.state_dir,
        &orchestration,
        &mut state,
        &seal,
        test_loopback,
    )?;
    let participant =
        ParticipantClient::new(state.participant_config(test_loopback), seal.as_bytes())?;
    let progress = poll::poll_pending_self_goal(poll::SelfPollBudget::self_goal_default(), || {
        participant.install_native_delegation(
            &state.participant_operation_id,
            &state.active_login_operation_id,
            &request.operation,
            &request.object,
            &request.action,
            request.limit,
            request.valid_ticks,
        )
    })?;
    Ok(json!({
        "api_revision": 1,
        "stage": progress.stage,
        "operation_id": progress.operation_id,
        "state": progress.state,
        "next_action": progress.next_action,
        "grant_id": grant_id,
        "period_id": period_id,
        "object_id": request.object,
        "action_kind": request.action,
        "limit_units": request.limit,
        "valid_ticks": request.valid_ticks,
        "resource_scope": progress.resource_scope,
        "payload_digest": progress.payload_digest,
        "canonical_commit": progress.canonical_commit,
        "receipt_ref": progress.receipt_ref,
    }))
}

/// Reads authenticated `ordinary_starter` status from owner view, validates
/// eligibility and offer/slot binding, constructs `OrdinaryStarterCommandV1::Claim`,
/// and submits it through the signed task-context `world_rule` commit path.
pub fn self_starter_claim(request: SelfStarterClaimRequest) -> Result<Value, String> {
    self_starter_claim_inner(request, false)
}

fn self_starter_claim_inner(
    request: SelfStarterClaimRequest,
    test_loopback: bool,
) -> Result<Value, String> {
    if request.context.trim().is_empty()
        || request.context.len() > 256
        || request.context.chars().any(char::is_control)
    {
        return Err("invalid --context identifier".into());
    }
    let seal = machine_seal::load_existing(&request.state_dir)?;
    let (orchestration, _lock, mut state) =
        open_locked_self_state(&request.state_dir, &seal, test_loopback, false)?;
    ensure_valid_self_session_locked(
        &request.state_dir,
        &orchestration,
        &mut state,
        &seal,
        test_loopback,
    )?;
    let client = Client::from_authenticated_config(
        state.executor_device_config(test_loopback),
        seal.as_bytes(),
    )?;
    let action = if let Some(cached) = client.cached_intent(
        crate::operation_store::ClientStateKind::Action,
        &request.context,
    )? {
        match_cached_starter_claim_action(
            &cached,
            &client.agent,
            &request.offer,
            &request.slot,
            &request.request_id,
        )?
    } else {
        let (ordinary_starter, actor_id) = match client
            .industry()
            .ok()
            .and_then(|ind| extract_ordinary_starter_status(&ind))
            .filter(|status| {
                status.owner_binding.as_deref() == Some(state.active_fence.owner_binding.as_str())
                    && status.owner_generation == Some(state.active_fence.owner_generation.0)
            }) {
            Some(status) => (status, client.agent.clone()),
            None => {
                let participant = ParticipantClient::new(
                    state.participant_config(test_loopback),
                    seal.as_bytes(),
                )?;
                let owner_industry = participant.current_owner_industry(
                    &state.participant_operation_id,
                    &state.active_login_operation_id,
                )?;
                (
                    owner_industry.ordinary_starter,
                    owner_industry.owner.agent_id,
                )
            }
        };
        build_ordinary_starter_claim_action(
            &ordinary_starter,
            &actor_id,
            &request.offer,
            &request.slot,
            &request.request_id,
        )?
    };
    let response = client.submit_action(&request.context, action)?;
    serde_json::to_value(response).map_err(|_| "starter-claim response encoding failed".into())
}

fn parse_option_pairs<'a>(
    args: &'a [String],
    allowed: &[&str],
) -> Result<BTreeMap<&'a str, &'a str>, String> {
    if !args.len().is_multiple_of(2) {
        return Err("options require a value".into());
    }
    let mut opts = BTreeMap::new();
    for pair in args.chunks_exact(2) {
        let key = pair[0].as_str();
        if !allowed.contains(&key) || opts.insert(key, pair[1].as_str()).is_some() {
            return Err("unsupported or duplicate option".into());
        }
    }
    Ok(opts)
}

/// Dispatches `starter-status | self-grant | starter-claim` when invoked with
/// the command first (`<cmd> --self-dir <dir> ...`).
pub(crate) fn run_self_starter_grant_command(args: &[String]) -> Result<(), String> {
    let command = args
        .first()
        .map(String::as_str)
        .ok_or(SELF_STARTER_GRANT_HELP)?;
    let mut state_dir: Option<PathBuf> = None;
    let mut rest = Vec::with_capacity(args.len());
    rest.push(command.to_owned());
    let tail = &args[1..];
    if !tail.len().is_multiple_of(2) {
        return Err("options require a value".into());
    }
    for pair in tail.chunks_exact(2) {
        if pair[0] == "--self-dir" {
            if state_dir.is_some() {
                return Err("duplicate --self-dir option".into());
            }
            state_dir = Some(PathBuf::from(&pair[1]));
        } else {
            rest.push(pair[0].clone());
            rest.push(pair[1].clone());
        }
    }
    let dir = state_dir.ok_or("missing --self-dir")?;
    run_self_starter_grant_command_with_dir(&dir, &rest)
}

/// Dispatches `starter-status | self-grant | starter-claim` when `--self-dir <dir>`
/// has already been extracted (`--self-dir <dir> <cmd> ...`).
pub(crate) fn run_self_starter_grant_command_with_dir(
    state_dir: &Path,
    args: &[String],
) -> Result<(), String> {
    let command = args
        .first()
        .map(String::as_str)
        .ok_or(SELF_STARTER_GRANT_HELP)?;
    match command {
        "starter-status" => {
            if args.len() != 1 {
                return Err("starter-status does not accept extra options".into());
            }
            let result = self_starter_status(state_dir)?;
            crate::device_client::print(&result)
        }
        "self-grant" => {
            let opts = parse_option_pairs(
                &args[1..],
                &[
                    "--operation",
                    "--object",
                    "--action",
                    "--limit",
                    "--valid-ticks",
                ],
            )?;
            let required = |key: &str| {
                opts.get(key)
                    .copied()
                    .ok_or_else(|| format!("missing {key}"))
            };
            let limit = required("--limit")?
                .parse::<u64>()
                .map_err(|_| "invalid --limit (expected positive u64)")?;
            let valid_ticks = match opts.get("--valid-ticks").copied() {
                Some(raw) => raw
                    .parse::<u64>()
                    .map_err(|_| "invalid --valid-ticks (expected positive u64)")?,
                None => DEFAULT_SELF_GRANT_VALID_TICKS,
            };
            let request = SelfGrantRequest {
                state_dir: state_dir.to_path_buf(),
                operation: required("--operation")?.to_owned(),
                object: required("--object")?.to_owned(),
                action: required("--action")?.to_owned(),
                limit,
                valid_ticks,
            };
            let result = self_grant(request)?;
            crate::device_client::print(&result)
        }
        "starter-claim" => {
            let opts = parse_option_pairs(
                &args[1..],
                &["--context", "--offer", "--slot", "--request-id"],
            )?;
            let required = |key: &str| {
                opts.get(key)
                    .copied()
                    .ok_or_else(|| format!("missing {key}"))
            };
            let request = SelfStarterClaimRequest {
                state_dir: state_dir.to_path_buf(),
                context: required("--context")?.to_owned(),
                offer: required("--offer")?.to_owned(),
                slot: required("--slot")?.to_owned(),
                request_id: required("--request-id")?.to_owned(),
            };
            let result = self_starter_claim(request)?;
            crate::device_client::print(&result)
        }
        _ => Err(SELF_STARTER_GRANT_HELP.into()),
    }
}

#[cfg(test)]
#[path = "self_starter_grant_tests.rs"]
mod tests;
