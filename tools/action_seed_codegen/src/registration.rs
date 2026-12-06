//! One-source admission plan for the original registration constructors.
//! This is a closed Rust-expression evaluator, not a second default-value table.
use super::{Decl, Model};
use quote::ToTokens;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
use syn::{Expr, Fields, GenericArgument, Item, Member, PathArguments, Stmt, Type};

#[derive(Clone, Debug, Default)]
struct Plan {
    allocations: Vec<String>,
    text_bytes: usize,
    dynamic_texts: usize,
    visits: usize,
    depth: usize,
}
impl Plan {
    fn node(depth: usize) -> Self {
        Self {
            visits: 1,
            depth,
            ..Self::default()
        }
    }
    fn merge(&mut self, other: Self) {
        self.allocations.extend(other.allocations);
        self.text_bytes += other.text_bytes;
        self.dynamic_texts += other.dynamic_texts;
        self.visits += other.visits;
        self.depth = self.depth.max(other.depth);
    }
}
#[derive(Clone)]
enum Binding {
    Scalar,
    Text,
    Constructed(Plan),
}
struct Audit<'a> {
    root: &'a Path,
    model: &'a Model,
    contracts: BTreeMap<String, String>,
    active: Vec<String>,
}
fn name(ty: &Type) -> Result<String, String> {
    let Type::Path(p) = ty else {
        return Err("registration non-path storage type".into());
    };
    if p.qself.is_some() {
        return Err("registration qualified storage type".into());
    }
    Ok(p.path
        .segments
        .last()
        .ok_or("empty registration type")?
        .ident
        .to_string())
}
fn argument(ty: &Type) -> Result<Type, String> {
    let Type::Path(p) = ty else {
        return Err("registration container type".into());
    };
    let PathArguments::AngleBracketed(args) = &p.path.segments.last().unwrap().arguments else {
        return Err("registration container argument".into());
    };
    if args.args.len() != 1 {
        return Err("registration single container argument".into());
    }
    let GenericArgument::Type(t) = args.args.first().unwrap() else {
        return Err("registration non-type argument".into());
    };
    Ok(t.clone())
}
fn path_name(expr: &Expr) -> Option<String> {
    if let Expr::Path(p) = expr {
        if p.qself.is_none() {
            return p.path.segments.last().map(|p| p.ident.to_string());
        }
    }
    None
}
impl Audit<'_> {
    fn canonical_type(&self, file: &Path, ty: &Type) -> Result<String, String> {
        // These original storage exports are outside the Action wire's export
        // namespace. Verify their identity through the same Model graph.
        let base = name(ty)?;
        let special = match base.as_str() {
            "RobotBodySpec" => Some("oasis7_agent_api::world_entity::RobotBodySpec"),
            "ResourceStock" => Some("oasis7_agent_api::world_resource::ResourceStock"),
            "VecDeque" => Some("std::collections::VecDeque"),
            _ => None,
        };
        if let Some(special) = special {
            let mut out = special.to_string();
            if base == "VecDeque" {
                out += &format!("<{}>", self.model.ty(&argument(ty)?)?);
            }
            self.model.graph.verify_type(file, ty, &out)?;
            Ok(out)
        } else {
            self.model.ty_at(file, ty)
        }
    }
    fn schema(&mut self, kind: &str) -> Result<(PathBuf, syn::ItemStruct), String> {
        let (file, decl) = self
            .model
            .types
            .get(kind)
            .ok_or_else(|| format!("registration unknown type {kind}"))?;
        let Decl::Struct(st) = decl else {
            return Err(format!("registration expected struct {kind}"));
        };
        if !st.generics.params.is_empty()
            || st.generics.where_clause.is_some()
            || !matches!(st.fields, Fields::Named(_))
        {
            return Err(format!("registration unsupported storage shape {kind}"));
        }
        if self.model.manual_drop.contains(kind) || self.model.manual_clone.contains(kind) {
            return Err(format!("registration unreviewed Clone/Drop {kind}"));
        }
        self.model.graph.verify_derives(file, &st.attrs)?;
        self.contracts
            .insert(format!("type.{kind}"), st.to_token_stream().to_string());
        Ok((file.clone(), st.clone()))
    }
    fn constructor(
        &mut self,
        kind: &str,
        method: &str,
        is_default: bool,
        bindings: Vec<Binding>,
        depth: usize,
    ) -> Result<Plan, String> {
        let (file, _) = self.schema(kind)?;
        let source = std::fs::read_to_string(self.root.join(&file)).map_err(|e| e.to_string())?;
        let parsed = syn::parse_file(&source).map_err(|e| e.to_string())?;
        let mut found = None;
        for item in parsed.items {
            let Item::Impl(imp) = item else {
                continue;
            };
            if name(&imp.self_ty).ok().as_deref() != Some(kind) {
                continue;
            }
            let matching = if is_default {
                imp.trait_.as_ref().is_some_and(|(_, p, _)| {
                    p.segments.last().is_some_and(|s| s.ident == "Default")
                })
            } else {
                imp.trait_.is_none()
            };
            if !matching {
                continue;
            }
            for item in &imp.items {
                if let syn::ImplItem::Fn(f) = item {
                    if f.sig.ident == method {
                        if found.is_some() {
                            return Err(format!(
                                "registration ambiguous constructor {kind}.{method}"
                            ));
                        }
                        if !imp.attrs.is_empty()
                            || !imp.generics.params.is_empty()
                            || !f.attrs.is_empty()
                            || f.sig.asyncness.is_some()
                            || f.sig.unsafety.is_some()
                            || !f.sig.generics.params.is_empty()
                            || f.sig.variadic.is_some()
                        {
                            return Err(format!(
                                "registration unsupported constructor signature {kind}.{method}"
                            ));
                        }
                        found = Some(f.clone());
                    }
                }
            }
        }
        let function =
            found.ok_or_else(|| format!("registration constructor missing {kind}.{method}"))?;
        if function.sig.inputs.len() != bindings.len() {
            return Err(format!("registration argument count {kind}.{method}"));
        }
        let mut env = BTreeMap::new();
        for (arg, binding) in function.sig.inputs.iter().zip(bindings) {
            let syn::FnArg::Typed(arg) = arg else {
                return Err("registration receiver".into());
            };
            let syn::Pat::Ident(id) = &*arg.pat else {
                return Err("registration argument pattern".into());
            };
            if id.by_ref.is_some() || id.mutability.is_some() || id.subpat.is_some() {
                return Err("registration argument binding".into());
            }
            match &binding {
                Binding::Text if arg.ty.to_token_stream().to_string() != "impl Into < String >" => {
                    return Err("registration dynamic text argument contract".into());
                }
                Binding::Text => {
                    self.model.graph.verify_type(
                        &file,
                        &syn::parse_quote!(Into),
                        "core::convert::Into",
                    )?;
                }
                Binding::Scalar => {
                    let canonical = self.canonical_type(&file, &arg.ty)?;
                    if canonical != "u64" && canonical != "oasis7_agent_api::world_action::GeoPos" {
                        return Err("registration scalar argument contract".into());
                    }
                    if name(&arg.ty)? == "GeoPos" {
                        let (_, declaration) = self
                            .model
                            .types
                            .get("GeoPos")
                            .ok_or("registration GeoPos")?;
                        if !Model::derived(declaration, "Copy") {
                            return Err("registration position must remain Copy".into());
                        }
                        self.contracts.insert(
                            "type.GeoPos".into(),
                            match declaration {
                                Decl::Struct(st) => st.to_token_stream().to_string(),
                                Decl::Enum(_) => return Err("registration position shape".into()),
                            },
                        );
                    }
                }
                Binding::Constructed(_) if name(&arg.ty)? != "AgentState" => {
                    return Err("registration state argument contract".into());
                }
                _ => {}
            }
            env.insert(id.ident.to_string(), binding);
        }
        self.contracts.insert(
            format!("constructor.{kind}.{method}"),
            function.to_token_stream().to_string(),
        );
        if function.block.stmts.len() != 1 {
            return Err(format!(
                "registration constructor statement {kind}.{method}"
            ));
        }
        let Stmt::Expr(expr, None) = &function.block.stmts[0] else {
            return Err("registration constructor return expression".into());
        };
        let key = format!("{kind}.{method}");
        if self.active.contains(&key) {
            return Err(format!("registration recursive constructor {key}"));
        }
        self.active.push(key);
        let result = self.object(kind, expr, &env, depth);
        self.active.pop();
        result
    }
    fn constant(&mut self, file: &Path, id: &str) -> Result<Expr, String> {
        let source = std::fs::read_to_string(self.root.join(file)).map_err(|e| e.to_string())?;
        let parsed = syn::parse_file(&source).map_err(|e| e.to_string())?;
        let mut found = None;
        for item in parsed.items {
            if let Item::Const(value) = item {
                if value.ident == id {
                    if found.is_some() || !value.attrs.is_empty() {
                        return Err(format!("registration ambiguous/attributed constant {id}"));
                    }
                    self.contracts.insert(
                        format!("constant.{}.{id}", file.display()),
                        value.to_token_stream().to_string(),
                    );
                    found = Some(*value.expr);
                }
            }
        }
        found.ok_or_else(|| format!("registration unclosed constant {id}"))
    }
    fn text(
        &mut self,
        file: &Path,
        expr: &Expr,
        env: &BTreeMap<String, Binding>,
        depth: usize,
    ) -> Result<Plan, String> {
        if let Expr::Lit(lit) = expr {
            if let syn::Lit::Str(text) = &lit.lit {
                return Ok(Plan {
                    text_bytes: text.value().len(),
                    ..Plan::node(depth)
                });
            }
        }
        if let Some(id) = path_name(expr) {
            let Expr::Path(path) = expr else {
                unreachable!()
            };
            if path.path.segments.len() != 1 {
                return Err("registration qualified text source".into());
            }
            if matches!(env.get(&id), Some(Binding::Text)) {
                return Ok(Plan {
                    dynamic_texts: 1,
                    ..Plan::node(depth)
                });
            }
            let value = self.constant(file, &id)?;
            if !matches!(value, Expr::Lit(_)) {
                return Err("registration nonliteral text constant".into());
            }
            return self.text(file, &value, env, depth);
        }
        Err("registration unknown text expression".into())
    }
    fn object(
        &mut self,
        kind: &str,
        expr: &Expr,
        env: &BTreeMap<String, Binding>,
        depth: usize,
    ) -> Result<Plan, String> {
        let (file, st) = self.schema(kind)?;
        let Expr::Struct(value) = expr else {
            return Err(format!("registration expected struct expression {kind}"));
        };
        if value.qself.is_some() || value.rest.is_some() || !value.attrs.is_empty() {
            return Err("registration struct update/attributes".into());
        }
        let actual = value
            .path
            .segments
            .last()
            .ok_or("registration struct path")?
            .ident
            .to_string();
        if actual != "Self" && actual != kind {
            return Err(format!("registration wrong struct identity {actual}"));
        }
        let expected_ty: Type = syn::parse_str(kind).map_err(|e| format!("{e}"))?;
        self.canonical_type(&file, &expected_ty)?;
        let mut fields = BTreeMap::new();
        for field in &value.fields {
            let Member::Named(member) = &field.member else {
                return Err("registration tuple field".into());
            };
            if !field.attrs.is_empty() || fields.insert(member.to_string(), &field.expr).is_some() {
                return Err("registration duplicate/attributed field".into());
            }
        }
        if fields.len() != st.fields.len() {
            return Err(format!("registration storage field coverage {kind}"));
        }
        let mut plan = Plan::node(depth);
        for field in &st.fields {
            let id = field.ident.as_ref().unwrap().to_string();
            self.canonical_type(&file, &field.ty)?;
            let value = fields
                .remove(&id)
                .ok_or_else(|| format!("registration missing storage field {kind}.{id}"))?;
            plan.merge(self.value(&file, &field.ty, value, env, depth + 1)?);
        }
        Ok(plan)
    }
    fn default_value(&mut self, ty: &Type, depth: usize) -> Result<Plan, String> {
        let kind = name(ty)?;
        match kind.as_str() {
            "AgentBodyState" | "RobotBodySpec" => {
                self.constructor(&kind, "default", true, vec![], depth)
            }
            "String" | "Vec" | "VecDeque" | "BTreeMap" | "Option" => Ok(Plan::node(depth)),
            "u8" | "u16" | "u32" | "u64" | "usize" | "i8" | "i16" | "i32" | "i64" | "bool" => {
                Ok(Plan::node(depth))
            }
            _ => {
                let (file, st) = self.schema(&kind)?;
                let decl = &self.model.types[&kind].1;
                if self.model.manual_defaults.contains(&kind) || !Model::derived(decl, "Default") {
                    return Err(format!("registration unreviewed default {kind}"));
                }
                let mut plan = Plan::node(depth);
                for field in &st.fields {
                    self.canonical_type(&file, &field.ty)?;
                    plan.merge(self.default_value(&field.ty, depth + 1)?);
                }
                Ok(plan)
            }
        }
    }
    fn option_variant(&self, file: &Path, expr: &Expr, variant: &str) -> Result<(), String> {
        let Expr::Path(path) = expr else {
            return Err("registration Option constructor path".into());
        };
        if path.qself.is_some() || !path.path.is_ident(variant) {
            return Err("registration qualified Option constructor".into());
        }
        let original: Type = syn::parse2(path.to_token_stream()).map_err(|e| e.to_string())?;
        self.model
            .graph
            .verify_type(file, &original, &format!("core::option::Option::{variant}"))
    }
    fn scalar_enum(
        &mut self,
        file: &Path,
        kind: &str,
        variant: &str,
        depth: usize,
    ) -> Result<Plan, String> {
        let (enum_file, decl) = self.model.types.get(kind).ok_or("registration enum type")?;
        let Decl::Enum(en) = decl else {
            return Err("registration scalar enum identity".into());
        };
        if self.model.manual_clone.contains(kind) || self.model.manual_drop.contains(kind) {
            return Err(format!("registration unreviewed enum Clone/Drop {kind}"));
        }
        self.model
            .graph
            .verify_export(file, kind, &self.model.name(kind)?)?;
        self.model.graph.verify_derives(enum_file, &en.attrs)?;
        if !en
            .variants
            .iter()
            .any(|v| v.ident == variant && matches!(v.fields, Fields::Unit))
        {
            return Err("registration non-unit enum value".into());
        }
        self.contracts
            .insert(format!("type.{kind}"), en.to_token_stream().to_string());
        Ok(Plan::node(depth))
    }
    fn value(
        &mut self,
        file: &Path,
        ty: &Type,
        expr: &Expr,
        env: &BTreeMap<String, Binding>,
        depth: usize,
    ) -> Result<Plan, String> {
        let kind = name(ty)?;
        match expr {
            Expr::MethodCall(call)
                if call.args.is_empty()
                    && call.turbofish.is_none()
                    && (call.method == "to_string" || call.method == "into")
                    && kind == "String" =>
            {
                self.model.graph.verify_registration_text_scope(file)?;
                self.text(file, &call.receiver, env, depth)
            }
            Expr::Struct(_) => self.object(&kind, expr, env, depth),
            Expr::Macro(mac) if mac.mac.path.is_ident("vec") && kind == "Vec" => {
                self.model.graph.verify_registration_vec(file, &mac.mac)?;
                use syn::parse::Parser;
                let values = syn::punctuated::Punctuated::<Expr, syn::Token![,]>::parse_terminated
                    .parse2(mac.mac.tokens.clone())
                    .map_err(|_| "registration unsupported vec syntax")?;
                let element = argument(ty)?;
                let canonical = self.canonical_type(file, &element)?;
                let mut plan = Plan::node(depth);
                plan.allocations
                    .push(format!("mul({}, size_of::<{canonical}>())?", values.len()));
                for value in values {
                    plan.merge(self.value(file, &element, &value, env, depth + 1)?);
                }
                Ok(plan)
            }
            Expr::Call(call) if call.args.is_empty() => {
                let Expr::Path(path) = &*call.func else {
                    return Err("registration dynamic call".into());
                };
                if path.qself.is_some() || path.path.segments.len() != 2 {
                    return Err("registration call identity".into());
                }
                let receiver = path.path.segments[0].ident.to_string();
                let method = path.path.segments[1].ident.to_string();
                if receiver != kind {
                    return Err(format!("registration call type mismatch {receiver}/{kind}"));
                }
                if method == "default" {
                    self.model.graph.verify_registration_default(file, ty)?;
                    self.default_value(ty, depth)
                } else if method == "new" && ["Vec", "VecDeque"].contains(&kind.as_str()) {
                    Ok(Plan::node(depth))
                } else {
                    Err(format!("registration unknown call {receiver}::{method}"))
                }
            }
            Expr::Call(call)
                if path_name(&call.func).as_deref() == Some("Some")
                    && kind == "Option"
                    && call.args.len() == 1 =>
            {
                self.option_variant(file, &call.func, "Some")?;
                let mut plan = Plan::node(depth);
                plan.merge(self.value(
                    file,
                    &argument(ty)?,
                    call.args.first().unwrap(),
                    env,
                    depth + 1,
                )?);
                Ok(plan)
            }
            Expr::Path(path) => {
                let id = path_name(expr).ok_or("registration value path")?;
                if path.qself.is_some()
                    || path
                        .path
                        .segments
                        .iter()
                        .any(|p| !matches!(p.arguments, PathArguments::None))
                {
                    return Err("registration associated/generic value path".into());
                }
                if path.path.segments.len() != 1 {
                    if path.path.segments.len() == 2 && path.path.segments[0].ident == kind {
                        return self.scalar_enum(file, &kind, &id, depth);
                    }
                    return Err("registration qualified variable/constant path".into());
                }
                if let Some(binding) = env.get(&id) {
                    return match binding {
                        Binding::Constructed(plan) => Ok(plan.clone()),
                        Binding::Scalar => Ok(Plan::node(depth)),
                        Binding::Text => Err("registration implicit text clone".into()),
                    };
                }
                if id == "None" && kind == "Option" {
                    self.option_variant(file, expr, "None")?;
                    return Ok(Plan::node(depth));
                }
                let value = self.constant(file, &id)?;
                if !matches!(value, Expr::Lit(_)) {
                    return Err("registration nonliteral scalar constant".into());
                }
                self.value(file, ty, &value, env, depth)
            }
            Expr::Lit(lit)
                if matches!(lit.lit, syn::Lit::Int(_) | syn::Lit::Bool(_))
                    && [
                        "u8", "u16", "u32", "u64", "usize", "i8", "i16", "i32", "i64", "bool",
                    ]
                    .contains(&kind.as_str()) =>
            {
                Ok(Plan::node(depth))
            }
            _ => Err(format!(
                "registration unreviewed expression {}",
                expr.to_token_stream()
            )),
        }
    }
}
fn analyse(root: &Path, model: &Model) -> Result<(Plan, BTreeMap<String, String>), String> {
    let mut audit = Audit {
        root,
        model,
        contracts: BTreeMap::new(),
        active: Vec::new(),
    };
    let state = audit.constructor(
        "AgentState",
        "new",
        false,
        vec![Binding::Text, Binding::Scalar],
        1,
    )?;
    let mut cell = audit.constructor(
        "AgentCell",
        "new",
        false,
        vec![Binding::Constructed(state), Binding::Scalar],
        0,
    )?;
    cell.merge(audit.constructor("AgentActivityV1", "idle", false, vec![Binding::Scalar], 2)?);
    Ok((cell, audit.contracts))
}
fn contract_text(contracts: &BTreeMap<String, String>) -> String {
    contracts
        .iter()
        .map(|(key, value)| format!("{key} {}\n", blake3::hash(value.as_bytes())))
        .collect()
}
pub(super) fn inspect(root: &Path) -> Result<(), String> {
    let model = Model::load(root)?;
    let (plan, contracts) = analyse(root, &model)?;
    for (key, value) in &contracts {
        println!("// {key}\n{value}\n");
    }
    println!(
        "// registration allocation plan: {plan:?}\n// Reviewed contract fingerprints follow\n{}",
        contract_text(&contracts)
    );
    Ok(())
}
pub(super) fn render(root: &Path, model: &Model) -> Result<String, String> {
    let (plan, contracts) = analyse(root, model)?;
    let expected = std::fs::read_to_string(
        root.join("tools/action_seed_codegen/registration_contracts.txt"),
    )
    .map_err(|e| {
        format!(
            "registration constructor contract missing: {e}; inspect original AST before approval"
        )
    })?;
    if expected != contract_text(&contracts) {
        return Err(
            "registration constructor contract changed; review original AST before generation"
                .into(),
        );
    }
    let mut source = String::from(
        "// Generated by action_seed_codegen from original registration constructor AST.\nuse super::*;\n",
    );
    source += "pub(in crate::control_page_cbor::typed_owned_graph) fn allocation(agent_id:&str)->Result<usize>{let n=size_of::<crate::agent_cell::AgentCell>();";
    for allocation in &plan.allocations {
        source += &format!("let n=add(n,{allocation})?;");
    }
    source += &format!(
        "let n=add(n,{})?;add(n,mul(agent_id.len(),{})?)}}\n",
        plan.text_bytes, plan.dynamic_texts
    );
    source += &format!(
        "pub(in crate::control_page_cbor::typed_owned_graph) fn charge<C:FnMut()->bool>(ctx:&mut ControlPageContext<'_,C>,agent_id:&str)->Result<()>{{let bytes=add({},mul(agent_id.len(),{})?)?;ctx.charge_work_at_depth({},bytes as u64,{})}}\n",
        plan.text_bytes, plan.dynamic_texts, plan.visits, plan.depth
    );
    Ok(source)
}
#[cfg(test)]
#[path = "registration_tests.rs"]
mod tests;
