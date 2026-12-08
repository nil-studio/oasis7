//! Closed source profile used by the paid ActionEnvelope JSON producer.
//!
//! The runtime still invokes the original Serialize implementations. This
//! profile pins the reviewed closure and its only custom serializer errors;
//! it is not a second action schema or a replacement serializer.
use super::*;
use quote::ToTokens;
use std::path::Path;
use syn::visit::{self, Visit};
use syn::{GenericArgument, PathArguments, Type};

#[derive(Default)]
struct SerializerAudit {
    max_custom_error_bytes: usize,
    custom_errors: usize,
    collect_str: bool,
    dynamic_custom_error: bool,
}

impl<'ast> Visit<'ast> for SerializerAudit {
    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        let is_custom = match &*node.func {
            syn::Expr::Path(path) => path
                .path
                .segments
                .last()
                .is_some_and(|segment| segment.ident == "custom"),
            _ => false,
        };
        if is_custom {
            self.custom_errors += 1;
            match node.args.first() {
                Some(syn::Expr::Lit(value)) => match &value.lit {
                    syn::Lit::Str(value) if node.args.len() == 1 => {
                        self.max_custom_error_bytes =
                            self.max_custom_error_bytes.max(value.value().len());
                    }
                    _ => self.dynamic_custom_error = true,
                },
                _ => self.dynamic_custom_error = true,
            }
        }
        visit::visit_expr_call(self, node);
    }

    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        if node.method == "collect_str" {
            self.collect_str = true;
        }
        visit::visit_expr_method_call(self, node);
    }
}

fn audit_source(source: &str) -> Result<SerializerAudit, String> {
    let syntax = syn::parse_file(source).map_err(|error| error.to_string())?;
    let mut audit = SerializerAudit::default();
    audit.visit_file(&syntax);
    if audit.dynamic_custom_error {
        return Err("Action JSON custom serializer error is not a source literal".into());
    }
    if audit.collect_str {
        return Err("Action JSON collect_str requires an explicit allocation profile".into());
    }
    Ok(audit)
}

fn audit_map_keys(
    model: &Model,
    ty: &Type,
    seen: &mut std::collections::BTreeSet<String>,
) -> Result<(), String> {
    match ty {
        Type::Reference(reference) => audit_map_keys(model, &reference.elem, seen),
        Type::Array(array) => audit_map_keys(model, &array.elem, seen),
        Type::Tuple(tuple) => {
            for element in &tuple.elems {
                audit_map_keys(model, element, seen)?;
            }
            Ok(())
        }
        Type::Path(path) => {
            let segment = path.path.segments.last().ok_or("empty Action JSON path")?;
            let name = segment.ident.to_string();
            let arguments = match &segment.arguments {
                PathArguments::AngleBracketed(arguments) => arguments,
                _ => {
                    if let Some((_, declaration)) = model.types.get(&name) {
                        if seen.insert(name) {
                            for field in declaration.fields() {
                                audit_map_keys(model, &field.ty, seen)?;
                            }
                        }
                    }
                    return Ok(());
                }
            };
            let types = arguments
                .args
                .iter()
                .filter_map(|argument| match argument {
                    GenericArgument::Type(ty) => Some(ty),
                    _ => None,
                })
                .collect::<Vec<_>>();
            if name == "BTreeMap" {
                if types.len() != 2 || compact_type(types[0]) != "String" {
                    return Err("Action JSON map keys must remain String".into());
                }
                audit_map_keys(model, types[1], seen)?;
                return Ok(());
            }
            if ["Vec", "BTreeSet", "Option", "Box", "Arc"].contains(&name.as_str()) {
                for ty in types {
                    audit_map_keys(model, ty, seen)?;
                }
                return Ok(());
            }
            if name == "Value" && path.path.segments.len() >= 2 {
                return Ok(()); // serde_json::Value has String-keyed objects.
            }
            if let Some((_, declaration)) = model.types.get(&name)
                && seen.insert(name)
            {
                for field in declaration.fields() {
                    audit_map_keys(model, &field.ty, seen)?;
                }
            }
            for ty in types {
                audit_map_keys(model, ty, seen)?;
            }
            Ok(())
        }
        Type::Paren(paren) => audit_map_keys(model, &paren.elem, seen),
        Type::Group(group) => audit_map_keys(model, &group.elem, seen),
        _ => Ok(()),
    }
}

fn compact_type(ty: &Type) -> String {
    ty.to_token_stream().to_string().replace(' ', "")
}

