//! Unit tests for multi-stage `RulePlan` authority resolution (`#10362` M3 Wave 1).

use oasis7_wasm_abi::rule_plan::{
    ExecutionVersionSpecV1, RULE_PLAN_V1_EXECUTION_SPEC, RuleBatchLimitsV1, RuleGroupV1,
    RuleInputRefV1, RuleNodeV1, RulePlanCarrierKindV1, RulePlanLimitsV1, RulePlanV1, RuleSinkV1,
};

use super::{
    KnownRuleGroupKind, OrdinaryRuleGroupTarget, RULE_PLAN_PHASE_MULTI_STAGE_V2,
    ResolvedRuleStagePlan, RuleStageId, RuleStagePlanError, RuleStagePolicy, StageRuleAuthority,
    resolve_binding_stage_authority, resolve_rule_stage_plan,
};
use crate::{
    Manifest, World,
    world::{
        ActiveRuleBinding,
        rules::{
            factory_wear_rule_adapter::{
                FactoryWearPlanNodeConfig, build_factory_wear_v1_rule_plan,
            },
            transit_loss_rule_adapter::{
                TRANSIT_LOSS_V1_GROUP_ID, TRANSIT_LOSS_V1_MODULE_ID,
                transit_loss_node_schema_descriptor_v1, transit_loss_sink_descriptor_v1,
                transit_loss_source_descriptor_v1,
            },
        },
    },
};

fn sample_limits() -> RulePlanLimitsV1 {
    RulePlanLimitsV1 {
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
    }
}

fn sample_batch_limits() -> RuleBatchLimitsV1 {
    RuleBatchLimitsV1 {
        rows: 32,
        input_bytes: 8_192,
        request_bytes: 16_384,
        output_bytes: 8_192,
        batches: 4,
    }
}

fn factory_wear_plan() -> RulePlanV1 {
    build_factory_wear_v1_rule_plan(FactoryWearPlanNodeConfig {
        system_id: "sys.industrial".to_owned(),
        instance_id: "inst.factory_wear".to_owned(),
        module_version: "0.1.0".to_owned(),
        module_manifest_hash: [0x11; 32],
        wasm_hash: [0x22; 32],
        metering_schedule_hash: [0x33; 32],
        max_rows: 32,
        batch_limits: sample_batch_limits(),
        plan_limits: sample_limits(),
    })
}

fn transit_loss_group() -> RuleGroupV1 {
    RuleGroupV1 {
        group_id: TRANSIT_LOSS_V1_GROUP_ID.to_owned(),
        source: transit_loss_source_descriptor_v1(),
        max_rows: 32,
        nodes: vec![RuleNodeV1 {
            node_id: "transit_loss_v1".to_owned(),
            system_id: "sys.industrial".to_owned(),
            instance_id: "inst.transit_loss".to_owned(),
            module_id: TRANSIT_LOSS_V1_MODULE_ID.to_owned(),
            module_version: "0.1.0".to_owned(),
            module_manifest_hash: [0x42; 32],
            wasm_hash: [0x43; 32],
            interface_version: "wasm-1".to_owned(),
            metering_schedule_hash: [0x44; 32],
            schema: transit_loss_node_schema_descriptor_v1(),
            inputs: vec![
                RuleInputRefV1::Source(0),
                RuleInputRefV1::Source(1),
                RuleInputRefV1::Source(2),
            ],
            batch_limits: sample_batch_limits(),
        }],
        sinks: vec![RuleSinkV1 {
            adapter: transit_loss_sink_descriptor_v1(),
            inputs: vec![RuleInputRefV1::EarlierNode { node: 0, column: 0 }],
        }],
    }
}

fn plan_with(groups: Vec<RuleGroupV1>) -> RulePlanV1 {
    RulePlanV1 {
        limits: sample_limits(),
        groups,
    }
}

