//! Negative contract checks shared by ordinary admission and paged port selection.

use super::{
    KnownRuleGroupKind, RuleGroupV1, RuleInputRefV1, RuleStagePlanError, RuleStagePolicy,
    factory_wear_plan, plan_with, resolve_rule_stage_plan, transit_loss_group,
};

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
    use super::RuleStageId;
    for (group, kind, stage, other) in [
        (
            &wear,
            KnownRuleGroupKind::FactoryWearV1,
            RuleStageId::PreFifo,
            &transit,
        ),
        (
            &transit,
            KnownRuleGroupKind::TransitLossV1,
            RuleStageId::PostFifoTransit,
            &wear,
        ),
    ] {
        assert_eq!(KnownRuleGroupKind::classify(group, 0), Ok((kind, stage)));
        let sink = &group.sinks[0].adapter;
        assert_eq!(KnownRuleGroupKind::for_source(&group.source), Some(kind));
        assert_eq!(KnownRuleGroupKind::for_sink(sink), Some(kind));
        assert_eq!(KnownRuleGroupKind::for_source(sink), None);
        assert_eq!(KnownRuleGroupKind::for_sink(&group.source), None);
        // A canonical id alone cannot authorize a row projection or terminal.
        let mut crossed_source = other.source.clone();
        crossed_source.id.clone_from(&group.source.id);
        assert_eq!(KnownRuleGroupKind::for_source(&crossed_source), None);
        let mut crossed_sink = other.sinks[0].adapter.clone();
        crossed_sink.id.clone_from(&sink.id);
        assert_eq!(KnownRuleGroupKind::for_sink(&crossed_sink), None);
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
