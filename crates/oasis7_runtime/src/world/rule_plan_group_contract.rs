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

struct GroupContract {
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

// Resolve the closed identity before constructing an owned descriptor.
// A duplicate identity must never silently route to the first registration.
fn unique_contract(matches: impl Fn(&GroupContract) -> bool) -> Option<&'static GroupContract> {
    let mut entries = CONTRACTS.iter().filter(|entry| matches(entry));
    let contract = entries.next()?;
    entries.next().is_none().then_some(contract)
}

impl KnownRuleGroupKind {
    pub(crate) const fn stage(self) -> RuleStageId {
        match self {
            Self::FactoryWearV1 => RuleStageId::PreFifo,
            Self::TransitLossV1 => RuleStageId::PostFifoTransit,
        }
    }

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
    ) -> Result<Self, RuleStagePlanError> {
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
        Ok(contract.kind)
    }
}

#[cfg(test)]
mod registry_tests {
    use super::*;

    #[test]
    fn every_registration_has_one_route_in_each_direction() {
        assert!(unique_contract(|_| true).is_none());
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
