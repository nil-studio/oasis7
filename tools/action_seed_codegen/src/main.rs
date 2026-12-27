//! Generate the one Action DATA decoder from its existing Rust declarations.
//! This tool does not define a second persistence schema.
use quote::ToTokens;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
use syn::{Fields, GenericArgument, Item, PathArguments, Type};
mod action_json_profile;
mod action_labels_gen;
mod action_serialize_gen;
mod bindings;
mod bounded_debug;
mod emitter;
mod fixtures;
mod industrial_profile;
mod key_backend;
mod legacy_correlation_seed;
mod model_fields;
mod owned_graph;
mod prepare_profile;
mod registration;
mod rule_json;
mod shared_bridge;
mod shared_seed;
mod wire_profile;

use emitter::produce;

mod serde_attrs;
use serde_attrs::{Attrs, Site, attrs, site_attrs, site_attrs_with_predicate};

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
    manual_clone: BTreeSet<String>,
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
        #[cfg(test)]
        {
            use std::cell::RefCell;
            thread_local! {
                static WORKSPACE_MODEL: RefCell<Option<(PathBuf, Model)>> = const { RefCell::new(None) };
            }
            let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .parent()
                .unwrap();
            if root == workspace_root {
                if let Some(cached) = WORKSPACE_MODEL.with(|slot| {
                    slot.borrow()
                        .as_ref()
                        .filter(|(cached_root, _)| cached_root == root)
                        .map(|(_, model)| model.clone())
                }) {
                    return Ok(cached);
                }
                let loaded = Self::load_uncached(root)?;
                WORKSPACE_MODEL.with(|slot| {
                    *slot.borrow_mut() = Some((root.to_owned(), loaded.clone()));
                });
                return Ok(loaded);
            }
        }
        Self::load_uncached(root)
    }

    fn load_for_owned_graph(root: &Path) -> Result<Self, String> {
        #[cfg(test)]
        {
            use std::cell::RefCell;
            thread_local! {
                static WORKSPACE_OWNED_GRAPH_MODEL: RefCell<Option<(PathBuf, Model)>> =
                    const { RefCell::new(None) };
            }
            let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .parent()
                .unwrap();
            if root == workspace_root {
                if let Some(cached) = WORKSPACE_OWNED_GRAPH_MODEL.with(|slot| {
                    slot.borrow()
                        .as_ref()
                        .filter(|(cached_root, _)| cached_root == root)
                        .map(|(_, model)| model.clone())
                }) {
                    return Ok(cached);
                }
                let loaded = Self::load_for_owned_graph_uncached(root)?;
                WORKSPACE_OWNED_GRAPH_MODEL.with(|slot| {
                    *slot.borrow_mut() = Some((root.to_owned(), loaded.clone()));
                });
                return Ok(loaded);
            }
        }
        Self::load_for_owned_graph_uncached(root)
    }

    fn load_for_owned_graph_uncached(root: &Path) -> Result<Self, String> {
        let mut model = Self::load(root)?;
        for path in [
            "crates/oasis7_world_state_records/src/agent_claims.rs",
            "crates/oasis7_world_state_owned_graph/src/state/module_admission_freeze.rs",
            "crates/oasis7_world_state_owned_graph/src/world_rules/industrial.rs",
        ] {
            let relative = Path::new(path);
            let source = std::fs::read_to_string(root.join(relative)).map_err(|e| e.to_string())?;
            model.absorb_model_file(relative, extract_model_file(relative, &source)?)?;
        }
        Ok(model)
    }

    fn load_uncached(root: &Path) -> Result<Self, String> {
        let mut paths = Vec::new();
        for p in [
            "crates/oasis7_agent_api/src/world_action",
            "crates/oasis7_agent_api/src/game",
            "crates/oasis7_world_state_records/src/events/domain_event/serialization",
            "crates/oasis7_world_state_records/src/events/domain_event/behavior",
            "crates/oasis7_wasm_abi/src",
            "crates/oasis7_domain_types/src",
        ] {
            walk(&root.join(p), &mut paths)?;
        }
        for p in [
            "crates/oasis7_agent_api/src/economy.rs",
            "crates/oasis7_agent_api/src/provider.rs",
            "crates/oasis7_agent_api/src/recipe_substitution.rs",
            "crates/oasis7_agent_api/src/world_quote/authority.rs",
            "crates/oasis7_agent_api/src/game.rs",
            "crates/oasis7_world_state_records/src/events/domain_event/serialization.rs",
            "crates/oasis7_world_state_records/src/events/domain_event/behavior.rs",
            "crates/oasis7_client_api/src/safe_alternative.rs",
            "crates/oasis7_formal_protocol/src/controlled_authority/formal/types.rs",
            "crates/oasis7_world_state_records/src/task_terminal_v2.rs",
            "crates/oasis7_client_api/src/world_service.rs",
            "crates/oasis7_client_api/src/world_service_wire.rs",
            "crates/oasis7_world_state_records/src/events.rs",
            "crates/oasis7_world_state_records/src/events/domain_event.rs",
            "crates/oasis7_world_state_records/src/events/domain_event_rejections.rs",
            "crates/oasis7_world_state_records/src/world_event.rs",
            "crates/oasis7_world_state_records/src/service_admission/participant.rs",
            "crates/oasis7_world_state_records/src/service_admission/participant_policy.rs",
            "crates/oasis7_world_state_records/src/governance.rs",
            "crates/oasis7_world_state_records/src/manifest.rs",
            "crates/oasis7_world_state_records/src/modules.rs",
            "crates/oasis7_world_state_records/src/policy.rs",
            "crates/oasis7_world_state_records/src/rules.rs",
            "crates/oasis7_world_state_records/src/rollback_records.rs",
            "crates/oasis7_world_state_records/src/industry_records.rs",
            "crates/oasis7_world_state/src/snapshot.rs",
            "crates/oasis7_world_state/src/state.rs",
            "crates/oasis7_world_state_owned_graph/src/state.rs",
            "crates/oasis7_world_state/src/state/industry_state.rs",
            "crates/oasis7_world_state_records/src/agent_cell.rs",
            "crates/oasis7_world_state_records/src/agent_state.rs",
            "crates/oasis7_world_state_records/src/gameplay_state.rs",
            "crates/oasis7_world_state_records/src/main_token.rs",
            "crates/oasis7_world_state_records/src/reward_asset.rs",
            "crates/oasis7_world_state_records/src/effect.rs",
            "crates/oasis7_world_state_records/src/capability_authorization.rs",
            "crates/oasis7_world_state_owned_graph/src/lib.rs",
            "crates/oasis7_world_state_records/src/lib.rs",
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
            manual_clone: BTreeSet::new(),
            graph: bindings::Graph::load(root)?,
        };
        for p in paths {
            let rel = p.strip_prefix(root).unwrap().to_owned();
            let source = std::fs::read_to_string(&p).map_err(|e| e.to_string())?;
            let extracted = extract_model_file(&rel, &source)?;
            out.absorb_model_file(&rel, extracted)?;
        }
        Ok(out)
    }
    fn absorb_model_file(
        &mut self,
        rel: &Path,
        extracted: ExtractedModelFile,
    ) -> Result<(), String> {
        for (name, target) in extracted.aliases {
            if self
                .aliases
                .insert(name.clone(), target.clone())
                .is_some_and(|old| old != target)
            {
                return Err(format!("ambiguous primitive alias {name}"));
            }
        }
        for (n, decl) in extracted.types {
            if self
                .types
                .insert(n.clone(), (rel.to_owned(), decl))
                .is_some()
            {
                return Err(format!("ambiguous public type {n}"));
            }
        }
        for (name, expr) in extracted.defaults {
            self.defaults.insert((rel.to_owned(), name), expr);
        }
        self.manual_defaults.extend(extracted.manual_defaults);
        self.manual_order.extend(extracted.manual_order);
        self.manual_drop.extend(extracted.manual_drop);
        self.manual_clone.extend(extracted.manual_clone);
        for (entries, semantic_item) in extracted.item_semantics {
            let semantic_count = self.semantics.len();
            for (key, value) in entries {
                self.semantics.insert(key, value);
            }
            if self.semantics.len() != semantic_count {
                self.graph.pin_semantic_item(rel, &semantic_item)?;
            }
        }
        Ok(())
    }
    fn name(&self, n: &str) -> Result<String, String> {
        Ok(match n {
            "Vec" | "Option" | "Box" | "String" | "bool" | "u8" | "u16" | "u32" | "u64"
            | "u128" | "usize" | "i8" | "i16" | "i32" | "i64" | "f32" | "f64" => n.into(),
            "T" => "T".into(),
            "BTreeMap" | "BTreeSet" | "VecDeque" => format!("std::collections::{n}"),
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
                    "crates/oasis7_world_state_records/src/events/domain_event.rs",
                    "crates/oasis7_world_state_records/src/events/domain_event_rejections.rs",
                ]
                .contains(&p)
                {
                    format!("crate::events::{n}")
                } else if p == "crates/oasis7_world_state_records/src/effect.rs" {
                    format!("crate::effect::{n}")
                } else if p == "crates/oasis7_world_state_records/src/capability_authorization.rs" {
                    format!("crate::capability_authorization::{n}")
                } else if p == "crates/oasis7_world_state_records/src/rollback_records.rs" {
                    format!("crate::snapshot::{n}")
                } else if [
                    "crates/oasis7_world_state_records/src/industry_records.rs",
                    "crates/oasis7_world_state/src/state/industry_state.rs",
                    "crates/oasis7_world_state_owned_graph/src/state/module_admission_freeze.rs",
                ]
                .contains(&p)
                {
                    format!("crate::state::{n}")
                } else if let Some(file) = p
                    .strip_prefix("crates/oasis7_world_state/src/")
                    .or_else(|| p.strip_prefix("crates/oasis7_world_state_owned_graph/src/"))
                    .or_else(|| p.strip_prefix("crates/oasis7_world_state_records/src/"))
                {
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
                } else if p == "crates/oasis7_client_api/src/world_service_wire.rs"
                    && [
                        "CognitionIntentV1",
                        "CognitionCausalProposalV1",
                        "SchedulerOperationV1",
                        "SchedulerIntentV1",
                        "WorldServicePayloadV1",
                    ]
                    .contains(&n)
                {
                    format!("oasis7_client_api::world_service_wire::{n}")
                } else if p.starts_with("crates/oasis7_client_api/src/world_service") {
                    format!("crate::service_admission::{n}")
                } else if p.starts_with("crates/oasis7_agent_api/src/world_quote/") {
                    format!("oasis7_agent_api::world_quote::{n}")
                } else if p == "crates/oasis7_agent_api/src/legacy_economy.rs" {
                    format!("oasis7_agent_api::legacy_economy::{n}")
                } else if p == "crates/oasis7_agent_api/src/legacy_scheduler.rs" {
                    format!("oasis7_agent_api::legacy_scheduler::{n}")
                } else if p == "crates/oasis7_agent_api/src/world_cognition.rs" {
                    format!("oasis7_agent_api::world_cognition::{n}")
                } else if [
                    "crates/oasis7_agent_api/src/cognition.rs",
                    "crates/oasis7_agent_api/src/economy.rs",
                    "crates/oasis7_agent_api/src/provider.rs",
                    "crates/oasis7_agent_api/src/recipe_substitution.rs",
                ]
                .contains(&p)
                {
                    format!("oasis7_agent_api::{n}")
                } else if p.starts_with("crates/oasis7_agent_api/src/game/")
                    || p == "crates/oasis7_agent_api/src/game.rs"
                {
                    format!("oasis7_agent_api::game::{n}")
                } else if p == "crates/oasis7_domain_types/src/world_entity.rs" {
                    format!("oasis7_agent_api::world_entity::{n}")
                } else if p == "crates/oasis7_domain_types/src/world_resource.rs"
                    && n == "ResourceStock"
                {
                    format!("oasis7_agent_api::world_resource::{n}")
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
                } else if [
                    "crates/oasis7_proto/src/viewer.rs",
                    "crates/oasis7_proto/src/viewer/negotiation.rs",
                    "crates/oasis7_proto/src/canonical_agent_chat.rs",
                ]
                .contains(&p)
                {
                    format!("oasis7_proto::viewer::{n}")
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
        if file == Path::new("crates/oasis7_client_api/src/world_service.rs")
            && t.to_token_stream().to_string() == "T"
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
        if !["SignedReadRequest", "SubmitIntentRequest"].contains(&name)
            || file != Path::new("crates/oasis7_client_api/src/world_service.rs")
            || st.generics.where_clause.is_some()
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
}

fn closed_model(root: &Path) -> Result<(Model, String), String> {
    #[cfg(test)]
    {
        use std::cell::RefCell;
        thread_local! {
            static WORKSPACE_CLOSED_MODEL: RefCell<Option<(PathBuf, Model, String)>> =
                const { RefCell::new(None) };
        }
        let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        if root == workspace_root {
            if let Some(cached) = WORKSPACE_CLOSED_MODEL.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .filter(|(cached_root, _, _)| cached_root == root)
                    .map(|(_, model, source)| (model.clone(), source.clone()))
            }) {
                return Ok(cached);
            }
            let (loaded_model, loaded_source) = closed_model_uncached(root)?;
            WORKSPACE_CLOSED_MODEL.with(|slot| {
                *slot.borrow_mut() =
                    Some((root.to_owned(), loaded_model.clone(), loaded_source.clone()));
            });
            return Ok((loaded_model, loaded_source));
        }
    }
    closed_model_uncached(root)
}

