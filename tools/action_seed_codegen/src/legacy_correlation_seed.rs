//! Owner-local seed for the actual request correlation subtree.
//! Reuse the existing emitter; do not alter the historical WorldState profile.
use super::*;

const OUTLET: &str = "crates/oasis7_client_api/src/action_seed/legacy_correlation_seed.rs";
const OWNER: &str = "crates/oasis7_client_api/src/world_service.rs";
const WIRE_OWNER: &str = "crates/oasis7_client_api/src/world_service_wire.rs";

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
}

pub(super) fn produce(root: &Path, check: bool) -> Result<(), String> {
    let model = Model::load(root)?;
    model.graph.verify_legacy_signed_leaf_instances()?;
    let closure = model.closure_from(&[
        "SignedReadRequest",
        "SubmitIntentRequest",
        "AgentSignerDelegationChangeV1",
        "FeedbackAckIntentV1",
    ])?;
    let mut identities = BTreeSet::new();
    for name in &closure {
        let (file, decl) = &model.types[name];
        let signed_leaf = ["AgentSignerDelegationChangeV1", "FeedbackAckIntentV1"]
            .contains(&name.as_str());
        let owner = if signed_leaf { WIRE_OWNER } else { OWNER };
        let expected_attrs = Attrs {
            deny_unknown: name == "FeedbackAckIntentV1",
            ..Attrs::default()
        };
        if file != Path::new(owner)
            || !matches!(decl, Decl::Struct(_))
            || site_attrs(decl.attributes(), Site::Struct)? != expected_attrs
        {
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
            if site_attrs(&field.attrs, Site::Field)? != Attrs::default() {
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
