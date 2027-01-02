use oasis7_agent_api::world_action::{
    GeoPos, HandoffMode, STARTER_CAUSAL_HANDOFF_PROFILE_ID, StarterBootstrapLedgerMode,
};
use oasis7_agent_api::{MaterialDefaultPriority, MaterialTransportLossClass};

use crate::world::pure_helpers::MATERIAL_TRANSFER_MAX_INFLIGHT;
use crate::*;
use oasis7_agent_api::{FactoryProfileV1, MaterialProfileV1};
use std::collections::BTreeMap;

const OWNER: &str = "agent-owner";
const DELEGATE: &str = "agent-delegate";
const INTRUDER: &str = "agent-intruder";
const STARTER_LOC: &str = "loc-starter";
const REMOTE_LOC: &str = "loc-remote";
const SITE_SMELTER: &str = "site-smelter";
const SITE_ASSEMBLER: &str = "site-assembler";
const SITE_REMOTE: &str = "site-remote";
const IRON_INGOT: &str = "iron_ingot";

fn starter_colocated_state() -> WorldState {
    let mut state = WorldState {
        time: 10,
        ..WorldState::default()
    };
    for agent_id in [OWNER, DELEGATE, INTRUDER] {
        state.agents.insert(
            agent_id.into(),
            AgentCell::new(AgentState::new(agent_id, GeoPos::new(0, 0, 0)), 1),
        );
    }
    for location_id in [STARTER_LOC, REMOTE_LOC] {
        state.location_anchors.insert(
            location_id.into(),
            LocationAnchorV1 {
                location_id: location_id.into(),
                active: true,
                authority_revision: 1,
                effective_at: 0,
            },
        );
    }
    for (agent_id, location_id) in [
        (OWNER, STARTER_LOC),
        (DELEGATE, STARTER_LOC),
        (INTRUDER, STARTER_LOC),
    ] {
        state.agent_location_authorities.insert(
            agent_id.into(),
            AgentLocationAuthorityV1 {
                agent_id: agent_id.into(),
                location_id: location_id.into(),
                active: true,
                authority_revision: 1,
                effective_at: 0,
            },
        );
    }
    for (site_id, location_id, owner_id) in [
        (SITE_SMELTER, STARTER_LOC, OWNER),
        (SITE_ASSEMBLER, STARTER_LOC, OWNER),
        (SITE_REMOTE, REMOTE_LOC, OWNER),
    ] {
        state.factory_site_authorities.insert(
            site_id.into(),
            FactorySiteAuthorityV1 {
                site_id: site_id.into(),
                location_id: location_id.into(),
                owner_agent_id: owner_id.into(),
                authorized_agent_ids: vec![DELEGATE.into()],
                chunk_ready: true,
                active: true,
                authority_revision: 1,
                registered_at: 0,
            },
        );
    }
    state.material_profiles.insert(
        IRON_INGOT.into(),
        MaterialProfileV1 {
            kind: IRON_INGOT.into(),
            tier: 1,
            category: "refined_metal".into(),
            stack_limit: 50,
            transport_loss_class: MaterialTransportLossClass::Medium,
            decay_bps_per_tick: 0,
            default_priority: MaterialDefaultPriority::Standard,
        },
    );
    state.material_ledgers.insert(
        MaterialLedgerId::site(SITE_SMELTER),
        BTreeMap::from([(IRON_INGOT.into(), 12)]),
    );
    state.material_ledgers.insert(
        MaterialLedgerId::site(SITE_ASSEMBLER),
        BTreeMap::from([(IRON_INGOT.into(), 4)]),
    );
    state.material_ledgers.insert(
        MaterialLedgerId::agent(OWNER),
        BTreeMap::from([(IRON_INGOT.into(), 6)]),
    );
    state
}

fn saturate_pending_transits(state: &mut WorldState) {
    for idx in 0..(MATERIAL_TRANSFER_MAX_INFLIGHT as u64) {
        let job_id = 900 + idx;
        state.pending_material_transits.insert(
            job_id,
            MaterialTransitJobState {
                job_id,
                requester_agent_id: OWNER.into(),
                from_ledger: MaterialLedgerId::site(SITE_REMOTE),
                to_ledger: MaterialLedgerId::site(SITE_ASSEMBLER),
                kind: "iron_ore".into(),
                amount: 5,
                distance_km: 120,
                loss_bps: 10,
                priority: MaterialTransitPriority::Standard,
                route_id: None,
                path_id: None,
                route_ids: Vec::new(),
                tariff_electricity_total: 0,
                reroute_count: 0,
                ready_at: 25,
            },
        );
    }
    assert_eq!(
        state.pending_material_transits.len(),
        MATERIAL_TRANSFER_MAX_INFLIGHT
    );
}

