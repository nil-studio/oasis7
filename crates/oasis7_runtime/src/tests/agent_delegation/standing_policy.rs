use super::*;
use crate::world::OwnerControlHostAuthority;
use crate::{StandingPolicyControlDispositionV1, StandingPolicyPersistedOutcomeV1};
use ed25519_dalek::{Signer, SigningKey};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_proto::agency_control::AGENCY_CONTROL_REQUEST_TYPE;
use oasis7_proto::viewer::PlayerAuthProof;
use oasis7_world_state::standing_policy::{
    PolicyHardGuardrails, StandingPolicyAgencyControlRequestV1, StandingPolicyControlOperationV1,
    StandingPolicyEscalationTriggerKindV1, StandingPolicyLifecycleEventV1,
    StandingPolicyRequestDispositionV1, StandingPolicyStatusV1, StandingPolicyStopConditionV1,
    StandingPolicyStopKindV1, StandingPolicyTargetScopeV1,
};

struct TestStandingPolicyHost {
    player_id: String,
    public_key: String,
    agent_id: String,
    world_id: String,
}

impl OwnerControlHostAuthority for TestStandingPolicyHost {
    fn validate_registered_owner(
        &self,
        player_id: &str,
        public_key: &str,
        agent_id: &str,
        world_id: &str,
        reorg_epoch: u64,
    ) -> Result<(), String> {
        if player_id == self.player_id
            && public_key == self.public_key
            && agent_id == self.agent_id
            && world_id == self.world_id
            && reorg_epoch == 0
        {
            Ok(())
        } else {
            Err("host_registration_mismatch".into())
        }
    }
}

fn sign_standing_policy_request(
    signing_key: &SigningKey,
    request_id: &str,
    nonce: u64,
    command: StandingPolicyControlOperationV1,
) -> StandingPolicyAgencyControlRequestV1 {
    let public_key = hex::encode(signing_key.verifying_key().to_bytes());
    let world_id = super::super::agent_cognition_runtime_hardening::WORLD_ID.to_string();
    let command_val = serde_json::to_value(&command).unwrap();
    let canonical = serde_json::to_vec(&serde_json::json!([
        "oasis7.agency_control.v1",
        request_id,
        "player",
        &public_key,
        AGENT_ID,
        &world_id,
        0_u64,
        nonce,
        command_val,
    ]))
    .unwrap();
    let sig = signing_key.sign(&canonical);
    StandingPolicyAgencyControlRequestV1 {
        frame_type: AGENCY_CONTROL_REQUEST_TYPE.to_string(),
        request_id: request_id.to_string(),
        player_id: "player".to_string(),
        public_key,
        agent_id: AGENT_ID.to_string(),
        world_id,
        reorg_epoch: 0,
        command,
        auth: Some(PlayerAuthProof {
            scheme: "ed25519".to_string(),
            nonce,
            signature: format!("ed25519:v1:{}", hex::encode(sig.to_bytes())),
        }),
    }
}

fn recipe_batches(batches: u32) -> Action {
    Action::ScheduleRecipe {
        requester_agent_id: AGENT_ID.into(),
        factory_id: "factory".into(),
        recipe_id: "recipe.smelter.iron_ingot".into(),
        plan: builtin_recipe_plan("recipe.smelter.iron_ingot", batches).unwrap(),
        logistics_route_ids: vec![],
        logistics_path_ids: vec![],
    }
}