#[test]
fn policy_maps_known_phases_and_rejects_unknown_phase_fail_closed() {
    assert_eq!(
        RuleStagePolicy::for_execution_spec(&RULE_PLAN_V1_EXECUTION_SPEC),
        Ok(RuleStagePolicy::PreFifoFactoryWearOnly)
    );
    let v2 = ExecutionVersionSpecV1 {
        version_id: "oasis7.execution.rule_plan.v2",
        manifest_field: "rule_plan_v2",
        phase: RULE_PLAN_PHASE_MULTI_STAGE_V2,
        carrier: RulePlanCarrierKindV1::ContentAddressedRefV1,
    };
    assert_eq!(
        RuleStagePolicy::for_execution_spec(&v2),
        Ok(RuleStagePolicy::MultiStagePreFifoAndPostFifoTransit)
    );
    let bad = ExecutionVersionSpecV1 {
        version_id: "oasis7.execution.rule_plan.bad",
        manifest_field: "rule_plan_bad",
        phase: "post_fifo_unregistered",
        carrier: RulePlanCarrierKindV1::ContentAddressedRefV1,
    };
    assert_eq!(
        RuleStagePolicy::for_execution_spec(&bad),
        Err(RuleStagePlanError::UnsupportedExecutionPhase)
    );
}

#[test]
fn v1_policy_preserves_strict_factory_wear_exclusivity_and_rejects_multi_group() {
    let fw = factory_wear_plan();
    let resolved = resolve_rule_stage_plan(&fw, RuleStagePolicy::PreFifoFactoryWearOnly)
        .expect("v1 single factory-wear group must resolve");
    assert_eq!(
        resolved.authority_for(RuleStageId::PreFifo),
        StageRuleAuthority::GovernedGroup {
            group_index: 0,
            rule_kind: KnownRuleGroupKind::FactoryWearV1,
        }
    );
    assert_eq!(
        resolved.authority_for(RuleStageId::PostFifoTransit),
        StageRuleAuthority::Native
    );

    assert!(matches!(
        resolve_rule_stage_plan(
            &plan_with(vec![transit_loss_group()]),
            RuleStagePolicy::PreFifoFactoryWearOnly
        ),
        Err(RuleStagePlanError::FactoryWearExclusivityRejected(_))
    ));

    let mut dual = fw;
    dual.groups.push(transit_loss_group());
    assert_eq!(
        resolve_rule_stage_plan(&dual, RuleStagePolicy::PreFifoFactoryWearOnly),
        Err(RuleStagePlanError::SingleGroupRequiredForV1)
    );
}

#[test]
fn multi_stage_policy_resolves_ordered_plans_and_rejects_structural_and_contract_mutations() {
    let multi = RuleStagePolicy::MultiStagePreFifoAndPostFifoTransit;

    let mut dual = factory_wear_plan();
    dual.groups.push(transit_loss_group());
    let resolved = resolve_rule_stage_plan(&dual, multi).expect("dual-stage plan must resolve");
    assert_eq!(
        resolved.authority_for(RuleStageId::PreFifo),
        StageRuleAuthority::GovernedGroup {
            group_index: 0,
            rule_kind: KnownRuleGroupKind::FactoryWearV1,
        }
    );
    assert_eq!(
        resolved.authority_for(RuleStageId::PostFifoTransit),
        StageRuleAuthority::GovernedGroup {
            group_index: 1,
            rule_kind: KnownRuleGroupKind::TransitLossV1,
        }
    );

    let resolved_transit = resolve_rule_stage_plan(&plan_with(vec![transit_loss_group()]), multi)
        .expect("transit-only multi-stage plan must resolve");
    assert_eq!(
        resolved_transit.authority_for(RuleStageId::PreFifo),
        StageRuleAuthority::Native
    );
    assert_eq!(
        resolved_transit.authority_for(RuleStageId::PostFifoTransit),
        StageRuleAuthority::GovernedGroup {
            group_index: 0,
            rule_kind: KnownRuleGroupKind::TransitLossV1,
        }
    );

    assert_eq!(
        resolve_rule_stage_plan(&plan_with(vec![]), multi),
        Err(RuleStagePlanError::EmptyPlan)
    );
    let reversed = plan_with(vec![
        transit_loss_group(),
        factory_wear_plan().groups.remove(0),
    ]);
    assert_eq!(
        resolve_rule_stage_plan(&reversed, multi),
        Err(RuleStagePlanError::OutOfOrderStageGroups {
            previous_stage: RuleStageId::PostFifoTransit,
            current_stage: RuleStageId::PreFifo,
            group_index: 1,
        })
    );
    let dup = plan_with(vec![transit_loss_group(), transit_loss_group()]);
    assert_eq!(
        resolve_rule_stage_plan(&dup, multi),
        Err(RuleStagePlanError::DuplicateStageAuthority {
            stage: RuleStageId::PostFifoTransit,
            first_group_index: 0,
            duplicate_group_index: 1,
        })
    );
}