fn closed_model_uncached(root: &Path) -> Result<(Model, String), String> {
    let model = Model::load(root)?;
    // Resolve every generated outlet and field before checking the explicit
    // semantic contracts. A changed binding is never approved by regeneration.
    let source = model.generate()?;
    model.generate_grant_json()?;
    shared_seed::verify(&model)?;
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

fn run() -> Result<(), String> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.iter().any(|a| {
        a.starts_with("--")
            && ![
                "--check",
                "--inspect-contracts",
                "--inspect-graph",
                "--inspect-wire-contracts",
                "--inspect-wire-graph",
                "--inspect-legacy-concrete-serde",
                "--inspect-registration-contracts",
                "--owned-graph",
                "--industrial-profile",
                "--rule-json",
            ]
            .contains(&a.as_str())
    }) {
        return Err("unknown generator option".into());
    }
    let root = args
        .iter()
        .find(|a| !a.starts_with("--"))
        .map(PathBuf::from)
        .unwrap_or(std::env::current_dir().map_err(|e| e.to_string())?);
    if args.iter().any(|a| a == "--inspect-legacy-concrete-serde") {
        if args
            .iter()
            .any(|a| a.starts_with("--") && a != "--inspect-legacy-concrete-serde")
        {
            return Err("legacy concrete inspection cannot combine generator modes".into());
        }
        return bindings::Graph::inspect_legacy_concrete_serde(&root);
    }
    if let Some(mode) = args
        .iter()
        .find(|arg| matches!(arg.as_str(), "--owned-graph" | "--industrial-profile"))
    {
        return owned_graph::run(&root, &args, mode);
    }
    if args.iter().any(|a| a == "--inspect-registration-contracts") {
        if args
            .iter()
            .any(|a| a.starts_with("--") && a != "--inspect-registration-contracts")
        {
            return Err("registration inspection cannot combine generator modes".into());
        }
        return registration::inspect(&root);
    }
    if args.iter().any(|a| a == "--rule-json") {
        return rule_json::produce(&root, args.iter().any(|a| a == "--check"));
    }
    if args.iter().any(|a| a == "--inspect-wire-graph") {
        return wire_profile::inspect_graph(&root);
    }
    if args.iter().any(|a| a == "--inspect-wire-contracts") {
        return wire_profile::inspect(&root);
    }
    if args.iter().any(|a| a == "--inspect-graph") {
        print!("{}", closed_model(&root)?.0.graph.inspect());
        return Ok(());
    }
    let check = args.iter().any(|a| a == "--check");
    let inspect = args.iter().any(|a| a == "--inspect-contracts");
    produce_all(&root, check, inspect)
}
fn produce_all(root: &Path, check: bool, inspect: bool) -> Result<(), String> {
    produce(root, check, inspect)?;
    if !inspect {
        prepare_profile::produce(root, check)?;
        action_json_profile::produce(root, check)?;
        rule_json::produce(root, check)?;
        legacy_correlation_seed::produce(root, check)?;
        action_serialize_gen::produce(root, check)?;
        action_labels_gen::produce(root, check)?;
    }
    Ok(())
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

#[cfg(test)]
pub(crate) fn test_temp_root() -> PathBuf {
    if let Some(dir) = std::env::var_os("RUNNER_TEMP").map(PathBuf::from)
        && dir.is_dir()
        && !dir
            .symlink_metadata()
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(true)
    {
        return dir;
    }
    std::env::temp_dir()
}

#[cfg(test)]
pub(crate) fn run_on_cached_test_worker(job: impl FnOnce() + Send + 'static) {
    use std::any::Any;
    use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
    use std::sync::{Arc, Mutex, OnceLock, mpsc};
    type PanicPayload = Box<dyn Any + Send + 'static>;
    type TaskResult = Result<(), PanicPayload>;
    type TaskFn = Box<dyn FnOnce() + Send + 'static>;
    type WorkItem = (TaskFn, mpsc::SyncSender<TaskResult>);
    static POOL: OnceLock<mpsc::Sender<WorkItem>> = OnceLock::new();
    let sender = POOL.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<WorkItem>();
        let shared_rx = Arc::new(Mutex::new(rx));
        let workers = std::thread::available_parallelism()
            .map(|n| n.get().clamp(1, 4))
            .unwrap_or(2);
        for index in 0..workers {
            let rx = Arc::clone(&shared_rx);
            std::thread::Builder::new()
                .name(format!("action-seed-test-worker-{index}"))
                .stack_size(16 << 20)
                .spawn(move || {
                    while let Ok((task, reply)) = {
                        let guard = rx.lock().unwrap();
                        guard.recv()
                    } {
                        let outcome = catch_unwind(AssertUnwindSafe(task));
                        let _ = reply.send(outcome);
                    }
                })
                .expect("spawn action_seed_codegen test worker");
        }
        tx
    });
    let (reply_tx, reply_rx) = mpsc::sync_channel(1);
    sender
        .send((Box::new(job), reply_tx))
        .expect("dispatch action_seed_codegen test worker");
    if let Err(payload) = reply_rx
        .recv()
        .expect("join action_seed_codegen test worker")
    {
        resume_unwind(payload);
    }
}