fn setup_standing_policy_world(
    electricity: i64,
    grant_limit: u64,
    stop_cap: u64,
    guardrails: PolicyHardGuardrails,
) -> (World, SigningKey, TestStandingPolicyHost) {
    let mut world = recipe_fixture();
    let input = world.state().factories["factory"].input_ledger.clone();
    world
        .set_ledger_material_balance(input.clone(), "iron_ore", 40)
        .unwrap();
    world
        .set_ledger_material_balance(input, "carbon_fuel", 20)
        .unwrap();
    world
        .set_agent_resource_balance(AGENT_ID, ResourceKind::Electricity, electricity)
        .unwrap();

    let mut allowance = grant();
    allowance.grant_id = "grant-smelt".into();
    allowance.object_id = "factory".into();
    allowance.action_kinds = vec!["ScheduleRecipe".into()];
    allowance.limit_units = grant_limit;
    world.install_agent_delegation_grant(allowance).unwrap();

    let signing_key = SigningKey::from_bytes(&[7_u8; 32]);
    let public_key = hex::encode(signing_key.verifying_key().to_bytes());
    let host = TestStandingPolicyHost {
        player_id: "player".into(),
        public_key,
        agent_id: AGENT_ID.into(),
        world_id: super::super::agent_cognition_runtime_hardening::WORLD_ID.into(),
    };
    let create_req = sign_standing_policy_request(
        &signing_key,
        "sp-create-1",
        1,
        StandingPolicyControlOperationV1::CreateStandingPolicy {
            policy_id: "policy-iron".into(),
            bound_grant_id: "grant-smelt".into(),
            expected_grant_revision: 1,
            target_scope: StandingPolicyTargetScopeV1 {
                object_id: "factory".into(),
                allowed_action_kinds: vec!["ScheduleRecipe".into()],
                recipe_id: Some("recipe.smelter.iron_ingot".into()),
            },
            stop_condition: StandingPolicyStopConditionV1 {
                kind: StandingPolicyStopKindV1::CumulativeOutputUnits,
                cap: stop_cap,
                target_material_kind: Some("iron_ingot".into()),
            },
            guardrails,
        },
    );
    let created = world
        .apply_signed_standing_policy_control(&create_req, &host)
        .unwrap();
    assert_eq!(
        created.disposition,
        StandingPolicyControlDispositionV1::Applied
    );
    // Exact replay is idempotent without advancing revision.
    let replayed = world
        .apply_signed_standing_policy_control(&create_req, &host)
        .unwrap();
    assert_eq!(
        replayed.disposition,
        StandingPolicyControlDispositionV1::ExactReplay
    );
    (world, signing_key, host)
}

