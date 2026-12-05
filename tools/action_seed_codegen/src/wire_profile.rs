//! Independent guest-wire profile of the same source model and binding audit.
use super::*;
use emitter::save_generated;

fn profile(root: &Path) -> Result<(Model, BTreeSet<String>, String), String> {
    let model = Model::load(root)?;
    let closure = model.closure_from(&["ModuleOutput"])?;
    // Deferred tagged fields presently have an allocation-free u64 carrier.
    // Future owned fields need a reviewed seed adapter, never Serde Content.
    for name in &closure {
        let (file, declaration) = &model.types[name];
        if let Decl::Enum(item) = declaration {
            let attributes = attrs(&item.attrs)?;
            if attributes.tag.is_none() || attributes.content.is_some() {
                return Err("unreviewed ModuleOutput wire enum representation".into());
            }
            let mut fields = BTreeSet::new();
            for variant in &item.variants {
                for field in &variant.fields {
                    if model.ty_at(file, &field.ty)? != "u64"
                        || !fields
                            .insert(field.ident.as_ref().ok_or("wire tagged tuple")?.to_string())
                    {
                        return Err("unreviewed deferred ModuleOutput wire field".into());
                    }
                }
            }
        }
    }
    let source = model
        .generate_types(closure.clone())?
        .replace("decode_struct!", "wire_struct!")
        .replace("decode_enum!", "wire_enum!");
    let mut closed = BTreeSet::new();
    for name in &closure {
        closed.insert(model.graph.definition(&model.types[name].0, name)?);
    }
    model.graph.audit_closed_effects(closed)?;
    Ok((model, closure, source))
}

fn contract(model: &Model) -> String {
    format!("binding.module_output_wire_v1 {}\n", model.graph.digest())
}

pub(super) fn inspect(root: &Path) -> Result<(), String> {
    let (model, _, _) = profile(root)?;
    print!("{}", contract(&model));
    Ok(())
}

pub(super) fn inspect_graph(root: &Path) -> Result<(), String> {
    let (model, _, _) = profile(root)?;
    print!("{}", model.graph.inspect());
    Ok(())
}

pub(super) fn produce(root: &Path, check: bool) -> Result<(), String> {
    let (model, closure, source) = profile(root)?;
    let expected = std::fs::read_to_string(
        root.join("tools/action_seed_codegen/module_output_wire_contracts.txt"),
    )
    .map_err(|e| e.to_string())?;
    if expected != contract(&model) {
        return Err(
            "ModuleOutput wire binding changed; review the independent profile before regeneration"
                .into(),
        );
    }
    let mut manifest =
        String::from("# Type\tSource declaration\tBLAKE3 of normalized declaration AST\n");
    for name in closure {
        let (path, declaration) = &model.types[&name];
        let tokens = match declaration {
            Decl::Struct(item) => item.to_token_stream(),
            Decl::Enum(item) => item.to_token_stream(),
        }
        .to_string();
        manifest += &format!(
            "{name}\t{}\t{}\n",
            path.display(),
            blake3::hash(tokens.as_bytes()).to_hex()
        );
    }
    let path = root.join("tools/action_seed_codegen/module_output_wire_declarations.tsv");
    if check {
        if std::fs::read_to_string(&path).map_err(|e| e.to_string())? != manifest {
            return Err("ModuleOutput wire declaration manifest is stale".into());
        }
    } else {
        std::fs::write(path, manifest).map_err(|e| e.to_string())?;
    }
    save_generated(
        &root.join("crates/oasis7_world_state/src/module_output_wire_generated.rs"),
        &source,
        check,
    )
}

#[cfg(test)]
#[path = "wire_profile_tests.rs"]
mod tests;
