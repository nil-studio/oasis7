//! Owner-local seed for the actual request correlation subtree.
//! Reuse the existing emitter; do not alter the historical WorldState profile.
use super::*;

const OUTLET: &str = "crates/oasis7_client_api/src/action_seed/legacy_correlation_seed.rs";
const OWNER: &str = "crates/oasis7_client_api/src/world_service.rs";
const WIRE_OWNER: &str = "crates/oasis7_client_api/src/world_service_wire.rs";
const SAFE_OWNER: &str = "crates/oasis7_client_api/src/safe_alternative.rs";

fn owner_path(path: &str) -> String {
    path.replace(
        "crate::service_admission::AgentSignerDelegationChangeV1",
        "crate::world_service_wire::AgentSignerDelegationChangeV1",
    )
    .replace(
        "crate::service_admission::FeedbackAckIntentV1",
        "crate::world_service_wire::FeedbackAckIntentV1",
    )
    .replace("crate::service_admission::", "crate::world_service::")
    .replace(
        "oasis7_client_api::safe_alternative::",
        "crate::safe_alternative::",
    )
}

pub(super) fn produce(root: &Path, check: bool) -> Result<(), String> {
    let model = Model::load(root)?;
    model.graph.verify_legacy_signed_leaf_instances()?;
    let mut closure = model.closure_from(&[
        "SignedReadRequest",
        "SubmitIntentRequest",
        "AgentSignerDelegationChangeV1",
        "FeedbackAckIntentV1",
        "SafeAlternativeCommandV1",
        "GameStarterClaimV1",
        "GameTaskCreateV1",
        "GameGoalPublishV1",
        "GameExecutorControlV1",
        "GameNativeDelegationControlV1",
        "GameParticipantRegisterV1",
        "GameParticipantAdmissionV1",
    ])?;
    // GeoPos already has a generated sealed seed in the shared Action outlet.
    // Verify its original identity rather than generating a competing impl.
    if !closure.remove("GeoPos") {
        return Err("missing SafeAlternative position dependency".into());
    }
    let (file, _) = &model.types["GeoPos"];
    model.graph.verify_seed_export(
        file,
        "GeoPos",
        "oasis7_agent_api::world_action::GeoPos",
        Path::new(OUTLET),
    )?;
    // DecimalU64 has the existing reviewed manual seed used by Cleanup.
    // This new profile only composes it, preserving the decimal wire image.
    if !closure.remove("DecimalU64") {
        return Err("missing Game decimal dependency".into());
    }
    let (file, _) = &model.types["DecimalU64"];
    model.graph.verify_seed_export(
        file,
        "DecimalU64",
        "oasis7_agent_api::game::DecimalU64",
        Path::new(OUTLET),
    )?;
    // The shared Action support already owns the complete task fence subtree.
    for name in [
        "GameTaskFenceV1",
        "GameExecutorBindingV1",
        "GameGoalReferenceV1",
        "GameTaskStatusV1",
    ] {
        if !closure.remove(name) {
            return Err(format!("missing Game fence dependency {name}"));
        }
        let (file, _) = &model.types[name];
        model.graph.verify_seed_export(
            file,
            name,
            &format!("oasis7_agent_api::game::{name}"),
            Path::new(OUTLET),
        )?;
    }
    let mut identities = BTreeSet::new();
    for name in &closure {
        let (file, decl) = &model.types[name];
        let signed_leaf =
            ["AgentSignerDelegationChangeV1", "FeedbackAckIntentV1"].contains(&name.as_str());
        let safe = [
            "FineGrainedMoveRequestV1",
            "SafeAlternativeCommandV1",
            "SafeAlternativeOperationV1",
        ]
        .contains(&name.as_str());
        let game_owner = match name.as_str() {
            "GameExecutorControlV1" | "GameExecutorOperationV1" => {
                Some("crates/oasis7_agent_api/src/game/executor.rs")
            }
            "GameNativeDelegationControlV1" | "GameNativeDelegationOperationV1" => {
                Some("crates/oasis7_agent_api/src/game/native_delegation.rs")
            }
            "GameStarterClaimV1" => Some("crates/oasis7_agent_api/src/game/starter.rs"),
            "GameTaskCreateV1" => Some("crates/oasis7_agent_api/src/game/task.rs"),
            "GameGoalPublishV1" => Some("crates/oasis7_agent_api/src/game/goal_publish.rs"),
            "GameParticipantRegisterV1"
            | "GameParticipantAdmissionV1"
            | "GameIdentityNamespaceV1" => Some("crates/oasis7_agent_api/src/game/participant.rs"),
            _ => None,
        };
        let owner = if let Some(owner) = game_owner {
            owner
        } else if safe {
            SAFE_OWNER
        } else if signed_leaf {
            WIRE_OWNER
        } else {
            OWNER
        };
        let (site, expected_attrs) = if name == "SafeAlternativeOperationV1" {
            if !matches!(decl, Decl::Enum(_)) {
                return Err("SafeAlternative operation shape changed".into());
            }
            (
                Site::Enum(name),
                Attrs {
                    tag: Some("operation".into()),
                    content: Some("data".into()),
                    rename_all: Some("snake_case".into()),
                    deny_unknown: true,
                    ..Attrs::default()
                },
            )
        } else if ["GameExecutorOperationV1", "GameNativeDelegationOperationV1"]
            .contains(&name.as_str())
        {
            if !matches!(decl, Decl::Enum(_)) {
                return Err(format!("Game control operation shape changed: {name}"));
            }
            (
                Site::Enum(name),
                Attrs {
                    tag: Some("operation".into()),
                    rename_all: Some("snake_case".into()),
                    deny_unknown: true,
                    ..Attrs::default()
                },
            )
        } else {
            if !matches!(decl, Decl::Struct(_)) {
                return Err(format!("unreviewed legacy declaration shape {name}"));
            }
            (
                Site::Struct,
                Attrs {
                    deny_unknown: safe || game_owner.is_some() || name == "FeedbackAckIntentV1",
                    ..Attrs::default()
                },
            )
        };
        if file != Path::new(owner) || site_attrs(decl.attributes(), site)? != expected_attrs {
            return Err(format!("unreviewed legacy correlation declaration {name}"));
        }
        let generic = model.generic_struct(name)?;
        let target = owner_path(&model.name(name)?);
        identities.insert(model.graph.verify_seed_export(
            file,
            name,
            &target,
            Path::new(OUTLET),
        )?);
        for field in decl.fields() {
            let expected_field = if name == "SafeAlternativeOperationV1"
                && field
                    .ident
                    .as_ref()
                    .is_some_and(|id| id == "predecessor_request_id")
            {
                Attrs {
                    default: Some(None),
                    predicate: Some("Option::is_none".into()),
                    skip: true,
                    ..Attrs::default()
                }
            } else {
                Attrs::default()
            };
            if site_attrs(&field.attrs, Site::Field)? != expected_field {
                return Err(format!("unreviewed legacy correlation field {name}"));
            }
            // The only admitted generic parameter is the exact owner-local T.
            // Concrete arguments must themselves implement the sealed seed.
            if field.ty.to_token_stream().to_string() == "T" {
                if !generic {
                    return Err(format!("unbound legacy wrapper parameter {name}"));
                }
                continue;
            }
            let ty = owner_path(&model.ty_at(file, &field.ty)?);
            model
                .graph
                .verify_seed_type(file, &field.ty, &ty, Path::new(OUTLET))?;
        }
    }
    model.graph.audit_closed_effects(identities)?;
    let source = owner_path(&model.generate_types(closure)?);
    emitter::save_generated(&root.join(OUTLET), &source, check)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actual_correlation_outlet_matches_source_emitter() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        produce(root, true).unwrap();
    }
}
