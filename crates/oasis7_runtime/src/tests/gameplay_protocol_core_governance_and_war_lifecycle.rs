use super::*;

#[cfg(feature = "test_tier_full")]
#[test]
fn governance_vote_enforces_identity_snapshot_cap() {
    let mut world = World::new();
    register_agents(&mut world, &["a", "b"]);
    world
        .set_agent_reputation_score("a", 20)
        .expect("set reputation");
    world
        .set_governance_identity_profile("a", 16, 0, GovernanceIdentityStatus::Active)
        .expect("set governance identity profile");

    open_governance_proposal(&mut world, "proposal.identity.snapshot", 6, 1, 5_000);
    let snapshot_cap = world
        .state()
        .governance_proposals
        .get("proposal.identity.snapshot")
        .and_then(|proposal| proposal.vote_weight_snapshot.get("a"))
        .map(|snapshot| snapshot.vote_weight_cap)
        .expect("snapshot cap");
    assert_eq!(snapshot_cap, 6);

    world
        .set_agent_reputation_score("a", 2_000)
        .expect("raise live reputation");
    world
        .set_governance_identity_profile("a", 65_536, 0, GovernanceIdentityStatus::Active)
        .expect("raise live stake");

    world.submit_action(Action::CastGovernanceVote {
        voter_agent_id: "a".to_string(),
        proposal_key: "proposal.identity.snapshot".to_string(),
        option: "approve".to_string(),
        weight: snapshot_cap.saturating_add(1),
    });
    world
        .step()
        .expect("vote above snapshot cap should be rejected");
    assert_latest_rule_denied_contains(&world, "exceeds snapshot cap");

    world.submit_action(Action::CastGovernanceVote {
        voter_agent_id: "a".to_string(),
        proposal_key: "proposal.identity.snapshot".to_string(),
        option: "approve".to_string(),
        weight: snapshot_cap,
    });
    world.step().expect("vote at snapshot cap");
    let governance = world
        .state()
        .governance_votes
        .get("proposal.identity.snapshot")
        .expect("governance vote state");
    assert_eq!(governance.total_weight, u64::from(snapshot_cap));
}

#[cfg(feature = "test_tier_full")]
#[test]
fn governance_vote_rejects_voter_not_in_snapshot() {
    let mut world = World::new();
    register_agents(&mut world, &["a"]);
    open_governance_proposal(&mut world, "proposal.snapshot.membership", 6, 1, 5_000);

    world.submit_action(Action::RegisterAgent {
        agent_id: "late".to_string(),
        pos: pos(3, 0),
    });
    world.step().expect("register late voter");

    world.submit_action(Action::CastGovernanceVote {
        voter_agent_id: "late".to_string(),
        proposal_key: "proposal.snapshot.membership".to_string(),
        option: "approve".to_string(),
        weight: 1,
    });
    world.step().expect("late voter should be rejected");
    assert_latest_rule_denied_contains(&world, "not in governance snapshot");
}

