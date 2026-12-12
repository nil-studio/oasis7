//! Candidate generic argument binding; not connected to generated output.
//! Explicit arguments resolve in the caller's scope, defaults in the
//! declaration's scope with only the previously bound parameters visible.
use std::collections::BTreeMap;
use syn::{GenericArgument, GenericParam, Generics, PathArguments, Type};

pub(super) fn bind_type_arguments<T>(
    generics: &Generics,
    arguments: &PathArguments,
    mut explicit: impl FnMut(&Type) -> Result<T, String>,
    mut default: impl FnMut(&Type, &BTreeMap<String, T>) -> Result<T, String>,
) -> Result<BTreeMap<String, T>, String> {
    if generics.where_clause.is_some() {
        return Err("unreviewed generic where clause".into());
    }
    let supplied = match arguments {
        PathArguments::None => None,
        PathArguments::AngleBracketed(args) => Some(&args.args),
        PathArguments::Parenthesized(_) => return Err("unsupported generic call syntax".into()),
    };
    let count = supplied.map_or(0, |args| args.len());
    if count > generics.params.len() {
        return Err("too many concrete generic arguments".into());
    }
    let mut bound = BTreeMap::new();
    for (index, param) in generics.params.iter().enumerate() {
        let GenericParam::Type(param) = param else {
            return Err("unsupported lifetime or const generic parameter".into());
        };
        if !param.bounds.is_empty() || !param.attrs.is_empty() {
            return Err("unreviewed generic parameter bounds or attributes".into());
        }
        let value = match supplied.and_then(|args| args.iter().nth(index)) {
            Some(GenericArgument::Type(ty)) => explicit(ty)?,
            Some(_) => return Err("unsupported concrete generic argument".into()),
            None => default(
                param
                    .default
                    .as_ref()
                    .ok_or("missing concrete generic argument")?,
                &bound,
            )?,
        };
        if bound.insert(param.ident.to_string(), value).is_some() {
            return Err("duplicate generic parameter".into());
        }
    }
    Ok(bound)
}