fn validate_locked_serde(root: &Path) -> Result<(), String> {
    let source =
        std::fs::read_to_string(root.join("Cargo.lock")).map_err(|error| error.to_string())?;
    let lock: toml::Value = toml::from_str(&source).map_err(|error| error.to_string())?;
    for (name, expected) in [
        ("serde", "1.0.229"),
        ("serde_core", "1.0.229"),
        ("serde_derive", "1.0.229"),
        ("serde_json", "1.0.154"),
    ] {
        let found = lock
            .get("package")
            .and_then(toml::Value::as_array)
            .and_then(|packages| {
                packages
                    .iter()
                    .find(|package| package.get("name").and_then(toml::Value::as_str) == Some(name))
            })
            .and_then(|package| package.get("version"))
            .and_then(toml::Value::as_str);
        if found != Some(expected) {
            return Err(format!(
                "Action JSON profile requires locked {name} {expected}, found {found:?}"
            ));
        }
    }
    Ok(())
}

fn render(root: &Path, model: &Model) -> Result<String, String> {
    let payload_path =
        Path::new("crates/oasis7_agent_api/src/world_action/action_serialize_payloads.rs");
    let mut roots = vec!["ActionEnvelope".to_owned()];
    roots.extend(
        model
            .types
            .iter()
            .filter(|(_, (path, _))| path == payload_path)
            .map(|(name, _)| name.clone()),
    );
    let root_refs = roots.iter().map(String::as_str).collect::<Vec<_>>();
    let closure = model.closure_from(&root_refs)?;
    let mut closed = BTreeSet::new();
    for name in &closure {
        let (path, declaration) = &model.types[name];
        model.graph.verify_derives(path, declaration.attributes())?;
        if !Model::derived(declaration, "Serialize")
            && !["Action", "DecimalU64", "MaterialLedgerId"].contains(&name.as_str())
        {
            return Err(format!("unreviewed Action JSON serializer {name}"));
        }
        let mut types = BTreeSet::new();
        for field in declaration.fields() {
            audit_map_keys(model, &field.ty, &mut types)?;
        }
        closed.insert(model.graph.definition(path, name)?);
    }
    model.graph.audit_closed_effects(closed)?;

    let directory = root.join("crates/oasis7_agent_api/src/world_action");
    let mut sources = std::fs::read_dir(&directory)
        .map_err(|error| error.to_string())?
        .map(|entry| entry.map_err(|error| error.to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    sources.sort_by_key(|entry| entry.file_name());

    validate_locked_serde(root)?;
    let mut digest = blake3::Hasher::new();
    digest.update(model.graph.digest().as_bytes());
    digest.update(b"serde-1.0.229-serde-core-1.0.229-serde-derive-1.0.229-serde-json-1.0.154");
    let mut max_error = 0usize;
    for entry in sources {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !name.starts_with("action_serialize")
            || !name.ends_with(".rs")
            || name.contains("test")
            || name.contains("compatibility")
        {
            continue;
        }
        let source = std::fs::read_to_string(&path).map_err(|error| error.to_string())?;
        let audit = audit_source(&source).map_err(|error| format!("{name}: {error}"))?;
        max_error = max_error.max(audit.max_custom_error_bytes);
        digest.update(name.as_bytes());
        digest.update(source.as_bytes());
    }

    let fingerprint = digest.finalize().to_hex();
    Ok(format!(
        "// Generated by action_seed_codegen; do not edit.\n\
         pub(super) const ACTION_ENVELOPE_JSON_PROFILE_FINGERPRINT: &str = {fingerprint:?};\n\
         pub(super) const ACTION_ENVELOPE_SERDE_CUSTOM_ERROR_MAX_BYTES: usize = {max_error};\n\
         pub(super) const ACTION_ENVELOPE_COLLECT_STR_ALLOWED: bool = false;\n"
    ))
}

pub(super) fn produce(root: &Path, check: bool) -> Result<(), String> {
    let (model, _) = super::closed_model(root)?;
    super::validate_semantic_contracts(root, &model, false)?;
    let source = render(root, &model)?;
    super::emitter::save_generated(
        &root.join("crates/oasis7_runtime/src/world/paged_command_json_action_profile.rs"),
        &source,
        check,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_errors_need_literal_bounds_and_collect_str_needs_a_new_profile() {
        assert!(
            audit_source("fn rejected<E: serde::ser::Error>() { let _ = E::custom(\"static\"); }")
                .is_ok()
        );
        assert!(
            audit_source(
                "fn rejected<E: serde::ser::Error>(text: &str) { let _ = E::custom(text); }"
            )
            .is_err()
        );
        assert!(audit_source(
            "fn rejected<S: serde::Serializer, T: std::fmt::Display>(s: S, v: &T) { let _ = s.collect_str(v); }"
        )
        .is_err());
    }

    #[test]
    fn generated_profile_is_checked_with_the_whole_action_seed_generation() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let (model, _) = super::super::closed_model(root).unwrap();
        let output = render(root, &model).unwrap();
        assert!(output.contains("ACTION_ENVELOPE_COLLECT_STR_ALLOWED: bool = false"));
        assert!(output.contains("ACTION_ENVELOPE_SERDE_CUSTOM_ERROR_MAX_BYTES"));
    }

    #[test]
    fn source_profile_fingerprint_pins_the_serde_json_error_owner_versions() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        validate_locked_serde(root).unwrap();
    }
}
