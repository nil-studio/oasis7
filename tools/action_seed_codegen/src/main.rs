//! Generate the one Action DATA decoder from its existing Rust declarations.
//! This tool does not define a second persistence schema.
use quote::ToTokens;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
use syn::{Fields, GenericArgument, Item, PathArguments, Type};
mod bindings;
mod emitter;
mod fixtures;

use emitter::produce;

#[derive(Default, Clone)]
struct Attrs {
    tag: Option<String>,
    content: Option<String>,
    rename: Option<String>,
    rename_all: Option<String>,
    default: Option<Option<String>>,
    custom: Option<String>,
    try_from: Option<String>,
    into: Option<String>,
    predicate: Option<String>,
    deny_unknown: bool,
    skip: bool,
}
fn attrs(a: &[syn::Attribute]) -> Result<Attrs, String> {
    let mut out = Attrs::default();
    for a in a {
        if a.path().is_ident("cfg") {
            return Err("conditional wire declaration".into());
        }
        if a.path().is_ident("cfg_attr")
            && a.to_token_stream().to_string()
                != "# [cfg_attr (feature = \"schema\" , derive (schemars :: JsonSchema))]"
        {
            return Err("unsupported conditional attribute".into());
        }
        if a.path().is_ident("derive") {
            let derives = a
                .parse_args_with(
                    syn::punctuated::Punctuated::<syn::Path, syn::Token![,]>::parse_terminated,
                )
                .map_err(|e| e.to_string())?;
            for path in derives {
                if ![
                    "Debug",
                    "Clone",
                    "Copy",
                    "PartialEq",
                    "Eq",
                    "PartialOrd",
                    "Ord",
                    "Hash",
                    "Default",
                    "Serialize",
                    "Deserialize",
                ]
                .iter()
                .any(|name| path.is_ident(name))
                {
                    return Err(format!("unreviewed derive {}", path.to_token_stream()));
                }
            }
            continue;
        }
        if !a.path().is_ident("serde") {
            if [
                "cfg_attr",
                "doc",
                "allow",
                "warn",
                "deny",
                "forbid",
                "expect",
                "default",
                "repr",
                "must_use",
                "non_exhaustive",
            ]
            .iter()
            .any(|name| a.path().is_ident(name))
            {
                continue;
            }
            return Err(format!(
                "unreviewed procedural attribute {}",
                a.path().to_token_stream()
            ));
        }
        a.parse_nested_meta(|m| {
            let key = m
                .path
                .get_ident()
                .ok_or_else(|| m.error("qualified serde attribute"))?
                .to_string();
            match key.as_str() {
                "tag" => out.tag = Some(m.value()?.parse::<syn::LitStr>()?.value()),
                "content" => out.content = Some(m.value()?.parse::<syn::LitStr>()?.value()),
                "rename" => out.rename = Some(m.value()?.parse::<syn::LitStr>()?.value()),
                "rename_all" => out.rename_all = Some(m.value()?.parse::<syn::LitStr>()?.value()),
                "default" => {
                    out.default = Some(if m.input.peek(syn::Token![=]) {
                        Some(m.value()?.parse::<syn::LitStr>()?.value())
                    } else {
                        None
                    })
                }
                "deserialize_with" => out.custom = Some(m.value()?.parse::<syn::LitStr>()?.value()),
                "try_from" => out.try_from = Some(m.value()?.parse::<syn::LitStr>()?.value()),
                "into" => {
                    let value = m.value()?.parse::<syn::LitStr>()?.value();
                    if value != "String" {
                        return Err(m.error("unreviewed conversion serializer"));
                    }
                    out.skip = true;
                    out.into = Some(value);
                }
                "skip_serializing_if" => {
                    let value = m.value()?.parse::<syn::LitStr>()?.value();
                    if ![
                        "Option::is_none",
                        "Vec::is_empty",
                        "ModuleSchemaDeclarations::is_empty",
                    ]
                    .contains(&value.as_str())
                    {
                        return Err(m.error("unreviewed skip predicate"));
                    }
                    out.skip = true;
                    out.predicate = Some(value);
                }
                "deny_unknown_fields" => out.deny_unknown = true,
                _ => {
                    return Err(
                        m.error("unsupported serde semantics: explicit decoder contract required")
                    );
                }
            }
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    }
    Ok(out)
}

enum Site<'a> {
    Struct,
    Enum(&'a str),
    Variant,
    Field,
}
fn site_attrs(attributes: &[syn::Attribute], site: Site<'_>) -> Result<Attrs, String> {
    let a = attrs(attributes)?;
    let converted = a.into.is_some() || a.try_from.is_some();
    let invalid = match site {
        Site::Struct => {
            a.tag.is_some()
                || a.content.is_some()
                || a.rename.is_some()
                || a.rename_all.is_some()
                || a.default.is_some()
                || a.custom.is_some()
                || converted
                || a.predicate.is_some()
        }
        Site::Enum(name) => {
            if converted
                && !(name == "MaterialLedgerId"
                    && a.into.as_deref() == Some("String")
                    && a.try_from.as_deref() == Some("String"))
            {
                return Err("unreviewed conversion serializer".into());
            }
            if a.rename_all
                .as_deref()
                .is_some_and(|rule| rule != "snake_case")
            {
                return Err("unimplemented enum rename_all".into());
            }
            a.rename.is_some()
                || a.default.is_some()
                || a.custom.is_some()
                || a.predicate.is_some()
                || (a.content.is_some() && a.tag.is_none())
                || (converted && (a.tag.is_some() || a.content.is_some() || a.rename_all.is_some()))
        }
        Site::Variant => {
            a.tag.is_some()
                || a.content.is_some()
                || a.rename_all.is_some()
                || a.default.is_some()
                || a.custom.is_some()
                || converted
                || a.predicate.is_some()
                || a.deny_unknown
        }
        Site::Field => {
            a.tag.is_some()
                || a.content.is_some()
                || a.rename_all.is_some()
                || converted
                || a.deny_unknown
        }
    };
    if invalid {
        return Err("Serde attribute is not implemented at this declaration site".into());
    }
    Ok(a)
}
#[derive(Clone)]
enum Decl {
    Struct(syn::ItemStruct),
    Enum(syn::ItemEnum),
}
impl Decl {
    fn fields(&self) -> Vec<&syn::Field> {
        match self {
            Self::Struct(s) => s.fields.iter().collect(),
            Self::Enum(e) => e.variants.iter().flat_map(|v| v.fields.iter()).collect(),
        }
    }
    fn attributes(&self) -> &[syn::Attribute] {
        match self {
            Self::Struct(s) => &s.attrs,
            Self::Enum(e) => &e.attrs,
        }
    }
}
#[derive(Clone)]
struct Model {
    types: BTreeMap<String, (PathBuf, Decl)>,
    defaults: BTreeMap<(PathBuf, String), syn::Expr>,
    aliases: BTreeMap<String, String>,
    semantics: BTreeMap<String, String>,
    manual_defaults: BTreeSet<String>,
    manual_order: BTreeSet<String>,
    manual_drop: BTreeSet<String>,
    graph: bindings::Graph,
}
fn collect_aliases(items: &[Item], aliases: &mut Vec<(String, String)>) -> Result<(), String> {
    for item in items {
        match item {
            Item::Type(t)
                if ["ProposalId", "WorldTime", "ActionId", "LocationId"]
                    .contains(&t.ident.to_string().as_str()) =>
            {
                attrs(&t.attrs)?;
                if !t.generics.params.is_empty() {
                    return Err("generic wire alias".into());
                }
                let Type::Path(p) = &*t.ty else {
                    return Err("nonprimitive wire alias".into());
                };
                if p.qself.is_some() || p.path.segments.len() != 1 {
                    return Err("qualified wire alias".into());
                }
                let segment = p.path.segments.first().unwrap();
                let name = segment.ident.to_string();
                if !matches!(segment.arguments, PathArguments::None)
                    || !["u64", "String"].contains(&name.as_str())
                {
                    return Err("unreviewed wire alias target".into());
                }
                aliases.push((t.ident.to_string(), name));
            }
            Item::Use(u)
                if u.to_token_stream().to_string() == "use serde_json :: Value as JsonValue ;" =>
            {
                aliases.push(("JsonValue".into(), "serde_json::Value".into()));
            }
            Item::Use(u) if u.to_token_stream().to_string().contains("as JsonValue") => {
                return Err("unreviewed JsonValue import alias".into());
            }
            Item::Mod(m) => {
                if let Some((_, items)) = &m.content {
                    collect_aliases(items, aliases)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}
fn walk(p: &Path, v: &mut Vec<PathBuf>) -> Result<(), String> {
    for e in std::fs::read_dir(p).map_err(|e| e.to_string())? {
        let p = e.map_err(|e| e.to_string())?.path();
        if p.is_dir() {
            walk(&p, v)?
        } else if p.extension().is_some_and(|x| x == "rs") {
            v.push(p)
        }
    }
    Ok(())
}
impl Model {
    fn load(root: &Path) -> Result<Self, String> {
        let mut paths = Vec::new();
        for p in [
            "crates/oasis7_agent_api/src/world_action",
            "crates/oasis7_wasm_abi/src",
            "crates/oasis7_domain_types/src",
        ] {
            walk(&root.join(p), &mut paths)?;
        }
        for p in [
            "crates/oasis7_world_state/src/events.rs",
            "crates/oasis7_world_state/src/lib.rs",
            "crates/oasis7_agent_api/src/world_action.rs",
            "crates/oasis7_proto/src/gameplay_submission_origin.rs",
        ] {
            paths.push(root.join(p));
        }
        paths.sort();
        let mut out = Self {
            types: BTreeMap::new(),
            defaults: BTreeMap::new(),
            aliases: BTreeMap::new(),
            semantics: BTreeMap::new(),
            manual_defaults: BTreeSet::new(),
            manual_order: BTreeSet::new(),
            manual_drop: BTreeSet::new(),
            graph: bindings::Graph::load(root)?,
        };
        for p in paths {
            let rel = p.strip_prefix(root).unwrap().to_owned();
            let f = parse_rust_file(&std::fs::read_to_string(&p).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            let mut aliases = Vec::new();
            collect_aliases(&f.items, &mut aliases)?;
            for (name, target) in aliases {
                if out
                    .aliases
                    .insert(name.clone(), target.clone())
                    .is_some_and(|old| old != target)
                {
                    return Err(format!("ambiguous primitive alias {name}"));
                }
            }
            for item in f.items {
                let semantic_count = out.semantics.len();
                let semantic_item = item.clone();
                if rel
                    .file_name()
                    .and_then(|p| p.to_str())
                    .is_some_and(|p| p.starts_with("action_serialize") && !p.contains("test"))
                {
                    let key = match &item {
                        Item::Fn(f) => Some(format!(
                            "Action.Serialize.{}.fn.{}",
                            rel.display(),
                            f.sig.ident
                        )),
                        Item::Impl(i) => Some(format!(
                            "Action.Serialize.{}.impl.{}.{}",
                            rel.display(),
                            i.self_ty.to_token_stream(),
                            i.trait_
                                .as_ref()
                                .map(|(_, p, _)| p.to_token_stream().to_string())
                                .unwrap_or("inherent".into())
                        )),
                        Item::Struct(st) => Some(format!(
                            "Action.Serialize.{}.struct.{}",
                            rel.display(),
                            st.ident
                        )),
                        Item::Enum(en) => Some(format!(
                            "Action.Serialize.{}.enum.{}",
                            rel.display(),
                            en.ident
                        )),
                        _ => None,
                    };
                    if let Some(key) = key {
                        out.semantics
                            .insert(key, item.to_token_stream().to_string());
                    }
                }

                match item {
                    Item::Struct(st) if st.ident == "GeoPosRepr" => {
                        out.semantics
                            .insert("GeoPos.GeoPosRepr".into(), st.to_token_stream().to_string());
                    }
                    Item::Enum(en) if en.ident == "GeoCoordValue" => {
                        out.semantics.insert(
                            "GeoPos.GeoCoordValue".into(),
                            en.to_token_stream().to_string(),
                        );
                    }

                    Item::Struct(s) if matches!(s.vis, syn::Visibility::Public(_)) => {
                        let n = s.ident.to_string();
                        if n == "GeoPos" {
                            out.semantics.insert(
                                "GeoPos.declaration".into(),
                                s.to_token_stream().to_string(),
                            );
                        }

                        if out
                            .types
                            .insert(n.clone(), (rel.clone(), Decl::Struct(s)))
                            .is_some()
                        {
                            return Err(format!("ambiguous public type {n}"));
                        }
                    }
                    Item::Enum(e) if matches!(e.vis, syn::Visibility::Public(_)) => {
                        let n = e.ident.to_string();
                        if out
                            .types
                            .insert(n.clone(), (rel.clone(), Decl::Enum(e)))
                            .is_some()
                        {
                            return Err(format!("ambiguous public type {n}"));
                        }
                    }
                    Item::Fn(f) if f.sig.ident.to_string().starts_with("default_") => {
                        if let [syn::Stmt::Expr(e, None)] = f.block.stmts.as_slice() {
                            out.defaults
                                .insert((rel.clone(), f.sig.ident.to_string()), e.clone());
                        }
                    }
                    Item::Fn(f) if f.sig.ident == "unique_signatures" => {
                        out.semantics.insert(
                            "GovernanceAuthorizationV1.unique_signatures".into(),
                            f.to_token_stream().to_string(),
                        );
                    }
                    Item::Impl(i) => {
                        if let Type::Path(t) = &*i.self_ty {
                            let n = t.path.segments.last().unwrap().ident.to_string();
                            if n == "GeoPos"
                                && i.trait_.as_ref().is_some_and(|(_, p, _)| {
                                    p.segments.last().unwrap().ident == "Deserialize"
                                })
                            {
                                out.semantics.insert(
                                    "GeoPos.Deserialize".into(),
                                    i.to_token_stream().to_string(),
                                );
                            }
                            if n == "ModuleSchemaDeclarations" && i.trait_.is_none() {
                                out.semantics.insert(
                                    "ModuleSchemaDeclarations.is_empty".into(),
                                    i.to_token_stream().to_string(),
                                );
                            }
                            if n == "GeoCoordValue" && i.trait_.is_none() {
                                out.semantics.insert(
                                    "GeoPos.into_i64".into(),
                                    i.to_token_stream().to_string(),
                                );
                            }

                            if let Some((_, tr, _)) = &i.trait_ {
                                let name = tr.segments.last().unwrap().ident.to_string();
                                if name == "Default" {
                                    out.manual_defaults.insert(n.clone());
                                }
                                if ["Ord", "PartialOrd", "Eq", "PartialEq"].contains(&name.as_str())
                                {
                                    out.manual_order.insert(n.clone());
                                }
                                if name == "Drop" {
                                    out.manual_drop.insert(n.clone());
                                }
                                if n == "MaterialLedgerId"
                                    && ["Serialize", "Display"].contains(&name.as_str())
                                {
                                    out.semantics.insert(
                                        format!("{n}.{name}"),
                                        i.to_token_stream().to_string(),
                                    );
                                }
                            }

                            if i.trait_.as_ref().is_some_and(|(_, p, _)| {
                                p.segments.last().unwrap().ident == "Default"
                            }) && ["ModuleLimits", "GameplayContract"].contains(&n.as_str())
                            {
                                out.semantics.insert(
                                    format!("{n}.Default"),
                                    i.to_token_stream().to_string(),
                                );
                            }
                            if n == "MaterialLedgerId"
                                && i.trait_.as_ref().is_some_and(|(_, p, _)| {
                                    p.segments.last().unwrap().ident == "TryFrom"
                                })
                            {
                                out.semantics.insert(
                                    "MaterialLedgerId.TryFrom".into(),
                                    i.to_token_stream().to_string(),
                                );
                            }
                        }
                    }
                    _ => {}
                }
                if out.semantics.len() != semantic_count {
                    out.graph.pin_semantic_item(&rel, &semantic_item)?;
                }
            }
        }
        Ok(out)
    }
    fn name(&self, n: &str) -> Result<String, String> {
        Ok(match n {
            "Vec" | "Option" | "Box" | "String" | "bool" | "u8" | "u16" | "u32" | "u64" | "i8"
            | "i16" | "i32" | "i64" | "f32" | "f64" => n.into(),
            "BTreeMap" | "BTreeSet" => format!("std::collections::{n}"),
            "Value" => "serde_json::Value".into(),
            "JsonValue" | "ProposalId" | "WorldTime" | "ActionId" | "LocationId" => self
                .aliases
                .get(n)
                .cloned()
                .ok_or_else(|| format!("unclosed original alias {n}"))?,
            _ => {
                let (p, _) = self
                    .types
                    .get(n)
                    .ok_or_else(|| format!("unclosed type {n}"))?;
                let p = p.to_str().unwrap();
                if p.starts_with("crates/oasis7_world_state/") {
                    format!("crate::events::{n}")
                } else if p.starts_with("crates/oasis7_agent_api/")
                    || p.starts_with("crates/oasis7_domain_types/")
                {
                    format!("oasis7_agent_api::world_action::{n}")
                } else if p.starts_with("crates/oasis7_wasm_abi/") {
                    format!("oasis7_wasm_abi::{n}")
                } else if p.starts_with("crates/oasis7_proto/") {
                    format!("oasis7_proto::gameplay_submission_origin::{n}")
                } else {
                    return Err(format!("unclosed owner {p}"));
                }
            }
        })
    }
    fn ty(&self, t: &Type) -> Result<String, String> {
        match t {
            Type::Path(t) if t.qself.is_none() => {
                let p = t.path.segments.last().unwrap();
                let mut s = self.name(&p.ident.to_string())?;
                match &p.arguments {
                    PathArguments::None => {}
                    PathArguments::AngleBracketed(a) => {
                        let v = a
                            .args
                            .iter()
                            .map(|a| match a {
                                GenericArgument::Type(t) => self.ty(t),
                                _ => Err("non-type generic".into()),
                            })
                            .collect::<Result<Vec<_>, _>>()?;
                        s += &format!("<{}>", v.join(", "));
                    }
                    _ => return Err("unsupported type arguments".into()),
                }
                Ok(s)
            }
            Type::Array(a) => {
                let syn::Expr::Lit(l) = &a.len else {
                    return Err("nonliteral array length".into());
                };
                let syn::Lit::Int(n) = &l.lit else {
                    return Err("noninteger array length".into());
                };
                Ok(format!("[{}; {}]", self.ty(&a.elem)?, n.base10_digits()))
            }
            _ => Err(format!("unsupported type {}", t.to_token_stream())),
        }
    }
    fn ty_at(&self, file: &Path, t: &Type) -> Result<String, String> {
        let output = self.ty(t)?;
        self.graph.verify_type(file, t, &output)?;
        Ok(output)
    }
    fn closure(&self) -> Result<BTreeSet<String>, String> {
        let mut seen = BTreeSet::new();
        let mut todo = vec!["ActionEnvelope".to_string()];
        while let Some(n) = todo.pop() {
            if seen.contains(&n) {
                continue;
            }
            let (p, d) = self
                .types
                .get(&n)
                .ok_or_else(|| format!("missing root {n}"))?;
            seen.insert(n);
            for f in d.fields() {
                self.ty_at(p, &f.ty)?;
                for x in
                    f.ty.to_token_stream()
                        .to_string()
                        .split(|c: char| !c.is_alphanumeric() && c != '_')
                {
                    if self.types.contains_key(x) {
                        todo.push(x.to_string());
                    }
                }
            }
        }
        Ok(seen)
    }
    fn derived(d: &Decl, name: &str) -> bool {
        d.attributes()
            .iter()
            .filter(|a| a.path().is_ident("derive"))
            .any(|a| {
                a.parse_args_with(
                    syn::punctuated::Punctuated::<syn::Path, syn::Token![,]>::parse_terminated,
                )
                .is_ok_and(|ps| ps.iter().any(|p| p.is_ident(name)))
            })
    }
    fn default_type(&self, t: &Type) -> Result<(), String> {
        let Type::Path(t) = t else {
            return Err("unsupported default shape".into());
        };
        let n = t.path.segments.last().unwrap().ident.to_string();
        if [
            "Option", "Vec", "BTreeMap", "BTreeSet", "String", "bool", "u8", "u16", "u32", "u64",
            "i8", "i16", "i32", "i64", "f32", "f64",
        ]
        .contains(&n.as_str())
        {
            return Ok(());
        }
        if self.manual_defaults.contains(&n) {
            if ["ModuleLimits", "GameplayContract"].contains(&n.as_str()) {
                return Ok(());
            }
            return Err(format!("unreviewed manual Default {n}"));
        }
        let (_, d) = self
            .types
            .get(&n)
            .ok_or_else(|| format!("unclosed Default {n}"))?;
        if !Self::derived(d, "Default") {
            return Err(format!("Default not derived for {n}"));
        }
        match d {
            Decl::Struct(s) => {
                for f in &s.fields {
                    self.default_type(&f.ty)?;
                }
            }
            Decl::Enum(e) => {
                let v = e
                    .variants
                    .iter()
                    .find(|v| v.attrs.iter().any(|a| a.path().is_ident("default")))
                    .ok_or_else(|| format!("no default variant {n}"))?;
                if !matches!(v.fields, Fields::Unit) {
                    return Err(format!("allocating default variant {n}"));
                }
            }
        }
        Ok(())
    }
    fn order_type(&self, t: &Type) -> Result<(), String> {
        let Type::Path(t) = t else {
            return Err("unsupported ordered key shape".into());
        };
        let seg = t.path.segments.last().unwrap();
        let n = seg.ident.to_string();
        if [
            "String", "bool", "u8", "u16", "u32", "u64", "i8", "i16", "i32", "i64",
        ]
        .contains(&n.as_str())
        {
            return Ok(());
        }
        if ["Vec", "Option", "Box"].contains(&n.as_str()) {
            let PathArguments::AngleBracketed(a) = &seg.arguments else {
                return Err("key arguments".into());
            };
            for a in &a.args {
                let GenericArgument::Type(t) = a else {
                    return Err("key generic".into());
                };
                self.order_type(t)?;
            }
            return Ok(());
        }
        if self.manual_order.contains(&n) {
            return Err(format!("custom key ordering {n}"));
        }
        let (_, d) = self
            .types
            .get(&n)
            .ok_or_else(|| format!("unclosed ordering {n}"))?;
        if !Self::derived(d, "Ord") || !Self::derived(d, "Eq") {
            return Err(format!("unproved key ordering {n}"));
        }
        for f in d.fields() {
            self.order_type(&f.ty)?;
        }
        Ok(())
    }
    fn container_contracts(&self, t: &Type) -> Result<(), String> {
        match t {
            Type::Array(a) => self.container_contracts(&a.elem),
            Type::Path(p) => {
                let s = p.path.segments.last().unwrap();
                if let PathArguments::AngleBracketed(a) = &s.arguments {
                    if s.ident == "BTreeMap" || s.ident == "BTreeSet" {
                        let Some(GenericArgument::Type(k)) = a.args.first() else {
                            return Err("tree key".into());
                        };
                        self.order_type(k)?;
                    }
                    for x in &a.args {
                        if let GenericArgument::Type(t) = x {
                            self.container_contracts(t)?;
                        }
                    }
                }
                Ok(())
            }
            _ => Err("container contract shape".into()),
        }
    }
}
fn closed_model(root: &Path) -> Result<(Model, String), String> {
    let model = Model::load(root)?;
    // Resolve every generated outlet and field before checking the explicit
    // semantic contracts. A changed binding is never approved by regeneration.
    let source = model.generate()?;
    let mut closed = BTreeSet::new();
    for name in model.closure()? {
        let (path, _) = &model.types[&name];
        closed.insert(model.graph.definition(path, &name)?);
    }
    model.graph.audit_closed_effects(closed)?;
    Ok((model, source))
}

fn validate_semantic_contracts(root: &Path, model: &Model, inspect: bool) -> Result<(), String> {
    // Each manually implemented semantic node is pinned separately. Regeneration
    // may not silently accept changed custom/default semantics.
    let contracts = root.join("tools/action_seed_codegen/semantic_contracts.txt");
    let mut actual = model
        .semantics
        .iter()
        .map(|(n, s)| format!("{n} {}\n", blake3::hash(s.as_bytes()).to_hex()))
        .collect::<String>();
    actual += &format!("binding.closed_graph_v1 {}\n", model.graph.digest());
    if inspect {
        print!("{actual}");
        return Ok(());
    }
    let expected = std::fs::read_to_string(&contracts).map_err(|e| e.to_string())?;
    if actual != expected {
        return Err("custom/default semantic contract changed; review and update explicit adapters before regeneration".into());
    }
    Ok(())
}

fn run() -> Result<(), String> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.iter().any(|a| {
        a.starts_with("--")
            && !["--check", "--inspect-contracts", "--inspect-graph"].contains(&a.as_str())
    }) {
        return Err("unknown generator option".into());
    }
    let root = args
        .iter()
        .find(|a| !a.starts_with("--"))
        .map(PathBuf::from)
        .unwrap_or(std::env::current_dir().map_err(|e| e.to_string())?);
    if args.iter().any(|a| a == "--inspect-graph") {
        print!("{}", closed_model(&root)?.0.graph.inspect());
        return Ok(());
    }
    produce(
        &root,
        args.iter().any(|a| a == "--check"),
        args.iter().any(|a| a == "--inspect-contracts"),
    )
}
#[cfg(test)]
mod tests;

#[cfg(not(test))]
pub(crate) fn parse_rust_file(source: &str) -> Result<syn::File, syn::Error> {
    syn::parse_file(source)
}

#[cfg(test)]
type ContentKey = ([u8; 32], usize);

#[cfg(test)]
pub(crate) fn parse_rust_file(source: &str) -> Result<syn::File, syn::Error> {
    use std::cell::RefCell;
    use std::collections::HashMap;
    thread_local! {
        static CACHE: RefCell<HashMap<ContentKey, syn::File>> = RefCell::new(HashMap::new());
    }
    let key = (*blake3::hash(source.as_bytes()).as_bytes(), source.len());
    if let Some(parsed) = CACHE.with(|cache| cache.borrow().get(&key).cloned()) {
        return Ok(parsed);
    }
    let parsed = syn::parse_file(source)?;
    CACHE.with(|cache| {
        cache.borrow_mut().insert(key, parsed.clone());
    });
    Ok(parsed)
}

#[cfg(not(test))]
pub(crate) fn parse_toml_value(source: &str) -> Result<toml::Value, toml::de::Error> {
    toml::from_str(source)
}

#[cfg(test)]
pub(crate) fn parse_toml_value(source: &str) -> Result<toml::Value, toml::de::Error> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    type TomlCache = HashMap<ContentKey, toml::Value>;
    static CACHE: OnceLock<Mutex<TomlCache>> = OnceLock::new();
    let key = (*blake3::hash(source.as_bytes()).as_bytes(), source.len());
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(parsed) = cache.lock().unwrap().get(&key) {
        return Ok(parsed.clone());
    }
    let parsed: toml::Value = toml::from_str(source)?;
    cache.lock().unwrap().insert(key, parsed.clone());
    Ok(parsed)
}

fn main() {
    if let Err(e) = run() {
        eprintln!("action-seed-codegen: {e}");
        std::process::exit(1)
    }
}

#[cfg(test)]
mod effect_tests;

#[cfg(test)]
mod method_scope_tests;
