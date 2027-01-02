use oasis7_agent_api::MaterialStack;
use oasis7_world_state::WorldState;

use crate::events::{DomainEvent, MaterialTransitPriority};
use crate::gameplay_state::{AgentClaimControlSourceV1, AgentClaimState};
use crate::types::MaterialLedgerId;
use oasis7_world_state::agent_service_record::*;

const AGENT_ID: &str = "agent-unit-07";
const CANONICAL_LABEL: &str = "Hauler #07";
const OWNER_A: &str = "player-alice";
const OWNER_B: &str = "player-bob";

fn claim_state(target_agent_id: &str, owner_id: &str, generation: u64) -> AgentClaimState {
    AgentClaimState {
        control_source: Some(AgentClaimControlSourceV1 {
            acquisition_sequence: generation,
            root_agent_id: owner_id.to_string(),
            player_id: owner_id.to_string(),
            root_claimed_at: 1,
            acquired_event_digest: format!("digest-gen-{generation}"),
        }),
        target_agent_id: target_agent_id.to_string(),
        claim_owner_id: owner_id.to_string(),
        owner_account_id: None,
        reputation_tier: 0,
        slot_index: 1,
        activation_fee_amount: 0,
        activation_fee_burn_amount: 0,
        activation_fee_treasury_amount: 0,
        claim_bond_amount: 0,
        locked_bond_amount: 0,
        upfront_restricted_spent_amount: 0,
        upfront_liquid_spent_amount: 0,
        claim_bond_locked_restricted_amount: 0,
        claim_bond_locked_liquid_amount: 0,
        claim_bond_restricted_source_treasury_bucket_id: None,
        upkeep_per_epoch: 0,
        release_cooldown_epochs: 0,
        grace_epochs: 0,
        idle_warning_epochs: 0,
        forced_idle_reclaim_epochs: 0,
        forced_reclaim_penalty_bps: 0,
        claimed_at_epoch: 1,
        upkeep_paid_through_epoch: 1,
        delinquent_since_epoch: None,
        grace_deadline_epoch: None,
        release_requested_at_epoch: None,
        release_ready_at_epoch: None,
        idle_warning_emitted_at_epoch: None,
    }
}

fn world_with_owner(agent_id: &str, owner_id: &str, generation: u64) -> WorldState {
    let mut state = WorldState {
        time: 50,
        ..WorldState::default()
    };
    state.agent_claims.insert(
        agent_id.to_string(),
        claim_state(agent_id, owner_id, generation),
    );
    state
        .agent_claim_acquisition_sequences
        .insert(agent_id.to_string(), generation);
    state
}

fn sample_events() -> Vec<(DomainEvent, ServiceBadgeReplayContextV1)> {
    vec![
        (
            DomainEvent::RecipeCompleted {
                committed_recipe_origin: None,
                job_id: 1,
                requester_agent_id: AGENT_ID.to_string(),
                factory_id: "smelter-1".to_string(),
                recipe_id: "iron_ingot".to_string(),
                accepted_batches: 1,
                produce: vec![MaterialStack::new("iron_ingot", 2)],
                byproducts: vec![],
                output_ledger: MaterialLedgerId::World,
                bottleneck_tags: vec![],
                logistics_route_ids: vec![],
                logistics_path_ids: vec![],
            },
            ServiceBadgeReplayContextV1 {
                tick: 12,
                active_radiation_hazard: true,
                agent_electricity_after: Some(10),
                clutch_electricity_threshold: 15,
                transfer_transit_loss_qty: 0,
            },
        ),
        (
            DomainEvent::MaterialTransferred {
                transfer_id: Some(2),
                requester_agent_id: AGENT_ID.to_string(),
                from_ledger: MaterialLedgerId::World,
                to_ledger: MaterialLedgerId::site("site-a"),
                kind: "iron_ingot".to_string(),
                amount: 2,
                distance_km: 5,
                priority: MaterialTransitPriority::Standard,
                route_id: None,
            },
            ServiceBadgeReplayContextV1 {
                tick: 15,
                active_radiation_hazard: false,
                agent_electricity_after: Some(50),
                clutch_electricity_threshold: 15,
                transfer_transit_loss_qty: 0,
            },
        ),
        (
            DomainEvent::MaterialTransferred {
                transfer_id: Some(3),
                requester_agent_id: AGENT_ID.to_string(),
                from_ledger: MaterialLedgerId::site("site-a"),
                to_ledger: MaterialLedgerId::site("site-b"),
                kind: "iron_ingot".to_string(),
                amount: 2,
                distance_km: 5,
                priority: MaterialTransitPriority::Standard,
                route_id: None,
            },
            ServiceBadgeReplayContextV1 {
                tick: 18,
                active_radiation_hazard: true,
                agent_electricity_after: Some(8),
                clutch_electricity_threshold: 15,
                transfer_transit_loss_qty: 0,
            },
        ),
    ]
}

