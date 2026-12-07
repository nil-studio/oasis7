use super::*;
use crate::world::safe_alternative::tests::{fixture, proposal};
use serde_json::json;
use std::{cell::RefCell, rc::Rc};
#[test]
fn actual_hot_scope_keeps_original_fixed_errors_and_lazy_precedence() {
    let (mut world, private) = fixture();
    let record = world
        .apply_authenticated_safe_alternative(&proposal(&private, "scope-order"))
        .unwrap();
    let candidate = record["candidates"][0].clone();
    world
        .validate_alternative_scope(&record, &candidate, world.state.time)
        .unwrap();
    let mut stale = candidate.clone();
    stale["cost_upper_bound"] = json!(1);
    assert_eq!(
        world
            .validate_alternative_scope(&record, &stale, world.state.time)
            .unwrap_err(),
        "candidate_stale"
    );
    let mut unauthorized = record.clone();
    unauthorized["owner_public_key"] = json!("wrong");
    assert_eq!(
        world
            .validate_alternative_scope(&unauthorized, &stale, world.state.time)
            .unwrap_err(),
        "authority_changed"
    );
    let mut missing_binding = world.clone();
    missing_binding.cognition = json!({});
    assert_eq!(
        missing_binding
            .validate_alternative_scope(&record, &candidate, world.state.time)
            .unwrap_err(),
        "authority_changed"
    );
    let mut malformed = record.clone();
    malformed["binding"] = Value::Null;
    assert_eq!(
        missing_binding
            .validate_alternative_scope(&malformed, &candidate, world.state.time)
            .unwrap_err(),
        "outcome_unknown"
    );
}
struct Kept<T> {
    value: T,
    label: &'static str,
    trace: Rc<RefCell<Vec<&'static str>>>,
}
impl<T> Borrow<T> for Kept<T> {
    fn borrow(&self) -> &T {
        &self.value
    }
}
impl<T> Drop for Kept<T> {
    fn drop(&mut self) {
        self.trace.borrow_mut().push(self.label);
    }
}
#[test]
fn ordered_scope_preserves_complete_owner_lifetimes_and_short_circuit_getters() {
    let (mut world, private) = fixture();
    let record = world
        .apply_authenticated_safe_alternative(&proposal(&private, "scope-lifetimes"))
        .unwrap();
    let candidate = &record["candidates"][0];
    let command: SafeAlternativeCommandV1 =
        serde_json::from_value(record["binding"].clone()).unwrap();
    let trace = Rc::new(RefCell::new(Vec::new()));
    let result = run_scope(
        &record,
        candidate,
        &command,
        world.state.time,
        ScopeGetters {
            identity: |agent: &str| {
                trace.borrow_mut().push("identity");
                Ok::<_, String>(Kept {
                    value: world.current_agent_identity(agent).unwrap(),
                    label: "drop_identity",
                    trace: trace.clone(),
                })
            },
            binding: || {
                trace.borrow_mut().push("binding");
                Ok(Kept {
                    value: world.current_cognition_runtime_binding().unwrap(),
                    label: "drop_binding",
                    trace: trace.clone(),
                })
            },
            owner: |agent: &str| {
                trace.borrow_mut().push("owner");
                Ok(Kept {
                    value: world.current_agent_owner(agent).unwrap(),
                    label: "drop_owner",
                    trace: trace.clone(),
                })
            },
            // This unit probe injects a nonzero count to test the shared lazy
            // branch; it is not a module-install or permission fixture.
            module_instances: || {
                trace.borrow_mut().push("instances");
                Ok(1)
            },
            active_modules: || -> Result<usize, String> {
                panic!("first nonempty module count must short circuit")
            },
            owner_key: |_: &str| -> Result<Option<String>, String> {
                panic!("module rejection must precede owner key")
            },
            position_equal: |_: &str, _: &Value| -> Result<bool, String> {
                panic!("module rejection must precede position")
            },
            forbidden_location: |_: &Value| -> Result<bool, String> {
                panic!("module rejection must precede policy")
            },
            literal_failure: |reason: &'static str| {
                trace.borrow_mut().push("error");
                reason.to_owned()
            },
        },
    );
    assert!(
        matches!(result,Err(ScopeFailure::Rejected(ref reason)) if reason=="evaluation_unavailable")
    );
    assert_eq!(
        *trace.as_ref().borrow(),
        [
            "identity",
            "binding",
            "owner",
            "instances",
            "error",
            "drop_owner",
            "drop_binding",
            "drop_identity"
        ]
    );
}
