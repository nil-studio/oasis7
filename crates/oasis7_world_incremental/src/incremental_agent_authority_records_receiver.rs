//! Replay integrity plus changed-path closure inherited from a qualified parent.
use super::*;
use crate::incremental_qualified_transition_receiver::define_world_field_transition_receiver_v1;

define_world_field_transition_receiver_v1! {
    family: (accept_agent_authority_transition_v1, AgentAuthorityFamilyQualificationV1, AgentAuthorityRecordKindV1, AgentAuthorityCellV1, qualify_agent_authority_body_v1),
    labels: ("agent_authority changed closure", "agent_authority outer changed cells", "agent_authority diff", "agent_authority changed paths", "agent_authority diff stack"),
    |name| AgentAuthorityRecordKindV1::ALL.into_iter().find(|k| k.field_name() == name),
    |cell, kind| cell.accepts(kind),
    |kind| match kind {
        AgentAuthorityRecordKindV1::IntentLedger => 0,
        AgentAuthorityRecordKindV1::AgentLocation => 1,
        AgentAuthorityRecordKindV1::LocationAnchor => 2,
    },
}
