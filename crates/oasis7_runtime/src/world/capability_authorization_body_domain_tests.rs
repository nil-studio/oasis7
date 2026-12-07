//! A Body scalar DATA port cannot widen action or lifecycle authority.
use super::*;
use crate::{CausedBy, DomainEvent, WorldEvent};
use oasis7_agent_api::world_action::BodyKernelView;

#[test]
fn body_scalar_port_requires_exact_action_cause_and_rejects_other_domains() {
    let view = BodyKernelView {
        mass_kg: 1,
        radius_cm: 2,
        thrust_limit: 3,
        cross_section_cm2: 4,
    };
    for body in [
        DomainEvent::BodyAttributesUpdated {
            agent_id: "body".into(),
            view,
            reason: "update".into(),
        },
        DomainEvent::BodyAttributesRejected {
            agent_id: "body".into(),
            reason: "reject".into(),
        },
        DomainEvent::BodyInterfaceExpandRejected {
            agent_id: "body".into(),
            consumed_item_id: "item".into(),
            reason: "reject".into(),
        },
    ] {
        let mut event = WorldEvent {
            id: 1,
            time: 2,
            caused_by: Some(CausedBy::Action(7)),
            body: WorldEventBody::Domain(body),
        };
        assert!(EventDomain::BodyScalar(7).accepts(&event));
        assert!(!EventDomain::BodyScalar(8).accepts(&event));
        assert!(!EventDomain::CoreActor(7).accepts(&event));
        assert!(!EventDomain::FactoryDepreciation.accepts(&event));
        event.caused_by = None;
        assert!(!EventDomain::BodyScalar(7).accepts(&event));
    }
    let unrelated = WorldEvent {
        id: 1,
        time: 2,
        caused_by: Some(CausedBy::Action(7)),
        body: WorldEventBody::Domain(DomainEvent::FactoryDurabilityChanged {
            factory_id: "factory".into(),
            previous_durability_ppm: 100,
            durability_ppm: 90,
            reason: "depreciation_tick".into(),
        }),
    };
    assert!(!EventDomain::BodyScalar(7).accepts(&unrelated));
}
