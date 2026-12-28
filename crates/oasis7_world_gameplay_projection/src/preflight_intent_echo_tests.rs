use super::*;
use oasis7_agent_api::standing_policy::StandingPolicyStopKindV1;
use oasis7_agent_api::world_action::GeoPos;
use oasis7_agent_api::world_quote::AgentDelegationGrantV1;
use oasis7_world_state::gameplay_state::StarterOcClaimState;
use oasis7_world_state::{AgentCell, AgentState};

fn sample_state_with_owner(agent_id: &str, owner_id: &str, electricity: i64) -> WorldState {
    let mut state = WorldState::default();
    let mut agent = AgentState::new(agent_id, GeoPos::new(0, 0, 0));
    agent
        .resources
        .set(ResourceKind::Electricity, electricity)
        .expect("set electricity");
    state
        .agents
        .insert(agent_id.to_string(), AgentCell::new(agent, 0));
    state.starter_oc_claims.insert(
        agent_id.to_string(),
        StarterOcClaimState {
            agent_id: agent_id.to_string(),
            player_id: owner_id.to_string(),
            public_key: None,
            amount: 1,
            claimed_at: 0,
            source_treasury_bucket_id: None,
        },
    );
    state
}

fn sample_base_guardrails() -> PolicyHardGuardrails {
    PolicyHardGuardrails {
        electricity_floor: 20,
        max_batch_per_job: 4,
        max_transit_loss_bps: 500,
        min_durability_ppm: 300_000,
    }
}

fn sample_stop_condition(cap: u64) -> StandingPolicyStopConditionV1 {
    StandingPolicyStopConditionV1 {
        kind: StandingPolicyStopKindV1::CumulativeOutputUnits,
        cap,
        target_material_kind: Some("iron_ingot".into()),
    }
}

fn sample_grant_auth(owner_id: &str, agent_id: &str) -> AgentDelegationAuthorizationV1 {
    AgentDelegationAuthorizationV1 {
        grant: AgentDelegationGrantV1 {
            grant_id: "grant-echo-1".into(),
            source_id: format!("starter_claim:{agent_id}:0"),
            issuer_id: owner_id.into(),
            owner_id: owner_id.into(),
            organization_id: None,
            agent_id: agent_id.into(),
            object_id: "factory-1".into(),
            action_kinds: vec!["ScheduleRecipe".into()],
            revision: 1,
            period_id: "p1".into(),
            valid_from_tick: 0,
            valid_until_tick: 120,
            limit_units: 50,
            resource_kind: "electricity".into(),
            revoked: false,
        },
        cost_units: 4,
        spent_units: 12,
        remaining_units: 38,
    }
}

#[test]
fn risk_posture_presets_produce_distinct_valid_guardrails_without_mutating_base() {
    let base = sample_base_guardrails();
    let halt =
        apply_risk_posture_to_guardrails(base, RiskPosturePresetV1::HaltOnRisk, 100, Some(20));
    let balanced =
        apply_risk_posture_to_guardrails(base, RiskPosturePresetV1::Balanced, 100, Some(20));
    let sprint =
        apply_risk_posture_to_guardrails(base, RiskPosturePresetV1::SprintToCap, 100, Some(20));

    assert!(halt.validate().is_ok());
    assert!(balanced.validate().is_ok());
    assert!(sprint.validate().is_ok());

    assert_eq!(halt.electricity_floor, 30);
    assert_eq!(halt.max_batch_per_job, 2);
    assert_eq!(halt.max_transit_loss_bps, 0);
    assert_eq!(halt.min_durability_ppm, 500_000);

    assert_eq!(balanced.electricity_floor, 20);
    assert_eq!(balanced.max_batch_per_job, 4);
    assert_eq!(balanced.max_transit_loss_bps, 500);
    assert_eq!(balanced.min_durability_ppm, 300_000);

    assert_eq!(sprint.electricity_floor, 5);
    assert_eq!(sprint.max_batch_per_job, 16);
    assert_eq!(sprint.max_transit_loss_bps, 500);
    assert_eq!(sprint.min_durability_ppm, 50_000);

    // Base guardrails remain untouched.
    assert_eq!(base, sample_base_guardrails());
}