#[test]
fn colocated_direct_handoff_succeeds_atomically_when_pending_transits_are_full() {
    let mut state = starter_colocated_state();
    saturate_pending_transits(&mut state);

    let plan = StarterBootstrapLedgerMode::causal_default()
        .resolve_seed_plan()
        .unwrap();
    assert_eq!(plan.profile_id, STARTER_CAUSAL_HANDOFF_PROFILE_ID);

    let from = MaterialLedgerId::site(SITE_SMELTER);
    let to_builder = MaterialLedgerId::agent(OWNER);
    let to_assembler = MaterialLedgerId::site(SITE_ASSEMBLER);

    // Bridge the 4-unit builder deficit even while 2/2 pending transits are saturated.
    let receipt_builder = state
        .execute_colocated_direct_handoff(
            101,
            OWNER,
            &from,
            &to_builder,
            IRON_INGOT,
            plan.builder_iron_ingot_deficit,
            11,
        )
        .unwrap();
    assert_eq!(receipt_builder.handoff_mode, HandoffMode::DirectColocated);
    assert_eq!(receipt_builder.location_id, STARTER_LOC);
    assert_eq!(receipt_builder.site_id.as_deref(), Some(SITE_SMELTER));
    assert_eq!(
        receipt_builder.source_site_id.as_deref(),
        Some(SITE_SMELTER)
    );
    assert_eq!(receipt_builder.target_site_id, None);
    assert!(state.completed_logistics_route_ids.is_empty());

    // Authorized delegate also bridges the 4-unit site-assembler deficit with 0 loss.
    let receipt_assembler = state
        .execute_colocated_direct_handoff(
            102,
            DELEGATE,
            &from,
            &to_assembler,
            IRON_INGOT,
            plan.assembler_site_iron_ingot_deficit,
            12,
        )
        .unwrap();
    assert_eq!(receipt_assembler.handoff_mode, HandoffMode::DirectColocated);
    assert_eq!(receipt_assembler.site_id.as_deref(), Some(SITE_ASSEMBLER));
    assert_eq!(
        state.colocated_transfer_receipt(102).as_ref(),
        Some(&receipt_assembler)
    );
    assert!(state.completed_logistics_route_ids.is_empty());

    // Exact material conservation: 12 + 6 + 4 = 22 before; 4 + 10 + 8 = 22 after (zero loss).
    assert_eq!(state.material_ledgers[&from][IRON_INGOT], 4);
    assert_eq!(state.material_ledgers[&to_builder][IRON_INGOT], 10);
    assert_eq!(state.material_ledgers[&to_assembler][IRON_INGOT], 8);
    assert_eq!(
        state.pending_material_transits.len(),
        MATERIAL_TRANSFER_MAX_INFLIGHT
    );
}

#[test]
fn cross_location_zero_distance_is_rejected_without_state_mutation() {
    let mut state = starter_colocated_state();
    let before = state.clone();

    let from = MaterialLedgerId::site(SITE_SMELTER);
    let remote = MaterialLedgerId::site(SITE_REMOTE);
    let denial =
        evaluate_material_transfer_handoff(&state, OWNER, &from, &remote, IRON_INGOT, 4, 0, false)
            .unwrap_err();
    assert_eq!(denial, ColocatedHandoffDenial::CrossLocationZeroDistance);

    let err = state
        .execute_colocated_direct_handoff(201, OWNER, &from, &remote, IRON_INGOT, 4, 11)
        .unwrap_err();
    let detail = format!("{err:?}");
    assert!(
        detail.contains("cross-location material transfer cannot use zero-distance direct handoff"),
        "unexpected error: {detail}"
    );
    assert_eq!(state, before);

    // Distance-bearing cross-site transfer remains classified as TransitLogistics.
    let transit_decision = evaluate_material_transfer_handoff(
        &state, OWNER, &from, &remote, IRON_INGOT, 4, 150, false,
    )
    .unwrap();
    assert_eq!(transit_decision, ColocatedHandoffDecision::TransitLogistics);
    assert_eq!(
        transit_decision.handoff_mode(),
        HandoffMode::TransitLogistics
    );
}