#[cfg(feature = "test_tier_full")]
#[test]
fn governance_identity_penalty_and_appeal_drive_vote_rights() {
    let mut world = World::new();
    register_agents(&mut world, &["a", "b"]);
    world
        .set_governance_identity_profile("a", 25, 0, GovernanceIdentityStatus::Active)
        .expect("set identity profile");
    let penalty_id = world
        .apply_identity_penalty(
            "a",
            "evidence.sybil.vote",
            "suspected sybil voting ring",
            5,
            10,
            "guardian-1",
            local_guardians(),
        )
        .expect("apply identity penalty");

    open_governance_proposal(&mut world, "proposal.penalty.block", 6, 1, 5_000);
    world.submit_action(Action::CastGovernanceVote {
        voter_agent_id: "a".to_string(),
        proposal_key: "proposal.penalty.block".to_string(),
        option: "approve".to_string(),
        weight: 1,
    });
    world.step().expect("frozen voter should be rejected");
    assert_latest_rule_denied_contains(&world, "identity is not active");

    world
        .appeal_identity_penalty(penalty_id, "a", "appeal with evidence")
        .expect("appeal penalty");
    world
        .resolve_identity_penalty_appeal(penalty_id, "committee", true, "appeal accepted")
        .expect("resolve appeal");

    open_governance_proposal(&mut world, "proposal.penalty.restore", 6, 1, 5_000);
    world.submit_action(Action::CastGovernanceVote {
        voter_agent_id: "a".to_string(),
        proposal_key: "proposal.penalty.restore".to_string(),
        option: "approve".to_string(),
        weight: 1,
    });
    world.step().expect("restored voter should pass");

    let governance = world
        .state()
        .governance_votes
        .get("proposal.penalty.restore")
        .expect("governance vote state");
    assert_eq!(governance.total_weight, 1);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn crisis_cycle_spawns_and_times_out_if_unresolved() {
    let mut world = World::new();
    let snapshot_before_spawn_prepare = world.snapshot();
    let journal_before_spawn_prepare = world.journal().clone();
    let prepared_spawn = world.prepared_crisis_auto_spawn_event_for_test(8);
    assert_eq!(world.snapshot(), snapshot_before_spawn_prepare);
    assert_eq!(world.journal(), &journal_before_spawn_prepare);
    assert!(matches!(
        prepared_spawn,
        Some(DomainEvent::CrisisSpawned {
            crisis_id,
            kind,
            severity: 2,
            expires_at: 16,
        }) if crisis_id == "crisis.auto.8" && kind == "solar_storm"
    ));

    register_agents(&mut world, &["a"]);
    let crisis_id = advance_until_auto_crisis(&mut world);

    let expires_at = world
        .state()
        .crises
        .get(&crisis_id)
        .expect("active crisis")
        .expires_at;
    let snapshot_before_timeout_prepare = world.snapshot();
    let journal_before_timeout_prepare = world.journal().clone();
    let prepared_timeouts = world.prepared_crisis_timeout_events_for_test(expires_at);
    assert_eq!(world.snapshot(), snapshot_before_timeout_prepare);
    assert_eq!(world.journal(), &journal_before_timeout_prepare);
    assert!(matches!(
        prepared_timeouts.as_slice(),
        [DomainEvent::CrisisTimedOut {
            crisis_id: prepared_crisis_id,
            penalty_impact,
        }] if prepared_crisis_id.as_str() == crisis_id.as_str() && *penalty_impact < 0
    ));

    while world.state().time <= expires_at {
        world.step().expect("advance to crisis timeout");
    }

    let crisis = world
        .state()
        .crises
        .get(&crisis_id)
        .expect("timed out crisis");
    assert_eq!(crisis.status, CrisisStatus::TimedOut);
    assert_eq!(crisis.success, Some(false));
    assert!(crisis.impact < 0);
    assert!(matches!(
        last_domain_event(&world),
        DomainEvent::CrisisTimedOut { .. }
    ));
}

#[cfg(feature = "test_tier_full")]
#[test]
fn war_auto_concludes_after_duration() {
    let mut world = World::new();
    register_agents(&mut world, &["a", "b", "c", "d"]);

    world.submit_action(Action::FormAlliance {
        proposer_agent_id: "a".to_string(),
        alliance_id: "alliance.red".to_string(),
        members: vec!["b".to_string()],
        charter: "charter.red".to_string(),
    });
    world.step().expect("form red alliance");

    world.submit_action(Action::FormAlliance {
        proposer_agent_id: "c".to_string(),
        alliance_id: "alliance.blue".to_string(),
        members: vec!["d".to_string()],
        charter: "charter.blue".to_string(),
    });
    world.step().expect("form blue alliance");
    seed_war_ready_resources(&mut world, &["a", "b", "c", "d"]);

    world.submit_action(Action::DeclareWar {
        initiator_agent_id: "a".to_string(),
        war_id: "war.auto".to_string(),
        aggressor_alliance_id: "alliance.red".to_string(),
        defender_alliance_id: "alliance.blue".to_string(),
        objective: "hold position".to_string(),
        intensity: 2,
    });
    world.step().expect("declare war");

    let active_war = world.state().wars.get("war.auto").expect("active war");
    let due_at = active_war
        .declared_at
        .saturating_add(active_war.max_duration_ticks.max(1));
    let snapshot_before_prepare = world.snapshot();
    let journal_before_prepare = world.journal().clone();
    let prepared = world.prepared_next_due_war_event_for_test(due_at);
    assert_eq!(world.snapshot(), snapshot_before_prepare);
    assert_eq!(world.journal(), &journal_before_prepare);
    assert!(matches!(
        prepared,
        Some(DomainEvent::WarConcluded {
            war_id,
            winner_alliance_id,
            loser_alliance_id,
            participant_outcomes,
            ..
        }) if war_id == "war.auto"
            && winner_alliance_id == "alliance.red"
            && loser_alliance_id == "alliance.blue"
            && !participant_outcomes.is_empty()
    ));

    for _ in 0..12 {
        world.step().expect("advance war lifecycle");
    }

    let war = world.state().wars.get("war.auto").expect("war state");
    assert!(!war.active);
    assert_eq!(war.winner_alliance_id.as_deref(), Some("alliance.red"));
    assert_eq!(war.loser_alliance_id.as_deref(), Some("alliance.blue"));
    assert!(!war.participant_outcomes.is_empty());
    assert!(war.concluded_at.is_some());
    assert!(
        war.settlement_summary
            .as_deref()
            .unwrap_or_default()
            .contains("auto settlement")
    );
}

#[cfg(feature = "test_tier_full")]
#[test]
fn alliance_join_leave_dissolve_lifecycle_updates_state() {
    let mut world = World::new();
    register_agents(&mut world, &["a", "b", "c"]);

    world.submit_action(Action::FormAlliance {
        proposer_agent_id: "a".to_string(),
        alliance_id: "alliance.alpha".to_string(),
        members: vec!["b".to_string()],
        charter: "alpha charter".to_string(),
    });
    world.step().expect("form alliance");

    world.submit_action(Action::JoinAlliance {
        operator_agent_id: "a".to_string(),
        alliance_id: "alliance.alpha".to_string(),
        member_agent_id: "c".to_string(),
    });
    world.step().expect("join alliance");
    let alliance = world
        .state()
        .alliances
        .get("alliance.alpha")
        .expect("alliance after join");
    assert_eq!(
        alliance.members,
        vec!["a".to_string(), "b".to_string(), "c".to_string()]
    );

    world.submit_action(Action::LeaveAlliance {
        operator_agent_id: "a".to_string(),
        alliance_id: "alliance.alpha".to_string(),
        member_agent_id: "c".to_string(),
    });
    world.step().expect("leave alliance");
    let alliance = world
        .state()
        .alliances
        .get("alliance.alpha")
        .expect("alliance after leave");
    assert_eq!(alliance.members, vec!["a".to_string(), "b".to_string()]);

    world.submit_action(Action::DissolveAlliance {
        operator_agent_id: "a".to_string(),
        alliance_id: "alliance.alpha".to_string(),
        reason: "merge into coalition".to_string(),
    });
    world.step().expect("dissolve alliance");
    assert!(!world.state().alliances.contains_key("alliance.alpha"));
    assert!(matches!(
        last_domain_event(&world),
        DomainEvent::AllianceDissolved { .. }
    ));
}

#[cfg(feature = "test_tier_full")]
#[test]
fn war_declaration_requires_mobilization_resources_and_conclusion_applies_outcomes() {
    let mut world = World::new();
    register_agents(&mut world, &["a", "b", "c", "d", "e"]);

    world.submit_action(Action::FormAlliance {
        proposer_agent_id: "a".to_string(),
        alliance_id: "alliance.red".to_string(),
        members: vec!["b".to_string()],
        charter: "charter.red".to_string(),
    });
    world.step().expect("form red alliance");
    world.submit_action(Action::FormAlliance {
        proposer_agent_id: "c".to_string(),
        alliance_id: "alliance.blue".to_string(),
        members: vec!["d".to_string()],
        charter: "charter.blue".to_string(),
    });
    world.step().expect("form blue alliance");

    world.submit_action(Action::DeclareWar {
        initiator_agent_id: "a".to_string(),
        war_id: "war.reject.cost".to_string(),
        aggressor_alliance_id: "alliance.red".to_string(),
        defender_alliance_id: "alliance.blue".to_string(),
        objective: "no budget".to_string(),
        intensity: 3,
    });
    world
        .step()
        .expect("reject war for insufficient mobilization");
    match last_domain_event(&world) {
        DomainEvent::ActionRejected {
            reason:
                RejectReason::InsufficientResource {
                    kind: ResourceKind::Electricity,
                    ..
                },
            ..
        } => {}
        other => panic!("unexpected event: {other:?}"),
    }

    set_agent_resources(&mut world, "a", 120, 120);
    set_agent_resources(&mut world, "b", 80, 60);
    set_agent_resources(&mut world, "c", 90, 70);
    set_agent_resources(&mut world, "d", 60, 50);
    let before_a_electricity = world
        .agent_resource_balance("a", ResourceKind::Electricity)
        .expect("a electricity before war");
    let before_a_data = world
        .agent_resource_balance("a", ResourceKind::Data)
        .expect("a data before war");

    world.submit_action(Action::DeclareWar {
        initiator_agent_id: "a".to_string(),
        war_id: "war.outcome".to_string(),
        aggressor_alliance_id: "alliance.red".to_string(),
        defender_alliance_id: "alliance.blue".to_string(),
        objective: "hold belt".to_string(),
        intensity: 3,
    });
    world.step().expect("declare war with mobilization");
    let war = world.state().wars.get("war.outcome").expect("war state");
    assert_eq!(war.declared_mobilization_electricity_cost, 24);
    assert_eq!(war.declared_mobilization_data_cost, 17);
    let after_a_electricity = world
        .agent_resource_balance("a", ResourceKind::Electricity)
        .expect("a electricity after declare");
    let after_a_data = world
        .agent_resource_balance("a", ResourceKind::Data)
        .expect("a data after declare");
    assert_eq!(
        before_a_electricity - after_a_electricity,
        war.declared_mobilization_electricity_cost
    );
    assert_eq!(
        before_a_data - after_a_data,
        war.declared_mobilization_data_cost
    );

    world.submit_action(Action::JoinAlliance {
        operator_agent_id: "a".to_string(),
        alliance_id: "alliance.red".to_string(),
        member_agent_id: "e".to_string(),
    });
    world.step().expect("join during active war rejected");
    match last_domain_event(&world) {
        DomainEvent::ActionRejected {
            reason: RejectReason::RuleDenied { notes },
            ..
        } => {
            assert!(
                notes
                    .iter()
                    .any(|note| note.contains("cannot change members"))
            );
        }
        other => panic!("unexpected event: {other:?}"),
    }

    for _ in 0..12 {
        world.step().expect("advance war lifecycle");
    }
    let war = world
        .state()
        .wars
        .get("war.outcome")
        .expect("war after conclude");
    assert!(!war.active);
    assert!(
        war.participant_outcomes
            .iter()
            .any(|item| item.electricity_delta < 0)
    );
    assert!(
        war.participant_outcomes
            .iter()
            .any(|item| item.electricity_delta > 0)
    );
    assert!(
        war.participant_outcomes
            .iter()
            .any(|item| item.reputation_delta != 0)
    );
    let total_electricity_delta: i64 = war
        .participant_outcomes
        .iter()
        .map(|item| item.electricity_delta)
        .sum();
    let total_data_delta: i64 = war
        .participant_outcomes
        .iter()
        .map(|item| item.data_delta)
        .sum();
    assert_eq!(total_electricity_delta, 0);
    assert_eq!(total_data_delta, 0);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn meta_progress_unlocks_track_tiers() {
    let mut world = World::new();
    register_agents(&mut world, &["a", "b"]);

    world.submit_action(Action::GrantMetaProgress {
        operator_agent_id: "a".to_string(),
        target_agent_id: "b".to_string(),
        track: "campaign".to_string(),
        points: 20,
        achievement_id: None,
    });
    world.step().expect("grant bronze points");

    world.submit_action(Action::GrantMetaProgress {
        operator_agent_id: "a".to_string(),
        target_agent_id: "b".to_string(),
        track: "campaign".to_string(),
        points: 30,
        achievement_id: None,
    });
    world.step().expect("grant silver points");

    world.submit_action(Action::GrantMetaProgress {
        operator_agent_id: "a".to_string(),
        target_agent_id: "b".to_string(),
        track: "campaign".to_string(),
        points: 50,
        achievement_id: None,
    });
    world.step().expect("grant gold points");

    let progress = world.state().meta_progress.get("b").expect("meta progress");
    assert_eq!(progress.track_points.get("campaign"), Some(&100));
    let tiers = progress
        .unlocked_tiers
        .get("campaign")
        .expect("campaign tiers");
    assert!(tiers.iter().any(|tier| tier == "bronze"));
    assert!(tiers.iter().any(|tier| tier == "silver"));
    assert!(tiers.iter().any(|tier| tier == "gold"));
    assert!(
        progress
            .achievements
            .iter()
            .any(|value| value == "tier.campaign.bronze")
    );
    assert!(
        progress
            .achievements
            .iter()
            .any(|value| value == "tier.campaign.silver")
    );
    assert!(
        progress
            .achievements
            .iter()
            .any(|value| value == "tier.campaign.gold")
    );
}
