//! Closed business contracts shared by multi-stage admission and paged routing.
//! Only canonical one-node, one-output groups are eligible. This does not grant
//! execution authority or replace the legacy v1 exclusivity check.

use oasis7_wasm_abi::rule_plan::{RuleDescriptorRefV1, RuleGroupV1};

use super::{RuleStageId, RuleStagePlanError};
use crate::world::rules::{
    factory_wear_rule_adapter as wear, scalar_rule_group::ScalarRule,
    transit_loss_rule_adapter as transit,
};

/// Closed registry of recognized governed business rule groups and their fixed stages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum KnownRuleGroupKind {
    FactoryWearV1,
    TransitLossV1,
}

#[derive(Clone, Copy)]
struct GroupContract<K = KnownRuleGroupKind> {
    stage: RuleStageId,
    kind: K,
    rule: ScalarRule,
}

const CONTRACTS: &[GroupContract] = &[
    GroupContract {
        stage: RuleStageId::PreFifo,
        kind: KnownRuleGroupKind::FactoryWearV1,
        rule: wear::RULE,
    },
    GroupContract {
        stage: RuleStageId::PostFifoTransit,
        kind: KnownRuleGroupKind::TransitLossV1,
        rule: transit::RULE,
    },
];

// Keep admission and both routes on the same validated table. A stage may
// have alternative registrations, but the execution policy separately limits
// authority in any one plan. The live entry points only use CONTRACTS.
struct Registry<'a, K>(&'a [GroupContract<K>]);

impl<'a, K: Copy + Eq> Registry<'a, K> {
    fn checked(entries: &'a [GroupContract<K>]) -> Option<Self> {
        for (i, entry) in entries.iter().enumerate() {
            if entries[..i].iter().any(|other| {
                other.kind == entry.kind
                    || other.rule.group_id == entry.rule.group_id
                    || other.rule.source_id == entry.rule.source_id
                    || other.rule.sink_id == entry.rule.sink_id
            }) {
                return None;
            }
        }
        Some(Self(entries))
    }

    fn find(&self, matches: impl Fn(&GroupContract<K>) -> bool) -> Option<&GroupContract<K>> {
        self.0.iter().find(|entry| matches(entry))
    }

    fn for_source(&self, source: &RuleDescriptorRefV1) -> Option<K> {
        let contract = self.find(|c| c.rule.source_id == source.id)?;
        (contract.rule.source() == *source).then_some(contract.kind)
    }

    fn for_sink(&self, sink: &RuleDescriptorRefV1) -> Option<K> {
        let contract = self.find(|c| c.rule.sink_id == sink.id)?;
        (contract.rule.sink() == *sink).then_some(contract.kind)
    }

    fn classify(
        &self,
        group: &RuleGroupV1,
        group_index: usize,
    ) -> Result<(K, RuleStageId), RuleStagePlanError> {
        let ([node], [sink]) = (group.nodes.as_slice(), group.sinks.as_slice()) else {
            return Err(RuleStagePlanError::InvalidGroupShape { group_index });
        };
        let mismatch = RuleStagePlanError::UnknownOrMismatchedGroup { group_index };
        let Some(contract) = self.find(|c| c.rule.group_id == group.group_id) else {
            return Err(mismatch);
        };
        let inputs = contract.rule.inputs();
        if group.source != contract.rule.source()
            || sink.adapter != contract.rule.sink()
            || node.module_id != contract.rule.module_id
            || node.schema != contract.rule.schema()
            || !node.inputs.iter().cloned().eq(inputs)
            || sink.inputs.as_slice() != [ScalarRule::OUTPUT]
        {
            return Err(mismatch);
        }
        Ok((contract.kind, contract.stage))
    }
}

// A conflict disables the entire table. Cache only the immutable registration
// check, never an incoming descriptor, group, or activation decision.
static REGISTRY: std::sync::LazyLock<Registry<'static, KnownRuleGroupKind>> =
    std::sync::LazyLock::new(|| Registry::checked(CONTRACTS).unwrap_or(Registry(&[])));

impl KnownRuleGroupKind {
    pub(in crate::world) fn for_source(source: &RuleDescriptorRefV1) -> Option<Self> {
        REGISTRY.for_source(source)
    }

    pub(in crate::world) fn for_sink(sink: &RuleDescriptorRefV1) -> Option<Self> {
        REGISTRY.for_sink(sink)
    }

    pub(super) fn classify(
        group: &RuleGroupV1,
        group_index: usize,
    ) -> Result<(Self, RuleStageId), RuleStagePlanError> {
        REGISTRY.classify(group, group_index)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/rule_contract_extension_tests.rs"]
mod extension_tests;

#[cfg(test)]
mod registry_tests {
    use super::*;

    #[test]
    fn conflicting_registration_blocks_admission_and_both_routes() {
        let [first, second, ..] = CONTRACTS else {
            panic!("expected wear and transit registrations");
        };
        for collision in [
            GroupContract {
                kind: first.kind,
                ..*second
            },
            GroupContract {
                rule: ScalarRule {
                    group_id: first.rule.group_id,
                    ..second.rule
                },
                ..*second
            },
            GroupContract {
                rule: ScalarRule {
                    source_id: first.rule.source_id,
                    ..second.rule
                },
                ..*second
            },
            GroupContract {
                rule: ScalarRule {
                    sink_id: first.rule.sink_id,
                    ..second.rule
                },
                ..*second
            },
        ] {
            for pair in [[*first, collision], [collision, *first]] {
                assert!(Registry::checked(&pair).is_none());
            }
        }
    }

    #[test]
    fn every_registration_has_one_route_in_each_direction() {
        assert!(REGISTRY.find(|_| false).is_none());
        for c in CONTRACTS {
            assert_eq!(
                REGISTRY
                    .find(|x| x.rule.group_id == c.rule.group_id)
                    .map(|x| x.kind),
                Some(c.kind)
            );
            assert_eq!(
                REGISTRY.find(|x| x.kind == c.kind).map(|x| x.rule.group_id),
                Some(c.rule.group_id)
            );
            assert_eq!(
                KnownRuleGroupKind::for_source(&c.rule.source()),
                Some(c.kind)
            );
            assert_eq!(KnownRuleGroupKind::for_sink(&c.rule.sink()), Some(c.kind));
        }
    }
}