#[derive(Clone)]
struct ExtractedModelFile {
    aliases: Vec<(String, String)>,
    types: Vec<(String, Decl)>,
    defaults: Vec<(String, syn::Expr)>,
    item_semantics: Vec<(Vec<(String, String)>, Item)>,
    manual_defaults: BTreeSet<String>,
    manual_order: BTreeSet<String>,
    manual_drop: BTreeSet<String>,
    manual_clone: BTreeSet<String>,
}

#[cfg(not(test))]
fn extract_model_file(rel: &Path, source: &str) -> Result<ExtractedModelFile, String> {
    extract_model_file_uncached(rel, source)
}

#[cfg(test)]
fn extract_model_file(rel: &Path, source: &str) -> Result<ExtractedModelFile, String> {
    use std::cell::RefCell;
    use std::collections::HashMap;
    type FileKey = (PathBuf, ContentKey);
    type FileExtractCache = HashMap<FileKey, Result<ExtractedModelFile, String>>;
    thread_local! {
        static FILE_CACHE: RefCell<FileExtractCache> = RefCell::new(HashMap::new());
    }
    let key = (
        rel.to_owned(),
        (*blake3::hash(source.as_bytes()).as_bytes(), source.len()),
    );
    if let Some(cached) = FILE_CACHE.with(|cache| cache.borrow().get(&key).cloned()) {
        return cached;
    }
    let extracted = extract_model_file_uncached(rel, source);
    FILE_CACHE.with(|cache| {
        cache.borrow_mut().insert(key, extracted.clone());
    });
    extracted
}