#[test]
fn replay_equivalence_for_all_four_badges_and_zero_economic_mutation() {
    let events = sample_events();
    let replay_a = derive_service_badges_from_domain_events(AGENT_ID, &events);
    let replay_b = derive_service_badges_from_domain_events(AGENT_ID, &events);
    assert_eq!(replay_a, replay_b);
    assert_eq!(replay_a.first_ingot_founder_tick, Some(12));
    assert_eq!(replay_a.high_radiation_completions, 2);
    assert_eq!(replay_a.low_battery_clutch_returns, 2);
    assert_eq!(replay_a.zero_loss_courier_streak, 2);
    assert_eq!(replay_a.best_zero_loss_courier_streak, 2);

    assert_eq!(
        replay_a.to_badges(),
        vec![
            ServiceBadgeV1::FirstIngotFounder,
            ServiceBadgeV1::HighRadiationCompletions(2),
            ServiceBadgeV1::LowBatteryClutchReturn(2),
            ServiceBadgeV1::ZeroLossCourierStreak(2),
        ]
    );

    let mut state = world_with_owner(AGENT_ID, OWNER_A, 1);
    let materials_before = state.materials.clone();
    let ledgers_before = state.material_ledgers.clone();
    state
        .record_agent_settled_service_fact(&SettledServiceFactV1::RecipeCompleted {
            agent_id: AGENT_ID.to_string(),
            tick: 12,
            produced_ingot: true,
            under_high_radiation: true,
            electricity_after: Some(10),
            clutch_electricity_threshold: 15,
        })
        .expect("record recipe fact");
    state
        .record_agent_settled_service_fact(&SettledServiceFactV1::CourierTransferSettled {
            agent_id: AGENT_ID.to_string(),
            transit_loss_qty: 1,
            under_high_radiation: false,
            electricity_after: Some(0),
            clutch_electricity_threshold: 15,
        })
        .expect("record lossy transfer");

    assert_eq!(state.materials, materials_before);
    assert_eq!(state.material_ledgers, ledgers_before);

    let view = state.project_agent_service_record_for_audience(
        AGENT_ID,
        CANONICAL_LABEL,
        Some(OWNER_A),
        true,
    );
    assert_eq!(view.badge_state.zero_loss_courier_streak, 0);
    assert_eq!(view.badge_state.low_battery_clutch_returns, 1);
}

#[test]
fn zero_loss_courier_streak_resets_on_loss_and_preserves_best() {
    let mut badges = AgentServiceBadgeStateV1::default();
    for _ in 0..3 {
        record_settled_service_fact(
            &mut badges,
            &SettledServiceFactV1::CourierTransferSettled {
                agent_id: AGENT_ID.to_string(),
                transit_loss_qty: 0,
                under_high_radiation: false,
                electricity_after: None,
                clutch_electricity_threshold: 15,
            },
        );
    }
    assert_eq!(badges.zero_loss_courier_streak, 3);
    assert_eq!(badges.best_zero_loss_courier_streak, 3);

    record_settled_service_fact(
        &mut badges,
        &SettledServiceFactV1::CourierTransferSettled {
            agent_id: AGENT_ID.to_string(),
            transit_loss_qty: 2,
            under_high_radiation: false,
            electricity_after: None,
            clutch_electricity_threshold: 15,
        },
    );
    assert_eq!(badges.zero_loss_courier_streak, 0);
    assert_eq!(badges.best_zero_loss_courier_streak, 3);
    assert!(
        !badges
            .to_badges()
            .contains(&ServiceBadgeV1::ZeroLossCourierStreak(0))
    );
}

#[test]
fn callsign_scalar_cap_and_control_character_stripping() {
    let cjk_24 = "星际开拓者号甲乙丙丁戊己庚辛壬癸子丑寅卯辰巳午未";
    assert_eq!(cjk_24.chars().count(), 24);
    assert_eq!(
        sanitize_custom_callsign(cjk_24).expect("24 CJK scalars should pass"),
        Some(cjk_24.to_string())
    );

    let cjk_25 = format!("{cjk_24}申");
    assert_eq!(cjk_25.chars().count(), 25);
    assert!(sanitize_custom_callsign(&cjk_25).is_err());

    let spoofed = "  \x00Hauler\n[SYSTEM]\r\t07  ";
    assert_eq!(
        sanitize_custom_callsign(spoofed).expect("control chars stripped"),
        Some("Hauler[SYSTEM]07".to_string())
    );

    assert_eq!(
        sanitize_custom_callsign(" \n\t\x07 ").expect("empty after strip clears"),
        None
    );
}

