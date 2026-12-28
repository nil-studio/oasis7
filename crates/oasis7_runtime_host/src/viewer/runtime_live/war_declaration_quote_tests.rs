use super::*;
use oasis7_agent_api::conflict_logistics::{
    ConflictLogisticsQuoteExtensionV1, ConflictResolutionOutcomeV1, ConflictSettlementProfileV1,
};

#[test]
fn war_response_preserves_the_base_frame_and_all_optional_logistics_fields() {
    let mut world = RuntimeWorld::new();
    for (index, id) in ["a", "b", "c", "d", "e"].iter().enumerate() {
        world.submit_action(RuntimeAction::RegisterAgent {
            agent_id: id.to_string(),
            pos: GeoPos::new(index as i64, 0, 0),
        });
    }
    world.step().expect("register agents");
    for (actor, alliance, members) in [
        ("a", "red", vec!["b".to_string()]),
        ("c", "blue", vec!["d".to_string(), "e".to_string()]),
    ] {
        world.submit_action(RuntimeAction::FormAlliance {
            proposer_agent_id: actor.into(),
            alliance_id: format!("alliance.{alliance}"),
            members,
            charter: format!("charter.{alliance}"),
        });
        world.step().expect("form alliance");
    }
    let before = world.snapshot();
    let mut projection = world
        .war_declaration_quote("a", "alliance.red", "alliance.blue", 3)
        .expect("quote");
    assert_eq!(world.snapshot(), before);
    projection.conflict_logistics_preview = None;
    let mut plain = Vec::new();
    write_war_response(&mut plain, projection.clone()).unwrap();
    assert_eq!(plain.last(), Some(&b'\n'));
    let mut expected: serde_json::Value = serde_json::from_slice(&plain).unwrap();
    let fields = &mut expected["quote"];
    assert_eq!(fields["actor_alliance_id"], "alliance.red");
    assert_eq!(fields["target_alliance_id"], "alliance.blue");
    assert_eq!(fields["intensity"], 3);
    assert_eq!(fields["quoted_at_tick"], projection.quoted_at_tick);
    assert_eq!(fields["state_fingerprint"], projection.state_fingerprint);
    assert!(fields.get("conflict_logistics_preview").is_none());

    let ext = ConflictLogisticsQuoteExtensionV1 {
        profile: ConflictSettlementProfileV1::CheckpointLogisticsV1,
        estimated_supply_runway_windows: 11,
        defender_estimated_supply_runway_windows: 12,
        route_loss_sensitivity_bps: 13,
        defender_hold_threshold: 14,
        required_offensive_upkeep_per_window: 15,
        tie_or_starvation_outcome: ConflictResolutionOutcomeV1::DefenderHoldsStatusQuo,
    };
    fields["estimated_supply_runway_windows"] = 11.into();
    fields["defender_estimated_supply_runway_windows"] = 12.into();
    fields["route_loss_sensitivity_bps"] = 13.into();
    fields["defender_hold_threshold"] = 14.into();
    fields["conflict_logistics_preview"] = serde_json::to_value(&ext).unwrap();
    projection.conflict_logistics_preview = Some(ext);
    let mut extended = Vec::new();
    write_war_response(&mut extended, projection).unwrap();
    let mut expected_frame = serde_json::to_vec(&expected).unwrap();
    expected_frame.push(b'\n');
    assert_eq!(extended, expected_frame);
}
