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
use oasis7_client_storage::machine_seal;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub(crate) const SELF_STARTER_GRANT_HELP: &str = "\
oasis7_game_client --self-dir <0700-dir> starter-status\n\
oasis7_game_client --self-dir <0700-dir> self-grant --operation <stable-id> --object <id> --action <WorldRule|BuildFactory|ScheduleRecipe|TransferMaterial> --limit <units> [--valid-ticks <N>]\n\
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
        || !offered.available_slots.iter().any(|s| s == slot_id)
        || !offered.offer.slots.contains_key(slot_id)
        || status.world_binding.as_ref() != Some(&offered.offer.world_binding)
    {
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

fn slot_rings(
    offer: &oasis7_agent_api::world_action::OrdinaryStarterOfferV1,
) -> BTreeMap<String, u32> {
    use oasis7_agent_api::world_action::ORDINARY_STARTER_RING_SLOTS;
    let mut ordered = offer.slots.keys().map(String::as_str).collect::<Vec<_>>();
    ordered.sort_by_key(|slot_id| canonical_slot_sort_key(slot_id));
    ordered
        .into_iter()
        .enumerate()
        .map(|(rank, slot_id)| {
            let ring = u32::try_from(rank / ORDINARY_STARTER_RING_SLOTS + 1).unwrap_or(1);
            (slot_id.to_owned(), ring)
        })
        .collect()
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
    entries.sort_by(|(a, _), (b, _)| a.cmp(b));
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

/// Builds the `ordinary_starter` projection block for `starter-status`, surfacing
/// rolling frontier ring progress, 300-tick pioneer lease metadata, and public micro-depots.
pub fn build_ordinary_starter_projection(
    status: &OrdinaryStarterStatusV1,
    site_environments: Option<&Value>,
) -> Value {
    let available_slots = enrich_ordinary_starter_slots(status, site_environments);
    let public_micro_depots = extract_public_micro_depots(site_environments);
    let active_offer = status
        .offers
        .values()
        .find(|o| o.blocker.is_none())
        .or_else(|| status.offers.values().next());
    let unlocked_ring = active_offer.map_or(0, |o| o.unlocked_ring);
    let total_rings = active_offer.map_or(0, |o| o.total_rings);
    let pioneer_lease_ticks = active_offer.map_or(0, |o| o.pioneer_lease_ticks);
    let lease_until_tick = status.claim.as_ref().and_then(|c| c.lease_until_tick);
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
    let mut slots = Vec::new();
    for (offer_id, offered) in &status.offers {
        if offered.blocker.is_some() {
            continue;
        }
        let rings = slot_rings(&offered.offer);
        for slot_id in &offered.available_slots {
            let Some(slot) = offered.offer.slots.get(slot_id) else {
                continue;
            };
            let ring = rings.get(slot_id).copied().unwrap_or(1);
            let site_env = env_items.and_then(|items| items.get(&slot.site_id));
            let biome_material = site_env.and_then(|e| e.get("material")).cloned();
            let chunk_coord = site_env.and_then(|e| e.get("chunk_coord")).cloned();
            let pos_cm = site_env.and_then(|e| e.get("pos_cm")).cloned();
            slots.push(json!({
                "offer_id": offer_id,
                "offer_revision": offered.offer.revision,
                "slot_id": slot.slot_id,
                "ring": ring,
                "unlocked_ring": offered.unlocked_ring,
                "total_rings": offered.total_rings,
                "pioneer_lease_ticks": offered.pioneer_lease_ticks,
                "site_id": slot.site_id,
                "factory_id": slot.factory_id,
                "factory_kind": offered.offer.factory_kind,
                "recipe_id": offered.offer.recipe_id,
                "location_id": slot.location_id,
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
        let participant =
            ParticipantClient::new(state.participant_config(test_loopback), seal.as_bytes())?;
        let owner_industry = participant.current_owner_industry(
            &state.participant_operation_id,
            &state.active_login_operation_id,
        )?;
        build_ordinary_starter_claim_action(
            &owner_industry.ordinary_starter,
            &owner_industry.owner.agent_id,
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
mod tests {
    use super::*;
    use crate::identity_client::MAX_SELF_GRANT_VALID_TICKS;
    use oasis7_agent_api::world_quote::builtin_factory_spec;

    fn sample_starter_status() -> OrdinaryStarterStatusV1 {
        let spec = builtin_factory_spec("factory.smelter.mk1", "factory.starter.1").unwrap();
        serde_json::from_value(json!({
            "world_binding": "bound-world",
            "eligible": true,
            "blocker": null,
            "owner_binding": "owner-1",
            "owner_generation": 7,
            "claim": null,
            "offers": {
                "offer.1": {
                    "offer": {
                        "offer_id": "offer.1",
                        "revision": 2,
                        "world_binding": "bound-world",
                        "supplier_agent_id": "supplier-1",
                        "profile_id": "ordinary-industrial-starter-v1",
                        "profile_revision": 1,
                        "factory_kind": "factory.smelter.mk1",
                        "recipe_id": "recipe.smelter.iron_ingot",
                        "input_batches": 2,
                        "materials": { "iron_ore": 8 },
                        "recipe_electricity": 16,
                        "dependency_digest": "recipe-digest",
                        "published_at": 3,
                        "slots": {
                            "slot.1": {
                                "slot_id": "slot.1",
                                "site_id": "site.homestead.1",
                                "factory_id": "factory.starter.1",
                                "location_id": "yard.1",
                                "location_anchor_revision": 1,
                                "site_authority_revision": 1,
                                "factory_profile": {
                                    "factory_id": "factory.starter.1",
                                    "tier": spec.tier,
                                    "recipe_slots": spec.recipe_slots,
                                    "tags": spec.tags
                                },
                                "construction_power_revision": 1,
                                "construction_electricity": 10
                            }
                        }
                    },
                    "offer_digest": "observed-digest-1",
                    "available_slots": ["slot.1"],
                    "supplier_materials": { "iron_ore": 64 },
                    "supplier_electricity": 208,
                    "blocker": null
                }
            }
        }))
        .unwrap()
    }

    #[test]
    fn starter_claim_builder_validates_eligibility_and_offer_slot_binding() {
        let status = sample_starter_status();
        let action = build_ordinary_starter_claim_action(
            &status,
            "agent-1",
            "offer.1",
            "slot.1",
            "req-claim-1",
        )
        .expect("eligible starter offer/slot must build claim action");
        match action {
            Action::WorldRule {
                actor_id,
                request_id,
                command: WorldRuleCommandV1::OrdinaryStarter { command },
            } => {
                assert_eq!(actor_id, "agent-1");
                assert_eq!(request_id, "req-claim-1");
                assert_eq!(
                    *command,
                    OrdinaryStarterCommandV1::Claim {
                        offer_id: "offer.1".into(),
                        offer_revision: 2,
                        slot_id: "slot.1".into(),
                        offer_digest: "observed-digest-1".into(),
                        owner_binding: "owner-1".into(),
                        owner_generation: 7,
                    }
                );
            }
            other => panic!("unexpected action: {other:?}"),
        }

        // Ineligible status rejected.
        let mut ineligible = status.clone();
        ineligible.eligible = false;
        assert_eq!(
            build_ordinary_starter_claim_action(
                &ineligible,
                "agent-1",
                "offer.1",
                "slot.1",
                "req-claim-2",
            )
            .unwrap_err(),
            "ordinary_starter_not_eligible"
        );

        // Top-level blocker rejected.
        let mut blocked = status.clone();
        blocked.blocker = Some("already_claimed".into());
        assert_eq!(
            build_ordinary_starter_claim_action(
                &blocked,
                "agent-1",
                "offer.1",
                "slot.1",
                "req-claim-3",
            )
            .unwrap_err(),
            "ordinary_starter_not_eligible"
        );

        // Missing offer rejected.
        assert_eq!(
            build_ordinary_starter_claim_action(
                &status,
                "agent-1",
                "offer.missing",
                "slot.1",
                "req-claim-4",
            )
            .unwrap_err(),
            "ordinary_starter_offer_missing"
        );

        // Stale / unavailable slot rejected.
        let mut stale = status.clone();
        stale
            .offers
            .get_mut("offer.1")
            .unwrap()
            .available_slots
            .clear();
        assert_eq!(
            build_ordinary_starter_claim_action(
                &stale,
                "agent-1",
                "offer.1",
                "slot.1",
                "req-claim-5",
            )
            .unwrap_err(),
            "ordinary_starter_offer_unavailable"
        );

        // World binding mismatch rejected.
        let mut wrong_world = status;
        wrong_world.world_binding = Some("other-world".into());
        assert_eq!(
            build_ordinary_starter_claim_action(
                &wrong_world,
                "agent-1",
                "offer.1",
                "slot.1",
                "req-claim-6",
            )
            .unwrap_err(),
            "ordinary_starter_offer_unavailable"
        );
    }

    #[test]
    fn enrich_ordinary_starter_slots_attaches_site_environment_biome_and_coords() {
        let status = sample_starter_status();
        // Exact nested shape returned by `Client::industry()`.
        let nested_industry_response = json!({
            "api_revision": 1,
            "industry": {
                "site_environments": {
                    "items": {
                        "site.homestead.1": {
                            "site_id": "site.homestead.1",
                            "material": "iron_ore",
                            "chunk_coord": { "x": 1, "y": -2, "z": 0 },
                            "pos_cm": { "x_cm": 1500, "y_cm": -1500, "z_cm": 0 }
                        }
                    },
                    "count": 1,
                    "truncated": false
                }
            }
        });
        let enriched = enrich_ordinary_starter_slots(&status, Some(&nested_industry_response));
        assert_eq!(enriched.len(), 1);
        assert_eq!(enriched[0]["offer_id"], "offer.1");
        assert_eq!(enriched[0]["slot_id"], "slot.1");
        assert_eq!(enriched[0]["site_id"], "site.homestead.1");
        assert_eq!(enriched[0]["material"], "iron_ore");
        assert_eq!(enriched[0]["chunk_coord"], json!({"x": 1, "y": -2, "z": 0}));
        assert_eq!(
            enriched[0]["pos_cm"],
            json!({"x_cm": 1500, "y_cm": -1500, "z_cm": 0})
        );
        assert_eq!(enriched[0]["electricity"]["total_electricity"], 26);

        // Missing site_environments still succeeds cleanly with null enrichment fields.
        let unenriched = enrich_ordinary_starter_slots(&status, None);
        assert_eq!(unenriched.len(), 1);
        assert!(unenriched[0]["material"].is_null());
        assert!(unenriched[0]["pos_cm"].is_null());
        assert_eq!(unenriched[0]["ring"], 1);
    }

    #[test]
    fn ordinary_starter_projection_surfaces_frontier_rings_lease_and_public_micro_depots() {
        let mut status = sample_starter_status();
        {
            let offered = status.offers.get_mut("offer.1").unwrap();
            offered.unlocked_ring = 2;
            offered.total_rings = 4;
            offered.pioneer_lease_ticks = 300;
            let tmpl = offered.offer.slots["slot.1"].clone();
            offered.offer.slots.clear();
            for idx in 1..=33 {
                let mut slot = tmpl.clone();
                slot.slot_id = format!("ordinary-starter-slot-{idx}");
                slot.site_id = format!("ordinary-starter-site-{idx}");
                slot.factory_id = format!("ordinary-starter-smelter-{idx}");
                offered.offer.slots.insert(slot.slot_id.clone(), slot);
            }
            offered.available_slots = vec![
                "ordinary-starter-slot-32".into(),
                "ordinary-starter-slot-33".into(),
            ];
        }
        status.claim = Some(
            serde_json::from_value(json!({
                "world_binding": "bound-world",
                "owner_binding": "owner-1",
                "owner_generation": 7,
                "agent_id": "agent-1",
                "offer_id": "offer.1",
                "offer_revision": 2,
                "offer_digest": "observed-digest-1",
                "slot_id": "ordinary-starter-slot-1",
                "site_id": "ordinary-starter-site-1",
                "factory_id": "ordinary-starter-smelter-1",
                "location_id": "yard.1",
                "profile_id": "ordinary-industrial-starter-v1",
                "profile_revision": 1,
                "recipe_id": "recipe.smelter.iron_ingot",
                "materials": { "iron_ore": 8 },
                "electricity": 26,
                "receipt": {
                    "receipt_key": "rk-1",
                    "request_id": "req-1",
                    "actor_id": "agent-1",
                    "command": {
                        "kind": "Claim",
                        "data": {
                            "offer_id": "offer.1",
                            "offer_revision": 2,
                            "slot_id": "ordinary-starter-slot-1",
                            "offer_digest": "observed-digest-1",
                            "owner_binding": "owner-1",
                            "owner_generation": 7
                        }
                    },
                    "committed_at": 15
                },
                "lease_until_tick": 315
            }))
            .unwrap(),
        );
        let site_envs = json!({
            "industry": {
                "site_environments": {
                    "items": {
                        "civic-micro-depot-0": {
                            "site_id": "civic-micro-depot-0",
                            "location_id": "yard.1",
                            "material": "metal",
                            "chunk_coord": { "x": 0, "y": 0, "z": 0 },
                            "pos_cm": { "x_cm": 500, "y_cm": 500, "z_cm": 0 },
                            "is_micro_depot": true
                        },
                        "ordinary-starter-site-33": {
                            "site_id": "ordinary-starter-site-33",
                            "location_id": "yard.1",
                            "material": "carbon",
                            "chunk_coord": { "x": 1, "y": 11, "z": 0 },
                            "is_micro_depot": false
                        }
                    }
                }
            }
        });
        let proj = build_ordinary_starter_projection(&status, Some(&site_envs));
        assert_eq!(proj["unlocked_ring"], 2);
        assert_eq!(proj["total_rings"], 4);
        assert_eq!(proj["pioneer_lease_ticks"], 300);
        assert_eq!(proj["lease_until_tick"], 315);
        assert_eq!(proj["available_slots"][0]["ring"], 1);
        assert_eq!(proj["available_slots"][1]["ring"], 2);
        assert_eq!(proj["available_slots"][1]["material"], "carbon");
        assert_eq!(proj["public_micro_depots"].as_array().unwrap().len(), 1);
        assert_eq!(
            proj["public_micro_depots"][0]["site_id"],
            "civic-micro-depot-0"
        );
        assert_eq!(proj["public_micro_depots"][0]["is_micro_depot"], true);
    }

    #[test]
    fn cached_starter_claim_reconciliation_matches_original_and_rejects_mismatch() {
        use oasis7_agent_api::world_cognition::{
            RuntimeCognitionBaseBindingV1, RuntimeCognitionCommitRequestV1,
            RuntimeCognitionResponseArtifactV1,
        };
        use oasis7_client_api::{
            world_service::{self as ws, WorldIdentity},
            world_service_correlation::derive_correlation,
            world_service_wire::{CognitionIntentV1, WorldServicePayloadV1},
        };

        let status = sample_starter_status();
        let original_action = build_ordinary_starter_claim_action(
            &status,
            "agent-1",
            "offer.1",
            "slot.1",
            "req-claim-1",
        )
        .unwrap();

        let make_cached = |action: Action| {
            let world = WorldIdentity {
                world_id: "w-1".into(),
                genesis_digest: format!("blake3:{}", "a".repeat(64)),
            };
            let cog_req = RuntimeCognitionCommitRequestV1 {
                agent_id: "agent-1".into(),
                agent_session_id: "sess-1".into(),
                agent_turn_id: "turn-1".into(),
                decision_request_id: "dec-1".into(),
                retry_seq: 1,
                transport_attempt: 1,
                request_digest: format!("blake3:{}", "1".repeat(64)),
                observation_digest: format!("blake3:{}", "2".repeat(64)),
                context_digest: format!("blake3:{}", "2".repeat(64)),
                capability_snapshot_hash: format!("blake3:{}", "4".repeat(64)),
                authority_context_hash: format!("blake3:{}", "5".repeat(64)),
                captured_base_binding: RuntimeCognitionBaseBindingV1 {
                    world_id: "w-1".into(),
                    branch_id: "main".into(),
                    finality_epoch: 0,
                    finality_block_hash: None,
                    finality_status: "pending".into(),
                    base_tick: 1,
                    base_world_hash: format!("blake3:{}", "6".repeat(64)),
                    reorg_epoch: 0,
                    runtime_manifest_hash: format!("blake3:{}", "7".repeat(64)),
                },
            };
            let mut response_artifact = RuntimeCognitionResponseArtifactV1 {
                schema_version: 1,
                context_discriminator: RuntimeCognitionResponseArtifactV1::CONTEXT_DISCRIMINATOR
                    .into(),
                context_version: 1,
                agent_session_id: cog_req.agent_session_id.clone(),
                agent_turn_id: cog_req.agent_turn_id.clone(),
                decision_request_id: cog_req.decision_request_id.clone(),
                retry_seq: 1,
                transport_attempt: 1,
                request_digest: cog_req.request_digest.clone(),
                response_digest: format!("blake3:{}", "8".repeat(64)),
                artifact_digest: String::new(),
            };
            response_artifact.refresh_artifact_digest();
            let signed_payload = WorldServicePayloadV1::Cognition(
                ws::sign_read_request(
                    "cognition",
                    CognitionIntentV1 {
                        request: cog_req,
                        action,
                        response_artifact,
                        delegation_generation: 1,
                        causal_proposal: None,
                        task_fence: None,
                    },
                    &hex::encode([7u8; 32]),
                )
                .unwrap(),
            );
            ws::SubmitIntentRequest {
                contract_version: 1,
                correlation: derive_correlation(world, &signed_payload).unwrap(),
                deadline_unix_ms: None,
                signed_payload,
            }
        };

        let cached = make_cached(original_action.clone());
        // Retry with matching (agent, offer, slot, request_id) reconciles cleanly
        // even when fresh owner status would now reject as already claimed.
        let reconciled = match_cached_starter_claim_action(
            &cached,
            "agent-1",
            "offer.1",
            "slot.1",
            "req-claim-1",
        )
        .expect("matching cached starter-claim must reconcile");
        assert_eq!(reconciled, original_action);

        // Mismatched offer, slot, request_id, or agent must fail closed.
        assert!(
            match_cached_starter_claim_action(
                &cached,
                "agent-1",
                "offer.2",
                "slot.1",
                "req-claim-1",
            )
            .is_err()
        );
        assert!(
            match_cached_starter_claim_action(
                &cached,
                "agent-1",
                "offer.1",
                "slot.2",
                "req-claim-1",
            )
            .is_err()
        );
        assert!(
            match_cached_starter_claim_action(
                &cached,
                "agent-1",
                "offer.1",
                "slot.1",
                "req-claim-other",
            )
            .is_err()
        );
        assert!(
            match_cached_starter_claim_action(
                &cached,
                "agent-other",
                "offer.1",
                "slot.1",
                "req-claim-1",
            )
            .is_err()
        );

        // Non-starter cached action must fail closed.
        let cached_move = make_cached(Action::MoveAgent {
            agent_id: "agent-1".into(),
            to: oasis7_agent_api::world_action::GeoPos::new(1, 2, 3),
        });
        assert!(
            match_cached_starter_claim_action(
                &cached_move,
                "agent-1",
                "offer.1",
                "slot.1",
                "req-claim-1",
            )
            .is_err()
        );
    }

    #[test]
    fn self_grant_param_validation_enforces_allowlist_and_bounds() {
        for action in [
            "WorldRule",
            "BuildFactory",
            "ScheduleRecipe",
            "TransferMaterial",
        ] {
            let (grant_id, period_id) =
                validate_self_grant_params("op-grant-1", "factory.1", action, 250, 1000)
                    .expect("allowlisted action must succeed");
            assert_eq!(grant_id, "self-grant-op-grant-1");
            assert_eq!(period_id, "self-period-op-grant-1");
        }
        assert!(
            validate_self_grant_params("op-grant-1", "factory.1", "MoveAgent", 250, 1000).is_err()
        );
        assert!(
            validate_self_grant_params("op-grant-1", "factory.1", "BuildFactory", 0, 1000).is_err()
        );
        assert!(
            validate_self_grant_params("op-grant-1", "factory.1", "BuildFactory", 10, 0).is_err()
        );
        assert!(
            validate_self_grant_params(
                "op-grant-1",
                "factory.1",
                "BuildFactory",
                10,
                MAX_SELF_GRANT_VALID_TICKS + 1,
            )
            .is_err()
        );
    }

    #[test]
    fn commands_run_rejects_self_starter_and_grant_outside_self_dir() {
        for mode in ["--config", "--executor-config"] {
            for cmd in ["starter-status", "self-grant", "starter-claim"] {
                let err = crate::commands::run(vec![
                    mode.to_owned(),
                    "/tmp/nonexistent.json".to_owned(),
                    cmd.to_owned(),
                ])
                .unwrap_err();
                assert!(
                    err.contains("require --self-dir"),
                    "expected --self-dir enforcement for {mode} {cmd}, got: {err}"
                );
            }
        }
    }
}
