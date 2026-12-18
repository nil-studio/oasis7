//! Bounded outer-key recognition; original Supply IDs are streamed, not retained.
use super::*;
use crate::incremental_world_rule_parent::{
    WorldRuleOuterKeyLabels, WorldRuleOuterOwner, WorldRuleOuterProbe,
};

impl WorldRuleOuterOwner for SupplyRootKeyV1<'static> {
    const OUTER_LABELS: WorldRuleOuterKeyLabels = WorldRuleOuterKeyLabels {
        utf8: "supply outer key UTF-8",
        semantic_domain: "supply outer semantic domain",
        key_depth: "supply outer key depth",
        key_root: "supply outer key root",
        static_key_length: "supply outer static key length",
        static_key_utf8: "supply outer static key UTF-8",
        flat_orphan: "supply flat orphan descendant",
        map_key_type: "supply original map key type",
        truncated: "supply outer key truncated",
        empty: "supply outer key empty",
        trailing_bytes: "supply outer key trailing bytes",
        prefix_bound: "supply outer prefix bound",
    };

    fn classify_outer_field(name: &str) -> Option<Self> {
        match name {
            "supply_authorizations" => Some(Self::Authorization("")),
            "supply_batches" => Some(Self::Batch("")),
            _ => None,
        }
    }
}

pub(in super::super) type OuterProbe<'a> = WorldRuleOuterProbe<'a, SupplyRootKeyV1<'static>>;