#[test]
fn both_contracts_require_exact_descriptors_and_column_wiring() {
    let multi = RuleStagePolicy::MultiStagePreFifoAndPostFifoTransit;
    let mutations: [fn(&mut RuleGroupV1); 8] = [
        |g| g.nodes[0].inputs.truncate(2),
        |g| g.nodes[0].inputs.push(RuleInputRefV1::Source(0)),
        |g| g.nodes[0].module_id = "module.rule_plan.unknown_v1".to_owned(),
        |g| g.source.hash[0] ^= 0xff,
        |g| g.sinks[0].adapter.version = "v2".to_owned(),
        |g| g.nodes[0].schema.hash[0] ^= 0xff,
        |g| g.nodes[0].inputs.swap(0, 1),
        |g| g.sinks[0].inputs = vec![RuleInputRefV1::Source(0)],
    ];
    let wear = factory_wear_plan().groups.remove(0);
    let transit = transit_loss_group();
    for (group, kind, other) in [
        (&wear, KnownRuleGroupKind::FactoryWearV1, &transit),
        (&transit, KnownRuleGroupKind::TransitLossV1, &wear),
    ] {
        let sink = &group.sinks[0].adapter;
        assert_eq!(KnownRuleGroupKind::for_source(&group.source), Some(kind));
        assert_eq!(KnownRuleGroupKind::for_sink(sink), Some(kind));
        assert_eq!(KnownRuleGroupKind::for_source(sink), None);
        assert_eq!(KnownRuleGroupKind::for_sink(&group.source), None);
        let mut forged = group.source.clone();
        forged.hash[0] ^= 1;
        assert_eq!(KnownRuleGroupKind::for_source(&forged), None);
        let mut forged = sink.clone();
        forged.version.push('2');
        assert_eq!(KnownRuleGroupKind::for_sink(&forged), None);

        let reject = |g| {
            assert_eq!(
                resolve_rule_stage_plan(&plan_with(vec![g]), multi),
                Err(RuleStagePlanError::UnknownOrMismatchedGroup { group_index: 0 })
            );
        };
        let mut crossed = group.clone();
        crossed.sinks[0].adapter = other.sinks[0].adapter.clone();
        reject(crossed);
        for mutate in mutations {
            let mut g = group.clone();
            mutate(&mut g);
            reject(g);
        }
    }
}

#[test]
fn group_admission_requires_the_exact_stage_and_index_even_for_zero_rows() {
    let multi = RuleStagePolicy::MultiStagePreFifoAndPostFifoTransit;
    let mut dual = factory_wear_plan();
    dual.groups.push(transit_loss_group());
    let both = resolve_rule_stage_plan(&dual, multi).unwrap();
    let transit = resolve_rule_stage_plan(&plan_with(vec![transit_loss_group()]), multi).unwrap();
    let native = ResolvedRuleStagePlan::all_native();

    use RuleStageId::{PostFifoTransit, PreFifo};
    for (plan, stage, expected) in [
        (native, PreFifo, None),
        (native, PostFifoTransit, None),
        (transit, PreFifo, None),
        (transit, PostFifoTransit, Some(0)),
        (both, PreFifo, Some(0)),
        (both, PostFifoTransit, Some(1)),
    ] {
        for read_point_cardinality in [0, 32] {
            for group_index in [0, 1, 2] {
                let target = OrdinaryRuleGroupTarget {
                    stage,
                    group_index,
                    read_point_cardinality,
                };
                let allowed = expected == Some(group_index);
                assert_eq!(plan.require_target(target).is_ok(), allowed, "{target:?}");
            }
        }
    }
}

#[test]
fn unactivated_world_resolves_all_native_and_carrier_without_binding_fails_closed() {
    let world = World::new();
    assert_eq!(
        resolve_binding_stage_authority(&world.manifest, None).expect("unactivated world"),
        ResolvedRuleStagePlan::all_native()
    );
    let bad_native = ActiveRuleBinding::NativeV0 {
        activation_id: [0x01; 32],
        governing_manifest_hash: [0x99; 32],
        metering_schedule_hash: [0x02; 32],
    };
    assert!(resolve_binding_stage_authority(&world.manifest, Some(&bad_native)).is_err());
    let carrier_manifest = Manifest {
        version: 2,
        content: serde_json::json!({
            "rule_plan_v1": { "digest": "0".repeat(64), "byte_length": "128" }
        }),
    };
    assert!(resolve_binding_stage_authority(&carrier_manifest, None).is_err());
}