#[test]
fn sprint_to_cap_respects_narrow_stop_cap_and_warns_of_tradeoff() {
    let state = sample_state_with_owner("agent-1", "player-a", 100);
    let stop = sample_stop_condition(6);
    let echo = derive_preflight_intent_echo(&PreFlightIntentEchoInputV1 {
        state: &state,
        evaluated_at_world_revision: 42,
        authoritative_live_owner_id: None,
        caller_owner_id: Some("player-a"),
        controlled_agent_id: Some("agent-1"),
        raw_goal_text: Some("smelt iron ingots"),
        target_action_hint: None,
        base_guardrails: sample_base_guardrails(),
        risk_posture: RiskPosturePresetV1::SprintToCap,
        stop_condition: Some(&stop),
        delegation_authorization: None,
    });

    assert_eq!(echo.resolved_guardrails.max_batch_per_job, 6);
    assert!(echo.posture_disposition_line.en_us.contains("drawdown"));
    assert!(echo.posture_disposition_line.zh_cn.contains("回压"));
}

#[test]
fn detects_fine_grain_micro_control_verbs_in_zh_cn_and_en_us() {
    let zh = detect_fine_grain_action_translation("走到坐标(12,8)手动搬铁矿")
        .expect("should translate zh-CN micro control");
    assert_eq!(zh.supported_agency_class, "mine_ore");
    assert!(zh.explanation.zh_cn.contains("mine_ore"));

    let en = detect_fine_grain_action_translation(
        "move step by step to waypoint (4,9) and poke slot 2 for iron ingot",
    )
    .expect("should translate en-US micro control");
    assert_eq!(en.supported_agency_class, "refine_iron_ingot");
    assert!(en.explanation.en_us.contains("refine_iron_ingot"));

    assert!(detect_fine_grain_action_translation("produce 10 iron ingots safely").is_none());
}

#[test]
fn detects_stale_revision_and_unauthorized_caller() {
    let state = sample_state_with_owner("agent-1", "player-a", 80);
    let auth = sample_grant_auth("player-a", "agent-1");
    let stop = sample_stop_condition(20);
    let echo = derive_preflight_intent_echo(&PreFlightIntentEchoInputV1 {
        state: &state,
        evaluated_at_world_revision: 17,
        authoritative_live_owner_id: Some(Some("player-a")),
        caller_owner_id: Some("player-b"),
        controlled_agent_id: Some("agent-1"),
        raw_goal_text: Some("走到坐标(12,8)手动搬铁矿"),
        target_action_hint: None,
        base_guardrails: sample_base_guardrails(),
        risk_posture: RiskPosturePresetV1::Balanced,
        stop_condition: Some(&stop),
        delegation_authorization: Some(&auth),
    });

    assert!(!echo.caller_is_authorized_owner);
    assert!(!echo.is_stale_for_revision(17));
    assert!(echo.is_stale_for_revision(18));
    assert!(!echo.readiness.is_stale_for_revision(17));
    assert!(echo.readiness.is_stale_for_revision(18));
    assert_eq!(
        echo.guardrail_ceiling.bound_grant_id.as_deref(),
        Some("grant-echo-1")
    );
    assert_eq!(echo.guardrail_ceiling.grant_remaining_units, Some(38));
    assert_eq!(echo.guardrail_ceiling.grant_valid_until_tick, Some(120));
}

