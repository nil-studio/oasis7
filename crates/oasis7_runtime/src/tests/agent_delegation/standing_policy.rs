use super::*;
use crate::world::OwnerControlHostAuthority;
use crate::{StandingPolicyControlDispositionV1, StandingPolicyPersistedOutcomeV1};
use ed25519_dalek::SigningKey;
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_proto::agency_control::AGENCY_CONTROL_REQUEST_TYPE;
use oasis7_proto::player_auth::sign_agency_control_auth_proof;
use oasis7_world_state::standing_policy::{
    PolicyHardGuardrails, StandingPolicyAgencyControlRequestV1, StandingPolicyControlOperationV1,
    StandingPolicyEscalationTriggerKindV1, StandingPolicyLifecycleEventV1,
    StandingPolicyRequestDispositionV1, StandingPolicyStatusV1, StandingPolicyStopConditionV1,
    StandingPolicyStopKindV1, StandingPolicyTargetScopeV1,
};

struct TestHost(String);
impl OwnerControlHostAuthority for TestHost {
    fn validate_registered_owner(
        &self,
        pid: &str,
        pk: &str,
        aid: &str,
        wid: &str,
        epoch: u64,
    ) -> Result<(), String> {
        let exp_wid = super::super::agent_cognition_runtime_hardening::WORLD_ID;
        if (pid, pk, aid, wid, epoch) == ("player", self.0.as_str(), AGENT_ID, exp_wid, 0) {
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
    let private_key = hex::encode(signing_key.to_bytes());
    let world_id = super::super::agent_cognition_runtime_hardening::WORLD_ID.to_string();
    let command_val = serde_json::to_value(&command).unwrap();
    let auth = sign_agency_control_auth_proof(
        request_id,
        "player",
        &public_key,
        AGENT_ID,
        &world_id,
        0,
        &command_val,
        nonce,
        &public_key,
        &private_key,
    )
    .unwrap();
    StandingPolicyAgencyControlRequestV1 {
        frame_type: AGENCY_CONTROL_REQUEST_TYPE.to_string(),
        request_id: request_id.to_string(),
        player_id: "player".to_string(),
        public_key,
        agent_id: AGENT_ID.to_string(),
        world_id,
        reorg_epoch: 0,
        command,
        auth: Some(auth),
    }
}

fn guardrails(floor: u64, max_batch: u32, min_dur: u32) -> PolicyHardGuardrails {
    PolicyHardGuardrails {
        electricity_floor: floor,
        max_batch_per_job: max_batch,
        max_transit_loss_bps: 500,
        min_durability_ppm: min_dur,
    }
}

fn create_iron_policy_cmd(
    policy_id: &str,
    stop_cap: u64,
    guardrails: PolicyHardGuardrails,
) -> StandingPolicyControlOperationV1 {
    StandingPolicyControlOperationV1::CreateStandingPolicy {
        policy_id: policy_id.into(),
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
    }
}

struct OwnerCtx {
    key: SigningKey,
    host: TestHost,
}

impl OwnerCtx {
    fn pause(&self, world: &mut World, nonce: u64, policy_id: &str) {
        let rev = current_policy(world).revision;
        let op = StandingPolicyControlOperationV1::PauseStandingPolicy {
            policy_id: policy_id.into(),
            expected_policy_revision: rev,
        };
        let req = sign_standing_policy_request(&self.key, &format!("sp-p-{nonce}"), nonce, op);
        world
            .apply_signed_standing_policy_control(&req, &self.host)
            .unwrap();
    }
    fn resume(
        &self,
        world: &mut World,
        nonce: u64,
        policy_id: &str,
        g: Option<PolicyHardGuardrails>,
        ack: bool,
    ) -> Result<StandingPolicyRuntimeControlResultV1, StandingPolicyControlErrorV1> {
        let rev = current_policy(world).revision;
        let op = StandingPolicyControlOperationV1::ResumeStandingPolicy {
            policy_id: policy_id.into(),
            expected_policy_revision: rev,
            updated_guardrails: g,
            updated_bound_grant_id: None,
            expected_grant_revision: None,
            blocker_cleared_ack: ack,
        };
        let req = sign_standing_policy_request(&self.key, &format!("sp-r-{nonce}"), nonce, op);
        world.apply_signed_standing_policy_control(&req, &self.host)
    }
}

fn install_smelt_grant(world: &mut World, limit_units: u64) {
    let mut allowance = grant();
    allowance.grant_id = "grant-smelt".into();
    allowance.object_id = "factory".into();
    allowance.action_kinds = vec!["ScheduleRecipe".into()];
    allowance.limit_units = limit_units;
    world.install_agent_delegation_grant(allowance).unwrap();
}

fn stale_act_envelope(world: &World, nonce: &str, action: Action) -> AgentDecisionEnvelopeV1 {
    let mut env = envelope(world);
    env.action = serde_json::to_value(action).unwrap();
    env.agent_turn_id = format!("turn.{nonce}");
    env.decision_request_id = format!("request.{nonce}");
    env.base_tick = world.state().time + 50;
    env.decision_kind = "act".into();
    env.decision_digest = env.derive_decision_digest();
    env.envelope_digest = env.derive_envelope_digest();
    env.provider_invocation_key = env.derive_provider_invocation_key();
    env.envelope_idempotency_key = env.derive_envelope_idempotency_key();
    env
}

fn set_factory_durability(world: &mut World, durability_ppm: i64) {
    world
        .mutate_state_and_refresh_tick_consensus_for_test(|state| {
            state.factories.get_mut("factory").unwrap().durability_ppm = durability_ppm;
        })
        .unwrap();
    *world = restore_owner_world(world);
    assert_eq!(
        world.state().factories["factory"].durability_ppm,
        durability_ppm
    );
}

fn assert_escalated(world: &World, kind: StandingPolicyEscalationTriggerKindV1) {
    assert!(
        matches!(current_policy(world).status, StandingPolicyStatusV1::Escalated(ref rec) if rec.trigger_kind == kind)
    );
    assert!(world.agent_standing_policy_events(AGENT_ID).unwrap().iter().any(|ev| matches!(
        ev,
        StandingPolicyLifecycleEventV1::StandingPolicyEscalated { trigger_kind, .. } if *trigger_kind == kind
    )));
}

fn assert_floor_denial_without_debit(world: &World, electricity: i64) {
    assert_eq!(current_policy(world).in_flight_reserved_progress, 0);
    assert_escalated(
        world,
        StandingPolicyEscalationTriggerKindV1::ElectricityFloorBreached,
    );
    assert_eq!(
        world.agent_delegation_authorizations(AGENT_ID).unwrap()[0].spent_units,
        0
    );
    assert_eq!(
        world.state().agents[AGENT_ID]
            .state
            .resources
            .get(ResourceKind::Electricity),
        electricity
    );
}

fn batch1_power() -> u64 {
    u64::try_from(
        builtin_recipe_plan("recipe.smelter.iron_ingot", 1)
            .unwrap()
            .power_required,
    )
    .unwrap()
}

fn current_policy(w: &World) -> oasis7_world_state::standing_policy::StandingPolicyV1 {
    w.agent_standing_policies(AGENT_ID).unwrap().remove(0)
}
fn bind_default(world: &mut World, req_id: &str, action: &Action) -> Result<(), WorldError> {
    world.bind_agent_causal_decision(req_id, AGENT_ID, action, Default::default())
}

fn prepare_recipe(world: &mut World, nonce: &str, batches: u32, cost: u64) -> WorldCommitRecordV1 {
    prepare(
        world,
        nonce,
        recipe_batches(batches),
        cost,
        Default::default(),
    )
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
) -> (World, OwnerCtx) {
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
    // The fixture setters change balances after the last factory tick.
    // Refresh that tick before installing any grant or exercising owner controls.
    world
        .mutate_state_and_refresh_tick_consensus_for_test(|_| {})
        .unwrap();
    install_smelt_grant(&mut world, grant_limit);
    let key = SigningKey::from_bytes(&[7_u8; 32]);
    let host = TestHost(hex::encode(key.verifying_key().to_bytes()));
    let ctx = OwnerCtx { key, host };
    let create_req = sign_standing_policy_request(
        &ctx.key,
        "sp-create-1",
        1,
        create_iron_policy_cmd("policy-iron", stop_cap, guardrails),
    );
    assert_eq!(
        world
            .apply_signed_standing_policy_control(&create_req, &ctx.host)
            .unwrap()
            .disposition,
        StandingPolicyControlDispositionV1::Applied
    );
    assert_eq!(
        world
            .apply_signed_standing_policy_control(&create_req, &ctx.host)
            .unwrap()
            .disposition,
        StandingPolicyControlDispositionV1::ExactReplay
    );
    (world, ctx)
}

#[test]
fn standing_policy_restore_rejects_durability_changed_after_checkpoint() {
    let (world, _) = setup_standing_policy_world(100, 100, 20, guardrails(20, 2, 600_000));
    world.verify_tick_consensus_chain().unwrap();
    let mut stale = world.snapshot();
    stale
        .state
        .factories
        .get_mut("factory")
        .unwrap()
        .durability_ppm = 450_000;
    assert!(matches!(
        World::from_snapshot(stale, world.journal().clone()),
        Err(WorldError::DistributedValidationFailed { reason })
            if reason.starts_with("latest state root mismatch")
    ));
}

#[test]
fn standing_policy_continuous_runs_and_electricity_floor_escalates_zero_debit() {
    let batch1_cost = batch1_power();
    let initial_elec = (batch1_cost * 2 + 2) as i64;
    let floor = batch1_cost + 1;
    let (mut world, ctx) =
        setup_standing_policy_world(initial_elec, 100, 10, guardrails(floor, 2, 200_000));
    let marker1 = prepare_recipe(&mut world, "sp-run-1", 1, batch1_cost);
    world.finalize_cognition_commit(&marker1.commit_id).unwrap();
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
    let elec_after_1 = world.state().agents[AGENT_ID]
        .state
        .resources
        .get(ResourceKind::Electricity);
    let err = bind_default(&mut world, "request.sp-run-2", &recipe_batches(1)).unwrap_err();
    assert!(format!("{err:?}").contains("electricity_floor_breached"));
    assert_eq!(
        world.agent_delegation_authorizations(AGENT_ID).unwrap()[0].spent_units,
        spent_after_1
    );
    assert_eq!(
        world.state().agents[AGENT_ID]
            .state
            .resources
            .get(ResourceKind::Electricity),
        elec_after_1
    );
    assert_escalated(
        &world,
        StandingPolicyEscalationTriggerKindV1::ElectricityFloorBreached,
    );
    ctx.resume(
        &mut world,
        2,
        "policy-iron",
        Some(guardrails(0, 2, 200_000)),
        false,
    )
    .unwrap();
    let reloaded = World::from_snapshot(world.snapshot(), world.journal().clone()).unwrap();
    let restored_policy = &current_policy(&reloaded);
    assert!(restored_policy.status.is_active());
    assert_eq!(restored_policy.guardrails.electricity_floor, 0);
}

#[test]
fn standing_policy_durability_stop_cap_and_reconcile() {
    let batch1_plan = builtin_recipe_plan("recipe.smelter.iron_ingot", 1).unwrap();
    let batch1_cost = u64::try_from(batch1_plan.power_required).unwrap();
    let batch1_out = u64::try_from(batch1_plan.produce[0].amount).unwrap();
    let (mut world, ctx) =
        setup_standing_policy_world(200, 200, batch1_out, guardrails(5, 3, 500_000));
    let overshoot_err =
        bind_default(&mut world, "request.overshoot", &recipe_batches(2)).unwrap_err();
    assert!(format!("{overshoot_err:?}").contains("exceeds_remaining_stop_cap"));
    assert!(current_policy(&world).status.is_active());
    bind_default(&mut world, "request.unknown-1", &recipe_batches(1)).unwrap();
    world
        .mark_standing_policy_request_outcome_unknown(AGENT_ID, "policy-iron", "request.unknown-1")
        .unwrap();
    let blocked_new =
        bind_default(&mut world, "request.new-while-unknown", &recipe_batches(1)).unwrap_err();
    assert!(format!("{blocked_new:?}").contains("policy_not_active:escalated"));
    let reconcile_req = sign_standing_policy_request(
        &ctx.key,
        "sp-reconcile-1",
        2,
        StandingPolicyControlOperationV1::ReconcileOriginalRequest {
            policy_id: "policy-iron".into(),
            request_id: "request.unknown-1".into(),
        },
    );
    let rec_res = world
        .apply_signed_standing_policy_control(&reconcile_req, &ctx.host)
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
    ctx.resume(&mut world, 3, "policy-iron", None, true)
        .unwrap();
    let marker = prepare_recipe(&mut world, "sp-complete-1", 1, batch1_cost);
    world.finalize_cognition_commit(&marker.commit_id).unwrap();
    let completed = &current_policy(&world);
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
    let (mut world, ctx) = setup_standing_policy_world(100, 100, 20, guardrails(20, 2, 600_000));
    set_factory_durability(&mut world, 450_000);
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
    let dur_err =
        bind_default(&mut world, "request.durability-low", &paced_degraded_action).unwrap_err();
    assert!(format!("{dur_err:?}").contains("durability_below_threshold"));
    assert_escalated(
        &world,
        StandingPolicyEscalationTriggerKindV1::DurabilityBelowThreshold,
    );
    assert_eq!(
        world.agent_delegation_authorizations(AGENT_ID).unwrap()[0].spent_units,
        0
    );
    set_factory_durability(&mut world, 1_000_000);
    ctx.resume(&mut world, 2, "policy-iron", None, true)
        .unwrap();
    let marker = prepare_recipe(&mut world, "sp-commit-drift", 1, batch1_cost);
    world
        .set_agent_resource_balance(AGENT_ID, ResourceKind::Electricity, 10)
        .unwrap();
    // A balance edit changes the prepared world head. The outer fence wins,
    // but denial still has to record the policy escalation without a debit.
    let stale = world
        .finalize_cognition_commit(&marker.commit_id)
        .unwrap_err();
    assert!(matches!(
        stale,
        WorldError::DistributedValidationFailed { reason }
            if reason.contains("cognition_world_head_mismatch")
    ));
    assert_floor_denial_without_debit(&world, 10);
    // Restore the exact prepared state, then tighten only the owner's floor.
    // Retrying the same marker now reaches the policy check at commit.
    world
        .set_agent_resource_balance(AGENT_ID, ResourceKind::Electricity, 100)
        .unwrap();
    ctx.resume(
        &mut world,
        3,
        "policy-iron",
        Some(guardrails(100, 2, 600_000)),
        true,
    )
    .unwrap();
    assert_eq!(
        world.current_state_root_hash().unwrap(),
        marker.parent_world_hash
    );
    let commit_err = world
        .finalize_cognition_commit(&marker.commit_id)
        .unwrap_err();
    assert!(format!("{commit_err:?}").contains("electricity_floor_breached"));
    assert_floor_denial_without_debit(&world, 100);
    ctx.resume(
        &mut world,
        4,
        "policy-iron",
        Some(guardrails(20, 2, 600_000)),
        true,
    )
    .unwrap();
    let mut g_rev = world.agent_delegation_authorizations(AGENT_ID).unwrap()[0]
        .grant
        .clone();
    (g_rev.revision, g_rev.revoked) = (g_rev.revision + 1, true);
    world.install_agent_delegation_grant(g_rev).unwrap();
    let revoke_err = bind_default(
        &mut world,
        "request.after-grant-revoked",
        &recipe_batches(1),
    )
    .unwrap_err();
    assert!(format!("{revoke_err:?}").contains("grant_revoked"));
    assert_escalated(
        &world,
        StandingPolicyEscalationTriggerKindV1::GrantInvalidOrRevoked,
    );
    let (mut world, _ctx) =
        setup_standing_policy_world(200, batch1_cost + 1, 20, guardrails(0, 2, 200_000));
    let aborted_marker = prepare_recipe(&mut world, "sp-abort-1", 1, batch1_cost);
    assert!(current_policy(&world).in_flight_reserved_progress > 0);
    world
        .abort_cognition_commit(&aborted_marker.commit_id, "cancelled")
        .unwrap();
    let after_abort = &current_policy(&world);
    assert_eq!(after_abort.in_flight_reserved_progress, 0);
    assert!(after_abort.status.is_active());
    assert!(matches!(
        after_abort
            .last_submitted_request
            .as_ref()
            .map(|r| &r.disposition),
        Some(StandingPolicyRequestDispositionV1::RejectedNoEffect { .. })
    ));
    let marker1 = prepare_recipe(&mut world, "sp-budget-1", 1, batch1_cost);
    world.finalize_cognition_commit(&marker1.commit_id).unwrap();
    for _ in 0..6 {
        world.step().unwrap();
    }
    let budget_err =
        bind_default(&mut world, "request.sp-budget-2", &recipe_batches(1)).unwrap_err();
    assert!(format!("{budget_err:?}").contains("budget_exhausted"));
    assert_escalated(
        &world,
        StandingPolicyEscalationTriggerKindV1::GrantBudgetExhausted,
    );
}

#[test]
fn standing_policy_quote_authority_root_and_retry_invariants() {
    let batch1_cost = batch1_power();
    let (mut world, ctx) = setup_standing_policy_world(200, 200, 20, guardrails(0, 1, 200_000));
    let dir = std::env::temp_dir().join(format!(
        "oasis7-sp-quote-preview-{}-{}",
        std::process::id(),
        world.state().time
    ));
    let _ = std::fs::remove_dir_all(&dir);
    world.save_to_dir(&dir).unwrap();
    assert_standing_policy_err(
        &world.builtin_recipe_quote(AGENT_ID, "factory", "recipe.smelter.iron_ingot", 2),
        "world .builtin_recipe_quote(AGENT_ID, \"factory\", \"recipe.smelter.iron...",
    );
    assert!(current_policy(&world).status.is_active());
    let reloaded = World::load_from_dir(&dir).unwrap();
    assert!(current_policy(&reloaded).status.is_active());
    assert_eq!(current_policy(&reloaded).in_flight_reserved_progress, 0);
    let root_before = world.native_task_authorization_root(AGENT_ID).unwrap();
    let stale_env = stale_act_envelope(&world, "stale-pre", recipe_batches(1));
    bind_default(
        &mut world,
        &stale_env.decision_request_id,
        &recipe_batches(1),
    )
    .unwrap();
    assert!(current_policy(&world).in_flight_reserved_progress > 0);
    assert_eq!(
        world.native_task_authorization_root(AGENT_ID).unwrap(),
        root_before
    );
    assert_standing_policy_err(
        &world.prepare_cognition_envelope(stale_env, None),
        "world.prepare_cognition_envelope(stale_env, None)",
    );
    let after_stale = &current_policy(&world);
    assert_eq!(after_stale.in_flight_reserved_progress, 0);
    assert!(after_stale.status.is_active());
    let retry_marker = prepare_recipe(&mut world, "sp-retry-after-pause", 1, batch1_cost);
    ctx.pause(&mut world, 2, "policy-iron");
    assert_ne!(
        world.native_task_authorization_root(AGENT_ID).unwrap(),
        root_before
    );
    assert_standing_policy_err(
        &world.finalize_cognition_commit(&retry_marker.commit_id),
        "world .finalize_cognition_commit(&retry_marker.commit_id)",
    );
    assert_eq!(current_policy(&world).in_flight_reserved_progress, 0);
    let paused = current_policy(&world);
    let denial = ctx
        .resume(&mut world, 3, "policy-iron", None, false)
        .unwrap_err();
    assert_eq!(denial.stage, StandingPolicyControlStageV1::Scope);
    assert!(
        matches!(denial.source, WorldError::ResourceBalanceInvalid { reason }
        if reason.contains("blocker_cleared_ack"))
    );
    assert_eq!(current_policy(&world), paused);
    ctx.resume(&mut world, 4, "policy-iron", None, true)
        .unwrap();
    world
        .finalize_cognition_commit(&retry_marker.commit_id)
        .unwrap();
    let settled_policy = &current_policy(&world);
    assert!(settled_policy.settled_progress >= 1);
    assert_eq!(settled_policy.in_flight_reserved_progress, 0);
    let _ = std::fs::remove_dir_all(&dir);
    let mut late_world = recipe_fixture();
    late_world
        .set_agent_resource_balance(AGENT_ID, ResourceKind::Electricity, 100)
        .unwrap();
    install_smelt_grant(&mut late_world, 100);
    let late_marker = prepare_recipe(&mut late_world, "sp-late-policy", 1, batch1_cost);
    let c_req = sign_standing_policy_request(
        &ctx.key,
        "sp-c-10",
        10,
        create_iron_policy_cmd("policy-late", 10, guardrails(0, 1, 200_000)),
    );
    late_world
        .apply_signed_standing_policy_control(&c_req, &ctx.host)
        .unwrap();
    ctx.pause(&mut late_world, 11, "policy-late");
    assert_standing_policy_err(
        &late_world.finalize_cognition_commit(&late_marker.commit_id),
        "late_world .finalize_cognition_commit(&late_marker.commit_id)",
    );
    ctx.resume(&mut late_world, 12, "policy-late", None, true)
        .unwrap();
    late_world
        .finalize_cognition_commit(&late_marker.commit_id)
        .unwrap();
    assert!(current_policy(&late_world).settled_progress >= 1);
    assert_eq!(
        late_world.agent_causal_receipts(AGENT_ID).unwrap()[0]
            .policy_id
            .as_deref(),
        Some("policy-late")
    );
}

fn assert_standing_policy_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
