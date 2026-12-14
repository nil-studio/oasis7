//! A terminal admission failure must also abandon the paid prefix.
use super::super::super::super::governance::tests::{proof, required_actions};
use super::*;

fn compare_abort(action: Action, signed: bool, late: bool) {
    let (mut world, build) = funded_build();
    if late {
        world.submit_action(build.clone());
    }
    if signed {
        world.submit_governance_action(action, proof());
    } else {
        world.submit_action(action);
    }
    if !late {
        world.submit_action(build);
    }
    let mut hot = world.clone();
    let expected = hot.step_with_modules(&mut NoModule).unwrap_err();
    assert_eq!(hot.state, world.state);
    assert_eq!(hot.journal, world.journal);
    with_phase(world, no_stop, |phase, worker| {
        let control = phase.frame.control;
        match phase.drain_native_fifo(worker, MAX) {
            Err(NativeBuildFifoFailure::Control(PagedActionError::Effects(error))) => {
                assert_eq!(
                    format!("{:?}", error.world_error().unwrap()),
                    format!("{expected:?}")
                );
            }
            _ => panic!("native FIFO did not preserve {expected:?}"),
        }
        assert_aborted(control);
    });
}
#[test]
fn ordinary_governance_aborts_before_changing_authority_or_installing_prefix() {
    for action in required_actions() {
        for signed in [false, true] {
            compare_abort(action.clone(), signed, true);
        }
    }
}
#[test]
fn service_intent_requires_driver_and_preserves_governance_error_priority() {
    for late in [false, true] {
        for signed in [false, true] {
            compare_abort(
                Action::WorldServiceIntent {
                    request: serde_json::json!({"request":"opaque"}),
                },
                signed,
                late,
            );
        }
    }
}
