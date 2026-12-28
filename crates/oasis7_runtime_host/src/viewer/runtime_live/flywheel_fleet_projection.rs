//! Host projection wiring for slot-derived fleet roles, multi-agent dilemma
//! inbox prioritization, and committed lineage-backed relay credits.

use oasis7_agent_api::dilemma_projection::DilemmaInboxView;
use oasis7_agent_api::standing_policy::FleetRoleProjectionV1;
use oasis7_world_gameplay_projection::fleet_coordination::{
    FleetDilemmaCandidateV1, build_fleet_dilemma_inbox_view, derive_fleet_role_from_slots,
};
use oasis7_world_state::WorldState;

/// Derive an agent's fleet role strictly from active mounted capability slots.
pub(super) fn derive_agent_fleet_role(
    state: &WorldState,
    agent_id: &str,
    stationed_factory_id: Option<&str>,
) -> FleetRoleProjectionV1 {
    let slots: Vec<_> = state
        .capability_backpressure_registry()
        .map(|reg| reg.mounted_slots.into_values().collect())
        .unwrap_or_default();
    derive_fleet_role_from_slots(agent_id, stationed_factory_id, &slots)
}

/// Collect agents owned by `owner_id` from authoritative claims, including `active_agent_id`.
pub(super) fn owned_fleet_agent_ids(
    state: &WorldState,
    owner_id: Option<&str>,
    active_agent_id: Option<&str>,
) -> Vec<String> {
    let mut ids: Vec<String> = active_agent_id.into_iter().map(str::to_owned).collect();
    if let Some(owner) = owner_id {
        for (target_id, claim) in &state.agent_claims {
            if claim.claim_owner_id == owner && !ids.iter().any(|id| id == target_id) {
                ids.push(target_id.clone());
            }
        }
    }
    ids.sort();
    ids
}

/// Project a fleet dilemma view into `DilemmaInboxView`, keeping the `<= 2` card cap.
pub(super) fn apply_fleet_dilemma_priority(
    base_inbox: DilemmaInboxView,
    owner_id: Option<&str>,
    owned_agent_ids: &[String],
    candidates: Vec<FleetDilemmaCandidateV1>,
) -> DilemmaInboxView {
    let (Some(owner), false) = (owner_id, candidates.is_empty()) else {
        return base_inbox;
    };
    let fleet = build_fleet_dilemma_inbox_view(
        owner,
        owned_agent_ids,
        base_inbox.window_completeness,
        candidates,
    );
    DilemmaInboxView {
        window_completeness: fleet.window_completeness,
        total_pending_dilemmas: fleet.total_pending_dilemmas,
        cards: fleet.cards,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_agent_api::dilemma_projection::{
        DilemmaCardV1, DilemmaEscalationCauseV1, DilemmaPriorityClassV1,
        DilemmaSettledProgressSummaryV1, DilemmaWindowCompletenessV1,
    };
    use oasis7_agent_api::standing_policy::DerivedFleetRoleV1;
    use oasis7_world_gameplay_projection::fleet_coordination::FLEET_IDLE_RECLAIM_WARNING_EPOCHS;
    use std::collections::BTreeMap;

    fn card(id: &str, agent: &str, priority: DilemmaPriorityClassV1) -> DilemmaCardV1 {
        DilemmaCardV1 {
            card_id: id.into(),
            agent_id: agent.into(),
            escalation_cause: DilemmaEscalationCauseV1 {
                priority_class: priority,
                trigger_kind: "guardrail_breached".into(),
                policy_id: None,
                intent_id: None,
                target_object_id: None,
                blocking_request_id: None,
                observed_value: None,
                threshold_value: None,
                blocking_cut_seq: Some(1),
                summary: id.into(),
            },
            settled_progress_summary: DilemmaSettledProgressSummaryV1 {
                window_completeness: DilemmaWindowCompletenessV1::CompleteSinceAck,
                last_acknowledged_seq: None,
                earliest_retained_event_seq: None,
                settled_output_stacks: Vec::new(),
                settled_grant_spent_units: 0,
                current_authoritative_balances: BTreeMap::new(),
                receipt_refs: Vec::new(),
            },
            verified_options: Vec::new(),
        }
    }

    #[test]
    fn fleet_role_defaults_to_command_and_inbox_prioritizes_unknown_and_idle() {
        let role = derive_agent_fleet_role(&WorldState::default(), "a1", None);
        assert_eq!(role.role, DerivedFleetRoleV1::Command);
        let base = DilemmaInboxView {
            window_completeness: DilemmaWindowCompletenessV1::CompleteSinceAck,
            total_pending_dilemmas: 0,
            cards: Vec::new(),
        };
        let owned = ["a1", "a2", "a3"].map(String::from);
        let merged = apply_fleet_dilemma_priority(
            base,
            Some("owner-1"),
            &owned,
            vec![
                FleetDilemmaCandidateV1 {
                    card: card("low", "a1", DilemmaPriorityClassV1::GuardrailEscalated),
                    display_callsign_or_id: "A1".into(),
                    idle_epochs_elapsed: 0,
                },
                FleetDilemmaCandidateV1 {
                    card: card("idle", "a2", DilemmaPriorityClassV1::GuardrailEscalated),
                    display_callsign_or_id: "A2".into(),
                    idle_epochs_elapsed: FLEET_IDLE_RECLAIM_WARNING_EPOCHS,
                },
                FleetDilemmaCandidateV1 {
                    card: card("unk", "a3", DilemmaPriorityClassV1::PriorOutcomeUnknown),
                    display_callsign_or_id: "A3".into(),
                    idle_epochs_elapsed: 0,
                },
            ],
        );
        assert_eq!(merged.total_pending_dilemmas, 3);
        assert_eq!(merged.cards.len(), 2);
        assert_eq!(merged.cards[0].card_id, "unk");
        assert_eq!(merged.cards[1].card_id, "idle");
    }
}
