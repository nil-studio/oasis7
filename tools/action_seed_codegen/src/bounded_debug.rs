//! Source-bound bounds for the two standard-derived diagnostic leaves.
//! This admits std Debug; it does not implement a replacement formatter.
use super::*;
use quote::ToTokens;
pub(super) fn qualify(model: &mut Model) -> Result<BTreeSet<bindings::Identity>, String> {
    let mut closed = BTreeSet::new();
    for (name, maximum) in [("ResourceKind", 32usize), ("StockError", 192usize)] {
        let (path, decl) = &model.types[name];
        let Decl::Enum(en) = decl else {
            return Err(format!("bounded Debug enum required: {name}"));
        };
        let id = model.graph.qualify_bounded_debug(path, name, &en.attrs)?;
        let mut bound = 0usize;
        for variant in &en.variants {
            let mut bytes = variant
                .ident
                .to_string()
                .len()
                .checked_add(8)
                .ok_or("Debug bound overflow")?;
            for field in &variant.fields {
                let field_name = field
                    .ident
                    .as_ref()
                    .ok_or("bounded Debug requires named fields")?;
                let leaf = if model.graph.verify_type(path, &field.ty, "i64").is_ok() {
                    20
                } else {
                    model
                        .graph
                        .verify_type(path, &field.ty, &model.name("ResourceKind")?)?;
                    32
                };
                bytes = bytes
                    .checked_add(field_name.to_string().len())
                    .and_then(|n| n.checked_add(8 + leaf))
                    .ok_or("Debug bound overflow")?;
            }
            bound = bound.max(bytes);
        }
        if bound > maximum {
            return Err(format!(
                "bounded Debug exceeds admitted diagnostic bound: {name} {bound}>{maximum}"
            ));
        }
        model.semantics.insert(
            format!("bounded_debug.{name}"),
            format!(
                "builtin-derived-debug-v1;maximum={maximum};computed={bound};{}",
                en.to_token_stream()
            ),
        );
        closed.insert(id);
    }
    Ok(closed)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn model() -> Model {
        Model::load_for_owned_graph(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .parent()
                .unwrap(),
        )
        .unwrap()
    }
    #[test]
    fn bounded_diagnostic_profile_qualifies_only_closed_standard_derived_leaves() {
        crate::run_on_cached_test_worker(|| {
            let mut original = model();
            let identities = qualify(&mut original).unwrap();
            assert_eq!(identities.len(), 2);
            assert!(original.semantics["bounded_debug.ResourceKind"].contains("maximum=32"));
            assert!(original.semantics["bounded_debug.StockError"].contains("maximum=192"));
            let mut changed = model();
            let (_, Decl::Enum(en)) = changed.types.get_mut("StockError").unwrap() else {
                panic!("enum")
            };
            en.attrs.retain(|attr| !attr.path().is_ident("derive"));
            assert!(qualify(&mut changed).unwrap_err().contains("derive(Debug)"));
            let mut changed = model();
            let (_, Decl::Enum(en)) = changed.types.get_mut("StockError").unwrap() else {
                panic!("enum")
            };
            en.variants[0].fields.iter_mut().next().unwrap().ty = syn::parse_quote!(String);
            assert!(qualify(&mut changed).is_err());
        });
    }
}