#[test]
fn unauthorized_owner_scope_is_rejected_without_state_mutation() {
    let mut state = starter_colocated_state();
    let before = state.clone();

    let from = MaterialLedgerId::site(SITE_SMELTER);
    let intruder_ledger = MaterialLedgerId::agent(INTRUDER);

    let denial = evaluate_material_transfer_handoff(
        &state,
        INTRUDER,
        &from,
        &intruder_ledger,
        IRON_INGOT,
        3,
        0,
        false,
    )
    .unwrap_err();
    assert_eq!(denial, ColocatedHandoffDenial::UnauthorizedSourceOwner);

    let err = state
        .execute_colocated_direct_handoff(202, INTRUDER, &from, &intruder_ledger, IRON_INGOT, 3, 11)
        .unwrap_err();
    let detail = format!("{err:?}");
    assert!(
        detail.contains("outside requester owner scope"),
        "unexpected error: {detail}"
    );
    assert_eq!(state, before);
}

#[test]
fn insufficient_balance_and_target_stack_limit_overflow_leave_state_untouched() {
    let mut state = starter_colocated_state();
    let from = MaterialLedgerId::site(SITE_SMELTER);
    let to = MaterialLedgerId::site(SITE_ASSEMBLER);

    // 1. Insufficient source balance (request 20 > 12 available).
    let before_insufficient = state.clone();
    let err = state
        .execute_colocated_direct_handoff(301, OWNER, &from, &to, IRON_INGOT, 20, 11)
        .unwrap_err();
    let detail = format!("{err:?}");
    assert!(
        detail.contains("insufficient material"),
        "unexpected error: {detail}"
    );
    assert_eq!(state, before_insufficient);

    // 2. Target stack_limit overflow (destination 48 + 4 = 52 > stack_limit 50).
    state
        .material_ledgers
        .get_mut(&to)
        .unwrap()
        .insert(IRON_INGOT.into(), 48);
    let before_overflow = state.clone();
    let err = state
        .execute_colocated_direct_handoff(302, OWNER, &from, &to, IRON_INGOT, 4, 11)
        .unwrap_err();
    let detail = format!("{err:?}");
    assert!(
        detail.contains("stack_limit exceeded"),
        "unexpected error: {detail}"
    );
    assert_eq!(state, before_overflow);
}

#[test]
fn colocated_direct_handoff_replay_is_idempotent_and_rejects_conflicting_payload() {
    let mut state = starter_colocated_state();
    let from = MaterialLedgerId::site(SITE_SMELTER);
    let to = MaterialLedgerId::site(SITE_ASSEMBLER);

    let first = state
        .execute_colocated_direct_handoff(401, OWNER, &from, &to, IRON_INGOT, 4, 11)
        .unwrap();
    assert_eq!(state.material_ledgers[&from][IRON_INGOT], 8);
    assert_eq!(state.material_ledgers[&to][IRON_INGOT], 8);

    // Identical replay with same transfer_id must not double-debit or double-credit.
    let replayed = state
        .execute_colocated_direct_handoff(401, OWNER, &from, &to, IRON_INGOT, 4, 12)
        .unwrap();
    assert_eq!(replayed, first);
    assert_eq!(state.material_ledgers[&from][IRON_INGOT], 8);
    assert_eq!(state.material_ledgers[&to][IRON_INGOT], 8);

    // Conflicting amount under same transfer_id must fail without mutating balances.
    let snapshot_after_first = state.clone();
    let conflict = state
        .execute_colocated_direct_handoff(401, OWNER, &from, &to, IRON_INGOT, 3, 13)
        .unwrap_err();
    let detail = format!("{conflict:?}");
    assert!(
        detail.contains("receipt mismatch"),
        "unexpected error: {detail}"
    );
    assert_eq!(state, snapshot_after_first);
}

