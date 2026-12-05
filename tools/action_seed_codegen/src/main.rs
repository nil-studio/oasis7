//! Generate the one Action DATA decoder from its existing Rust declarations.
//! This tool does not define a second persistence schema.
use quote::ToTokens;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
use syn::{Fields, GenericArgument, Item, PathArguments, Type};
mod bindings;
mod fixtures;
mod model_fields;

#[derive(Default, Clone, PartialEq, Eq)]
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
    flatten: bool,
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
                        "String::is_empty",
                        "BTreeMap::is_empty",
                        "BTreeSet::is_empty",
                        "is_legacy_claim_contract_version",
                    ]
                    .contains(&value.as_str())
                    {
                        return Err(m.error(format!("unreviewed skip predicate {value}")));
                    }
                    out.skip = true;
                    out.predicate = Some(value);
                }
                "deny_unknown_fields" => out.deny_unknown = true,
                "flatten" => out.flatten = true,
                _ => {
                    return Err(m.error(format!(
                        "unsupported serde semantics {key}: explicit decoder contract required"
                    )));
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
            Item::Type(t) if t.ident == "PatchPath" => {
                attrs(&t.attrs)?;
                if !t.generics.params.is_empty()
                    || t.ty.to_token_stream().to_string() != "Vec < String >"
                {
                    return Err("unreviewed PatchPath alias target".into());
                }
                aliases.push((t.ident.to_string(), "crate::types::PatchPath".into()));
            }
            Item::Type(t)
                if [
                    "ProposalId",
                    "WorldTime",
                    "WorldEventId",
                    "ActionId",
                    "LocationId",
                ]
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
            "crates/oasis7_agent_api/src/game",
            "crates/oasis7_world_state/src/events/domain_event/serialization",
            "crates/oasis7_world_state/src/events/domain_event/behavior",
            "crates/oasis7_wasm_abi/src",
            "crates/oasis7_domain_types/src",
        ] {
            walk(&root.join(p), &mut paths)?;
        }
        for p in [
            "crates/oasis7_agent_api/src/provider.rs",
            "crates/oasis7_agent_api/src/world_quote/authority.rs",
            "crates/oasis7_agent_api/src/game.rs",
            "crates/oasis7_world_state/src/events/domain_event/serialization.rs",
            "crates/oasis7_world_state/src/events/domain_event/behavior.rs",
            "crates/oasis7_client_api/src/safe_alternative.rs",
            "crates/oasis7_formal_protocol/src/controlled_authority/formal/types.rs",
            "crates/oasis7_world_state/src/task_terminal_v2.rs",
            "crates/oasis7_client_api/src/world_service.rs",
            "crates/oasis7_client_api/src/world_service_wire.rs",
            "crates/oasis7_world_state/src/events.rs",
            "crates/oasis7_world_state/src/events/domain_event.rs",
            "crates/oasis7_world_state/src/events/domain_event_rejections.rs",
            "crates/oasis7_world_state/src/world_event.rs",
            "crates/oasis7_world_state/src/service_admission/participant.rs",
            "crates/oasis7_world_state/src/service_admission/participant_policy.rs",
            "crates/oasis7_world_state/src/governance.rs",
            "crates/oasis7_world_state/src/manifest.rs",
            "crates/oasis7_world_state/src/modules.rs",
            "crates/oasis7_world_state/src/policy.rs",
            "crates/oasis7_world_state/src/rules.rs",
            "crates/oasis7_world_state/src/snapshot.rs",
            "crates/oasis7_world_state/src/state.rs",
            "crates/oasis7_world_state/src/state/industry_state.rs",
            "crates/oasis7_world_state/src/agent_cell.rs",
            "crates/oasis7_world_state/src/agent_state.rs",
            "crates/oasis7_world_state/src/gameplay_state.rs",
            "crates/oasis7_world_state/src/main_token.rs",
            "crates/oasis7_world_state/src/reward_asset.rs",
            "crates/oasis7_world_state/src/effect.rs",
            "crates/oasis7_world_state/src/capability_authorization.rs",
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
            let f = syn::parse_file(&std::fs::read_to_string(&p).map_err(|e| e.to_string())?)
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
                let semantic_family = if rel
                    .starts_with("crates/oasis7_world_state/src/events/domain_event/behavior")
                    || rel
                        == Path::new(
                            "crates/oasis7_world_state/src/events/domain_event/behavior.rs",
                        ) {
                    Some("DomainEventBehavior")
                } else if rel
                    .starts_with("crates/oasis7_world_state/src/events/domain_event/serialization")
                    || rel
                        == Path::new(
                            "crates/oasis7_world_state/src/events/domain_event/serialization.rs",
                        )
                {
                    Some("DomainEvent")
                } else if rel
                    .file_name()
                    .and_then(|p| p.to_str())
                    .is_some_and(|p| p.starts_with("action_serialize") && !p.contains("test"))
                {
                    Some("Action")
                } else {
                    None
                };
                if let Some(semantic_family) = semantic_family {
                    let key = match &item {
                        Item::Fn(f)
                            if semantic_family == "DomainEventBehavior" && f.sig.ident == "fmt" =>
                        {
                            None
                        }
                        Item::Impl(i)
                            if semantic_family == "DomainEventBehavior"
                                && i.trait_.as_ref().is_some_and(|(_, path, _)| {
                                    path.segments.last().is_some_and(|s| s.ident == "Debug")
                                }) =>
                        {
                            None
                        }
                        Item::Fn(f) => Some(format!(
                            "{semantic_family}.Serialize.{}.fn.{}",
                            rel.display(),
                            f.sig.ident
                        )),
                        Item::Impl(i) => Some(format!(
                            "{semantic_family}.Serialize.{}.impl.{}.{}",
                            rel.display(),
                            i.self_ty.to_token_stream(),
                            i.trait_
                                .as_ref()
                                .map(|(_, p, _)| p.to_token_stream().to_string())
                                .unwrap_or("inherent".into())
                        )),
                        Item::Struct(st) => Some(format!(
                            "{semantic_family}.Serialize.{}.struct.{}",
                            rel.display(),
                            st.ident
                        )),
                        Item::Enum(en) => Some(format!(
                            "{semantic_family}.Serialize.{}.enum.{}",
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
                    Item::Fn(f) if f.sig.ident == "required_stop_intent" => {
                        out.semantics.insert(
                            "GameTaskCloseConditionsV2.required_stop_intent".into(),
                            f.to_token_stream().to_string(),
                        );
                    }
                    Item::Fn(f) if f.sig.ident == "is_legacy_claim_contract_version" => {
                        out.semantics.insert(
                            "DomainEvent.is_legacy_claim_contract_version".into(),
                            f.to_token_stream().to_string(),
                        );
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
                            if i.trait_.is_none()
                                && [
                                    "MaterialStack",
                                    "ProductValidationDecision",
                                    "MaterialLedgerId",
                                ]
                                .contains(&n.as_str())
                            {
                                for item in &i.items {
                                    if let syn::ImplItem::Fn(method) = item {
                                        let method_name = method.sig.ident.to_string();
                                        if [
                                            ("MaterialStack", "new"),
                                            ("ProductValidationDecision", "rejected"),
                                            ("MaterialLedgerId", "world"),
                                        ]
                                        .contains(&(n.as_str(), method_name.as_str()))
                                        {
                                            out.semantics.insert(
                                                format!("{n}.{method_name}"),
                                                method.to_token_stream().to_string(),
                                            );
                                        }
                                    }
                                }
                            }
                            if n == "DomainEvent"
                                && i.trait_
                                    .as_ref()
                                    .is_some_and(|(_, path, _)| path.is_ident("PartialEq"))
                            {
                                out.semantics.insert(
                                    "DomainEvent.PartialEq".into(),
                                    i.to_token_stream().to_string(),
                                );
                            }
                            if n == "DecimalU64"
                                && rel == Path::new("crates/oasis7_agent_api/src/game.rs")
                                && let Some((_, tr, _)) = &i.trait_
                            {
                                let name = tr.segments.last().unwrap().ident.to_string();
                                if ["Serialize", "Deserialize"].contains(&name.as_str()) {
                                    out.semantics.insert(
                                        format!("DecimalU64.{name}"),
                                        i.to_token_stream().to_string(),
                                    );
                                }
                            }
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
            "Vec" | "Option" | "Box" | "String" | "bool" | "u8" | "u16" | "u32" | "u64"
            | "usize" | "i8" | "i16" | "i32" | "i64" | "f32" | "f64" => n.into(),
            "T" => "T".into(),
            "BTreeMap" | "BTreeSet" => format!("std::collections::{n}"),
            "Value" => "serde_json::Value".into(),
            "PatchPath" | "JsonValue" | "ProposalId" | "WorldTime" | "WorldEventId"
            | "ActionId" | "LocationId" => self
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
                if [
                    "crates/oasis7_world_state/src/events/domain_event.rs",
                    "crates/oasis7_world_state/src/events/domain_event_rejections.rs",
                ]
                .contains(&p)
                {
                    format!("crate::events::{n}")
                } else if p == "crates/oasis7_world_state/src/effect.rs" {
                    format!("crate::effect::{n}")
                } else if p == "crates/oasis7_world_state/src/capability_authorization.rs" {
                    format!("crate::capability_authorization::{n}")
                } else if p == "crates/oasis7_world_state/src/state/industry_state.rs" {
                    format!("crate::state::{n}")
                } else if let Some(file) = p.strip_prefix("crates/oasis7_world_state/src/") {
                    let module = file
                        .strip_suffix(".rs")
                        .ok_or("unsupported WorldState owner")?;
                    if module == "lib" {
                        format!("crate::{n}")
                    } else {
                        format!("crate::{}::{n}", module.replace('/', "::"))
                    }
                } else if p == "crates/oasis7_client_api/src/safe_alternative.rs" {
                    format!("oasis7_client_api::safe_alternative::{n}")
                } else if p.starts_with("crates/oasis7_client_api/src/world_service") {
                    format!("crate::service_admission::{n}")
                } else if p.starts_with("crates/oasis7_agent_api/src/world_quote/") {
                    format!("oasis7_agent_api::world_quote::{n}")
                } else if p == "crates/oasis7_agent_api/src/provider.rs" {
                    format!("oasis7_agent_api::{n}")
                } else if p.starts_with("crates/oasis7_agent_api/src/game/")
                    || p == "crates/oasis7_agent_api/src/game.rs"
                {
                    format!("oasis7_agent_api::game::{n}")
                } else if p.starts_with("crates/oasis7_agent_api/")
                    || p.starts_with("crates/oasis7_domain_types/")
                {
                    format!("oasis7_agent_api::world_action::{n}")
                } else if p.starts_with("crates/oasis7_wasm_abi/") {
                    format!("oasis7_wasm_abi::{n}")
                } else if p
                    == "crates/oasis7_formal_protocol/src/controlled_authority/formal/types.rs"
                {
                    format!("oasis7_formal_protocol::controlled_authority::formal::types::{n}")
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
        if t.to_token_stream().to_string() == "T"
            && file == Path::new("crates/oasis7_client_api/src/world_service.rs")
        {
            if !self.generic_struct("SignedReadRequest")? {
                return Err("unbound generic wrapper parameter".into());
            }
        } else {
            self.graph.verify_type(file, t, &output)?;
        }
        Ok(output)
    }
    // The original generic wrapper is closed to exactly one unconstrained
    // type parameter. Its concrete arguments still participate in the caller
    // field's identity verification and source closure.
    fn generic_struct(&self, name: &str) -> Result<bool, String> {
        let (file, declaration) = &self.types[name];
        let Decl::Struct(st) = declaration else {
            return Ok(false);
        };
        if st.generics.params.is_empty() && st.generics.where_clause.is_none() {
            return Ok(false);
        }
        if name != "SignedReadRequest"
            || file != Path::new("crates/oasis7_client_api/src/world_service.rs")
            || st.generics.to_token_stream().to_string() != "< T >"
        {
            return Err(format!("unreviewed generic declaration {name}"));
        }
        Ok(true)
    }
    fn closure(&self) -> Result<BTreeSet<String>, String> {
        self.closure_from(&[
            "ActionEnvelope",
            "EffectIntent",
            "CapabilityEffectReceiptLink",
            "WorldEvent",
        ])
    }
    fn closure_from(&self, roots: &[&str]) -> Result<BTreeSet<String>, String> {
        let mut seen = BTreeSet::new();
        let mut todo = roots.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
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
    fn source_closure(&self) -> Result<BTreeSet<String>, String> {
        let mut closure = self.closure()?;
        closure.extend(self.closure_from(&["CapabilityGrantV2"])?);
        Ok(closure)
    }
    fn generate_grant_json(&self) -> Result<String, String> {
        let closure = self.closure_from(&["CapabilityGrantV2"])?;
        for name in &closure {
            let (_, declaration) = &self.types[name];
            let a = attrs(declaration.attributes())?;
            // The JSON reader preserves these declarations' unknown-field
            // policy. A future stricter schema needs an explicit adapter.
            if a.deny_unknown
                || matches!(declaration, Decl::Enum(_)) && (a.tag.is_none() || a.content.is_some())
            {
                return Err(format!("unreviewed Grant JSON representation {name}"));
            }
            for field in declaration.fields() {
                let field_attrs = site_attrs(&field.attrs, Site::Field)?;
                if self.ty(&field.ty)?.starts_with("Option<") && field_attrs.default.is_none() {
                    return Err(format!("unreviewed Grant JSON sequence default {name}"));
                }
            }
        }
        self.generate_types(closure)
    }
    fn generate(&self) -> Result<String, String> {
        self.generate_types(self.closure()?)
    }
    fn generate_types(&self, closure: BTreeSet<String>) -> Result<String, String> {
        let mut s = String::from(
            "// Generated by tools/action_seed_codegen; do not edit.\n// Original declarations remain the sole wire ABI.\nuse super::*;\n\n",
        );
        for n in closure {
            let (p, d) = &self.types[&n];
            self.graph.verify_export(p, &n, &self.name(&n)?)?;
            self.graph.verify_derives(p, d.attributes())?;
            let a = site_attrs(
                d.attributes(),
                match d {
                    Decl::Struct(_) => Site::Struct,
                    Decl::Enum(_) => Site::Enum(&n),
                },
            )?;
            if !["GeoPos", "DecimalU64"].contains(&n.as_str()) && !Self::derived(d, "Deserialize") {
                return Err(format!("unreviewed manual Deserialize {n}"));
            }
            if !["Action", "MaterialLedgerId", "DecimalU64", "DomainEvent"].contains(&n.as_str())
                && !Self::derived(d, "Serialize")
            {
                return Err(format!("unreviewed manual Serialize {n}"));
            }
            if self.manual_drop.contains(&n) {
                return Err(format!("unreviewed Drop {n}"));
            }
            if n == "DecimalU64" {
                let Decl::Struct(st) = d else {
                    return Err("decimal representation changed".into());
                };
                if p != Path::new("crates/oasis7_agent_api/src/game.rs")
                    || !matches!(&st.fields, Fields::Unnamed(fields) if fields.unnamed.len() == 1 && fields.unnamed[0].ty.to_token_stream().to_string() == "u64")
                {
                    return Err("decimal representation changed".into());
                }
                continue;
            }
            if n == "MaterialLedgerId" {
                if a.try_from.as_deref() != Some("String") {
                    return Err("ledger wire changed".into());
                }
                continue;
            }
            if a.try_from.is_some() {
                return Err(format!("unreviewed try_from {n}"));
            }
            s += &format!("// Source: {} :: {n}\n", p.display());
            match d {
                Decl::Struct(st) => {
                    if !matches!(st.fields, Fields::Named(_)) {
                        return Err(format!("unsupported struct shape {n}"));
                    }
                    let flattened = st
                        .fields
                        .iter()
                        .filter(|f| attrs(&f.attrs).is_ok_and(|a| a.flatten))
                        .collect::<Vec<_>>();
                    if !flattened.is_empty() {
                        if n != "ModuleEvent"
                            || p != Path::new("crates/oasis7_wasm_abi/src/lib.rs")
                            || flattened.len() != 1
                            || st.fields.len() != 2
                        {
                            return Err(format!("unreviewed flattened declaration {n}"));
                        }
                        let flat = flattened[0];
                        if site_attrs(&flat.attrs, Site::Field)?
                            != (Attrs {
                                flatten: true,
                                ..Attrs::default()
                            })
                        {
                            return Err(format!("unreviewed flattened field semantics {n}"));
                        }
                        let ordinary = st
                            .fields
                            .iter()
                            .find(|f| !attrs(&f.attrs).unwrap().flatten)
                            .unwrap();
                        let Type::Path(path) = &flat.ty else {
                            return Err("flattened type shape".into());
                        };
                        let child = path.path.segments.last().unwrap().ident.to_string();
                        let Some((_, Decl::Enum(child_decl))) = self.types.get(&child) else {
                            return Err("flattened child is not an enum".into());
                        };
                        let child_attrs = attrs(&child_decl.attrs)?;
                        let (Some(tag), Some(content)) = (child_attrs.tag, child_attrs.content)
                        else {
                            return Err("flattened enum is not adjacent".into());
                        };
                        let flat_type = self.ty_at(p, &flat.ty)?;
                        let flat_name = flat.ident.as_ref().unwrap();
                        s += &format!(
                            "decode_flattened_struct!({}, roundtrip_{} {{\n",
                            self.name(&n)?,
                            rename(&n, Some("snake_case"))
                        );
                        s += &self.field(p, ordinary, 4)?;
                        s += &format!(
                            "    {flat_name}: ({flat_type}, {tag:?}, {content:?})\n}});\n\n"
                        );
                        continue;
                    }
                    if self.generic_struct(&n)? {
                        s += &format!("decode_generic_struct!({}, T {{\n", self.name(&n)?);
                    } else {
                        s += &format!(
                            "decode_struct!({}, roundtrip_{} {{\n",
                            self.name(&n)?,
                            rename(&n, Some("snake_case"))
                        );
                    }
                    for f in &st.fields {
                        s += &self.field(p, f, 4)?;
                    }
                    s += "});\n\n";
                }
                Decl::Enum(en) => {
                    let kind = if a.tag.is_some() {
                        if a.content.is_some() {
                            "adjacent"
                        } else {
                            "internal"
                        }
                    } else {
                        "external"
                    };
                    s += &format!(
                        "decode_enum!({}, roundtrip_{}, {kind}, {:?}, {:?}, {{\n",
                        self.name(&n)?,
                        rename(&n, Some("snake_case")),
                        a.tag.as_deref().unwrap_or(""),
                        a.content.as_deref().unwrap_or("")
                    );
                    for v in &en.variants {
                        let va = site_attrs(&v.attrs, Site::Variant)?;
                        let ident = v.ident.to_string();
                        let wire = va
                            .rename
                            .unwrap_or_else(|| rename(&ident, a.rename_all.as_deref()));
                        if wire.len() > 128 {
                            return Err("enum tag exceeds admitted identifier workspace".into());
                        }
                        match &v.fields {
                            Fields::Unit => s += &format!("    {wire:?} => {ident},\n"),
                            Fields::Named(fs) => {
                                s += &format!("    {wire:?} => {ident} {{\n");
                                for f in &fs.named {
                                    s += &self.field(p, f, 8)?;
                                }
                                s += "    },\n";
                            }
                            Fields::Unnamed(fields) if fields.unnamed.len() == 1 => {
                                if kind == "internal" {
                                    return Err(format!(
                                        "internal newtype {n} needs reviewed adapter"
                                    ));
                                }
                                let field = &fields.unnamed[0];
                                if !field.attrs.is_empty() {
                                    return Err(format!("newtype field attributes {n}"));
                                }
                                self.container_contracts(&field.ty)?;
                                let ty = self.ty_at(p, &field.ty)?;
                                s += &format!("    {wire:?} => {ident} ({ty}),\n");
                            }
                            _ => return Err(format!("tuple enum {n} needs reviewed adapter")),
                        }
                    }
                    s += "});\n\n";
                }
            }
        }
        Ok(s)
    }
}
fn rename(s: &str, rule: Option<&str>) -> String {
    match rule {
        None => s.into(),
        Some("snake_case") => {
            let mut o = String::new();
            for (i, c) in s.chars().enumerate() {
                if i > 0 && c.is_uppercase() {
                    o.push('_')
                }
                o.push(c.to_ascii_lowercase())
            }
            o
        }
        Some(x) => panic!("unsupported rename_all {x}"),
    }
}
fn save_generated(path: &Path, source: &str, check: bool) -> Result<(), String> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut formatter = Command::new("rustfmt")
        .args(["--edition", "2024", "--emit", "stdout"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    formatter
        .stdin
        .take()
        .unwrap()
        .write_all(source.as_bytes())
        .map_err(|e| e.to_string())?;
    let result = formatter.wait_with_output().map_err(|e| e.to_string())?;
    if !result.status.success() {
        return Err(String::from_utf8_lossy(&result.stderr).into_owned());
    }
    let output = String::from_utf8(result.stdout).map_err(|e| e.to_string())?;
    if check {
        if std::fs::read_to_string(path).map_err(|e| e.to_string())? != output {
            return Err(format!(
                "generated Action decoder is stale: {}",
                path.display()
            ));
        }
    } else {
        std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::write(path, output).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn closed_model(root: &Path) -> Result<(Model, String), String> {
    let model = Model::load(root)?;
    // Resolve every generated outlet and field before checking the explicit
    // semantic contracts. A changed binding is never approved by regeneration.
    let source = model.generate()?;
    model.generate_grant_json()?;
    let mut closed = BTreeSet::new();
    for name in model.source_closure()? {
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

fn produce(root: &Path, check: bool, inspect: bool) -> Result<(), String> {
    let (model, source) = closed_model(root)?;
    validate_semantic_contracts(root, &model, inspect)?;
    if inspect {
        return Ok(());
    }
    let mut manifest =
        String::from("# Type\tSource declaration\tBLAKE3 of normalized declaration AST\n");
    for name in model.source_closure()? {
        let (path, decl) = &model.types[&name];
        let ast = match decl {
            Decl::Struct(s) => s.to_token_stream(),
            Decl::Enum(e) => e.to_token_stream(),
        }
        .to_string();
        manifest += &format!(
            "{name}\t{}\t{}\n",
            path.display(),
            blake3::hash(ast.as_bytes()).to_hex()
        );
    }
    let manifest_path = root.join("tools/action_seed_codegen/source_declarations.tsv");
    if check {
        if std::fs::read_to_string(&manifest_path).map_err(|e| e.to_string())? != manifest {
            return Err("Action declaration manifest is stale".into());
        }
    } else {
        std::fs::write(&manifest_path, manifest).map_err(|e| e.to_string())?;
    }
    let header = "// Generated by tools/action_seed_codegen; do not edit.\nuse super::*;\n\n";
    let mut groups: BTreeMap<&str, String> = BTreeMap::new();
    for block in source.split("// Source: ").skip(1) {
        let path = block.lines().next().ok_or("missing generated source")?;
        let group = if path.contains("/action.rs ::") {
            "actions"
        } else if path.starts_with("crates/oasis7_wasm_abi/") {
            "wasm"
        } else if [
            "world_rule",
            "industrial_work_command",
            "recipe_substitution",
            "ordinary_starter",
        ]
        .iter()
        .any(|n| path.contains(n))
        {
            "commands"
        } else {
            "support"
        };
        let text = groups.entry(group).or_insert_with(|| header.to_owned());
        text.push_str("// Source: ");
        text.push_str(block);
    }
    let mut index = header.to_owned();
    let directory = root.join("crates/oasis7_world_state/src/action_reader");
    for (group, source) in groups {
        index += &format!("#[path = \"generated_{group}.rs\"]\nmod {group};\n");
        save_generated(
            &directory.join(format!("generated_{group}.rs")),
            &source,
            check,
        )?;
    }
    save_generated(&directory.join("generated.rs"), &index, check)?;
    save_generated(
        &root.join("crates/oasis7_world_state/src/grant_json_generated.rs"),
        &model.generate_grant_json()?,
        check,
    )?;
    let fixture_directory =
        root.join("tools/action_seed_codegen/tests/fixtures/json_features/src/constructions");
    let mut fixture_index =
        String::from("// Generated by tools/action_seed_codegen; do not edit.\n");
    for (group, source) in model.generate_fixtures()? {
        fixture_index += &format!("#[path = \"{group}.rs\"]\nmod {group};\n");
        save_generated(
            &fixture_directory.join(format!("{group}.rs")),
            &source,
            check,
        )?;
    }
    save_generated(
        &fixture_directory.join("generated.rs"),
        &fixture_index,
        check,
    )?;
    println!(
        "Action decoder generation complete: {} closed types",
        model.closure()?.len()
    );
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
