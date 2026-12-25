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
    unit_enum_keys: bool,
) -> Result<(), String> {
    match ty {
        Type::Reference(reference) => audit_map_keys(model, &reference.elem, seen, unit_enum_keys),
        Type::Array(array) => audit_map_keys(model, &array.elem, seen, unit_enum_keys),
        Type::Tuple(tuple) => {
            for element in &tuple.elems {
                audit_map_keys(model, element, seen, unit_enum_keys)?;
            }
            Ok(())
        }
        Type::Path(path) => {
            let segment = path.path.segments.last().ok_or("empty Action JSON path")?;
            let name = segment.ident.to_string();
            let arguments = match &segment.arguments {
                PathArguments::AngleBracketed(arguments) => arguments,
                _ => {
                    if let Some((_, declaration)) = model.types.get(&name)
                        && seen.insert(name)
                    {
                        for field in declaration.fields() {
                            audit_map_keys(model, &field.ty, seen, unit_enum_keys)?;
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
                if types.len() != 2 {
                    return Err("routing JSON map shape".into());
                }
                let string_key = compact_type(types[0]) == "String";
                let unit_key = if unit_enum_keys {
                    let Type::Path(key) = types[0] else {
                        return Err("routing JSON key must be a String or derived unit enum".into());
                    };
                    key.path
                        .segments
                        .last()
                        .and_then(|key| model.types.get(&key.ident.to_string()))
                        .is_some_and(|(_, declaration)| {
                            let Decl::Enum(key) = declaration else {
                                return false;
                            };
                            let Ok(attributes) = attrs(&key.attrs) else {
                                return false;
                            };
                            Model::derived(declaration, "Serialize")
                                && attributes.tag.is_none()
                                && attributes.content.is_none()
                                && attributes.into.is_none()
                                && attributes.custom.is_none()
                                && key.variants.iter().all(|variant| {
                                    matches!(variant.fields, Fields::Unit)
                                        && attrs(&variant.attrs).is_ok_and(|attributes| {
                                            !attributes.skip && attributes.custom.is_none()
                                        })
                                })
                        })
                } else {
                    false
                };
                if !string_key && !unit_key {
                    return Err("routing JSON map key requires an explicit source profile".into());
                }
                audit_map_keys(model, types[1], seen, unit_enum_keys)?;
                return Ok(());
            }
            if ["Vec", "BTreeSet", "Option", "Box", "Arc"].contains(&name.as_str()) {
                for ty in types {
                    audit_map_keys(model, ty, seen, unit_enum_keys)?;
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
                    audit_map_keys(model, &field.ty, seen, unit_enum_keys)?;
                }
            }
            for ty in types {
                audit_map_keys(model, ty, seen, unit_enum_keys)?;
            }
            Ok(())
        }
        Type::Paren(paren) => audit_map_keys(model, &paren.elem, seen, unit_enum_keys),
        Type::Group(group) => audit_map_keys(model, &group.elem, seen, unit_enum_keys),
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
        ("serde", "1.0.230"),
        ("serde_core", "1.0.230"),
        ("serde_derive", "1.0.230"),
        ("serde_json", "1.0.157"),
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

// The only collect_str producer admitted by either closed routing root.
// Bind both its exact serializer and allocation-free Display, rather than
// accepting an arbitrary Display implementation through a generic flag.
fn audit_ledger_collect_str(model: &Model) -> Result<(), String> {
    let serializer: syn::ItemImpl = syn::parse_quote! {
        impl Serialize for MaterialLedgerId {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.collect_str(self)
            }
        }
    };
    let display: syn::ItemImpl = syn::parse_quote! {
        impl fmt::Display for MaterialLedgerId {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                match self {
                    MaterialLedgerId::World => write!(f, "world"),
                    MaterialLedgerId::Agent(agent_id) => write!(f, "agent:{agent_id}"),
                    MaterialLedgerId::Site(site_id) => write!(f, "site:{site_id}"),
                    MaterialLedgerId::Factory(factory_id) => write!(f, "factory:{factory_id}"),
                }
            }
        }
    };
    for (name, expected) in [
        (
            "MaterialLedgerId.Serialize",
            serializer.to_token_stream().to_string(),
        ),
        (
            "MaterialLedgerId.Display",
            display.to_token_stream().to_string(),
        ),
    ] {
        if model.semantics.get(name) != Some(&expected) {
            return Err(format!(
                "routing JSON requires reviewed {name} collect_str profile"
            ));
        }
    }
    Ok(())
}

fn render_source(
    root: &Path,
    model: &Model,
    source_root: &str,
    constant_prefix: &str,
) -> Result<String, String> {
    let payload_path = Path::new(
        "crates/oasis7_agent_api/src/world_action/generated_action_serialize_payloads.rs",
    );
    let mut roots = vec![source_root.to_owned()];
    roots.extend(
        model
            .types
            .iter()
            .filter(|(_, (path, _))| path == payload_path)
            .map(|(name, _)| name.clone()),
    );
    let domain_directory =
        Path::new("crates/oasis7_world_state_records/src/events/domain_event/serialization");
    if source_root == "WorldEvent" {
        roots.extend(
            model
                .types
                .iter()
                .filter(|(name, (path, _))| {
                    path.starts_with(domain_directory) && name.ends_with("Payload")
                })
                .map(|(name, _)| name.clone()),
        );
    }
    let root_refs = roots.iter().map(String::as_str).collect::<Vec<_>>();
    let closure = model.closure_from(&root_refs)?;
    let unit_enum_keys = source_root == "WorldEvent";
    let mut closed = BTreeSet::new();
    audit_ledger_collect_str(model)?;
    for name in &closure {
        let (path, declaration) = &model.types[name];
        model.graph.verify_derives(path, declaration.attributes())?;
        let domain_serializer = source_root == "WorldEvent" && name == "DomainEvent";
        if !Model::derived(declaration, "Serialize")
            && !domain_serializer
            && !["Action", "DecimalU64", "DecimalU128", "MaterialLedgerId"].contains(&name.as_str())
        {
            return Err(format!("unreviewed Action JSON serializer {name}"));
        }
        let mut types = BTreeSet::new();
        for field in declaration.fields() {
            audit_map_keys(model, &field.ty, &mut types, unit_enum_keys)?;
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
    digest.update(b"serde-1.0.230-serde-core-1.0.230-serde-derive-1.0.230-serde-json-1.0.157");
    let mut max_error = 0usize;
    for entry in sources {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if (name != "action_serialize.rs" && !name.starts_with("generated_action_serialize"))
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

    if source_root == "WorldEvent" {
        let directory = root.join(domain_directory);
        let mut paths = std::fs::read_dir(directory)
            .map_err(|error| error.to_string())?
            .map(|entry| {
                entry
                    .map(|entry| entry.path())
                    .map_err(|error| error.to_string())
            })
            .collect::<Result<Vec<_>, _>>()?;
        paths.push(
            root.join("crates/oasis7_world_state_records/src/events/domain_event/serialization.rs"),
        );
        paths.sort();
        for path in paths {
            if path.extension().is_none_or(|extension| extension != "rs") {
                continue;
            }
            let source = std::fs::read_to_string(&path).map_err(|error| error.to_string())?;
            let audit =
                audit_source(&source).map_err(|error| format!("{}: {error}", path.display()))?;
            max_error = max_error.max(audit.max_custom_error_bytes);
            digest.update(
                path.strip_prefix(root)
                    .map_err(|error| error.to_string())?
                    .to_string_lossy()
                    .as_bytes(),
            );
            digest.update(source.as_bytes());
        }
    }
    for name in ["MaterialLedgerId.Serialize", "MaterialLedgerId.Display"] {
        digest.update(name.as_bytes());
        digest.update(model.semantics[name].as_bytes());
    }
    let fingerprint = digest.finalize().to_hex();
    Ok(format!(
        "// Generated by action_seed_codegen; do not edit.\n\
         pub(super) const {constant_prefix}_JSON_PROFILE_FINGERPRINT: &str = {fingerprint:?};\n\
         pub(super) const {constant_prefix}_SERDE_CUSTOM_ERROR_MAX_BYTES: usize = {max_error};\n\
         pub(super) const {constant_prefix}_COLLECT_STR_ALLOWED: bool = true;\n\
         pub(super) const {constant_prefix}_UNIT_ENUM_MAP_KEYS_ALLOWED: bool = {unit_enum_keys};\n"
    ))
}

fn render(root: &Path, model: &Model) -> Result<String, String> {
    render_source(root, model, "ActionEnvelope", "ACTION_ENVELOPE")
}

pub(super) fn produce(root: &Path, check: bool) -> Result<(), String> {
    let (model, _) = super::closed_model(root)?;
    super::validate_semantic_contracts(root, &model, false)?;
    let source = render(root, &model)?;
    super::emitter::save_generated(
        &root.join("crates/oasis7_runtime/src/world/paged_command_json_action_profile.rs"),
        &source,
        check,
    )?;
    let event = render_source(root, &model, "WorldEvent", "WORLD_EVENT")?;
    super::emitter::save_generated(
        &root.join("crates/oasis7_runtime/src/world/paged_command_json_event_profile.rs"),
        &event,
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
        crate::run_on_cached_test_worker(|| {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .parent()
                .unwrap();
            let (model, _) = super::super::closed_model(root).unwrap();
            let output = render(root, &model).unwrap();
            assert!(output.contains("ACTION_ENVELOPE_COLLECT_STR_ALLOWED: bool = true"));
            assert!(output.contains("ACTION_ENVELOPE_SERDE_CUSTOM_ERROR_MAX_BYTES"));
        });
    }

    #[test]
    fn event_profile_closes_the_real_event_and_keeps_its_error_bound_separate() {
        crate::run_on_cached_test_worker(|| {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .parent()
                .unwrap();
            let (model, _) = super::super::closed_model(root).unwrap();
            let event = render_source(root, &model, "WorldEvent", "WORLD_EVENT").unwrap();
            assert!(event.contains("WORLD_EVENT_COLLECT_STR_ALLOWED: bool = true"));
            assert!(event.contains("WORLD_EVENT_SERDE_CUSTOM_ERROR_MAX_BYTES"));
            assert!(!event.contains("ACTION_ENVELOPE_JSON_PROFILE_FINGERPRINT"));
        });
    }

    #[test]
    fn event_profile_rejects_a_new_unreviewed_map_key_shape() {
        crate::run_on_cached_test_worker(|| {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .parent()
                .unwrap();
            let (mut model, _) = super::super::closed_model(root).unwrap();
            let (_, Decl::Struct(event)) = model.types.get_mut("WorldEvent").unwrap() else {
                panic!("event struct");
            };
            let syn::Fields::Named(fields) = &mut event.fields else {
                panic!("named fields");
            };
            fields
                .named
                .push(syn::parse_quote!(pub future: std::collections::BTreeMap<u64, String>));
            assert!(render_source(root, &model, "WorldEvent", "WORLD_EVENT").is_err());
        });
    }

    #[test]
    fn event_profile_rejects_a_resource_key_gaining_payload_or_custom_serialization() {
        crate::run_on_cached_test_worker(|| {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .parent()
                .unwrap();
            for mode in 0..2 {
                let (mut model, _) = super::super::closed_model(root).unwrap();
                let (_, Decl::Enum(key)) = model.types.get_mut("ResourceKind").unwrap() else {
                    panic!("resource enum");
                };
                if mode == 0 {
                    key.variants.push(syn::parse_quote!(Future(String)));
                } else {
                    key.variants[0]
                        .attrs
                        .push(syn::parse_quote!(#[serde(skip)]));
                }
                assert!(render_source(root, &model, "WorldEvent", "WORLD_EVENT").is_err());
            }
        });
    }

    #[test]
    fn ledger_collect_str_profile_rejects_display_and_serializer_changes() {
        crate::run_on_cached_test_worker(|| {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .parent()
                .unwrap();
            for name in ["MaterialLedgerId.Serialize", "MaterialLedgerId.Display"] {
                let (mut model, _) = super::super::closed_model(root).unwrap();
                model.semantics.get_mut(name).unwrap().push_str(" changed");
                assert!(render(root, &model).is_err());
                assert!(render_source(root, &model, "WorldEvent", "WORLD_EVENT").is_err());
            }
        });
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