#[test]
fn committed_colocated_receipt_and_replay_survive_subsequent_endpoint_relocation_and_revocation() {
    let mut state = starter_colocated_state();
    let from = MaterialLedgerId::site(SITE_SMELTER);
    let to_owner_target = MaterialLedgerId::agent(OWNER);

    let committed = state
        .execute_colocated_direct_handoff(450, OWNER, &from, &to_owner_target, IRON_INGOT, 4, 11)
        .unwrap();
    assert_eq!(committed.location_id, STARTER_LOC);
    assert_eq!(committed.site_id.as_deref(), Some(SITE_SMELTER));

    // Move agent-owner to loc-remote and relocate site-smelter to loc-remote afterwards.
    state
        .agent_location_authorities
        .get_mut(OWNER)
        .unwrap()
        .location_id = REMOTE_LOC.into();
    let site_auth = state
        .factory_site_authorities
        .get_mut(SITE_SMELTER)
        .unwrap();
    site_auth.location_id = REMOTE_LOC.into();
    site_auth.authorized_agent_ids.clear();

    // Historical receipt projection must retain the committed STARTER_LOC provenance.
    let projected = state.colocated_transfer_receipt(450).unwrap();
    assert_eq!(projected, committed);
    assert_eq!(projected.location_id, STARTER_LOC);

    // Exact replay of transfer_id 450 must still succeed idempotently even if site is deactivated.
    state
        .factory_site_authorities
        .get_mut(SITE_SMELTER)
        .unwrap()
        .active = false;
    let balances_before_replay = state.material_ledgers.clone();
    let replayed = state
        .execute_colocated_direct_handoff(450, OWNER, &from, &to_owner_target, IRON_INGOT, 4, 15)
        .unwrap();
    assert_eq!(replayed, committed);
    assert_eq!(state.material_ledgers, balances_before_replay);

    // A brand-new transfer_id against the deactivated site must still fail closed.
    let err = state
        .execute_colocated_direct_handoff(451, OWNER, &from, &to_owner_target, IRON_INGOT, 1, 16)
        .unwrap_err();
    let detail = format!("{err:?}");
    assert!(
        detail.contains("spatial authority inactive"),
        "unexpected error: {detail}"
    );
}

#[test]
fn starter_production_only_milestone_feasibility_is_unchanged_by_colocated_handoff() {
    let mut state = starter_colocated_state();
    for (factory_id, tag) in [
        (STARTER_SMELTER_FACTORY_ID, "smelter"),
        (STARTER_ASSEMBLER_FACTORY_ID, "assembler"),
    ] {
        state.factory_profiles.insert(
            factory_id.into(),
            FactoryProfileV1 {
                factory_id: factory_id.into(),
                tier: 1,
                recipe_slots: 2,
                tags: vec![tag.into()],
            },
        );
        state.factory_construction_power_profiles.insert(
            factory_id.into(),
            FactoryConstructionPowerProfileV1 {
                factory_id: factory_id.into(),
                factory_kind: factory_id.into(),
                source_module_id: None,
                electricity_amount: 10,
                mode: FactoryConstructionPowerMode::StartOnlySink,
                authority_revision: 1,
                active: true,
            },
        );
    }
    state.industry_progress.starter_industrial_milestone = Some(StarterIndustrialMilestoneV1 {
        settlement_summary: None,
        committed_recipe_origin: None,
        profile_id: STARTER_INDUSTRIAL_PROFILE_ID.into(),
        profile_revision: STARTER_INDUSTRIAL_PROFILE_REVISION,
        factory_id: STARTER_SMELTER_FACTORY_ID.into(),
        recipe_id: STARTER_SMELTER_RECIPE_ID.into(),
        output_ledger: MaterialLedgerId::site(SITE_SMELTER),
        settlement_job_id: 77,
        settled_at: 9,
    });

    let before_handoff = state.starter_industrial_feasibility();
    assert!(before_handoff.candidate_available());

    state
        .execute_colocated_direct_handoff(
            501,
            OWNER,
            &MaterialLedgerId::site(SITE_SMELTER),
            &MaterialLedgerId::agent(OWNER),
            IRON_INGOT,
            4,
            11,
        )
        .unwrap();

    let after_handoff = state.starter_industrial_feasibility();
    assert!(after_handoff.candidate_available());
    assert_eq!(
        after_handoff.completion_boundary,
        STARTER_INDUSTRIAL_COMPLETION_BOUNDARY
    );
}