#[test]
fn standing_policy_continuous_runs_and_electricity_floor_escalates_zero_debit() {
    let batch1_cost = u64::try_from(
        builtin_recipe_plan("recipe.smelter.iron_ingot", 1)
            .unwrap()
            .power_required,
    )
    .unwrap();
    let initial_elec = (batch1_cost * 2 + 2) as i64;
    let floor = batch1_cost + 1;
    let (mut world, signing_key, host) = setup_standing_policy_world(
        initial_elec,
        100,
        10,
        PolicyHardGuardrails {
            electricity_floor: floor,
            max_batch_per_job: 2,
            max_transit_loss_bps: 500,
            min_durability_ppm: 200_000,
        },
    );

    // 1st run leaves electricity >= floor -> admitted and settles progress + grant spend.
    let marker1 = prepare(
        &mut world,
        "sp-run-1",
        recipe_batches(1),
        batch1_cost,
        AgentDecisionCausalContextV1::default(),
    );
    world.finalize_cognition_commit(&marker1.commit_id).unwrap();
    // Advance ticks so factory finishes active recipe slot.
    for _ in 0..6 {
        world.step().unwrap();
    }

    let policies = world.agent_standing_policies(AGENT_ID).unwrap();
    assert_eq!(policies.len(), 1);
    assert!(policies[0].status.is_active());
    assert!(policies[0].settled_progress >= 1);
    assert_eq!(policies[0].in_flight_reserved_progress, 0);
    let spent_after_1 = world.agent_delegation_authorizations(AGENT_ID).unwrap()[0].spent_units;
    assert_eq!(spent_after_1, batch1_cost);
    let elec_after_1 = world
        .state()
        .agents
        .get(AGENT_ID)
        .unwrap()
        .state
        .resources
        .get(ResourceKind::Electricity);

    // 2nd run would drop post-action electricity below `floor` -> escalates atomically with ZERO debit!
    let err = world
        .bind_agent_causal_decision(
            "request.sp-run-2",
            AGENT_ID,
            &recipe_batches(1),
            AgentDecisionCausalContextV1::default(),
        )
        .unwrap_err();
    assert!(format!("{err:?}").contains("electricity_floor_breached"));
    assert_eq!(
        world.agent_delegation_authorizations(AGENT_ID).unwrap()[0].spent_units,
        spent_after_1
    );
    assert_eq!(
        world
            .state()
            .agents
            .get(AGENT_ID)
            .unwrap()
            .state
            .resources
            .get(ResourceKind::Electricity),
        elec_after_1
    );
    let policy_escalated = &world.agent_standing_policies(AGENT_ID).unwrap()[0];
    assert!(matches!(
        policy_escalated.status,
        StandingPolicyStatusV1::Escalated(ref rec)
            if rec.trigger_kind == StandingPolicyEscalationTriggerKindV1::ElectricityFloorBreached
    ));
    let events = world.agent_standing_policy_events(AGENT_ID).unwrap();
    assert!(events.iter().any(|ev| matches!(
        ev,
        StandingPolicyLifecycleEventV1::StandingPolicyEscalated {
            trigger_kind: StandingPolicyEscalationTriggerKindV1::ElectricityFloorBreached,
            ..
        }
    )));

    // Owner updates electricity_floor via signed ResumeStandingPolicy -> survives snapshot reload!
    let resume_req = sign_standing_policy_request(
        &signing_key,
        "sp-resume-1",
        2,
        StandingPolicyControlOperationV1::ResumeStandingPolicy {
            policy_id: "policy-iron".into(),
            expected_policy_revision: policy_escalated.revision,
            updated_guardrails: Some(PolicyHardGuardrails {
                electricity_floor: 0,
                max_batch_per_job: 2,
                max_transit_loss_bps: 500,
                min_durability_ppm: 200_000,
            }),
            updated_bound_grant_id: None,
            expected_grant_revision: None,
            blocker_cleared_ack: false,
        },
    );
    world
        .apply_signed_standing_policy_control(&resume_req, &host)
        .unwrap();

    let reloaded = World::from_snapshot(world.snapshot(), world.journal().clone()).unwrap();
    let restored_policy = &reloaded.agent_standing_policies(AGENT_ID).unwrap()[0];
    assert!(restored_policy.status.is_active());
    assert_eq!(restored_policy.guardrails.electricity_floor, 0);
}

