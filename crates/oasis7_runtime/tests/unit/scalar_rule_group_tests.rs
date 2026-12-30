//! Fixed pre-refactor wire identities and independent wiring expectations.
use super::*;
use crate::world::{
    rule_plan_stage_dispatch::{
        KnownRuleGroupKind, RuleStageId, RuleStagePolicy, StageRuleAuthority,
        resolve_rule_stage_plan,
    },
    rules::{factory_wear_rule_adapter as wear, transit_loss_rule_adapter as transit},
};
use oasis7_wasm_abi::rule_plan::rule_hash_hex_v1;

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

fn config() -> ScalarNodeConfig {
    ScalarNodeConfig {
        system_id: "sys.industrial".into(),
        instance_id: "test.instance".into(),
        module_version: "0.1.0".into(),
        module_manifest_hash: [11; 32],
        wasm_hash: [22; 32],
        metering_schedule_hash: [33; 32],
        max_rows: 37,
        batch_limits: sample_batch_limits(),
        plan_limits: sample_limits(),
    }
}

#[test]
fn scalar_descriptors_preserve_all_six_legacy_identities() {
    for (rule, expected) in [
        (
            wear::RULE,
            [
                "005072e8e21f78e0f111e629a31d3fd3a3e66679d28be8b18e18c531048deb0a",
                "7847e1d6fa50c397e2587d797835997a0bcae84e4e9746b4c6cbc8a419634705",
                "62e32da55707b58dc37f93574e7e007b2a041f14fbaecdaf03fb3d8d0965aa0f",
            ],
        ),
        (
            transit::RULE,
            [
                "4815f50e57a8b0216efeceb7659b4fdcacb274bd592bdba76948226c41711cdf",
                "c7294efd38df470e545f4ef3bde457618b69ca2efc99393cf624f78506e7be30",
                "84bf7dfda8063b368a9d8765aa676f60f8055767ed7671804355ea94d18ab241",
            ],
        ),
    ] {
        for (descriptor, hash) in [rule.source(), rule.sink(), rule.schema()]
            .into_iter()
            .zip(expected)
        {
            assert_eq!(descriptor.version, "v1");
            assert_eq!(rule_hash_hex_v1(&descriptor.hash), hash);
        }
    }
}

#[test]
fn scalar_builders_preserve_activation_fields_and_route_to_declared_stages() {
    let cfg = config();
    let wear = wear::build_factory_wear_v1_rule_plan(cfg.clone());
    let transit = transit::build_transit_loss_v1_rule_plan(cfg.clone());
    assert_eq!(transit.groups, [transit::build_transit_loss_v1_group(&cfg)]);
    for (plan, columns, node_id, kind, stage) in [
        (
            wear,
            5,
            "factory_wear_v1",
            KnownRuleGroupKind::FactoryWearV1,
            RuleStageId::PreFifo,
        ),
        (
            transit,
            3,
            "transit_loss_v1",
            KnownRuleGroupKind::TransitLossV1,
            RuleStageId::PostFifoTransit,
        ),
    ] {
        assert_eq!(plan.limits, cfg.plan_limits);
        assert_eq!(plan.groups.len(), 1);
        let group = &plan.groups[0];
        assert_eq!(group.group_id, format!("group.industrial.{node_id}"));
        assert_eq!(group.max_rows, cfg.max_rows);
        let node = &group.nodes[0];
        assert_eq!(node.node_id, node_id);
        assert_eq!(node.module_id, format!("module.rule_plan.{node_id}"));
        assert_eq!(node.interface_version, "wasm-1");
        assert_eq!(node.system_id, cfg.system_id);
        assert_eq!(node.instance_id, cfg.instance_id);
        assert_eq!(node.module_version, cfg.module_version);
        assert_eq!(node.module_manifest_hash, cfg.module_manifest_hash);
        assert_eq!(node.wasm_hash, cfg.wasm_hash);
        assert_eq!(node.metering_schedule_hash, cfg.metering_schedule_hash);
        assert_eq!(node.batch_limits, cfg.batch_limits);
        assert_eq!(
            node.inputs,
            (0..columns).map(RuleInputRefV1::Source).collect::<Vec<_>>()
        );
        assert_eq!(
            group.sinks[0].inputs,
            [RuleInputRefV1::EarlierNode { node: 0, column: 0 }]
        );
        let stages =
            resolve_rule_stage_plan(&plan, RuleStagePolicy::MultiStagePreFifoAndPostFifoTransit)
                .unwrap();
        assert_eq!(
            stages.authority_for(stage),
            StageRuleAuthority::GovernedGroup {
                group_index: 0,
                rule_kind: kind
            }
        );
    }
}
