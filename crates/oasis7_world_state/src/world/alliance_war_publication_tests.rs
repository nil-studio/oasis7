use super::*;
use crate::*;
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_agent_api::world_resource::StockError;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{TickWarFields, WorldStateProjection};

    #[test]
    fn projected_war_conclusion_preserves_native_original_fields_and_reputation_order() {
        let retained = WarState {
            war_id: "war".into(),
            initiator_agent_id: "initiator".into(),
            aggressor_alliance_id: "aggressor".into(),
            defender_alliance_id: "defender".into(),
            objective: "objective".into(),
            intensity: 2,
            active: true,
            declared_mobilization_electricity_cost: 12,
            declared_mobilization_data_cost: 8,
            max_duration_ticks: 10,
            aggressor_score: 0,
            defender_score: 0,
            concluded_at: None,
            winner_alliance_id: None,
            loser_alliance_id: None,
            settlement_summary: None,
            participant_outcomes: Vec::new(),
            declared_at: 1,
        };
        let mut base = WorldState::default();
        base.wars.insert("war".into(), retained.clone());
        base.wars.insert("unchanged".into(), retained);
        base.reputation_scores.insert("active".into(), 9);
        base.reputation_scores.insert("unchanged".into(), 4);

        let event = DomainEvent::WarConcluded {
            war_id: "war".into(),
            winner_alliance_id: "aggressor".into(),
            loser_alliance_id: String::new(),
            aggressor_score: 23,
            defender_score: 21,
            summary: "native result".into(),
            participant_outcomes: vec![WarParticipantOutcome {
                agent_id: "active".into(),
                electricity_delta: 2,
                data_delta: 0,
                reputation_delta: -3,
            }],
        };
        let (key, conclusion) = WarConclusionFields::from_event(&event, 11).unwrap();
        let mut expected = base.clone();
        conclusion.apply(expected.wars.get_mut(key).unwrap());
        expected.reputation_scores.insert("active".into(), 6);
        expected.reputation_scores.insert("absent".into(), 2);

        let settled = [(key, conclusion)];
        let reputation = [("absent", &2), ("active", &6)];
        let projected = WorldStateProjection::borrowed(&base).with_tick_wars(TickWarFields {
            declared: &[],
            settled: &settled,
            reputation: &reputation,
        });
        assert_eq!(
            serde_cbor::to_vec(&projected).unwrap(),
            serde_cbor::to_vec(&expected).unwrap(),
        );
        assert_eq!(
            expected.wars[key].loser_alliance_id.as_deref(),
            Some("defender")
        );
        assert!(base.wars[key].active);
        assert!(
            serde_cbor::to_vec(&WorldStateProjection::borrowed(&base).with_tick_wars(
                TickWarFields {
                    declared: &[],
                    settled: &[("absent", conclusion)],
                    reputation: &[]
                }
            ))
            .is_err()
        );
    }

    #[test]
    fn original_war_scalar_updates_preserve_unchanged_legacy_values_and_overflow() {
        let kind = ResourceKind::Electricity;
        assert_eq!(war_resource_update(kind, -1, 0), Ok(None));
        assert_eq!(war_resource_update(kind, 4, -4), Ok(Some(0)));
        assert!(matches!(
            war_resource_update(kind, 3, -4),
            Err(StockError::Insufficient { .. })
        ));
        assert!(matches!(
            war_resource_update(kind, i64::MAX, 1),
            Err(StockError::Overflow { .. })
        ));
    }
}
