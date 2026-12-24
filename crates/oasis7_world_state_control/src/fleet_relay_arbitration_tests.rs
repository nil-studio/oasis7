use super::*;

fn sample_edge() -> StandingPolicyRelayEdgeV1 {
    StandingPolicyRelayEdgeV1 {
        destination_site_id: "site-smelter".to_string(),
        material_kind: "iron_ore".to_string(),
        min_batch: 10,
        max_transit_loss_bps: 500,
    }
}

fn sample_grant(owner: &str, actor: &str) -> RelayActorGrantSnapshotV1 {
    RelayActorGrantSnapshotV1 {
        grant_owner_id: owner.to_string(),
        grant_actor_agent_id: actor.to_string(),
        allowed_action_kinds: vec!["TransferMaterial".to_string()],
        remaining_transfer_budget: 25,
        active: true,
    }
}

#[test]
fn relay_edge_rejects_cross_agent_grant_borrowing() {
    let decision = evaluate_relay_edge_grant_and_guardrails(
        "owner-1",
        "agent-a",
        &sample_edge(),
        12,
        100,
        &sample_grant("owner-1", "agent-b"),
    )
    .unwrap();
    assert!(matches!(
        decision,
        RelayEdgeDecisionV1::CrossAgentGrantForbidden { .. }
    ));

    let wrong_owner = evaluate_relay_edge_grant_and_guardrails(
        "owner-1",
        "agent-a",
        &sample_edge(),
        12,
        100,
        &sample_grant("owner-2", "agent-a"),
    )
    .unwrap();
    assert!(matches!(
        wrong_owner,
        RelayEdgeDecisionV1::CrossAgentGrantForbidden { .. }
    ));
}

#[test]
fn relay_edge_holds_below_threshold_and_escalates_excess_transit_loss() {
    let hold = evaluate_relay_edge_grant_and_guardrails(
        "owner-1",
        "agent-a",
        &sample_edge(),
        9,
        100,
        &sample_grant("owner-1", "agent-a"),
    )
    .unwrap();
    assert!(hold.is_bounded_hold());
    assert!(!hold.is_allowed());

    let loss = evaluate_relay_edge_grant_and_guardrails(
        "owner-1",
        "agent-a",
        &sample_edge(),
        15,
        501,
        &sample_grant("owner-1", "agent-a"),
    )
    .unwrap();
    assert_eq!(
        loss,
        RelayEdgeDecisionV1::RelayTransitLossExceeded {
            predicted_loss_bps: 501,
            max_transit_loss_bps: 500,
        }
    );

    let allowed = evaluate_relay_edge_grant_and_guardrails(
        "owner-1",
        "agent-a",
        &sample_edge(),
        30,
        250,
        &sample_grant("owner-1", "agent-a"),
    )
    .unwrap();
    assert_eq!(
        allowed,
        RelayEdgeDecisionV1::Allow {
            destination_site_id: "site-smelter".to_string(),
            material_kind: "iron_ore".to_string(),
            batch_units: 25,
            predicted_transit_loss_bps: 250,
        }
    );
}

#[test]
fn relay_edge_rejects_missing_scope_inactive_grant_and_exhausted_budget() {
    let mut no_scope = sample_grant("owner-1", "agent-a");
    no_scope.allowed_action_kinds = vec!["ScheduleRecipe".to_string()];
    assert_eq!(
        evaluate_relay_edge_grant_and_guardrails(
            "owner-1",
            "agent-a",
            &sample_edge(),
            12,
            0,
            &no_scope
        )
        .unwrap(),
        RelayEdgeDecisionV1::MissingTransferMaterialScope
    );

    let mut inactive = sample_grant("owner-1", "agent-a");
    inactive.active = false;
    assert_eq!(
        evaluate_relay_edge_grant_and_guardrails(
            "owner-1",
            "agent-a",
            &sample_edge(),
            12,
            0,
            &inactive
        )
        .unwrap(),
        RelayEdgeDecisionV1::GrantInactiveOrRevoked
    );

    let mut low_budget = sample_grant("owner-1", "agent-a");
    low_budget.remaining_transfer_budget = 4;
    assert_eq!(
        evaluate_relay_edge_grant_and_guardrails(
            "owner-1",
            "agent-a",
            &sample_edge(),
            12,
            0,
            &low_budget
        )
        .unwrap(),
        RelayEdgeDecisionV1::GrantBudgetExhausted {
            required: 10,
            remaining: 4,
        }
    );
}

