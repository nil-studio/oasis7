//! Derive the shared decoder boundary from verified original field types.
//! No list of Action variants or cross-root owner types is maintained here.
use super::*;
use syn::{GenericArgument, PathArguments, Type};

/// Key: resolved owner path. Value: retained fixtures need this type directly
/// (rather than through an empty container). The owner identities of all
/// source fields are verified by Model::ty_at before traversing them.
pub(super) fn plan(model: &Model) -> Result<BTreeMap<String, bool>, String> {
    let action = model.closure_from(&["ActionEnvelope"])?;
    let all = model.closure()?;
    let shared = action
        .into_iter()
        .filter(|name| !model.types[name].0.starts_with("crates/oasis7_world_state"))
        .collect::<BTreeSet<_>>();
    let mut owners = BTreeMap::new();
    for name in &shared {
        let resolved = model.name(name)?;
        let path: syn::Path = syn::parse_str(&resolved).map_err(|error| error.to_string())?;
        if owners
            .insert(path.to_token_stream().to_string(), resolved)
            .is_some()
        {
            return Err(format!("duplicate shared owner path: {name}"));
        }
    }
    let mut bridges = BTreeMap::new();
    for name in all.difference(&shared) {
        let (file, declaration) = &model.types[name];
        for field in declaration.fields() {
            let resolved = model.ty_at(file, &field.ty)?;
            let ty: Type = syn::parse_str(&resolved).map_err(|error| error.to_string())?;
            collect(&ty, true, &owners, &mut bridges)?;
        }
    }
    Ok(bridges)
}

fn collect(
    ty: &Type,
    fixture: bool,
    owners: &BTreeMap<String, String>,
    bridges: &mut BTreeMap<String, bool>,
) -> Result<(), String> {
    match ty {
        Type::Path(ty) if ty.qself.is_none() => {
            let mut base = ty.path.clone();
            let last = base.segments.last_mut().ok_or("empty resolved type path")?;
            let arguments = std::mem::replace(&mut last.arguments, PathArguments::None);
            let key = base.to_token_stream().to_string();
            if let Some(owner) = owners.get(&key) {
                if !matches!(arguments, PathArguments::None) {
                    return Err(format!("unreviewed generic shared owner: {owner}"));
                }
                let entry = bridges.entry(owner.clone()).or_insert(false);
                *entry |= fixture;
            }
            // Local Fixture implementations construct these containers empty;
            // Box, arrays, and the reviewed generic wrapper construct children.
            let child_fixture = fixture
                && !matches!(
                    key.as_str(),
                    "Option"
                        | "Vec"
                        | "std :: collections :: BTreeMap"
                        | "std :: collections :: BTreeSet"
                );
            match arguments {
                PathArguments::None => {}
                PathArguments::AngleBracketed(arguments) => {
                    for argument in arguments.args {
                        let GenericArgument::Type(child) = argument else {
                            return Err("non-type bridge argument".into());
                        };
                        collect(&child, child_fixture, owners, bridges)?;
                    }
                }
                _ => return Err("unsupported bridge type arguments".into()),
            }
        }
        Type::Array(array) => collect(&array.elem, fixture, owners, bridges)?,
        _ => {
            return Err(format!(
                "unsupported resolved bridge type: {}",
                ty.to_token_stream()
            ));
        }
    }
    Ok(())
}

pub(super) fn emit(model: &Model) -> Result<String, String> {
    let mut output = String::new();
    for (path, fixture) in plan(model)? {
        let mode = if fixture { ", fixture" } else { "" };
        output.push_str(&format!("delegate_shared_seed!({path}{mode});\n"));
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_demand_is_transitive_only_through_constructed_children() {
        let owner = "oasis7_agent_api::world_action::Action";
        let path: syn::Path = syn::parse_str(owner).unwrap();
        let owners = BTreeMap::from([(path.to_token_stream().to_string(), owner.to_owned())]);
        let mut actual = BTreeMap::new();
        for expression in [
            format!("Vec<{owner}>"),
            format!("Option<Box<{owner}>>"),
            format!("std::collections::BTreeMap<String, {owner}>"),
        ] {
            collect(
                &syn::parse_str(&expression).unwrap(),
                true,
                &owners,
                &mut actual,
            )
            .unwrap();
            assert_eq!(actual.get(owner), Some(&false));
        }
        collect(
            &syn::parse_str(&format!("Box<[{owner}; 2]>")).unwrap(),
            true,
            &owners,
            &mut actual,
        )
        .unwrap();
        assert_eq!(actual.get(owner), Some(&true));
        // A later empty-container use must not erase the earlier direct need.
        collect(
            &syn::parse_str(&format!("Vec<{owner}>")).unwrap(),
            true,
            &owners,
            &mut actual,
        )
        .unwrap();
        assert_eq!(actual.get(owner), Some(&true));
    }
}