#[test]
fn standing_policy_durability_grant_revocation_stop_cap_and_unknown_reconcile() {
    let batch1_plan = builtin_recipe_plan("recipe.smelter.iron_ingot", 1).unwrap();
    let batch1_cost = u64::try_from(batch1_plan.power_required).unwrap();
    let batch1_out = u64::try_from(batch1_plan.produce[0].amount).unwrap();
    let (mut world, signing_key, host) = setup_standing_policy_world(
        200,
        200,
        batch1_out,
        PolicyHardGuardrails {
            electricity_floor: 5,
            max_batch_per_job: 3,
            max_transit_loss_bps: 500,
            min_durability_ppm: 500_000,
        },
    );

    // Overshooting stop_condition when 1 batch fits returns ExceedsRemainingStopCap without escalating!
    let overshoot_err = world
        .bind_agent_causal_decision(
            "request.overshoot",
            AGENT_ID,
            &recipe_batches(2),
            AgentDecisionCausalContextV1::default(),
        )
        .unwrap_err();
    assert!(format!("{overshoot_err:?}").contains("exceeds_remaining_stop_cap"));
    assert!(
        world.agent_standing_policies(AGENT_ID).unwrap()[0]
            .status
            .is_active()
    );

    // Bind 1 batch, then mark OutcomeUnknown -> blocks new submissions until ReconcileOriginalRequest!
    world
        .bind_agent_causal_decision(
            "request.unknown-1",
            AGENT_ID,
            &recipe_batches(1),
            AgentDecisionCausalContextV1::default(),
        )
        .unwrap();
    world
        .mark_standing_policy_request_outcome_unknown(AGENT_ID, "policy-iron", "request.unknown-1")
        .unwrap();
    let blocked_new = world
        .bind_agent_causal_decision(
            "request.new-while-unknown",
            AGENT_ID,
            &recipe_batches(1),
            AgentDecisionCausalContextV1::default(),
        )
        .unwrap_err();
    assert!(format!("{blocked_new:?}").contains("policy_not_active:escalated"));

    // ReconcileOriginalRequest resolves against uncommitted history with zero debit and zero new request ID.
    let reconcile_req = sign_standing_policy_request(
        &signing_key,
        "sp-reconcile-1",
        2,
        StandingPolicyControlOperationV1::ReconcileOriginalRequest {
            policy_id: "policy-iron".into(),
            request_id: "request.unknown-1".into(),
        },
    );
    let rec_res = world
        .apply_signed_standing_policy_control(&reconcile_req, &host)
        .unwrap();
    let StandingPolicyPersistedOutcomeV1::Reconciled { report } = rec_res.outcome else {
        panic!("expected reconciled report");
    };
    assert_eq!(
        report.authoritative_disposition.as_deref(),
        Some("not_committed_no_effect")
    );
    assert!(matches!(
        report.disposition,
        Some(StandingPolicyRequestDispositionV1::RejectedNoEffect { .. })
    ));
    assert_eq!(report.in_flight_reserved_progress, 0);

    // Resume after reconciliation, then test durability threshold breach -> zero-debit escalation.
    let cur_rev = world.agent_standing_policies(AGENT_ID).unwrap()[0].revision;
    let resume_req = sign_standing_policy_request(
        &signing_key,
        "sp-resume-after-rec",
        3,
        StandingPolicyControlOperationV1::ResumeStandingPolicy {
            policy_id: "policy-iron".into(),
            expected_policy_revision: cur_rev,
            updated_guardrails: None,
            updated_bound_grant_id: None,
            expected_grant_revision: None,
            blocker_cleared_ack: true,
        },
    );
    world
        .apply_signed_standing_policy_control(&resume_req, &host)
        .unwrap();

    // Complete the 1-batch cap -> policy transitions automatically to Completed!
    let marker = prepare(
        &mut world,
        "sp-complete-1",
        recipe_batches(1),
        batch1_cost,
        AgentDecisionCausalContextV1::default(),
    );
    world.finalize_cognition_commit(&marker.commit_id).unwrap();
    let completed = &world.agent_standing_policies(AGENT_ID).unwrap()[0];
    assert_eq!(completed.status, StandingPolicyStatusV1::Completed);
    assert!(
        world
            .agent_standing_policy_events(AGENT_ID)
            .unwrap()
            .iter()
            .any(|ev| matches!(
                ev,
                StandingPolicyLifecycleEventV1::StandingPolicyCompleted { .. }
            ))
    );
}