#[test]
fn callsign_visibility_is_strictly_owner_private_and_generation_isolated() {
    let mut state = world_with_owner(AGENT_ID, OWNER_A, 1);
    let set = state
        .set_agent_custom_callsign(AGENT_ID, OWNER_A, "Red Comet")
        .expect("owner can set callsign");
    assert_eq!(set, Some("Red Comet".to_string()));

    // Non-owner cannot overwrite callsign.
    assert!(
        state
            .set_agent_custom_callsign(AGENT_ID, OWNER_B, "Hijack")
            .is_err()
    );

    // Live owner in owner_private audience sees custom callsign.
    let owner_view = state.project_agent_service_record_for_audience(
        AGENT_ID,
        CANONICAL_LABEL,
        Some(OWNER_A),
        true,
    );
    assert_eq!(
        owner_view.visible_custom_callsign,
        Some("Red Comet".to_string())
    );

    // Owner in non-private audience (public feed / AsyncReliefEcho) sees None.
    let public_view = state.project_agent_service_record_for_audience(
        AGENT_ID,
        CANONICAL_LABEL,
        Some(OWNER_A),
        false,
    );
    assert_eq!(public_view.visible_custom_callsign, None);

    // Non-owner observer (even with private flag) sees None.
    let non_owner_view = state.project_agent_service_record_for_audience(
        AGENT_ID,
        CANONICAL_LABEL,
        Some(OWNER_B),
        true,
    );
    assert_eq!(non_owner_view.visible_custom_callsign, None);

    // Ownership transfer to OWNER_B at generation 2 hides OWNER_A's callsign.
    state
        .agent_claims
        .insert(AGENT_ID.to_string(), claim_state(AGENT_ID, OWNER_B, 2));
    state
        .agent_claim_acquisition_sequences
        .insert(AGENT_ID.to_string(), 2);
    let new_owner_view = state.project_agent_service_record_for_audience(
        AGENT_ID,
        CANONICAL_LABEL,
        Some(OWNER_B),
        true,
    );
    assert_eq!(new_owner_view.visible_custom_callsign, None);

    // Re-claim by OWNER_A at higher generation 3 also hides generation 1 callsign.
    state
        .agent_claims
        .insert(AGENT_ID.to_string(), claim_state(AGENT_ID, OWNER_A, 3));
    state
        .agent_claim_acquisition_sequences
        .insert(AGENT_ID.to_string(), 3);
    let reclaimed_view = state.project_agent_service_record_for_audience(
        AGENT_ID,
        CANONICAL_LABEL,
        Some(OWNER_A),
        true,
    );
    assert_eq!(reclaimed_view.visible_custom_callsign, None);

    // Release clears ownership completely.
    state.agent_claims.remove(AGENT_ID);
    let released_view = state.project_agent_service_record_for_audience(
        AGENT_ID,
        CANONICAL_LABEL,
        Some(OWNER_A),
        true,
    );
    assert_eq!(released_view.visible_custom_callsign, None);
}

#[test]
fn empty_default_service_record_causes_zero_world_state_drift() {
    let baseline = WorldState::default();
    let baseline_json = serde_json::to_vec(&baseline).expect("serialize baseline");

    let mut roundtrip = WorldState::default();
    let empty_registry = AgentServiceRecordRegistryV1::default();
    roundtrip.store_agent_service_record_registry(&empty_registry);
    assert!(
        !roundtrip
            .module_states
            .contains_key(AGENT_SERVICE_RECORD_STATE_KEY)
    );
    let roundtrip_json = serde_json::to_vec(&roundtrip).expect("serialize roundtrip");
    assert_eq!(baseline_json, roundtrip_json);

    // Setting then clearing a callsign removes the module_states key completely.
    let mut owned = world_with_owner(AGENT_ID, OWNER_A, 1);
    let owned_baseline = serde_json::to_vec(&owned).expect("serialize owned baseline");
    owned
        .set_agent_custom_callsign(AGENT_ID, OWNER_A, "Temp")
        .expect("set temp callsign");
    assert!(
        owned
            .module_states
            .contains_key(AGENT_SERVICE_RECORD_STATE_KEY)
    );
    owned
        .set_agent_custom_callsign(AGENT_ID, OWNER_A, "   \n")
        .expect("clear callsign");
    assert!(
        !owned
            .module_states
            .contains_key(AGENT_SERVICE_RECORD_STATE_KEY)
    );
    let owned_after = serde_json::to_vec(&owned).expect("serialize owned after clear");
    assert_eq!(owned_baseline, owned_after);
}
