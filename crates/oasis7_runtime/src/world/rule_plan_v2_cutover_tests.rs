//! Regression tests for governed `oasis7.execution.rule_plan.v2` multi-stage tick cutover (`#10362`).

use oasis7_wasm_abi::{
    ModuleCallErrorCode, ModuleCallFailure, ModuleCallRequest, ModuleOutput, ModuleSandbox,
    rule_plan::{
        RULE_PLAN_V1_EXECUTION_SPEC, RULE_PLAN_V2_EXECUTION_SPEC, RuleBatchLimitsV1,
        RulePlanLimitsV1,
    },
};
use oasis7_world_state::state::MaterialTransitJobState;

use crate::{
    Manifest, MaterialLedgerId, MaterialTransitPriority, World, WorldError,
    world::{
        ActiveRuleBinding,
        activation_evidence::PlanReader,
        rule_plan_stage_dispatch::{self as sd, KnownRuleGroupKind, RuleStageId, RuleStagePolicy},
        rules::{factory_wear_rule_adapter as fw, transit_loss_rule_adapter as tl},
    },
};

struct RejectingSandbox;
impl ModuleSandbox for RejectingSandbox {
    fn call(&mut self, req: &ModuleCallRequest) -> Result<ModuleOutput, ModuleCallFailure> {
        Err(ModuleCallFailure {
            module_id: req.module_id.clone(),
            trace_id: req.trace_id.clone(),
            code: ModuleCallErrorCode::Trap,
            detail: "unexpected sandbox call".to_owned(),
        })
    }
}

fn dual_plan() -> oasis7_wasm_abi::rule_plan::RulePlanV1 {
    let batch = RuleBatchLimitsV1 {
        rows: 16,
        input_bytes: 4_096,
        request_bytes: 8_192,
        output_bytes: 4_096,
        batches: 4,
    };
    let limits = RulePlanLimitsV1 {
        groups: 2,
        nodes: 2,
        edges: 16,
        chain: 1,
        fanout: 1,
        rows: 64,
        calls: 8,
        input_bytes: 16_384,
        request_bytes: 32_768,
        output_bytes: 16_384,
        fuel: 2_000_000,
        work: 100_000,
        live_bytes: 65_536,
        original_events: 64,
    };
    let mut dual = fw::build_factory_wear_v1_rule_plan(fw::FactoryWearPlanNodeConfig {
        system_id: "sys.industrial".into(),
        instance_id: "inst.factory_wear".into(),
        module_version: "0.1.0".into(),
        module_manifest_hash: [0x11; 32],
        wasm_hash: [0x22; 32],
        metering_schedule_hash: [0x33; 32],
        max_rows: 32,
        batch_limits: batch.clone(),
        plan_limits: limits.clone(),
    });
    dual.groups.push(tl::build_transit_loss_v1_group(
        &tl::TransitLossPlanNodeConfig {
            system_id: "sys.industrial".into(),
            instance_id: "inst.transit_loss".into(),
            module_version: "0.1.0".into(),
            module_manifest_hash: [0x41; 32],
            wasm_hash: [0x42; 32],
            metering_schedule_hash: [0x43; 32],
            max_rows: 32,
            batch_limits: batch,
            plan_limits: limits,
        },
    ));

    dual
}

#[test]
fn v2_spec_admitted_by_plan_reader_and_resolves_dual_stage_plan() {
    assert!(PlanReader::from_spec(&RULE_PLAN_V1_EXECUTION_SPEC).is_some());
    assert!(PlanReader::from_spec(&RULE_PLAN_V2_EXECUTION_SPEC).is_some());
    let dual = dual_plan();
    let resolve = |spec| {
        sd::resolve_rule_stage_plan(&dual, RuleStagePolicy::for_execution_spec(spec).unwrap())
    };
    let g = |i, k| sd::StageRuleAuthority::GovernedGroup {
        group_index: i,
        rule_kind: k,
    };
    assert!(resolve(&RULE_PLAN_V1_EXECUTION_SPEC).is_err());
    let resolved = resolve(&RULE_PLAN_V2_EXECUTION_SPEC).expect("v2 dual-stage plan");
    assert_eq!(
        resolved.authority_for(RuleStageId::PreFifo),
        g(0, KnownRuleGroupKind::FactoryWearV1)
    );
    assert_eq!(
        resolved.authority_for(RuleStageId::PostFifoTransit),
        g(1, KnownRuleGroupKind::TransitLossV1)
    );
}

