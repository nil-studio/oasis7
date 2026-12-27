//! Generated industrial quote-hash borrowing and builtin factory construction
//! admission from the original declarations/callee bodies.
use super::*;
use quote::ToTokens;
use std::path::Path;
use syn::parse::Parser;
use syn::{Expr, Fields, Item, Lit, Member, Pat, Stmt};

const INCOMPLETE: &str =
    "// Incomplete industrial profile bootstrap; generation must replace this file.\n";

pub(super) struct Bootstrap {
    created: Option<PathBuf>,
}

impl Drop for Bootstrap {
    fn drop(&mut self) {
        if let Some(path) = self.created.take()
            && std::fs::read_to_string(&path).ok().as_deref() == Some(INCOMPLETE)
        {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// The binding graph follows `industrial_profile_generated.rs` before its
/// producer runs. Normal generation may temporarily satisfy that module edge;
/// checks and inspections still require the committed generated output.
pub(super) fn bootstrap(root: &Path, check: bool, inspect: bool) -> Result<Bootstrap, String> {
    let path = root.join(
        "crates/oasis7_world_state_owned_graph/src/world_rules/industrial_profile_generated.rs",
    );
    if (check || inspect) && !path.is_file() {
        return Err(format!(
            "industrial profile output missing: {}",
            path.display()
        ));
    }
    let mut guard = Bootstrap { created: None };
    if !check && !inspect && !path.exists() {
        let parent = path
            .parent()
            .ok_or("industrial profile output has no parent")?;
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                guard.created = Some(path);
                use std::io::Write as _;
                file.write_all(INCOMPLETE.as_bytes())
                    .map_err(|error| error.to_string())?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(guard)
}

fn compact(node: impl ToTokens) -> String {
    node.to_token_stream().to_string().replace(' ', "")
}

fn struct_item<'a>(file: &'a syn::File, name: &str) -> Result<&'a syn::ItemStruct, String> {
    file.items
        .iter()
        .find_map(|item| match item {
            Item::Struct(item) if item.ident == name => Some(item),
            _ => None,
        })
        .ok_or_else(|| format!("industrial source struct missing: {name}"))
}

fn validate_material_ledger_serialize_source_text(source: &str) -> Result<(), String> {
    let file = super::parse_rust_file(source).map_err(|error| error.to_string())?;
    let expected_serialize: syn::ItemImpl = syn::parse_str(
        "impl Serialize for MaterialLedgerId { fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> { serializer.collect_str(self) } }",
    )
    .map_err(|error| error.to_string())?;
    let expected_display: syn::ItemImpl = syn::parse_str(
        "impl fmt::Display for MaterialLedgerId { fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { match self { MaterialLedgerId::World => write!(f, \"world\"), MaterialLedgerId::Agent(agent_id) => write!(f, \"agent:{agent_id}\"), MaterialLedgerId::Site(site_id) => write!(f, \"site:{site_id}\"), MaterialLedgerId::Factory(factory_id) => write!(f, \"factory:{factory_id}\"), } } }",
    )
    .map_err(|error| error.to_string())?;
    let actual = file
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Impl(item)
                if compact(&item.self_ty) == "MaterialLedgerId"
                    && item.trait_.as_ref().is_some_and(|(_, trait_path, _)| {
                        matches!(compact(trait_path).as_str(), "Serialize" | "fmt::Display")
                    }) =>
            {
                Some(item)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    if actual.len() != 2
        || !actual
            .iter()
            .any(|item| compact(*item) == compact(expected_serialize.clone()))
        || !actual
            .iter()
            .any(|item| compact(*item) == compact(expected_display.clone()))
    {
        return Err("unreviewed MaterialLedgerId JSON serialization path".into());
    }
    Ok(())
}

fn validate_material_ledger_serialize_source(root: &Path) -> Result<String, String> {
    let path = root.join("crates/oasis7_domain_types/src/ledger.rs");
    let source = std::fs::read_to_string(&path).map_err(|error| error.to_string())?;
    validate_material_ledger_serialize_source_text(&source)?;
    Ok(source)
}

fn quote_serialize_closure_fingerprint(root: &Path) -> Result<String, String> {
    let model = Model::load_for_owned_graph(root)?;
    quote_serialize_closure_fingerprint_with_model(root, &model)
}

fn quote_serialize_closure_fingerprint_with_model(
    root: &Path,
    model: &Model,
) -> Result<String, String> {
    let closure = model.closure_from(&["AgentManufacturingQuoteV1"])?;
    let mut fingerprint = blake3::Hasher::new();
    fingerprint.update(b"oasis7-industrial-quote-serialize-closure-v1\0");
    for name in closure {
        let (path, declaration) = &model.types[&name];
        let rendered = model.name(&name)?;
        model.graph.verify_export(path, &name, &rendered)?;
        if name == "MaterialLedgerId" {
            let source = validate_material_ledger_serialize_source(root)?;
            fingerprint.update(b"manual-serialize:MaterialLedgerId\0");
            fingerprint.update(source.as_bytes());
            continue;
        }
        if !Model::derived(declaration, "Serialize") {
            return Err(format!("unreviewed industrial nested Serialize {name}"));
        }
        model.graph.verify_derives(path, declaration.attributes())?;
        let fields = declaration.fields();
        let attrs = match declaration {
            Decl::Struct(item) => super::attrs(&item.attrs)?,
            Decl::Enum(item) => super::attrs(&item.attrs)?,
        };
        if let Some(predicate) = &attrs.predicate {
            model.graph.verify_predicate(path, predicate)?;
        }
        if attrs.flatten
            || attrs.custom.is_some()
            || attrs.try_from.is_some()
            || attrs.into.is_some()
        {
            return Err(format!("unreviewed industrial nested serializer {name}"));
        }
        if let Decl::Enum(item) = declaration {
            for variant in &item.variants {
                let attrs = super::attrs(&variant.attrs)?;
                if let Some(predicate) = &attrs.predicate {
                    model.graph.verify_predicate(path, predicate)?;
                }
                if attrs.flatten
                    || attrs.custom.is_some()
                    || attrs.try_from.is_some()
                    || attrs.into.is_some()
                {
                    return Err(format!(
                        "unreviewed industrial nested serializer variant {name}"
                    ));
                }
            }
        }
        for field in fields {
            let attrs = super::attrs(&field.attrs)?;
            if let Some(predicate) = &attrs.predicate {
                model.graph.verify_predicate(path, predicate)?;
            }
            if attrs.flatten
                || attrs.custom.is_some()
                || attrs.try_from.is_some()
                || attrs.into.is_some()
            {
                return Err(format!(
                    "unreviewed industrial nested serializer field {name}"
                ));
            }
        }
        let source = std::fs::read_to_string(root.join(path)).map_err(|error| error.to_string())?;
        fingerprint.update(path.to_string_lossy().as_bytes());
        fingerprint.update(b"\0");
        fingerprint.update(source.as_bytes());
        fingerprint.update(b"\0");
    }
    Ok(fingerprint.finalize().to_hex().to_string())
}

fn quote_view(root: &Path) -> Result<String, String> {
    let path = root.join("crates/oasis7_world_state_owned_graph/src/world_rules/industrial.rs");
    let source = std::fs::read_to_string(&path).map_err(|error| error.to_string())?;
    let file = super::parse_rust_file(&source).map_err(|error| error.to_string())?;
    let closure_fingerprint = quote_serialize_closure_fingerprint(root)?;
    let item = struct_item(&file, "AgentManufacturingQuoteV1")?;
    if !item.generics.params.is_empty() || !Model::derived(&Decl::Struct(item.clone()), "Serialize")
    {
        return Err("unreviewed industrial quote source declaration".into());
    }
    let Fields::Named(fields) = &item.fields else {
        return Err("industrial quote must remain a named struct".into());
    };
    let container = attrs(&item.attrs)?;
    if container.rename.is_some()
        || container.rename_all.is_some()
        || container.deny_unknown
        || container.flatten
        || container.skip
        || container.custom.is_some()
        || container.default.is_some()
        || container.try_from.is_some()
        || container.into.is_some()
    {
        return Err("unreviewed industrial quote container attributes".into());
    }
    let mut declaration = String::from(
        "#[derive(serde::Serialize)]\npub struct AgentManufacturingQuoteDigestView<'a> {\n",
    );
    let mut constructor = String::from(
        "impl<'a> AgentManufacturingQuoteDigestView<'a> {\npub fn new(value: &'a super::AgentManufacturingQuoteV1) -> Self { Self {\n",
    );
    let mut seen_digest = false;
    for field in &fields.named {
        let name = field
            .ident
            .as_ref()
            .ok_or("unnamed industrial quote field")?;
        let original_type = compact(&field.ty);
        let attrs = super::attrs(&field.attrs)?;
        if attrs.tag.is_some()
            || attrs.content.is_some()
            || attrs.rename_all.is_some()
            || attrs.flatten
            || attrs.deny_unknown
            || attrs.custom.is_some()
            || attrs.try_from.is_some()
            || attrs.into.is_some()
        {
            return Err(format!(
                "unreviewed industrial quote field attributes {name}"
            ));
        }
        if name == "quote_digest" {
            if original_type != "String"
                || attrs.rename.is_some()
                || attrs.predicate.is_some()
                || attrs.default.is_some()
                || attrs.skip
            {
                return Err("unreviewed quote_digest field representation".into());
            }
            seen_digest = true;
            declaration.push_str("pub quote_digest: &'static str,\n");
            constructor.push_str("quote_digest: \"\",\n");
            continue;
        }
        if attrs.default.is_some()
            && !(*name == "world_binding"
                && original_type == "Option<String>"
                && attrs.default == Some(None))
        {
            return Err(format!("unreviewed industrial quote default {name}"));
        }
        if name == "world_binding" {
            if original_type != "Option<String>"
                || attrs.predicate.as_deref() != Some("Option::is_none")
                || attrs.rename.is_some()
            {
                return Err("unreviewed industrial quote world binding field".into());
            }
            declaration.push_str("#[serde(skip_serializing_if = \"Option::is_none\")]\npub world_binding: Option<&'a str>,\n");
            constructor.push_str("world_binding: value.world_binding.as_deref(),\n");
            continue;
        }
        if attrs.predicate.is_some() || attrs.skip {
            return Err(format!(
                "unreviewed industrial quote serializer field {name}"
            ));
        }
        if let Some(rename) = attrs.rename {
            declaration.push_str(&format!("#[serde(rename = {rename:?})]\n"));
        }
        if let Some(with_mod) = attrs.with_mod.as_deref() {
            if original_type == "u128"
                && matches!(
                    with_mod,
                    "decimal_u128_wire"
                        | "crate::decimal_u128_wire"
                        | "oasis7_agent_api::decimal_u128_wire"
                )
            {
                declaration.push_str(
                    "#[serde(with = \"oasis7_agent_api::decimal_u128_wire::ref_wire\")]\n",
                );
            } else {
                return Err(format!(
                    "unreviewed industrial quote serde(with = {with_mod:?}) on {name}: {original_type}"
                ));
            }
        }
        let ty = field.ty.to_token_stream().to_string();
        declaration.push_str(&format!("pub {name}: &'a {ty},\n"));
        constructor.push_str(&format!("{name}: &value.{name},\n"));
    }
    if !seen_digest {
        return Err("industrial quote_digest field missing".into());
    }
    declaration.push_str("}\n");
    constructor.push_str("} }\n}\n");
    Ok(format!(
        "// Source: crates/oasis7_world_state_owned_graph/src/world_rules/industrial.rs :: AgentManufacturingQuoteV1\n// INDUSTRIAL_QUOTE_SERIALIZE_CLOSURE_FINGERPRINT: {closure_fingerprint}\nuse super::*;\n{declaration}{constructor}"
    ))
}

fn string_to_owned(expr: &Expr) -> Result<String, String> {
    let Expr::MethodCall(call) = expr else {
        return Err("factory catalog string must use the reviewed owned conversion".into());
    };
    if call.method != "to_string" || !call.args.is_empty() {
        return Err("factory catalog string conversion changed".into());
    }
    let Expr::Lit(value) = &*call.receiver else {
        return Err("factory catalog string must be a literal".into());
    };
    let Lit::Str(value) = &value.lit else {
        return Err("factory catalog string must be a string literal".into());
    };
    Ok(value.value())
}

fn vec_string_literals(expr: &Expr) -> Result<Vec<String>, String> {
    let Expr::Macro(expr) = expr else {
        return Err("factory catalog vector must use the reviewed vec! form".into());
    };
    if !expr.mac.path.is_ident("vec") {
        return Err("factory catalog vector macro changed".into());
    }
    let values = syn::punctuated::Punctuated::<Expr, syn::Token![,]>::parse_terminated
        .parse2(expr.mac.tokens.clone())
        .map_err(|error| error.to_string())?;
    values.iter().map(string_to_owned).collect()
}

fn validate_factory_layout_source(source: &str) -> Result<(), String> {
    let file = super::parse_rust_file(source).map_err(|error| error.to_string())?;
    let factory = struct_item(&file, "FactoryModuleSpec")?;
    if !factory.generics.params.is_empty()
        || !Model::derived(&Decl::Struct(factory.clone()), "Serialize")
        || !Model::derived(&Decl::Struct(factory.clone()), "PartialEq")
        || super::attrs(&factory.attrs)? != Attrs::default()
    {
        return Err("unreviewed FactoryModuleSpec declaration".into());
    }
    let Fields::Named(fields) = &factory.fields else {
        return Err("FactoryModuleSpec must remain a named struct".into());
    };
    let expected = [
        ("factory_id", "String", false),
        ("display_name", "String", false),
        ("tier", "u8", false),
        ("tags", "Vec<String>", true),
        ("build_cost", "Vec<MaterialStack>", true),
        ("build_time_ticks", "u32", false),
        ("base_power_draw", "i64", false),
        ("recipe_slots", "u16", false),
        ("throughput_bps", "u32", false),
        ("maintenance_per_tick", "i64", false),
    ];
    if fields.named.len() != expected.len() {
        return Err("FactoryModuleSpec field count changed".into());
    }
    for (field, (name, ty, has_default)) in fields.named.iter().zip(expected) {
        if field.ident.as_ref().is_none_or(|ident| ident != name) || compact(&field.ty) != ty {
            return Err(format!("FactoryModuleSpec field changed: {name}"));
        }
        let actual = super::attrs(&field.attrs)?;
        let expected_attrs = if has_default {
            Attrs {
                default: Some(None),
                ..Attrs::default()
            }
        } else {
            Attrs::default()
        };
        if actual != expected_attrs {
            return Err(format!("FactoryModuleSpec attributes changed: {name}"));
        }
    }

    let material = struct_item(&file, "MaterialStack")?;
    if !material.generics.params.is_empty()
        || !Model::derived(&Decl::Struct(material.clone()), "Serialize")
        || !Model::derived(&Decl::Struct(material.clone()), "PartialEq")
        || super::attrs(&material.attrs)? != Attrs::default()
    {
        return Err("unreviewed MaterialStack declaration".into());
    }
    let Fields::Named(fields) = &material.fields else {
        return Err("MaterialStack must remain a named struct".into());
    };
    if fields.named.len() != 2
        || fields.named[0]
            .ident
            .as_ref()
            .is_none_or(|ident| ident != "kind")
        || compact(&fields.named[0].ty) != "String"
        || !fields.named[0].attrs.is_empty()
        || fields.named[1]
            .ident
            .as_ref()
            .is_none_or(|ident| ident != "amount")
        || compact(&fields.named[1].ty) != "i64"
        || !fields.named[1].attrs.is_empty()
    {
        return Err("MaterialStack allocation fields changed".into());
    }
    let impls = file
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Impl(item)
                if item.trait_.is_none() && compact(&item.self_ty) == "MaterialStack" =>
            {
                Some(item)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    if impls.len() != 1
        || !impls[0].generics.params.is_empty()
        || !impls[0].attrs.is_empty()
        || impls[0].items.len() != 1
    {
        return Err("MaterialStack allocation impl changed".into());
    }
    let constructor = impls[0]
        .items
        .iter()
        .find_map(|item| match item {
            syn::ImplItem::Fn(function)
                if function.sig.ident == "new" && function.attrs.is_empty() =>
            {
                Some(function)
            }
            _ => None,
        })
        .ok_or("MaterialStack::new missing")?;
    let expected_body: syn::Block = syn::parse_quote! {
        { Self { kind: kind.into(), amount, } }
    };
    if !constructor.sig.generics.params.is_empty()
        || constructor.sig.inputs.len() != 2
        || compact(&constructor.sig.inputs) != "kind:implInto<String>,amount:i64"
        || compact(&constructor.sig.output) != "->Self"
        || constructor.sig.asyncness.is_some()
        || constructor.sig.constness.is_some()
        || constructor.sig.unsafety.is_some()
        || compact(&constructor.block) != compact(expected_body)
    {
        return Err("unreviewed MaterialStack::new allocation body".into());
    }
    Ok(())
}

fn validate_factory_layout(root: &Path) -> Result<String, String> {
    let path = root.join("crates/oasis7_agent_api/src/economy.rs");
    let source = std::fs::read_to_string(&path).map_err(|error| error.to_string())?;
    validate_factory_layout_source(&source)?;
    Ok(source)
}

fn factory_spec_comparison_source(source: &str) -> Result<String, String> {
    let file = super::parse_rust_file(source).map_err(|error| error.to_string())?;
    let factory = struct_item(&file, "FactoryModuleSpec")?;
    let Fields::Named(fields) = &factory.fields else {
        return Err("FactoryModuleSpec comparison requires named fields".into());
    };
    let mut body = String::new();
    for field in &fields.named {
        let name = field
            .ident
            .as_ref()
            .ok_or("unnamed FactoryModuleSpec comparison field")?;
        match compact(&field.ty).as_str() {
            "String" => body.push_str(&format!(
                "work(1, left.{name}.len().saturating_add(right.{name}.len()) as u64)?;\nif left.{name} != right.{name} {{ return Ok(false); }}\n"
            )),
            "Vec<String>" => body.push_str(&format!(
                "work(1, 0)?;\nif left.{name}.len() != right.{name}.len() {{ return Ok(false); }}\nwork((left.{name}.len() as u64).saturating_add(1).saturating_mul(2), 0)?;\nfor (left_value, right_value) in left.{name}.iter().zip(&right.{name}) {{\nwork(1, left_value.len().saturating_add(right_value.len()) as u64)?;\nif left_value != right_value {{ return Ok(false); }}\n}}\n"
            )),
            "Vec<MaterialStack>" => body.push_str(&format!(
                "work(1, 0)?;\nif left.{name}.len() != right.{name}.len() {{ return Ok(false); }}\nwork((left.{name}.len() as u64).saturating_add(1).saturating_mul(2), 0)?;\nfor (left_value, right_value) in left.{name}.iter().zip(&right.{name}) {{\nwork(1, left_value.kind.len().saturating_add(right_value.kind.len()) as u64)?;\nif left_value.kind != right_value.kind {{ return Ok(false); }}\nwork(1, 0)?;\nif left_value.amount != right_value.amount {{ return Ok(false); }}\n}}\n"
            )),
            ty if ["u8", "u16", "u32", "i64"].contains(&ty) => body.push_str(&format!(
                "work(1, 0)?;\nif left.{name} != right.{name} {{ return Ok(false); }}\n"
            )),
            ty => return Err(format!("unreviewed FactoryModuleSpec compare type {ty}")),
        }
    }
    Ok(format!(
        "pub fn factory_module_spec_matches_with_work<E>(left: &oasis7_agent_api::FactoryModuleSpec, right: &oasis7_agent_api::FactoryModuleSpec, work: &mut impl FnMut(u64, u64) -> Result<(), E>) -> Result<bool, E> {{\n{body}Ok(true)\n}}\n"
    ))
}

fn material_stack_literals(expr: &Expr) -> Result<Vec<String>, String> {
    let Expr::Macro(expr) = expr else {
        return Err("factory build cost must use the reviewed vec! form".into());
    };
    if !expr.mac.path.is_ident("vec") {
        return Err("factory build cost vector macro changed".into());
    }
    let values = syn::punctuated::Punctuated::<Expr, syn::Token![,]>::parse_terminated
        .parse2(expr.mac.tokens.clone())
        .map_err(|error| error.to_string())?;
    values
        .iter()
        .map(|value| {
            let Expr::Call(call) = value else {
                return Err("factory build stack constructor changed".into());
            };
            if !call.attrs.is_empty()
                || compact(&call.func) != "MaterialStack::new"
                || call.args.len() != 2
            {
                return Err("factory build stack constructor changed".into());
            }
            if !matches!(
                &call.args[1],
                Expr::Lit(syn::ExprLit {
                    lit: Lit::Int(_),
                    ..
                })
            ) {
                return Err("factory build stack amount must remain a literal".into());
            }
            // The real generic constructor receives a borrowed literal and
            // performs its one String allocation inside the audited `new`.
            // An already-owned argument would introduce another producer.
            match &call.args[0] {
                Expr::Lit(syn::ExprLit {
                    attrs,
                    lit: Lit::Str(value),
                }) if attrs.is_empty() => Ok(value.value()),
                _ => Err("factory build stack kind must remain a borrowed string literal".into()),
            }
        })
        .collect()
}

fn factory_constructor_profile(root: &Path, graph: &bindings::Graph) -> Result<String, String> {
    let catalog = Path::new("crates/oasis7_agent_api/src/world_quote/factory_catalog.rs");
    let source = std::fs::read_to_string(root.join(catalog)).map_err(|error| error.to_string())?;
    let abi_source = validate_factory_layout(root)?;
    let comparison = factory_spec_comparison_source(&abi_source)?;
    let file = super::parse_rust_file(&source).map_err(|error| error.to_string())?;
    let function = file
        .items
        .iter()
        .find_map(|item| match item {
            Item::Fn(function) if function.sig.ident == "builtin_factory_spec" => Some(function),
            _ => None,
        })
        .ok_or("builtin_factory_spec source function missing")?;
    if !function.attrs.is_empty()
        || !function.sig.generics.params.is_empty()
        || function.sig.inputs.len() != 2
        || compact(&function.sig.inputs) != "factory_kind:&str,factory_id:&str"
        || compact(&function.sig.output) != "->Option<FactoryModuleSpec>"
        || function.sig.asyncness.is_some()
        || function.sig.constness.is_some()
        || function.sig.unsafety.is_some()
        || function.sig.abi.is_some()
    {
        return Err("unreviewed builtin_factory_spec signature".into());
    }
    let [
        Stmt::Local(local),
        Stmt::Expr(assign, _),
        Stmt::Expr(result, _),
    ] = function.block.stmts.as_slice()
    else {
        return Err("unreviewed builtin_factory_spec body shape".into());
    };
    let Pat::Ident(binding) = &local.pat else {
        return Err("unreviewed factory spec binding".into());
    };
    if binding.ident != "spec" || binding.mutability.is_none() {
        return Err("unreviewed factory spec binding".into());
    }
    let Some(init) = &local.init else {
        return Err("builtin_factory_spec match constructor missing".into());
    };
    let Expr::Match(match_expr) = &*init.expr else {
        return Err("builtin_factory_spec must retain its match constructor".into());
    };
    if compact(&match_expr.expr) != "factory_kind" {
        return Err("builtin_factory_spec match source changed".into());
    }
    let mut profiles = BTreeMap::new();
    let mut seen_kinds = BTreeSet::new();
    let mut default_arm = false;
    for arm in &match_expr.arms {
        if arm.guard.is_some() || !arm.attrs.is_empty() {
            return Err("factory catalog arm guard/attribute changed".into());
        }
        let label = match &arm.pat {
            Pat::Lit(value) => match &value.lit {
                Lit::Str(value) => value.value(),
                _ => return Err("factory kind label must be a string".into()),
            },
            Pat::Wild(_) => {
                default_arm = true;
                if compact(&arm.body) != "returnNone" {
                    return Err("factory catalog fallback changed".into());
                }
                continue;
            }
            _ => return Err("factory catalog match pattern changed".into()),
        };
        if !seen_kinds.insert(label.clone()) {
            return Err("duplicate factory catalog kind".into());
        }
        let Expr::Struct(spec) = &*arm.body else {
            return Err("factory catalog arm must construct FactoryModuleSpec".into());
        };
        if spec.qself.is_some()
            || !spec.attrs.is_empty()
            || spec.rest.is_some()
            || spec.dot2_token.is_some()
            || compact(&spec.path) != "FactoryModuleSpec"
        {
            return Err("factory catalog spec type changed".into());
        }
        let mut fields = BTreeMap::<String, &Expr>::new();
        for field in &spec.fields {
            let Member::Named(name) = &field.member else {
                return Err("factory catalog struct update syntax changed".into());
            };
            if !field.attrs.is_empty()
                || field.colon_token.is_none()
                || fields.insert(name.to_string(), &field.expr).is_some()
            {
                return Err("duplicate FactoryModuleSpec field".into());
            }
        }
        let expected_fields = [
            "factory_id",
            "display_name",
            "tier",
            "tags",
            "build_cost",
            "build_time_ticks",
            "base_power_draw",
            "recipe_slots",
            "throughput_bps",
            "maintenance_per_tick",
        ]
        .into_iter()
        .collect::<BTreeSet<_>>();
        if fields.keys().map(String::as_str).collect::<BTreeSet<_>>() != expected_fields {
            return Err("FactoryModuleSpec constructor fields changed".into());
        }
        let initial_id = string_to_owned(fields["factory_id"])?;
        let display = string_to_owned(fields["display_name"])?;
        let tags = vec_string_literals(fields["tags"])?;
        let stacks = material_stack_literals(fields["build_cost"])?;
        for field in [fields["tags"], fields["build_cost"]] {
            if let Expr::Macro(call) = field {
                graph.verify_std_vec(catalog, &call.mac)?;
            }
        }
        for scalar in [
            "tier",
            "build_time_ticks",
            "base_power_draw",
            "recipe_slots",
            "throughput_bps",
            "maintenance_per_tick",
        ] {
            if !matches!(
                fields[scalar],
                Expr::Lit(syn::ExprLit {
                    lit: Lit::Int(_),
                    ..
                })
            ) {
                return Err(format!("FactoryModuleSpec scalar field changed: {scalar}"));
            }
        }
        let static_text_bytes = std::iter::once(&initial_id)
            .chain(std::iter::once(&display))
            .chain(&tags)
            .chain(&stacks)
            .try_fold(0usize, |total, text| total.checked_add(text.len()))
            .ok_or("factory profile text length overflow")?;
        let visits = 4usize
            .checked_add(tags.len())
            .and_then(|n| n.checked_add(stacks.len()))
            .and_then(|n| n.checked_add(tags.len().min(1)))
            .ok_or("factory profile work overflow")?;
        let dynamic_string_count = 3usize
            .checked_add(tags.len())
            .and_then(|n| n.checked_add(stacks.len()))
            .ok_or("factory profile string count overflow")?;
        profiles.insert(
            label,
            (
                static_text_bytes,
                tags.len(),
                stacks.len(),
                visits,
                dynamic_string_count,
            ),
        );
    }
    if !default_arm
        || seen_kinds
            != BTreeSet::from([
                "factory.assembler.mk1".to_owned(),
                "factory.smelter.mk1".to_owned(),
            ])
    {
        return Err("builtin factory kind set changed".into());
    }
    let Expr::Assign(assign) = assign else {
        return Err("factory id replacement assignment missing".into());
    };
    if compact(&assign.left) != "spec.factory_id"
        || compact(&assign.right) != "factory_id.to_string()"
    {
        return Err("factory id replacement shape changed".into());
    }
    if compact(result) != "Some(spec)" {
        return Err("builtin factory spec result changed".into());
    }
    let mut profile_arms = String::new();
    for (kind, (text, tags, stacks, visits, strings)) in profiles {
        use std::fmt::Write as _;
        writeln!(
            profile_arms,
            "{kind:?} => ({text}usize, {tags}usize, {stacks}usize, {visits}u64, {strings}u64),"
        )
        .expect("writing factory profile to a string");
    }
    let mut fingerprint = blake3::Hasher::new();
    fingerprint.update(b"oasis7-industrial-factory-profile-v1\0");
    fingerprint.update(source.as_bytes());
    fingerprint.update(b"\0crates/oasis7_agent_api/src/economy.rs\0");
    fingerprint.update(abi_source.as_bytes());
    let source_fingerprint = fingerprint.finalize().to_hex().to_string();
    Ok(format!(
        "// Source: crates/oasis7_agent_api/src/world_quote/factory_catalog.rs :: builtin_factory_spec\n\
         // BUILTIN_FACTORY_SPEC_PROFILE_FINGERPRINT: {source_fingerprint}\n\
         pub struct BuiltinFactorySpecAllocationProfile {{ pub peak_bytes: usize, pub work_visits: u64, pub work_bytes: u64 }}\n\
         pub fn builtin_factory_spec_allocation_profile(factory_kind: &str, factory_id: &str) -> Option<BuiltinFactorySpecAllocationProfile> {{\n\
         let (static_text, tag_count, stack_count, visits, dynamic_string_count) = match factory_kind {{\n\
         {profile_arms}_ => return None,\n\
         }};\n\
         let static_vec_bytes = tag_count.checked_mul(std::mem::size_of::<String>())\n\
             .and_then(|n| n.checked_add(stack_count.checked_mul(std::mem::size_of::<oasis7_agent_api::MaterialStack>())?))?;\n\
         let peak_bytes = std::mem::size_of::<oasis7_agent_api::FactoryModuleSpec>()\n\
             .checked_add(static_text)?\n\
             .checked_add(static_vec_bytes)?\n\
             .checked_add(factory_id.len())?;\n\
         let work_bytes = static_text.checked_add(factory_id.len().checked_mul(2)?)?;\n\
         let work_visits = visits.checked_add(dynamic_string_count)?;\n\
         let work_bytes = u64::try_from(work_bytes).ok()?;\n\
         Some(BuiltinFactorySpecAllocationProfile {{ peak_bytes, work_visits, work_bytes }})\n\
         }}\n\
         {comparison}",
    ))
}

pub(super) fn produce(root: &Path, check: bool) -> Result<(), String> {
    let source = format!(
        "{}\n{}",
        quote_view(root)?,
        factory_constructor_profile(root, &bindings::Graph::load(root)?)?
    );
    syn::parse_file(&source).map_err(|error| error.to_string())?;
    super::emitter::save_generated(
        &root.join(
            "crates/oasis7_world_state_owned_graph/src/world_rules/industrial_profile_generated.rs",
        ),
        &source,
        check,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bootstrap_only_temporarily_creates_the_missing_profile_for_generation() {
        let root = std::env::temp_dir().join(format!(
            "oasis7-industrial-profile-bootstrap-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = root.join(
            "crates/oasis7_world_state_owned_graph/src/world_rules/industrial_profile_generated.rs",
        );
        assert!(bootstrap(&root, true, false).is_err());
        assert!(!path.exists());
        assert!(bootstrap(&root, false, true).is_err());
        assert!(!path.exists());
        {
            let _guard = bootstrap(&root, false, false).unwrap();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), INCOMPLETE);
        }
        assert!(!path.exists());
        {
            let _guard = bootstrap(&root, false, false).unwrap();
            std::fs::write(&path, "generated profile").unwrap();
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "generated profile");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn generated_profile_is_bound_to_the_order_quote_and_factory_constructor_sources() {
        crate::run_on_cached_test_worker(|| {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .parent()
                .unwrap();
            let view = quote_view(root).unwrap();
            let factory =
                factory_constructor_profile(root, &bindings::Graph::load(root).unwrap()).unwrap();
            assert!(view.contains("quote_digest: &'static str"));
            assert!(view.contains("world_binding: Option<&'a str>"));
            assert!(factory.contains("factory_id.len().checked_mul(2)"));
            for kind in ["factory.assembler.mk1", "factory.smelter.mk1"] {
                assert!(factory.contains(&format!("{kind:?} => ")));
            }
            assert!(factory.contains("size_of::<oasis7_agent_api::FactoryModuleSpec>()"));
        });
    }

    #[test]
    fn constructor_profile_rejects_changed_conversion_and_struct_updates() {
        crate::run_on_cached_test_worker(|| {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .ancestors()
                .nth(2)
                .unwrap();
            let relative = "crates/oasis7_agent_api/src/world_quote/factory_catalog.rs";
            let source = std::fs::read_to_string(root.join(relative)).unwrap();
            let graph = bindings::Graph::load(root).unwrap();
            let temp = crate::test_temp_root().join(format!(
                "o7-industrial-shape-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            std::fs::create_dir(&temp).unwrap();
            let catalog = temp.join(relative);
            let abi = "crates/oasis7_agent_api/src/economy.rs";
            std::fs::create_dir_all(catalog.parent().unwrap()).unwrap();
            std::fs::create_dir_all(temp.join(abi).parent().unwrap()).unwrap();
            std::fs::copy(root.join(abi), temp.join(abi)).unwrap();
            for (original, changed) in [
                ("factory_id.to_string()", "factory_id.to_owned()"),
                (
                    "display_name: \"Smelter MK1\".to_string(),",
                    "display_name: factory_id.to_string(),",
                ),
                (
                    "factory_id: \"factory.assembler.mk1\".to_string(),",
                    "factory_id: \"factory.assembler.mk1\".to_string(), ..factory_id.to_string(),",
                ),
            ] {
                let modified = source.replace(original, changed);
                assert_ne!(modified, source);
                std::fs::write(&catalog, modified).unwrap();
                assert!(factory_constructor_profile(&temp, &graph).is_err());
            }
            std::fs::remove_dir_all(temp).unwrap();
        });
    }

    #[test]
    fn quote_hash_source_closes_nested_serializers_and_pins_manual_ledger_formatting() {
        crate::run_on_cached_test_worker(|| {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .parent()
                .unwrap();
            let model = Model::load_for_owned_graph(root).unwrap();
            let closure = model.closure_from(&["AgentManufacturingQuoteV1"]).unwrap();
            assert!(closure.contains("AgentClaimCostQuote"));
            let fingerprint = quote_serialize_closure_fingerprint(root).unwrap();
            assert_eq!(fingerprint.len(), 64);
            let view = quote_view(root).unwrap();
            let (_, declaration) = &model.types["AgentManufacturingQuoteV1"];
            for field in declaration.fields() {
                assert!(
                    view.contains(&format!("pub {}:", field.ident.as_ref().unwrap())),
                    "quote hash view omitted source field {}",
                    field.ident.as_ref().unwrap()
                );
            }
            let source =
                std::fs::read_to_string(root.join("crates/oasis7_domain_types/src/ledger.rs"))
                    .unwrap();
            let changed = source.replace(
                "serializer.collect_str(self)",
                "serializer.serialize_str(\"world\")",
            );
            assert_ne!(changed, source);
            assert!(validate_material_ledger_serialize_source_text(&changed).is_err());
        });
    }

    #[test]
    fn material_stack_profile_fails_closed_when_its_allocation_body_changes() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let source =
            std::fs::read_to_string(root.join("crates/oasis7_agent_api/src/economy.rs")).unwrap();
        let changed = source.replace("kind: kind.into()", "kind: kind.to_string()");
        assert_ne!(changed, source);
        assert!(validate_factory_layout_source(&changed).is_err());
    }

    #[test]
    fn quote_hash_source_rejects_an_unreviewed_nested_skip_predicate() {
        crate::run_on_cached_test_worker(|| {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .parent()
                .unwrap();
            let mut model = Model::load_for_owned_graph(root).unwrap();
            let (_, Decl::Struct(claim_cost)) = model.types.get_mut("AgentClaimCostQuote").unwrap()
            else {
                panic!("claim cost declaration");
            };
            let Fields::Named(fields) = &mut claim_cost.fields else {
                panic!("claim cost fields");
            };
            fields.named[0].attrs.push(syn::parse_quote!(
                #[serde(skip_serializing_if = "allocating_predicate")]
            ));
            assert!(quote_serialize_closure_fingerprint_with_model(root, &model).is_err());
        });
    }

    #[test]
    fn build_cost_uses_the_original_borrowed_literal_constructor_argument() {
        let original: Expr = syn::parse_quote!(vec![MaterialStack::new("ore", 3)]);
        assert_eq!(material_stack_literals(&original).unwrap(), ["ore"]);
        let changed: Expr = syn::parse_quote!(vec![MaterialStack::new("ore".to_owned(), 3)]);
        assert!(material_stack_literals(&changed).is_err());
    }
}
