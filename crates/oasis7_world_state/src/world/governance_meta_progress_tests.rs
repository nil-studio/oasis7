use super::*;
use crate::*;
use oasis7_world_state_publications::control_page_cbor::ControlPageContext;
use std::collections::BTreeMap;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AgentCell, WorldState, agent_state::AgentState,
        world::governance_meta_publication::PreparedGovernanceMetaEvent,
    };
    use oasis7_agent_api::world_action::GeoPos;
    use oasis7_formal_protocol::incremental_value::ValueIoBudget;
    use oasis7_proto::memory_budget::MemoryBudget;
    use oasis7_wasm_abi::CanonicalCborWorkV1;

    #[test]
    fn paid_grants_match_native_rows_with_saturation_and_preexisting_history() {
        const CAP: usize = 1 << 20;
        let mut hot = WorldState::default();
        for id in ["operator", "recipient"] {
            hot.agents.insert(
                id.into(),
                AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 0),
            );
        }
        hot.meta_progress.insert(
            "recipient".into(),
            MetaProgressState {
                agent_id: "legacy-embedded-id".into(),
                track_points: BTreeMap::from([("track".into(), 49), ("other".into(), 12)]),
                total_points: i64::MAX - 25,
                achievements: vec!["z".into(), "repeat".into(), "repeat".into()],
                unlocked_tiers: BTreeMap::from([
                    ("track".into(), vec!["bronze".into(), "bronze".into()]),
                    ("other".into(), vec!["legacy".into()]),
                ]),
                last_granted_at: 1,
            },
        );
        let pool = MemoryBudget::new(CAP, 0).unwrap();
        let mut quota = ValueIoBudget {
            nodes_remaining: 0,
            read_bytes_remaining: 0,
            write_bytes_remaining: 0,
        };
        let work = CanonicalCborWorkV1 {
            visits_remaining: 1 << 20,
            bytes_remaining: 1 << 22,
            max_depth: 64,
            max_map_keys: 1 << 16,
            max_key_bytes: 1 << 16,
        };
        let mut ctx = ControlPageContext::new(&pool, &mut quota, work, 1 << 20, || false).unwrap();
        let mut paid: Option<OwnedMetaProgress> = None;
        for (now, points) in [(2, 51), (3, i64::MAX), (4, i64::MIN)] {
            let event = DomainEvent::MetaProgressGranted {
                operator_agent_id: "operator".into(),
                target_agent_id: "recipient".into(),
                track: "track".into(),
                points,
                achievement_id: Some("repeat".into()),
            };
            let fields = MetaProgressGrant::from_event(&event).unwrap();
            let current = paid
                .as_ref()
                .map(OwnedMetaProgress::value)
                .or_else(|| hot.meta_progress.get("recipient"));
            let candidate = ctx
                .prepare_meta_progress_row(fields, current, now, CAP)
                .unwrap();
            PreparedGovernanceMetaEvent::prepare(&hot, &event, now)
                .unwrap()
                .install_infallible(&mut hot);
            assert_eq!(candidate.value(), &hot.meta_progress["recipient"]);
            assert_eq!(candidate.value().agent_id, "legacy-embedded-id");
            assert_eq!(
                candidate.value().unlocked_tiers["track"],
                ["bronze", "gold", "silver"]
            );
            assert_eq!(candidate.value().track_points["other"], 12);
            if now == 4 {
                assert_eq!(candidate.value().track_points["track"], -1);
                assert!(
                    ctx.prepare_meta_progress_row(fields, Some(candidate.value()), now, 1)
                        .is_err()
                );
            }
            paid = Some(candidate);
        }
    }
}
