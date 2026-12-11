//! Owner-local seed for the actual request correlation subtree.
//! Reuse the existing emitter; do not alter the historical WorldState profile.
use super::*;

const OUTLET: &str = "crates/oasis7_client_api/src/action_seed/legacy_correlation_seed.rs";
const OWNER: &str = "crates/oasis7_client_api/src/world_service.rs";

pub(super) fn produce(root: &Path, check: bool) -> Result<(), String> {
    let model = Model::load(root)?;
    let closure = model.closure_from(&["SignedReadRequest", "SubmitIntentRequest"])?;
    let mut identities = BTreeSet::new();
    for name in &closure {
        let (file, decl) = &model.types[name];
        if file != Path::new(OWNER)
            || !matches!(decl, Decl::Struct(_))
            || site_attrs(decl.attributes(), Site::Struct)? != Attrs::default()
        {
            return Err(format!("unreviewed legacy correlation declaration {name}"));
        }
        let generic = model.generic_struct(name)?;
        let target = model
            .name(name)?
            .replace("crate::service_admission::", "crate::world_service::");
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
            let ty = model
                .ty_at(file, &field.ty)?
                .replace("crate::service_admission::", "crate::world_service::");
            model
                .graph
                .verify_seed_type(file, &field.ty, &ty, Path::new(OUTLET))?;
        }
    }
    model.graph.audit_closed_effects(identities)?;
    let source = model
        .generate_types(closure)?
        .replace("crate::service_admission::", "crate::world_service::");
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
