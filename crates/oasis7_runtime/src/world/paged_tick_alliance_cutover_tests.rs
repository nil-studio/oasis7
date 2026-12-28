//! Hot + Paged parity tests for `SC-32` `Alliance` post-`H_act` form-freeze and legacy drain
//! (`DES-WR-SC32-V1` §10.1; `< 300` LOC so it executes in `pr-fast` CI).

use super::super::build_factory::tests::with_frame;
use crate::world::gameplay_alliance_admission::SC32_ALLIANCE_PILOT_CUTOVER_FORM_FROZEN;
use crate::{Action, DomainEvent, RejectReason, World, WorldEventBody, agent_cell::AgentCell};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_world_state::agent_state::AgentState;
use oasis7_world_state::{GovernedSc32PilotActivationV1, Sc32PilotKindV1};

const MAX: usize = 1 << 20;

fn pilot_cert(pilot_kind: Sc32PilotKindV1) -> GovernedSc32PilotActivationV1 {
    GovernedSc32PilotActivationV1 {
        pilot_kind,
        module_id: "module.sc32.inst_alliance_charter".into(),
        module_version: "1.0.0".into(),
        artifact_hash: "1".repeat(64),
        manifest_hash: "2".repeat(64),
        activation_epoch: 1,
        activated_at_height: 1,
        governance_proposal_id: 1,
        admission_frozen: false,
        frozen_reason: None,
        updated_at_tick: 0,
    }
}

fn alliance_world() -> World {
    let mut world = World::new();
    for id in ["alice", "bob", "carol", "dave", "erin", "frank"] {
        let agent = AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 0);
        world.state.agents.insert(id.into(), agent);
    }
    world
}

#[test]
fn sc32_alliance_pilot_cutover_freezes_new_form_and_drains_legacy_in_hot_and_paged() {
    // 1) Unchosen candidate check: activating `EconomicContract` keeps native `FormAlliance` 100% live.
    let mut eco_world = alliance_world();
    eco_world.sc32_pilot_activation = Some(pilot_cert(Sc32PilotKindV1::EconomicContract));
    eco_world.submit_action(Action::FormAlliance {
        proposer_agent_id: "alice".into(),
        alliance_id: "ally-eco".into(),
        members: vec!["bob".into()],
        charter: "still compatibility keep".into(),
    });
    let mut eco_hot = eco_world.clone();
    with_frame(
        eco_world,
        || false,
        |frame, _| {
            let now = frame.clock.time();
            eco_hot.state.time = now;
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let expected = eco_hot.action_to_event(&front.original).unwrap();
            let paid = frame
                .prepare_form_alliance(&front.original, MAX)
                .unwrap()
                .unwrap();
            assert!(matches!(
                paid.value(),
                DomainEvent::AllianceFormed { alliance_id, .. } if alliance_id == "ally-eco"
            ));
            assert_eq!(expected, WorldEventBody::Domain(paid.value().clone()));
        },
    );

    // 2) `Alliance` pilot cutover: freezes new `FormAlliance` while draining pre-H_act alliances.
    let mut source = alliance_world();
    for (proposer, id, peer) in [
        ("alice", "legacy-join", "bob"),
        ("dave", "legacy-dissolve", "erin"),
    ] {
        source.submit_action(Action::FormAlliance {
            proposer_agent_id: proposer.into(),
            alliance_id: id.into(),
            members: vec![peer.into()],
            charter: "pre-H_act alliance".into(),
        });
        source.step().unwrap();
        assert!(source.state.alliances.contains_key(id));
    }
    source.state.time = 0;
    source.sc32_pilot_activation = Some(pilot_cert(Sc32PilotKindV1::Alliance));

    for action in [
        Action::FormAlliance {
            proposer_agent_id: "carol".into(),
            alliance_id: "post-h-act-blocked".into(),
            members: vec!["frank".into()],
            charter: "blocked post-H_act formation".into(),
        },
        Action::JoinAlliance {
            operator_agent_id: "alice".into(),
            alliance_id: "legacy-join".into(),
            member_agent_id: "carol".into(),
        },
        Action::DissolveAlliance {
            operator_agent_id: "dave".into(),
            alliance_id: "legacy-dissolve".into(),
            reason: "post-H_act legacy drain".into(),
        },
    ] {
        source.submit_action(action);
    }

    let mut hot = source.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            let now = frame.clock.time();
            hot.state.time = now;

            // Front 0: post-H_act FormAlliance rejected identically in Hot & Paged with zero mutation.
            let f_form = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let exp_form = hot.action_to_event(&f_form.original).unwrap();
            let paid_form = frame
                .prepare_form_alliance(&f_form.original, MAX)
                .unwrap()
                .unwrap();
            assert_eq!(exp_form, WorldEventBody::Domain(paid_form.value().clone()));
            assert!(matches!(
                paid_form.value(),
                DomainEvent::ActionRejected {
                    reason: RejectReason::RuleDenied { notes },
                    ..
                } if notes == &[SC32_ALLIANCE_PILOT_CUTOVER_FORM_FROZEN.to_string()]
            ));
            hot.state
                .apply_domain_event(paid_form.value(), now)
                .unwrap();
            assert!(!hot.state.alliances.contains_key("post-h-act-blocked"));
            assert_eq!(
                &*frame.prefix_state_root(MAX).unwrap(),
                &hot.current_state_root_hash().unwrap(),
            );

            // Front 1: pre-H_act `legacy-join` JoinAlliance drains cleanly in Hot & Paged.
            let f_join = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let exp_join = hot.action_to_event(&f_join.original).unwrap();
            let paid_join = frame
                .prepare_alliance_membership(&f_join.original, MAX)
                .unwrap()
                .unwrap();
            assert_eq!(exp_join, WorldEventBody::Domain(paid_join.value().clone()));
            assert!(matches!(
                paid_join.value(),
                DomainEvent::AllianceJoined { alliance_id, member_agent_id, .. }
                    if alliance_id == "legacy-join" && member_agent_id == "carol"
            ));
            hot.state
                .apply_domain_event(paid_join.value(), now)
                .unwrap();

            // Front 2: pre-H_act `legacy-dissolve` DissolveAlliance drains cleanly in Hot & Paged.
            let f_dissolve = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let exp_dissolve = hot.action_to_event(&f_dissolve.original).unwrap();
            let paid_dissolve = frame
                .prepare_alliance_membership(&f_dissolve.original, MAX)
                .unwrap()
                .unwrap();
            assert_eq!(
                exp_dissolve,
                WorldEventBody::Domain(paid_dissolve.value().clone())
            );
            assert!(matches!(
                paid_dissolve.value(),
                DomainEvent::AllianceDissolved { alliance_id, .. }
                    if alliance_id == "legacy-dissolve"
            ));
            hot.state
                .apply_domain_event(paid_dissolve.value(), now)
                .unwrap();
            assert!(!hot.state.alliances.contains_key("legacy-dissolve"));
        },
    );
}
