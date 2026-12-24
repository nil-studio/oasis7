use super::*;
use oasis7_agent_api::MaterialStack;
use oasis7_agent_api::dilemma_projection::{
    DilemmaEscalationCauseV1, DilemmaOptionKindV1, DilemmaOptionV1, DilemmaSettledProgressSummaryV1,
};
use oasis7_agent_api::world_action::{MaterialLedgerId, MaterialTransitPriority};
use oasis7_world_state::subsurface_discovery::{
    SubsurfaceDiscoveryTriggerKindV1, SubsurfaceRewardTierV1,
};

fn slot(
    slot_id: &str,
    host_target: CapabilityHostTarget,
    kind: CapabilityItemKind,
    remaining_service_units: u32,
) -> MountedCapabilitySlot {
    MountedCapabilitySlot {
        slot_id: slot_id.to_string(),
        owner_id: "owner-1".to_string(),
        host_target,
        kind,
        status:
            oasis7_agent_api::world_action::capability_backpressure::MountedCapabilityStatus::Active,
        remaining_service_units,
        commissioned_at_tick: 1,
        source_receipt_id: "rcpt-1".to_string(),
    }
}

fn candidate_card(
    card_id: &str,
    agent_id: &str,
    display: &str,
    priority_class: DilemmaPriorityClassV1,
    blocking_cut_seq: Option<u64>,
    idle_epochs_elapsed: u32,
) -> FleetDilemmaCandidateV1 {
    FleetDilemmaCandidateV1 {
        card: DilemmaCardV1 {
            card_id: card_id.to_string(),
            agent_id: agent_id.to_string(),
            settled_progress_summary: DilemmaSettledProgressSummaryV1::default(),
            escalation_cause: DilemmaEscalationCauseV1 {
                priority_class,
                trigger_kind: "test_trigger".to_string(),
                policy_id: None,
                intent_id: None,
                target_object_id: None,
                blocking_request_id: None,
                observed_value: None,
                threshold_value: None,
                blocking_cut_seq,
                summary: "summary".to_string(),
            },
            verified_options: vec![DilemmaOptionV1 {
                option_id: "opt-1".to_string(),
                kind: DilemmaOptionKindV1::HoldAndKeepSettledOutput,
                label: "Hold".to_string(),
                action_ref: "ref-1".to_string(),
                creates_new_request_identity: false,
                allowed: true,
                estimated_cost_summary: "0".to_string(),
                risk_summary: "none".to_string(),
                recommended: true,
            }],
        },
        display_callsign_or_id: display.to_string(),
        idle_epochs_elapsed,
    }
}

#[test]
fn slot_derived_role_precedence_and_finite_service_unit_badge() {
    let slots = vec![
        slot(
            "s-rack",
            CapabilityHostTarget::Factory {
                factory_id: "fac-1".to_string(),
            },
            CapabilityItemKind::ModuleRack,
            u32::MAX,
        ),
        slot(
            "s-drone",
            CapabilityHostTarget::Agent {
                agent_id: "agent-a".to_string(),
            },
            CapabilityItemKind::LogisticsDrone,
            3,
        ),
    ];
    let hauler = derive_fleet_role_from_slots("agent-a", Some("fac-1"), &slots);
    assert_eq!(hauler.role, DerivedFleetRoleV1::Hauler);
    assert_eq!(
        hauler.primary_capability_kind,
        Some(CapabilityItemKind::LogisticsDrone)
    );
    assert_eq!(hauler.remaining_service_units, Some(3));

    let mut with_sensor = slots.clone();
    with_sensor.push(slot(
        "s-sensor",
        CapabilityHostTarget::Agent {
            agent_id: "agent-a".to_string(),
        },
        CapabilityItemKind::SensorPack,
        u32::MAX,
    ));
    let scout = derive_fleet_role_from_slots("agent-a", Some("fac-1"), &with_sensor);
    assert_eq!(scout.role, DerivedFleetRoleV1::Scout);
    assert_eq!(
        scout.primary_capability_kind,
        Some(CapabilityItemKind::SensorPack)
    );
    assert_eq!(scout.remaining_service_units, None);

    let operator = derive_fleet_role_from_slots("agent-b", Some("fac-1"), &slots);
    assert_eq!(operator.role, DerivedFleetRoleV1::Operator);
    assert_eq!(operator.remaining_service_units, None);

    let command = derive_fleet_role_from_slots("agent-c", None, &slots);
    assert_eq!(command.role, DerivedFleetRoleV1::Command);
    assert_eq!(command.primary_capability_kind, None);
    assert_eq!(command.remaining_service_units, None);
}