#[test]
fn v2_carrier_manifest_fails_closed_without_verified_binding_and_unactivated_stays_native() {
    let bad =
        |r: Result<_, WorldError>| matches!(r, Err(WorldError::GovernancePolicyInvalid { .. }));
    let mut world = World::new();
    world.manifest = Manifest {
        version: 2,
        content: serde_json::json!({ "rule_plan_v2": { "digest": "a".repeat(64), "byte_length": "128" } }),
    };
    assert!(bad(world.step()));
    assert!(bad(world.step_with_modules(&mut RejectingSandbox)));
    assert!(bad(world.set_active_rule_binding(
        ActiveRuleBinding::NativeV0 {
            activation_id: [0x01; 32],
            governing_manifest_hash: [0x02; 32],
            metering_schedule_hash: [0x03; 32],
        }
    )));

    // Unactivated world settles due material transits natively with zero drift.
    let mut native_world = World::new();
    native_world.state.pending_material_transits.insert(
        7,
        MaterialTransitJobState {
            job_id: 7,
            requester_agent_id: "agent-7".into(),
            from_ledger: MaterialLedgerId::world(),
            to_ledger: MaterialLedgerId::site("site-7"),
            kind: "iron_ingot".into(),
            amount: 1_000,
            distance_km: 7,
            loss_bps: 333,
            priority: MaterialTransitPriority::Standard,
            route_id: Some("r-7".into()),
            path_id: Some("p-7".into()),
            route_ids: vec!["r-7".into()],
            tariff_electricity_total: 5,
            reroute_count: 0,
            ready_at: 1,
        },
    );
    native_world.step().expect("unactivated native tick");
    assert!(native_world.state.pending_material_transits.is_empty());
    let settled = &native_world.state.settled_logistics_transit_ids;
    assert!(settled.contains(&7));
}

#[test]
fn product_validation_resume_only_starts_a_first_governed_budget() {
    use super::resumed_post_fifo_ledger;
    use oasis7_wasm_orchestrator::{LogicalBudgetPort, LogicalUsage, PortError};
    let calls = |calls| LogicalUsage {
        calls,
        ..Default::default()
    };
    let mut plan = dual_plan();
    let policy = RuleStagePolicy::for_execution_spec(&RULE_PLAN_V2_EXECUTION_SPEC).unwrap();
    let dual = sd::resolve_rule_stage_plan(&plan, policy).unwrap();
    assert!(matches!(
        resumed_post_fifo_ledger(dual, Some(calls(3))),
        Err(WorldError::GovernancePolicyInvalid { .. })
    ));
    assert!(
        resumed_post_fifo_ledger(sd::ResolvedRuleStagePlan::all_native(), None)
            .unwrap()
            .is_none()
    );
    let transit = plan.groups.pop().unwrap();
    for spec in [&RULE_PLAN_V1_EXECUTION_SPEC, &RULE_PLAN_V2_EXECUTION_SPEC] {
        let prefix_only =
            sd::resolve_rule_stage_plan(&plan, RuleStagePolicy::for_execution_spec(spec).unwrap())
                .unwrap();
        assert!(
            resumed_post_fifo_ledger(prefix_only, Some(calls(3)))
                .unwrap()
                .is_none()
        );
    }
    plan.groups[0] = transit;
    let tail_only = sd::resolve_rule_stage_plan(&plan, policy).unwrap();
    assert!(resumed_post_fifo_ledger(tail_only, None).is_err());
    let mut ledger = resumed_post_fifo_ledger(tail_only, Some(calls(3)))
        .unwrap()
        .unwrap();
    let ticket = ledger.reserve(calls(2)).unwrap();
    ledger.settle(ticket, calls(2)).unwrap();
    assert_eq!(ledger.reserve(calls(2)), Err(PortError::Limit));
    let ticket = ledger.reserve(calls(1)).unwrap();
    ledger.settle(ticket, calls(1)).unwrap();
    assert_eq!(ledger.accounting().used().calls, 3);
}
