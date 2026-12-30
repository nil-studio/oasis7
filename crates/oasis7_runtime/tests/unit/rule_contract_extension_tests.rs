//! A third declaration can be tested against the same lookup and admission
//! logic without adding a new production kind, port or execution version.
use super::super::{RuleStagePolicy, resolve_rule_stage_plan, tests::sample_node_config};
use super::*;
use oasis7_wasm_abi::rule_plan::RuleInputRefV1;

const THIRD: ScalarRule = ScalarRule {
    group_id: "test.capacity",
    module_id: "test.capacity.module",
    node_id: "capacity_v1",
    interface_version: "wasm-1",
    descriptor_version: "v1",
    columns: 2,
    source_id: "test.capacity.inputs",
    source_layout: "available:u64,demand:u64",
    schema_id: "test.capacity.schema",
    node_layout: "available:u64,demand:u64->accepted:u64",
    sink_id: "test.capacity.output",
    sink_layout: "accepted:u64",
};

#[test]
fn third_declaration_routes_as_an_alternative_without_granting_authority() {
    let mut entries: Vec<_> = CONTRACTS
        .iter()
        .map(|c| GroupContract {
            kind: c.rule.group_id,
            stage: c.stage,
            rule: c.rule,
        })
        .collect();
    let third = GroupContract {
        kind: THIRD.group_id,
        stage: RuleStageId::PreFifo,
        rule: THIRD,
    };
    entries.push(third);
    for _ in 0..entries.len() {
        entries.rotate_left(1);
        let registry = Registry::checked(&entries).unwrap();
        for (index, entry) in entries.iter().enumerate() {
            let group = entry.rule.group(&sample_node_config());
            assert_eq!(
                registry.classify(&group, index),
                Ok((entry.kind, entry.stage))
            );
            assert_eq!(registry.for_source(&group.source), Some(entry.kind));
            assert_eq!(registry.for_sink(&group.sinks[0].adapter), Some(entry.kind));
        }
    }

    let plan = THIRD.plan(sample_node_config());
    let group = &plan.groups[0];
    assert_eq!(
        group.nodes[0].inputs,
        [RuleInputRefV1::Source(0), RuleInputRefV1::Source(1)]
    );
    assert_eq!(KnownRuleGroupKind::for_source(&group.source), None);
    assert_eq!(KnownRuleGroupKind::for_sink(&group.sinks[0].adapter), None);
    assert!(resolve_rule_stage_plan(&plan, RuleStagePolicy::PreFifoFactoryWearOnly).is_err());
    assert_eq!(
        resolve_rule_stage_plan(&plan, RuleStagePolicy::MultiStagePreFifoAndPostFifoTransit),
        Err(RuleStagePlanError::UnknownOrMismatchedGroup { group_index: 0 })
    );
}

#[test]
fn third_declaration_rechecks_every_descriptor_and_column_order() {
    let entry = GroupContract {
        kind: 3u8,
        stage: RuleStageId::PreFifo,
        rule: THIRD,
    };
    let entries = [entry];
    let registry = Registry::checked(&entries).unwrap();
    let good = THIRD.group(&sample_node_config());
    let reject = |group| {
        assert_eq!(
            registry.classify(&group, 2),
            Err(RuleStagePlanError::UnknownOrMismatchedGroup { group_index: 2 })
        )
    };
    let mut forged = good.clone();
    forged.source.hash[0] ^= 1;
    assert_eq!(registry.for_source(&forged.source), None);
    reject(forged);
    let mut forged = good.clone();
    forged.sinks[0].adapter.version.push('2');
    assert_eq!(registry.for_sink(&forged.sinks[0].adapter), None);
    reject(forged);
    let mut forged = good.clone();
    forged.nodes[0].schema = wear::RULE.schema();
    reject(forged);
    let mut forged = good.clone();
    forged.nodes[0].inputs.swap(0, 1);
    reject(forged);
    assert_eq!(registry.classify(&good, 2), Ok((entry.kind, entry.stage)));
}
