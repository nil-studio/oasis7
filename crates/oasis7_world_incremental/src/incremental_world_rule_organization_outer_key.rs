//! Bounded outer-key recognition; original Case IDs are streamed, not retained.
use super::*;
use crate::incremental_world_rule_parent::{
    WorldRuleOuterKeyLabels, WorldRuleOuterOwner, WorldRuleOuterProbe,
};

impl WorldRuleOuterOwner for OrganizationRootKeyV1<'static> {
    const OUTER_LABELS: WorldRuleOuterKeyLabels = WorldRuleOuterKeyLabels {
        utf8: "organization outer key UTF-8",
        semantic_domain: "organization outer semantic domain",
        key_depth: "organization outer key depth",
        key_root: "organization outer key root",
        static_key_length: "organization outer static key length",
        static_key_utf8: "organization outer static key UTF-8",
        flat_orphan: "organization flat orphan descendant",
        map_key_type: "organization original map key type",
        truncated: "organization outer key truncated",
        empty: "organization outer key empty",
        trailing_bytes: "organization outer key trailing bytes",
        prefix_bound: "organization outer prefix bound",
    };

    fn classify_outer_field(name: &str) -> Option<Self> {
        match name {
            "organization_cases" => Some(Self::Case("")),
            "organization_estate" => Some(Self::Estate("")),
            _ => None,
        }
    }
}

pub(in super::super) type OuterProbe<'a> = WorldRuleOuterProbe<'a, OrganizationRootKeyV1<'static>>;
