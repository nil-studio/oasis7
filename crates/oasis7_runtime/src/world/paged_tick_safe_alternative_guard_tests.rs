use super::*;
use crate::world::World;
use crate::world::safe_alternative::tests::{execute, fixture, proposal, signed};
use crate::{Action, ActionEnvelope};
use oasis7_client_api::safe_alternative::SafeAlternativeOperationV1 as Op;
use serde_json::json;
use std::cell::RefCell;
pub(in crate::world) fn bound_fixture() -> (World, ActionEnvelope) {
    let (mut world, private) = fixture();
    let record = world
        .apply_authenticated_safe_alternative(&proposal(&private, "guard-order"))
        .unwrap();
    let candidate = &record["candidates"][0];
    let confirm = signed(
        &private,
        Op::Confirm {
            request_id: record["request_id"].as_str().unwrap().into(),
            generation: 1,
            candidate_id: candidate["candidate_id"].as_str().unwrap().into(),
            candidate_digest: candidate["candidate_digest"].as_str().unwrap().into(),
            confirmation_id: "guard-confirm".into(),
            valid_until_tick: 15,
        },
    );
    let record = world
        .apply_authenticated_safe_alternative(&confirm)
        .unwrap();
    world
        .apply_authenticated_safe_alternative(&execute(&private, &record))
        .unwrap();
    let action = world.pending_actions.front().unwrap().clone();
    (world, action)
}
#[test]
fn hot_signed_fixture_keeps_expiry_missing_scope_and_identity_error_priority() {
    let (world, envelope) = bound_fixture();
    world.safe_alternative_action_guard(&envelope).unwrap();
    let mut expired = world.clone();
    let record = expired
        .capability_revocation_state
        .safe_alternatives
        .values_mut()
        .next()
        .unwrap();
    record["state"] = json!("revoked");
    record["binding"] = Value::Null;
    assert_eq!(
        expired
            .safe_alternative_action_guard(&envelope)
            .unwrap_err(),
        "authorization_expired_or_revoked"
    );
    let mut missing = world.clone();
    let record = missing
        .capability_revocation_state
        .safe_alternatives
        .values_mut()
        .next()
        .unwrap();
    record["candidates"] = Value::Null;
    record["binding"] = Value::Null;
    assert_eq!(
        missing
            .safe_alternative_action_guard(&envelope)
            .unwrap_err(),
        "outcome_unknown"
    );
    let mut invalid = world.clone();
    invalid
        .capability_revocation_state
        .safe_alternatives
        .values_mut()
        .next()
        .unwrap()["binding"] = Value::Null;
    let mut mismatch = envelope.clone();
    mismatch.action = Action::QueryObservation {
        agent_id: "agent".into(),
    };
    assert_eq!(
        invalid
            .safe_alternative_action_guard(&mismatch)
            .unwrap_err(),
        "outcome_unknown"
    );
    // Independent literal oracle for the original JSON diagnostic, not built
    // from the new runner's result or its serializer branch.
    assert_eq!(
        world.safe_alternative_action_guard(&mismatch).unwrap_err(),
        "identity_conflict:{\"MoveAgent\":{\"agent_id\":\"agent\",\"to\":{\"x_cm\":20,\"y_cm\":0,\"z_cm\":0}}}"
    );
}
#[test]
fn ordered_kernel_uses_first_candidate_and_first_record_failure_without_eager_callbacks() {
    let first = json!({"authorization":{"action_id":7,"state":"bound"},"state":"execution_bound",
        "confirmation":{"valid_until_tick":10,"candidate_id":"same"},
        "candidates":[{"candidate_id":"same","ordinal":1},{"candidate_id":"same","ordinal":2}]});
    let second = json!({"authorization":{"action_id":7,"state":"bound"},"state":"expired"});
    let ignored = json!({"authorization":{"action_id":8},"state":"expired"});
    let calls = RefCell::new(Vec::new());
    let result = ordered_guard(
        [&ignored, &first, &second],
        7,
        1,
        |_, candidate| {
            calls
                .borrow_mut()
                .push(("scope", candidate["ordinal"].as_u64().unwrap()));
            Ok::<_, &'static str>(())
        },
        |_, candidate| {
            calls
                .borrow_mut()
                .push(("typed", candidate["ordinal"].as_u64().unwrap()));
            Ok::<_, &'static str>(())
        },
    );
    assert!(matches!(
        result,
        Err(GuardFailure::Static("authorization_expired_or_revoked"))
    ));
    assert_eq!(*calls.borrow(), [("scope", 1), ("typed", 1)]);
    calls.borrow_mut().clear();
    let result = ordered_guard(
        [&first],
        7,
        1,
        |_, _| {
            calls.borrow_mut().push(("scope", 1));
            Err("scope-first")
        },
        |_, _| {
            calls.borrow_mut().push(("typed", 1));
            Err("typed-later")
        },
    );
    assert!(matches!(result, Err(GuardFailure::Scope("scope-first"))));
    assert_eq!(*calls.borrow(), [("scope", 1)]);
}