fn extract_model_file_uncached(rel: &Path, source: &str) -> Result<ExtractedModelFile, String> {
    let f = parse_rust_file(source).map_err(|e| e.to_string())?;
    let mut aliases = Vec::new();
    collect_aliases(&f.items, &mut aliases)?;
    let mut types = Vec::new();
    let mut defaults = Vec::new();
    let mut item_semantics = Vec::new();
    let mut manual_defaults = BTreeSet::new();
    let mut manual_order = BTreeSet::new();
    let mut manual_drop = BTreeSet::new();
    let mut manual_clone = BTreeSet::new();
    let semantic_family = if rel
        .starts_with("crates/oasis7_world_state_records/src/events/domain_event/behavior")
        || rel == Path::new("crates/oasis7_world_state_records/src/events/domain_event/behavior.rs")
    {
        Some("DomainEventBehavior")
    } else if rel
        .starts_with("crates/oasis7_world_state_records/src/events/domain_event/serialization")
        || rel
            == Path::new(
                "crates/oasis7_world_state_records/src/events/domain_event/serialization.rs",
            )
    {
        Some("DomainEvent")
    } else if rel.file_name().and_then(|p| p.to_str()).is_some_and(|p| {
        p == "action_serialize.rs"
            || (p.starts_with("generated_action_serialize") && !p.contains("test"))
    }) {
        Some("Action")
    } else {
        None
    };

    for item in f.items {
        let mut entries = Vec::new();
        let semantic_item = item.clone();
        let is_cfg_test = match &item {
            Item::Fn(i) => &i.attrs,
            Item::Impl(i) => &i.attrs,
            Item::Struct(i) => &i.attrs,
            Item::Enum(i) => &i.attrs,
            _ => &[][..],
        }
        .iter()
        .any(|a| a.path().is_ident("cfg") && a.to_token_stream().to_string() == "# [cfg (test)]");
        if let Some(semantic_family) = semantic_family
            && !is_cfg_test
        {
            let key = match &item {
                Item::Fn(f) if semantic_family == "DomainEventBehavior" && f.sig.ident == "fmt" => {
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
                entries.push((key, item.to_token_stream().to_string()));
            }
        }

        match item {
            Item::Struct(st) if st.ident == "GeoPosRepr" => {
                entries.push(("GeoPos.GeoPosRepr".into(), st.to_token_stream().to_string()));
            }
            Item::Enum(en) if en.ident == "GeoCoordValue" => {
                entries.push((
                    "GeoPos.GeoCoordValue".into(),
                    en.to_token_stream().to_string(),
                ));
            }
            Item::Struct(s) if matches!(s.vis, syn::Visibility::Public(_)) => {
                let n = s.ident.to_string();
                if n == "GeoPos" {
                    entries.push(("GeoPos.declaration".into(), s.to_token_stream().to_string()));
                }
                types.push((n, Decl::Struct(s)));
            }
            Item::Enum(e) if matches!(e.vis, syn::Visibility::Public(_)) => {
                types.push((e.ident.to_string(), Decl::Enum(e)));
            }
            Item::Fn(f) if f.sig.ident.to_string().starts_with("default_") => {
                if let [syn::Stmt::Expr(e, None)] = f.block.stmts.as_slice() {
                    defaults.push((f.sig.ident.to_string(), e.clone()));
                }
            }
            Item::Fn(f) if f.sig.ident == "required_stop_intent" => {
                entries.push((
                    "GameTaskCloseConditionsV2.required_stop_intent".into(),
                    f.to_token_stream().to_string(),
                ));
            }
            Item::Fn(f) if f.sig.ident == "is_legacy_claim_contract_version" => {
                entries.push((
                    "DomainEvent.is_legacy_claim_contract_version".into(),
                    f.to_token_stream().to_string(),
                ));
            }
            Item::Fn(f) if f.sig.ident == "unique_signatures" => {
                entries.push((
                    "GovernanceAuthorizationV1.unique_signatures".into(),
                    f.to_token_stream().to_string(),
                ));
            }
            Item::Impl(i) => {
                if let Type::Path(t) = &*i.self_ty {
                    let n = t.path.segments.last().unwrap().ident.to_string();
                    let clone_trait = i.trait_.as_ref().is_some_and(|(_, path, _)| {
                        path.segments
                            .last()
                            .is_some_and(|segment| segment.ident == "Clone")
                    });
                    let clone_method = i.trait_.is_none()
                        && i.items.iter().any(|item| {
                            matches!(item, syn::ImplItem::Fn(method)
                            if method.sig.ident == "clone" || method.sig.ident == "clone_from")
                        });
                    if clone_trait || clone_method {
                        manual_clone.insert(n.clone());
                    }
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
                                    entries.push((
                                        format!("{n}.{method_name}"),
                                        method.to_token_stream().to_string(),
                                    ));
                                }
                            }
                        }
                    }
                    if n == "DomainEvent"
                        && i.trait_
                            .as_ref()
                            .is_some_and(|(_, path, _)| path.is_ident("PartialEq"))
                    {
                        entries.push((
                            "DomainEvent.PartialEq".into(),
                            i.to_token_stream().to_string(),
                        ));
                    }
                    if matches!(n.as_str(), "DecimalU64" | "DecimalU128")
                        && rel == Path::new("crates/oasis7_agent_api/src/game.rs")
                        && let Some((_, tr, _)) = &i.trait_
                    {
                        let name = tr.segments.last().unwrap().ident.to_string();
                        if ["Serialize", "Deserialize"].contains(&name.as_str()) {
                            entries.push((format!("{n}.{name}"), i.to_token_stream().to_string()));
                        }
                    }
                    if n == "GeoPos"
                        && i.trait_.as_ref().is_some_and(|(_, p, _)| {
                            p.segments.last().unwrap().ident == "Deserialize"
                        })
                    {
                        entries
                            .push(("GeoPos.Deserialize".into(), i.to_token_stream().to_string()));
                    }
                    if n == "ModuleSchemaDeclarations" && i.trait_.is_none() {
                        entries.push((
                            "ModuleSchemaDeclarations.is_empty".into(),
                            i.to_token_stream().to_string(),
                        ));
                    }
                    if n == "GeoCoordValue" && i.trait_.is_none() {
                        entries.push(("GeoPos.into_i64".into(), i.to_token_stream().to_string()));
                    }

                    if let Some((_, tr, _)) = &i.trait_ {
                        let name = tr.segments.last().unwrap().ident.to_string();
                        if name == "Default" {
                            manual_defaults.insert(n.clone());
                        }
                        if ["Ord", "PartialOrd", "Eq", "PartialEq"].contains(&name.as_str()) {
                            manual_order.insert(n.clone());
                        }
                        if name == "Drop" {
                            manual_drop.insert(n.clone());
                        }
                        if n == "MaterialLedgerId"
                            && ["Serialize", "Display"].contains(&name.as_str())
                        {
                            entries.push((format!("{n}.{name}"), i.to_token_stream().to_string()));
                        }
                    }

                    if i.trait_
                        .as_ref()
                        .is_some_and(|(_, p, _)| p.segments.last().unwrap().ident == "Default")
                        && ["ModuleLimits", "GameplayContract"].contains(&n.as_str())
                    {
                        entries.push((format!("{n}.Default"), i.to_token_stream().to_string()));
                    }
                    if n == "MaterialLedgerId"
                        && i.trait_
                            .as_ref()
                            .is_some_and(|(_, p, _)| p.segments.last().unwrap().ident == "TryFrom")
                    {
                        entries.push((
                            "MaterialLedgerId.TryFrom".into(),
                            i.to_token_stream().to_string(),
                        ));
                    }
                }
            }
            _ => {}
        }
        if !entries.is_empty() {
            item_semantics.push((entries, semantic_item));
        }
    }

    Ok(ExtractedModelFile {
        aliases,
        types,
        defaults,
        item_semantics,
        manual_defaults,
        manual_order,
        manual_drop,
        manual_clone,
    })
}
fn main() {
    if let Err(e) = run() {
        eprintln!("action-seed-codegen: {e}");
        std::process::exit(1)
    }
}

#[cfg(test)]
mod action_evolution_drill_tests;
#[cfg(test)]
mod effect_tests;
#[cfg(test)]
mod method_scope_tests;