#[test]
fn shared_electricity_arbitration_yields_tier_2_to_preserve_tier_0_floor() {
    let submissions = vec![
        FleetElectricitySubmissionV1 {
            policy_id: "p-haul".to_string(),
            agent_id: "agent-haul".to_string(),
            fleet_priority_tier: 2,
            electricity_cost: 30,
            electricity_floor: 10,
        },
        FleetElectricitySubmissionV1 {
            policy_id: "p-power".to_string(),
            agent_id: "agent-cmd".to_string(),
            fleet_priority_tier: 0,
            electricity_cost: 20,
            electricity_floor: 50,
        },
        FleetElectricitySubmissionV1 {
            policy_id: "p-core".to_string(),
            agent_id: "agent-op".to_string(),
            fleet_priority_tier: 1,
            electricity_cost: 25,
            electricity_floor: 20,
        },
    ];

    let outcomes = arbitrate_shared_electricity_by_fleet_priority(100, &submissions).unwrap();
    assert_eq!(outcomes.len(), 3);
    assert_eq!(outcomes[0].policy_id, "p-power");
    assert_eq!(
        outcomes[0].disposition,
        FleetElectricityDispositionV1::Admitted {
            reserved_electricity: 20,
            remaining_pool_after: 80,
        }
    );
    assert_eq!(outcomes[1].policy_id, "p-core");
    assert_eq!(
        outcomes[1].disposition,
        FleetElectricityDispositionV1::Admitted {
            reserved_electricity: 25,
            remaining_pool_after: 55,
        }
    );
    assert_eq!(outcomes[2].policy_id, "p-haul");
    assert_eq!(
        outcomes[2].disposition,
        FleetElectricityDispositionV1::YieldedToHigherFleetPriority {
            blocker_policy_id: "p-power".to_string(),
            blocker_tier: 0,
            required_floor: 50,
            pool_if_executed: 25,
        }
    );
}

#[test]
fn contextual_reputation_distinguishes_missing_evidence_from_below_threshold() {
    assert_eq!(
        evaluate_contextual_agent_acquisition_reputation(1, None),
        AgentAcquisitionReputationDecisionV1::Slot1Exempt
    );
    assert_eq!(
        evaluate_contextual_agent_acquisition_reputation(2, None),
        AgentAcquisitionReputationDecisionV1::MissingContextualEvidence {
            slot_index: 2,
            required: 10,
        }
    );
    assert_eq!(
        evaluate_contextual_agent_acquisition_reputation(2, Some(9)),
        AgentAcquisitionReputationDecisionV1::BelowTierThreshold {
            slot_index: 2,
            current: 9,
            required: 10,
        }
    );
    assert_eq!(
        evaluate_contextual_agent_acquisition_reputation(2, Some(10)),
        AgentAcquisitionReputationDecisionV1::Eligible {
            slot_index: 2,
            score: 10,
            required: 10,
        }
    );
    assert_eq!(
        evaluate_contextual_agent_acquisition_reputation(3, None),
        AgentAcquisitionReputationDecisionV1::MissingContextualEvidence {
            slot_index: 3,
            required: 25,
        }
    );
    assert_eq!(
        evaluate_contextual_agent_acquisition_reputation(3, Some(24)),
        AgentAcquisitionReputationDecisionV1::BelowTierThreshold {
            slot_index: 3,
            current: 24,
            required: 25,
        }
    );
    assert_eq!(
        evaluate_contextual_agent_acquisition_reputation(3, Some(25)),
        AgentAcquisitionReputationDecisionV1::Eligible {
            slot_index: 3,
            score: 25,
            required: 25,
        }
    );
}