#[test]
fn readiness_invariants_and_json_cbor_roundtrip_are_deterministic() {
    let state = sample_state_with_owner("agent-1", "player-a", 100);
    let auth = sample_grant_auth("player-a", "agent-1");
    let stop = sample_stop_condition(20);
    let input = PreFlightIntentEchoInputV1 {
        state: &state,
        evaluated_at_world_revision: 9,
        authoritative_live_owner_id: None,
        caller_owner_id: Some("player-a"),
        controlled_agent_id: Some("agent-1"),
        raw_goal_text: Some("走到坐标(12,8)手动搬铁矿"),
        target_action_hint: None,
        base_guardrails: sample_base_guardrails(),
        risk_posture: RiskPosturePresetV1::HaltOnRisk,
        stop_condition: Some(&stop),
        delegation_authorization: Some(&auth),
    };

    let echo_a = derive_preflight_intent_echo(&input);
    let echo_b = derive_preflight_intent_echo(&input);
    assert_eq!(echo_a, echo_b);

    assert!(echo_a.caller_is_authorized_owner);
    assert_eq!(echo_a.readiness.phase, SubmissionPhaseV1::DraftPreviewOnly);
    assert!(!echo_a.readiness.mutates_world_state);
    assert!(!echo_a.readiness.reserves_inventory_or_grant);
    assert!(echo_a.readiness.requires_fresh_commit_revalidation);

    let json = serde_json::to_string(&echo_a).expect("serialize JSON");
    let from_json: PreFlightIntentEchoV1 = serde_json::from_str(&json).expect("deserialize JSON");
    assert_eq!(from_json, echo_a);

    let cbor = serde_cbor::to_vec(&echo_a).expect("serialize CBOR");
    let from_cbor: PreFlightIntentEchoV1 = serde_cbor::from_slice(&cbor).expect("deserialize CBOR");
    assert_eq!(from_cbor, echo_a);
}

#[test]
fn token_aware_english_goal_matching_avoids_substring_false_positives() {
    let power =
        detect_fine_grain_action_translation("walk to the power plant to restore electricity")
            .expect("should translate walk to power plant");
    assert_eq!(power.supported_agency_class, "build_power_plant");

    let explore =
        detect_fine_grain_action_translation("walk to the waypoint to explore power plant")
            .expect("should not match ore inside explore");
    assert_eq!(explore.supported_agency_class, "build_power_plant");

    let chinese_slag = detect_fine_grain_action_translation("走到坐标(5,5)清理炉渣")
        .expect("should translate zh-CN slag cleanup");
    assert_eq!(chinese_slag.supported_agency_class, "clear_byproduct");
}

#[test]
fn stop_condition_summary_and_line_2_reflect_kind_units() {
    let state = sample_state_with_owner("agent-1", "player-a", 100);
    let cases = [
        (
            StandingPolicyStopConditionV1 {
                kind: StandingPolicyStopKindV1::CumulativeOutputUnits,
                cap: 20,
                target_material_kind: Some("iron_ingot".into()),
            },
            "封顶 20 单位 iron_ingot",
            "Cap 20 iron_ingot units",
        ),
        (
            StandingPolicyStopConditionV1 {
                kind: StandingPolicyStopKindV1::CumulativeOutputUnits,
                cap: 15,
                target_material_kind: None,
            },
            "累计产出 15 单位",
            "Cap 15 output units",
        ),
        (
            StandingPolicyStopConditionV1 {
                kind: StandingPolicyStopKindV1::CompletedCycles,
                cap: 6,
                target_material_kind: Some("iron_ingot".into()),
            },
            "封顶 6 批次周期（目标 iron_ingot）",
            "Cap 6 cycles (scope: iron_ingot)",
        ),
        (
            StandingPolicyStopConditionV1 {
                kind: StandingPolicyStopKindV1::CompletedCycles,
                cap: 4,
                target_material_kind: None,
            },
            "封顶 4 批次周期",
            "Cap 4 cycles",
        ),
    ];

    for (stop, expected_zh, expected_en) in cases {
        let echo = derive_preflight_intent_echo(&PreFlightIntentEchoInputV1 {
            state: &state,
            evaluated_at_world_revision: 12,
            authoritative_live_owner_id: None,
            caller_owner_id: Some("player-a"),
            controlled_agent_id: Some("agent-1"),
            raw_goal_text: Some("smelt iron ingots"),
            target_action_hint: None,
            base_guardrails: sample_base_guardrails(),
            risk_posture: RiskPosturePresetV1::Balanced,
            stop_condition: Some(&stop),
            delegation_authorization: None,
        });

        let summary = echo
            .guardrail_ceiling
            .stop_condition_summary
            .as_ref()
            .expect("stop_condition_summary present");
        assert_eq!(summary.zh_cn, expected_zh);
        assert_eq!(summary.en_us, expected_en);
        assert!(echo.guardrail_ceiling_line.zh_cn.contains(expected_zh));
        assert!(echo.guardrail_ceiling_line.en_us.contains(expected_en));
    }
}
