//! Closed business contracts shared by multi-stage admission and paged routing.
//! Only canonical one-node, one-output groups are eligible. This does not grant
//! execution authority or replace the legacy v1 exclusivity check.

use oasis7_wasm_abi::rule_plan::{RuleDescriptorRefV1, RuleGroupV1, RuleInputRefV1};

use super::{RuleStageId, RuleStagePlanError};
use crate::world::rules::{
    factory_wear_rule_adapter as wear, transit_loss_rule_adapter as transit,
};

/// Closed registry of recognized governed business rule groups and their fixed stages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum KnownRuleGroupKind {
    FactoryWearV1,
    TransitLossV1,
}

#[derive(Clone, Copy)]
struct GroupContract {
    stage: RuleStageId,
    kind: KnownRuleGroupKind,
    group_id: &'static str,
    module_id: &'static str,
    columns: usize,
    source_id: &'static str,
    sink_id: &'static str,
    source: fn() -> RuleDescriptorRefV1,
    schema: fn() -> RuleDescriptorRefV1,
    sink: fn() -> RuleDescriptorRefV1,
}

const CONTRACTS: &[GroupContract] = &[
    GroupContract {
        stage: RuleStageId::PreFifo,
        kind: KnownRuleGroupKind::FactoryWearV1,
        group_id: wear::FACTORY_WEAR_V1_GROUP_ID,
        module_id: wear::FACTORY_WEAR_V1_MODULE_ID,
        columns: wear::FACTORY_WEAR_SOURCE_COLUMNS,
        source_id: wear::FACTORY_WEAR_V1_SOURCE_ID,
        sink_id: wear::FACTORY_WEAR_V1_SINK_ID,
        source: wear::factory_wear_source_descriptor_v1,
        schema: wear::factory_wear_node_schema_descriptor_v1,
        sink: wear::factory_wear_sink_descriptor_v1,
    },
    GroupContract {
        stage: RuleStageId::PostFifoTransit,
        kind: KnownRuleGroupKind::TransitLossV1,
        group_id: transit::TRANSIT_LOSS_V1_GROUP_ID,
        module_id: transit::TRANSIT_LOSS_V1_MODULE_ID,
        columns: transit::TRANSIT_LOSS_SOURCE_COLUMNS,
        source_id: transit::TRANSIT_LOSS_V1_SOURCE_ID,
        sink_id: transit::TRANSIT_LOSS_V1_SINK_ID,
        source: transit::transit_loss_source_descriptor_v1,
        schema: transit::transit_loss_node_schema_descriptor_v1,
        sink: transit::transit_loss_sink_descriptor_v1,
    },
];

// Admission and both paged routes must agree, even if a new registration
// collides in just one namespace. A stage can host multiple potential
// registrations; the version policy still limits authority per active plan.
fn checked_registry(contracts: &[GroupContract]) -> Option<&[GroupContract]> {
    for (i, entry) in contracts.iter().enumerate() {
        if contracts[..i].iter().any(|other| {
            other.kind == entry.kind
                || other.group_id == entry.group_id
                || other.source_id == entry.source_id
                || other.sink_id == entry.sink_id
        }) {
            return None;
        }
    }
    Some(contracts)
}

// Only the built-in identities are immutable. Always verify the caller's
// complete descriptor and column wiring against the selected entry.
fn unique_contract(matches: impl Fn(&GroupContract) -> bool) -> Option<&'static GroupContract> {
    static REGISTRY: std::sync::LazyLock<Option<&[GroupContract]>> =
        std::sync::LazyLock::new(|| checked_registry(CONTRACTS));
    (*REGISTRY)?.iter().find(|entry| matches(entry))
}

impl KnownRuleGroupKind {
    pub(in crate::world) fn for_source(source: &RuleDescriptorRefV1) -> Option<Self> {
        let contract = unique_contract(|c| c.source_id == source.id)?;
        ((contract.source)() == *source).then_some(contract.kind)
    }

    pub(in crate::world) fn for_sink(sink: &RuleDescriptorRefV1) -> Option<Self> {
        let contract = unique_contract(|c| c.sink_id == sink.id)?;
        ((contract.sink)() == *sink).then_some(contract.kind)
    }

    pub(super) fn classify(
        group: &RuleGroupV1,
        group_index: usize,
    ) -> Result<(Self, RuleStageId), RuleStagePlanError> {
        let ([node], [sink]) = (group.nodes.as_slice(), group.sinks.as_slice()) else {
            return Err(RuleStagePlanError::InvalidGroupShape { group_index });
        };
        let mismatch = RuleStagePlanError::UnknownOrMismatchedGroup { group_index };
        let Some(contract) = unique_contract(|c| c.group_id == group.group_id) else {
            return Err(mismatch);
        };
        let inputs = (0..contract.columns as u64).map(RuleInputRefV1::Source);
        if group.source != (contract.source)()
            || sink.adapter != (contract.sink)()
            || node.module_id != contract.module_id
            || node.schema != (contract.schema)()
            || !node.inputs.iter().cloned().eq(inputs)
            || sink.inputs.as_slice() != [RuleInputRefV1::EarlierNode { node: 0, column: 0 }]
        {
            return Err(mismatch);
        }
        Ok((contract.kind, contract.stage))
    }
}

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
                group_id: first.group_id,
                ..*second
            },
            GroupContract {
                source_id: first.source_id,
                ..*second
            },
            GroupContract {
                sink_id: first.sink_id,
                ..*second
            },
        ] {
            for pair in [[*first, collision], [collision, *first]] {
                assert!(checked_registry(&pair).is_none());
            }
        }
    }

    #[test]
    fn every_registration_has_one_route_in_each_direction() {
        assert!(unique_contract(|_| false).is_none());
        for c in CONTRACTS {
            assert_eq!(
                unique_contract(|x| x.group_id == c.group_id).map(|x| x.kind),
                Some(c.kind)
            );
            assert_eq!(
                unique_contract(|x| x.kind == c.kind).map(|x| x.group_id),
                Some(c.group_id)
            );
            assert_eq!(KnownRuleGroupKind::for_source(&(c.source)()), Some(c.kind));
            assert_eq!(KnownRuleGroupKind::for_sink(&(c.sink)()), Some(c.kind));
        }
    }
}