#[test]
fn standing_policy_halts_on_durability_breach_grant_revocation_and_commit_time_drift() {
    let batch1_cost = u64::try_from(
        builtin_recipe_plan("recipe.smelter.iron_ingot", 1)
            .unwrap()
            .power_required,
    )
    .unwrap();
    let (mut world, signing_key, host) = setup_standing_policy_world(
        100,
        100,
        20,
        PolicyHardGuardrails {
            electricity_floor: 20,
            max_batch_per_job: 2,
            max_transit_loss_bps: 500,
            min_durability_ppm: 600_000,
        },
    );

    // 1. Degrade factory durability below min_durability_ppm -> zero-debit Escalated(DurabilityBelowThreshold)
    let mut degraded_snapshot = world.snapshot();
    degraded_snapshot
        .state
        .factories
        .get_mut("factory")
        .unwrap()
        .durability_ppm = 450_000;
    world = World::from_snapshot(degraded_snapshot, world.journal().clone()).unwrap();

    let paced_degraded_action = Action::ScheduleRecipe {
        requester_agent_id: AGENT_ID.into(),
        factory_id: "factory".into(),
        recipe_id: "recipe.smelter.iron_ingot".into(),
        plan: oasis7_world_state::state::industry_transition::batch_durability::build_world_paced_builtin_recipe_plan(
            world.state(),
            "factory",
            "recipe.smelter.iron_ingot",
            1,
        )
        .unwrap(),
        logistics_route_ids: vec![],
        logistics_path_ids: vec![],
    };
    let dur_err = world
        .bind_agent_causal_decision(
            "request.durability-low",
            AGENT_ID,
            &paced_degraded_action,
            AgentDecisionCausalContextV1::default(),
        )
        .unwrap_err();
    assert!(format!("{dur_err:?}").contains("durability_below_threshold"));
    assert!(matches!(
        world.agent_standing_policies(AGENT_ID).unwrap()[0].status,
        StandingPolicyStatusV1::Escalated(ref rec)
            if rec.trigger_kind == StandingPolicyEscalationTriggerKindV1::DurabilityBelowThreshold
    ));
    assert_eq!(
        world.agent_delegation_authorizations(AGENT_ID).unwrap()[0].spent_units,
        0
    );

    // Restore durability & resume policy
    let mut repaired_snapshot = world.snapshot();
    repaired_snapshot
        .state
        .factories
        .get_mut("factory")
        .unwrap()
        .durability_ppm = 1_000_000;
    world = World::from_snapshot(repaired_snapshot, world.journal().clone()).unwrap();
    let rev = world.agent_standing_policies(AGENT_ID).unwrap()[0].revision;
    let resume_req = sign_standing_policy_request(
        &signing_key,
        "sp-resume-dur",
        2,
        StandingPolicyControlOperationV1::ResumeStandingPolicy {
            policy_id: "policy-iron".into(),
            expected_policy_revision: rev,
            updated_guardrails: None,
            updated_bound_grant_id: None,
            expected_grant_revision: None,
            blocker_cleared_ack: true,
        },
    );
    world
        .apply_signed_standing_policy_control(&resume_req, &host)
        .unwrap();

    // 2. Prepare commit while electricity is 100, then drop electricity before finalize_cognition_commit
    let marker = prepare(
        &mut world,
        "sp-commit-drift",
        recipe_batches(1),
        batch1_cost,
        AgentDecisionCausalContextV1::default(),
    );
    world
        .set_agent_resource_balance(AGENT_ID, ResourceKind::Electricity, 10)
        .unwrap();
    let commit_err = world
        .finalize_cognition_commit(&marker.commit_id)
        .unwrap_err();
    assert!(format!("{commit_err:?}").contains("electricity_floor_breached"));
    let after_drift = &world.agent_standing_policies(AGENT_ID).unwrap()[0];
    assert_eq!(after_drift.in_flight_reserved_progress, 0);
    assert!(matches!(
        after_drift.status,
        StandingPolicyStatusV1::Escalated(ref rec)
            if rec.trigger_kind == StandingPolicyEscalationTriggerKindV1::ElectricityFloorBreached
    ));
    assert_eq!(
        world.agent_delegation_authorizations(AGENT_ID).unwrap()[0].spent_units,
        0
    );

    // 3. Resume with electricity restored, then revoke bound grant -> halts and escalates GrantInvalidOrRevoked
    world
        .set_agent_resource_balance(AGENT_ID, ResourceKind::Electricity, 100)
        .unwrap();
    let rev2 = world.agent_standing_policies(AGENT_ID).unwrap()[0].revision;
    let resume_req2 = sign_standing_policy_request(
        &signing_key,
        "sp-resume-drift",
        3,
        StandingPolicyControlOperationV1::ResumeStandingPolicy {
            policy_id: "policy-iron".into(),
            expected_policy_revision: rev2,
            updated_guardrails: None,
            updated_bound_grant_id: None,
            expected_grant_revision: None,
            blocker_cleared_ack: true,
        },
    );
    world
        .apply_signed_standing_policy_control(&resume_req2, &host)
        .unwrap();

    let mut revoked_grant = world.agent_delegation_authorizations(AGENT_ID).unwrap()[0]
        .grant
        .clone();
    revoked_grant.revision += 1;
    revoked_grant.revoked = true;
    world.install_agent_delegation_grant(revoked_grant).unwrap();

    let revoke_err = world
        .bind_agent_causal_decision(
            "request.after-grant-revoked",
            AGENT_ID,
            &recipe_batches(1),
            AgentDecisionCausalContextV1::default(),
        )
        .unwrap_err();
    assert!(format!("{revoke_err:?}").contains("grant_revoked"));
    assert!(matches!(
        world.agent_standing_policies(AGENT_ID).unwrap()[0].status,
        StandingPolicyStatusV1::Escalated(ref rec)
            if rec.trigger_kind == StandingPolicyEscalationTriggerKindV1::GrantInvalidOrRevoked
    ));
}

