//! Regression contract for module-backed economy evaluation inside a staged action.
//!
//! Economy evaluation is already called on the outer action's staged `World`.
//! Runtime stage ownership is intentionally not observable from `ModuleSandbox`,
//! so this test guards the narrow source-level call-boundary contract until a
//! production-neutral instrumentation seam exists.

#[test]
fn economy_module_call_uses_outer_transaction() {
    let economy_source = include_str!("../domains/industrial/economy.rs");
    let economy_call = economy_source
        .split_once("    fn execute_economy_module_call<T: Serialize>(")
        .map(|(_, body)| body)
        .expect("economy module call helper exists")
        .split_once("\n    }\n")
        .map(|(body, _)| body)
        .expect("economy module call helper body is delimited");

    assert!(
        economy_call.contains("execute_module_call_with_manifest_and_state_key("),
        "already-staged economy evaluation must use the current-world inner call path"
    );
    for boundary in [
        "execute_module_call(",
        "execute_module_instance_call(",
        "execute_resolved_module_call(",
    ] {
        assert!(
            !economy_call.contains(boundary),
            "economy evaluation must not re-enter the staging boundary: {boundary}"
        );
    }

    let publication_source = include_str!("../world/module_runtime_publication.rs");
    for (signature, target_resolution) in [
        (
            "    pub fn execute_module_call(",
            "resolve_legacy_module_command_target(module_id)?",
        ),
        (
            "    pub fn execute_module_instance_call(",
            "resolve_explicit_module_instance_target(instance_id)?",
        ),
    ] {
        let public_call = function_body(publication_source, signature);
        let (_, after_resolution) = public_call
            .split_once(target_resolution)
            .expect("public module calls must resolve their command target");
        assert!(
            after_resolution.contains("self.execute_resolved_module_call("),
            "both public module calls must delegate to the shared staging boundary"
        );
        assert!(
            !public_call.contains("self.clone()"),
            "public module calls must not clone the full World"
        );
    }

    let resolved_call = function_body(publication_source, "    fn execute_resolved_module_call(");
    assert!(
        !resolved_call.contains("self.clone()"),
        "the shared staging boundary must not clone the full World"
    );
    let mut remainder = resolved_call;
    for (marker, message) in [
        (
            "TrustedCommandStage::new(self)?",
            "public module calls must use the borrowed typed staging boundary",
        ),
        (
            "staged.execute_module_call_with_manifest_and_state_key(",
            "the inner module call must run inside the typed stage",
        ),
        (
            "let state_root = staged.consensus_state_root_hash()?",
            "successful module calls must compute the staged state root",
        ),
        (
            "staged.prepare(state_root)?",
            "public module calls must prepare the typed stage before publication",
        ),
        (
            "Err(error) => {",
            "failed module calls must have a discard branch",
        ),
        (
            "drop(staged);",
            "failed module calls must discard the typed stage",
        ),
        (
            "Err(error)",
            "the discard branch must return the module error",
        ),
        (
            "self.publish_prepared_module_output(prepared)",
            "prepared module output must be published after staging",
        ),
    ] {
        remainder = remainder.split_once(marker).expect(message).1;
    }
}

fn function_body<'a>(source: &'a str, signature: &str) -> &'a str {
    source
        .split_once(signature)
        .map(|(_, body)| body)
        .expect("module call helper exists")
        .split_once("\n    }\n")
        .map(|(body, _)| body)
        .expect("module call helper body is delimited")
}
