use crate::*;
use oasis7_agent_api::world_action::GeoPos;
use oasis7_world_state::state::core_policy_transition::*;

#[test]
fn registration_contract_keeps_legacy_and_first_rejection_domains() {
    for (version, id, expected) in [
        (0, "industrial:legacy", None),
        (1, "ordinary", None),
        (
            1,
            "industrial:new",
            Some("industrial_identity_requires_delivery"),
        ),
        (
            2,
            "industrial:new",
            Some("unsupported_registration_contract"),
        ),
        (
            u8::MAX,
            "ordinary",
            Some("unsupported_registration_contract"),
        ),
    ] {
        assert_eq!(registration_contract_rejection(version, id), expected);
        let event = DomainEvent::AgentRegistered {
            registration_contract_version: version,
            agent_id: id.into(),
            pos: GeoPos::new(0, 0, 0),
        };
        let result = PreparedCorePolicyEvent::prepare(&WorldState::default(), &event, 0);
        match (expected, result) {
            (None, Ok(_)) => {}
            (Some(expected), Err(WorldError::ResourceBalanceInvalid { reason })) => {
                assert_eq!(reason, expected)
            }
            (_, result) => panic!("registration contract mismatch: {result:?}"),
        }
    }
}