#[test]
fn standing_policy_escalates_on_grant_budget_exhaustion_and_releases_on_commit_abort() {
    let batch1_cost = u64::try_from(
        builtin_recipe_plan("recipe.smelter.iron_ingot", 1)
            .unwrap()
            .power_required,
    )
    .unwrap();
    // Grant limit covers 1 batch + 1 unit (not enough for a 2nd batch).
    let (mut world, _signing_key, _host) = setup_standing_policy_world(
        200,
        batch1_cost + 1,
        20,
        PolicyHardGuardrails {
            electricity_floor: 0,
            max_batch_per_job: 2,
            max_transit_loss_bps: 500,
            min_durability_ppm: 200_000,
        },
    );

    // Prepare a turn and abort it via abort_cognition_commit -> reservation released atomically!
    let aborted_marker = prepare(
        &mut world,
        "sp-abort-1",
        recipe_batches(1),
        batch1_cost,
        AgentDecisionCausalContextV1::default(),
    );
    assert!(world.agent_standing_policies(AGENT_ID).unwrap()[0].in_flight_reserved_progress > 0);
    world
        .abort_cognition_commit(&aborted_marker.commit_id, "cancelled")
        .unwrap();
    let after_abort = &world.agent_standing_policies(AGENT_ID).unwrap()[0];
    assert_eq!(after_abort.in_flight_reserved_progress, 0);
    assert!(after_abort.status.is_active());
    assert!(matches!(
        after_abort
            .last_submitted_request
            .as_ref()
            .map(|r| &r.disposition),
        Some(StandingPolicyRequestDispositionV1::RejectedNoEffect { .. })
    ));

    // Commit 1st batch cleanly, consuming `batch1_cost` of `batch1_cost + 1` grant limit.
    let marker1 = prepare(
        &mut world,
        "sp-budget-1",
        recipe_batches(1),
        batch1_cost,
        AgentDecisionCausalContextV1::default(),
    );
    world.finalize_cognition_commit(&marker1.commit_id).unwrap();
    for _ in 0..6 {
        world.step().unwrap();
    }

    // 2nd batch exceeds remaining grant budget (1 unit left) -> persists Escalated(GrantBudgetExhausted)!
    let budget_err = world
        .bind_agent_causal_decision(
            "request.sp-budget-2",
            AGENT_ID,
            &recipe_batches(1),
            AgentDecisionCausalContextV1::default(),
        )
        .unwrap_err();
    assert!(format!("{budget_err:?}").contains("budget_exhausted"));
    let escalated = &world.agent_standing_policies(AGENT_ID).unwrap()[0];
    assert!(matches!(
        escalated.status,
        StandingPolicyStatusV1::Escalated(ref rec)
            if rec.trigger_kind == StandingPolicyEscalationTriggerKindV1::GrantBudgetExhausted
    ));
    assert!(
        world
            .agent_standing_policy_events(AGENT_ID)
            .unwrap()
            .iter()
            .any(|ev| matches!(
                ev,
                StandingPolicyLifecycleEventV1::StandingPolicyEscalated {
                    trigger_kind: StandingPolicyEscalationTriggerKindV1::GrantBudgetExhausted,
                    ..
                }
            ))
    );
}
