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
        source: wear::factory_wear_source_descriptor_v1,
        schema: wear::factory_wear_node_schema_descriptor_v1,
        sink: wear::factory_wear_sink_descriptor_v1,
    },
    GroupContract {
        kind: KnownRuleGroupKind::TransitLossV1,
        group_id: transit::TRANSIT_LOSS_V1_GROUP_ID,
        module_id: transit::TRANSIT_LOSS_V1_MODULE_ID,
        columns: transit::TRANSIT_LOSS_SOURCE_COLUMNS,
        source: transit::transit_loss_source_descriptor_v1,
        schema: transit::transit_loss_node_schema_descriptor_v1,
        sink: transit::transit_loss_sink_descriptor_v1,
    },
];

impl KnownRuleGroupKind {
    pub(crate) const fn stage(self) -> RuleStageId {
        match self {
            Self::FactoryWearV1 => RuleStageId::PreFifo,
            Self::TransitLossV1 => RuleStageId::PostFifoTransit,
        }
    }

    pub(in crate::world) fn for_source(source: &RuleDescriptorRefV1) -> Option<Self> {
        CONTRACTS
            .iter()
            .find(|c| (c.source)() == *source)
            .map(|c| c.kind)
    }

    pub(in crate::world) fn for_sink(sink: &RuleDescriptorRefV1) -> Option<Self> {
        CONTRACTS
            .iter()
            .find(|c| (c.sink)() == *sink)
            .map(|c| c.kind)
    }

    pub(super) fn classify(
        group: &RuleGroupV1,
        group_index: usize,
    ) -> Result<Self, RuleStagePlanError> {
        let ([node], [sink]) = (group.nodes.as_slice(), group.sinks.as_slice()) else {
            return Err(RuleStagePlanError::InvalidGroupShape { group_index });
        };
        let mismatch = RuleStagePlanError::UnknownOrMismatchedGroup { group_index };
        let Some(contract) = CONTRACTS.iter().find(|c| c.group_id == group.group_id) else {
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