#[test]
fn fleet_dilemma_inbox_prioritizes_unknown_and_idle_warning_and_digests_remainder() {
    let owned = vec![
        "agent-1".to_string(),
        "agent-2".to_string(),
        "agent-3".to_string(),
    ];
    let candidates = vec![
        candidate_card(
            "c-guard-fresh",
            "agent-1",
            "ALPHA",
            DilemmaPriorityClassV1::GuardrailEscalated,
            Some(10),
            1,
        ),
        candidate_card(
            "c-guard-idle",
            "agent-3",
            "CHARLIE",
            DilemmaPriorityClassV1::GuardrailEscalated,
            Some(50),
            9,
        ),
        candidate_card(
            "c-unknown",
            "agent-2",
            "BRAVO",
            DilemmaPriorityClassV1::PriorOutcomeUnknown,
            Some(99),
            0,
        ),
        candidate_card(
            "c-guard-extra",
            "agent-1",
            "ALPHA",
            DilemmaPriorityClassV1::GuardrailEscalated,
            Some(12),
            7,
        ),
        candidate_card(
            "c-foreign",
            "other-owner-agent",
            "FOREIGN",
            DilemmaPriorityClassV1::PriorOutcomeUnknown,
            Some(1),
            10,
        ),
    ];

    let view = build_fleet_dilemma_inbox_view(
        "owner-1",
        &owned,
        DilemmaWindowCompletenessV1::CompleteSinceAck,
        candidates,
    );
    assert_eq!(view.total_pending_dilemmas, 4);
    assert_eq!(view.total_suppressed_count, 2);
    assert_eq!(view.cards.len(), 2);
    assert_eq!(view.cards[0].card_id, "c-unknown");
    assert_eq!(view.cards[1].card_id, "c-guard-idle");
    assert_eq!(view.suppressed_fleet_dilemma_digest.len(), 1);
    assert_eq!(view.suppressed_fleet_dilemma_digest[0].agent_id, "agent-1");
    assert_eq!(view.suppressed_fleet_dilemma_digest[0].count, 2);
    assert!(view.suppressed_fleet_dilemma_digest[0].near_idle_reclaim);
}

#[test]
fn relay_chain_credit_assembles_three_agent_lineage_from_committed_events() {
    let reveal = SubsurfacePocketRevealedV1 {
        site_id: "site-ore".to_string(),
        target_factory_id: "fac-mine".to_string(),
        output_ledger: MaterialLedgerId::Site("site-ore".to_string()),
        reward_tier: SubsurfaceRewardTierV1::RichOrePocket,
        trigger_kind: SubsurfaceDiscoveryTriggerKindV1::CumulativeMiningThreshold,
        delivered_to_container: vec![],
        held_in_output_buffer: vec![],
        settled_at_tick: 12,
        buffer_job_id: None,
    };
    let transit = vec![DomainEvent::MaterialTransferred {
        transfer_id: Some(7),
        requester_agent_id: "agent-hauler".to_string(),
        from_ledger: MaterialLedgerId::Site("site-ore".to_string()),
        to_ledger: MaterialLedgerId::Factory("fac-smelt".to_string()),
        kind: "iron_ore".to_string(),
        amount: 18,
        distance_km: 5,
        priority: MaterialTransitPriority::Standard,
        route_id: Some("route-1".to_string()),
    }];
    let recipe_done = DomainEvent::RecipeCompleted {
        committed_recipe_origin: None,
        job_id: 99,
        requester_agent_id: "agent-operator".to_string(),
        factory_id: "fac-smelt".to_string(),
        recipe_id: "smelt_iron".to_string(),
        accepted_batches: 1,
        produce: vec![MaterialStack {
            kind: "iron_ore".to_string(),
            amount: 18,
        }],
        byproducts: vec![],
        output_ledger: MaterialLedgerId::Factory("fac-smelt".to_string()),
        bottleneck_tags: vec![],
        logistics_route_ids: vec!["route-1".to_string()],
        logistics_path_ids: vec![],
    };

    let credit = derive_relay_chain_credit_v1(RelayChainLineageInputV1 {
        upstream_scout_agent_id: Some("agent-scout"),
        scout_pocket_reveal: Some(&reveal),
        transit_events: &transit,
        recipe_completed_event: &recipe_done,
        material_kind: "iron_ore",
        gross_dispatched_units: 20,
        electricity_net_delta: -6,
    })
    .unwrap();

    assert_eq!(
        credit.upstream_scout_agent_id.as_deref(),
        Some("agent-scout")
    );
    assert_eq!(
        credit.transit_hauler_agent_id.as_deref(),
        Some("agent-hauler")
    );
    assert_eq!(credit.downstream_operator_agent_id, "agent-operator");
    assert_eq!(credit.settled_units, 18);
    assert_eq!(credit.electricity_net_delta, -6);
    assert_eq!(credit.transit_loss_units_actual, 2);
}
